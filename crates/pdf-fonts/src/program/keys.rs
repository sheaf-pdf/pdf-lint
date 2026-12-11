//! A CFF program's keys: its glyphs' names, by its charset (Adobe's Technical Note
//! #5176, §§11, 13, 18), the glyph each code shows, by its encoding (§12), and a bare
//! CIDFont's glyph by CID (§18); read once by cff-font as the program is opened, as
//! PDFium reads them as of chromium/8152 ([`Reading::Pdfium`]), and kept for the face's
//! life, charged to the budget it was opened within. With them, read by the same
//! reading and kept as long, what its glyphs are drawn by ([`Charstrings`]): its
//! charstrings, and the glyph each Standard Encoding code names, which an accented
//! character's components are found by (`seac`, Technical Note #5177, Appendix C), a
//! table of cff-font's. Drawing a glyph looks its CID or its components up in a table,
//! never walking the charset.
//!
//! A program cff-font refuses is no program, as PDFium reads one its FreeType doesn't
//! load: so the probes of `tests/pdfium` measured for a charset or an encoding that
//! ends short of what it gives, or of a format the note hasn't, and for a predefined
//! charset short of the font's glyphs (`program-cff-keys-isoadobe-230`). So is one whose
//! encoding, of format 0 and no codes, ends the program's file
//! (`program-cff-keys-no-codes`, `-otto-no-codes-last`), which cff-font reads, its
//! data being the `CFF ` table alone in an OpenType font, whose file goes on
//! (`program-cff-keys-otto-no-codes`). So too, by the probes `program-cff-open-*`, is
//! one with a DICT's entry short of the operands PDFium reads it with (a `FontMatrix`
//! of five numbers, a `FontBBox` of three: `program-cff-draw-matrix-five`,
//! `-bbox-three`), a DICT that ends in an escape byte, a header whose offSize is past
//! 4, or a CIDFont without FDSelect. And cff-font reads on, as PDFium draws, a
//! synthetic font by its own entries (`program-cff-keys-synthetic`) and the glyphs
//! before an FDSelect's first range by the first Font DICT (`-fdselect-gap`). Where
//! its reading departs from the note and goes on, the face says so
//! ([`Keys::departs`]).

use std::mem::size_of;

use cff_font::dict::Operator;
use cff_font::{
    Encoding, EncodingFormat, Error, Exhausted, Fault, Font, FontSet, Place, Reading, Sid,
    Structure,
};
use pdf_objects::limits::Budget;

use super::charstrings::Charstrings;
use crate::cff::{charge_back, exhausted, limits, memory};
use crate::type1::Refusal;

/// What a CFF program's charset and encoding give, and what its glyphs are drawn by,
/// read once by cff-font as the program is opened (Technical Note #5176, §§12, 13, 18;
/// Technical Note #5177), held for the face's life and charged to the budget it was
/// opened within.
pub(crate) struct Keys {
    /// Whether it's a CIDFont: its Top DICT has `ROS` (§18).
    keyed: bool,
    /// Each glyph's name, in order, where it has one, as where it is: a standard
    /// string's SID, or a String INDEX string's place in the program, never a copy. A
    /// CIDFont's glyph is named by its CID read as a SID, the String INDEX's strings
    /// among them, as PDFium names one in an OpenType font (the recorded
    /// `program-otto-keyed-no-cmap` and `program-cff-keys-cid-otto-names`). None for a
    /// bare CIDFont, whose glyphs no charmap names.
    names: Box<[(u32, Name)]>,
    /// The Adobe charmap of a name-keyed font's encoding: its ID, 0 Standard, 1
    /// Expert, 2 its own; and each code's glyph, 0 for none. A name-keyed font always
    /// has an encoding (§12: the Standard Encoding where its Top DICT gives none), and
    /// this charmap where PDFium makes one of it ([`charmapped`]): of format 0 though it
    /// give no code a glyph (`program-cff-keys-no-codes-padded`), of format 1 of a range
    /// or more though none give one (`-enc1-sup-notdef`), and a predefined one where it
    /// gives a code a glyph (`-std-none-latin`, `-expert-none-latin`). None for a
    /// CIDFont, which has no encoding (§18), and where PDFium makes none, whose codes
    /// are drawn by their glyphs' names.
    encoding: Option<(u16, Box<[u32; 256]>)>,
    /// A bare CIDFont's glyph by CID, to the largest CID its charset gives: the first
    /// glyph it gives the CID (§18; the recorded `program-cid-keyed`), None where it
    /// gives none. None for a name-keyed font, whose glyphs are drawn by their numbers,
    /// and in an OpenType font, whose CIDs are its glyphs.
    cids: Option<Box<[Cid]>>,
    /// What its glyphs are drawn by: its charstrings as cff-font keeps them, the
    /// numbers of its DICTs that place them, and the glyph each Standard Encoding code
    /// names, an accented character's base or accent (`seac`, Technical Note #5177,
    /// Appendix C), by cff-font's table of PDFium's reading: the code's SID (#5176,
    /// Appendix B), then the first glyph the charset names by it; in a CIDFont the
    /// first it gives that number as a CID (`program-cff-keys-seac-cid`). A code the
    /// encoding leaves out is SID 0, `.notdef`'s, so glyph 0
    /// (`program-cff-keys-seac-unencoded`). None where no glyph has the name.
    drawn: Charstrings,
    /// Whether cff-font told a fault reading it: a departure from the note, read past.
    departs: bool,
}

/// Where a glyph's name is: a standard string, by its SID (Appendix A), or a String
/// INDEX string (§10), at its place in the program's CFF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Name {
    Standard(Sid),
    At { at: usize, len: usize },
}

/// What a CFF program's keys hold, each table as it's kept, for the tests and the fuzz
/// body to hold to what they promise, and to tell two readings of a program apart.
#[cfg(any(test, fuzzing))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Seen<'k> {
    /// Whether it's a CIDFont.
    pub(crate) keyed: bool,
    /// Each named glyph, in order, and where its name is.
    pub(crate) names: &'k [(u32, Name)],
    /// The Adobe charmap of a name-keyed font's encoding, its ID and each code's glyph.
    pub(crate) encoding: Option<(u16, &'k Codes)>,
    /// A bare CIDFont's glyph by CID.
    pub(crate) cids: Option<&'k [Cid]>,
    /// The glyph each Standard Encoding code names, as the glyphs' drawing finds it.
    pub(crate) seac: Seac,
    /// Whether cff-font told a fault reading it.
    pub(crate) departs: bool,
}

/// A row of [`Keys::names`].
type Row = (u32, Name);

/// The bytes a row of [`Keys::names`] is charged, for the tests.
#[cfg(test)]
pub(crate) const ROW_BYTES: usize = size_of::<Row>();

/// A row of the names `Charmaps` copies a face's keys into, each glyph's, in order.
type Named = (u32, Vec<u8>);

/// An entry of the names `Charmaps` copies a face's keys into, by name.
type ByName = (Vec<u8>, u32);

/// A table of each code's glyph.
type Codes = [u32; 256];

/// An entry of [`Keys::cids`]: a CID's glyph.
type Cid = Option<u16>;

/// The bytes an entry of [`Keys::cids`] is charged, for the tests.
#[cfg(test)]
pub(crate) const CID_BYTES: usize = size_of::<Cid>();

/// A table of each Standard Encoding code's glyph, [`Keys::seac`]'s answers.
#[cfg(any(test, fuzzing))]
type Seac = [Option<u16>; 256];

impl Keys {
    /// `cff`, a CFF program, bare where `bare` says, else an OpenType font's `CFF `
    /// table, read by cff-font as PDFium reads it ([`Reading::Pdfium`]), its font 0 as
    /// FreeType opens it, within what's left of `budget`; `ends` saying whether the
    /// program's file ends where `cff` does.
    ///
    /// It charges `budget`'s work what cff-font's reading does, and beside it a unit
    /// for each glyph, for its name or, in a bare CIDFont, its CID, a unit for each of
    /// the 256 codes of an encoding, and what reading its charstrings for drawing takes
    /// ([`Charstrings::of`]): a unit for each of the 256 Standard Encoding codes an
    /// accented character's components are found by, for each Font DICT and each glyph
    /// of a CIDFont's table of them, and for each byte of each DICT read for its
    /// numbers. It charges its memory what the keys keep, each table by its rows' size,
    /// what its charstrings' tables hold, and the copies a face's charmaps make of its
    /// names and its codes, each name's bytes twice, held for the face's life; while
    /// cff-font's font is held, its tables and those are held beside it within what's
    /// left of the memory.
    ///
    /// Refused as [`Refusal::Malformed`] where cff-font refuses the program, or the
    /// encoding, of format 0 and no codes, ends the file ([`ends_the_file`]), as
    /// [`Refusal::Capped`] where the work runs out, all that's left then charged, as a
    /// Type 1 program's scan does, and as [`Refusal::Budget`] where the memory does.
    /// A refusal charges no memory.
    pub(crate) fn read(
        cff: &[u8],
        bare: bool,
        ends: bool,
        budget: &mut Budget,
    ) -> Result<Keys, Refusal> {
        let mut within = cff_font::Budget::new(limits(budget));
        let mut first = None;
        let read = Keys::read_within(cff, bare, ends, &mut within, &mut first);
        charge_back(budget, &within);
        let (keys, held) = match read {
            Ok(read) => read,
            Err(Error::Exhausted(Exhausted::Work { .. })) => {
                let _ = budget.charge_work(budget.work_remaining());
                return Err(Refusal::Capped);
            }
            Err(Error::Exhausted(ran_out)) => {
                let past = exhausted(ran_out, budget);
                let past = past
                    .unwrap_or_else(|| memory(budget, budget.memory_remaining().saturating_add(1)));
                return Err(Refusal::Budget(past));
            }
            Err(_) => return Err(Refusal::Malformed),
        };
        budget.charge_memory(held).map_err(Refusal::Budget)?;
        Ok(Keys {
            departs: first.is_some(),
            ..keys
        })
    }

    /// [`Keys::read`] within `within`, the first fault in `first`: the keys, and the
    /// memory they're to be charged, which `within` held while cff-font's font was and
    /// holds no more.
    fn read_within(
        cff: &[u8],
        bare: bool,
        ends: bool,
        within: &mut cff_font::Budget,
        first: &mut Option<(Place, Fault)>,
    ) -> Result<(Keys, usize), Error> {
        let set = FontSet::read(cff, within, &mut *first)?;
        let font = set.font_as(0, Reading::Pdfium, within, &mut *first)?;
        if ends && ends_the_file(&font, cff.len()) {
            font.release(within);
            let place = Place::new(Structure::Encoding, cff.len());
            return Err(Error::Truncated { place });
        }
        let made = Keys::of(cff, &font, bare, within);
        font.release(within);
        let (keys, held) = made?;
        within.release_working(held);
        Ok((keys, held))
    }

    /// The keys of `font`, read from `cff` (bare where `bare` says), their work charged
    /// to `within` and the memory they and their copies take held by it, before
    /// they're made: and that memory, which `within` holds until it's given back. Where
    /// a charge is refused, nothing is held.
    fn of(
        cff: &[u8],
        font: &Font<'_>,
        bare: bool,
        within: &mut cff_font::Budget,
    ) -> Result<(Keys, usize), Error> {
        let keyed = font.is_cid();
        let glyphs = u16::try_from(font.glyph_count()).unwrap_or(u16::MAX);
        let charset = font.charset();
        // A bare CIDFont's glyphs are drawn by CID, and aren't named by any charmap; any
        // other font's are named.
        let by_cid = bare && keyed;
        let named = |gid: u16| match by_cid {
            true => None,
            false => name(cff, font, gid),
        };
        within.charge_work(u64::from(glyphs))?;
        // A table to the largest CID, so a CID's glyph is an index.
        let entries = match by_cid {
            true => (0..glyphs)
                .filter_map(|gid| charset.cid(gid))
                .max()
                .map_or(0, |cid| usize::from(cid) + 1),
            false => 0,
        };
        let (rows, bytes) = (0..glyphs)
            .filter_map(named)
            .fold((0usize, 0usize), |(rows, bytes), name| {
                (rows + 1, bytes.saturating_add(len(name)))
            });
        let encoding = match font.encoding().filter(|encoding| charmapped(encoding)) {
            Some(encoding) => {
                within.charge_work(256)?;
                let codes: Codes =
                    std::array::from_fn(|code| encoding.gid(code as u8).map_or(0, u32::from));
                let id = match encoding.format() {
                    EncodingFormat::Predefined(predefined) => u16::from(predefined.id()),
                    _ => 2,
                };
                Some((id, codes))
            }
            None => None,
        };
        let codes = encoding.map_or(0, |_| size_of::<Codes>());
        // What's kept, and the copies the charmaps make: a row and an entry each name,
        // its bytes in each, and the codes; a CID's entry.
        let kept = rows.saturating_mul(size_of::<Row>()).saturating_add(codes);
        let kept = kept.saturating_add(entries.saturating_mul(size_of::<Cid>()));
        let copies = (rows.saturating_mul(size_of::<Named>() + size_of::<ByName>()))
            .saturating_add(bytes.saturating_mul(2))
            .saturating_add(codes);
        let held = kept.saturating_add(copies);
        within.charge_working(held)?;
        // Its charstrings, as its glyphs are drawn, and the components' table among
        // them: what they hold is held beside the keys' own.
        let drawn = match Charstrings::of(font, within) {
            Ok(drawn) => drawn,
            Err(error) => {
                within.release_working(held);
                return Err(error);
            }
        };
        let held = held.saturating_add(drawn.held());
        let mut names = Vec::with_capacity(rows);
        names.extend((0..glyphs).filter_map(|gid| Some((u32::from(gid), named(gid)?))));
        let cids = by_cid.then(|| {
            let mut table = vec![None; entries];
            for gid in 0..glyphs {
                let entry = charset
                    .cid(gid)
                    .and_then(|cid| table.get_mut(usize::from(cid)));
                // The first glyph of a CID given more than one.
                if let Some(entry) = entry {
                    entry.get_or_insert(gid);
                }
            }
            table.into_boxed_slice()
        });
        let keys = Keys {
            keyed,
            names: names.into_boxed_slice(),
            encoding: encoding.map(|(id, codes)| (id, Box::new(codes))),
            cids,
            drawn,
            departs: false,
        };
        Ok((keys, held))
    }

    /// Whether it's a CIDFont: its Top DICT has `ROS` (§18).
    pub(crate) fn is_cid(&self) -> bool {
        self.keyed
    }

    /// Each glyph's name, in order, where it has one, copied out of `cff`, the program
    /// it was read from: the copy its reading charged.
    pub(crate) fn named(&self, cff: &[u8]) -> Vec<(u32, Vec<u8>)> {
        let mut named = Vec::with_capacity(self.names.len());
        for &(gid, name) in &self.names {
            let bytes = match name {
                Name::Standard(sid) => sid.standard(),
                Name::At { at, len } => cff.get(at..at.saturating_add(len)),
            };
            if let Some(bytes) = bytes {
                named.push((gid, bytes.to_vec()));
            }
        }
        named
    }

    /// The Adobe charmap of a name-keyed font's encoding, its ID and each code's glyph,
    /// a copy: none for a CIDFont.
    pub(crate) fn encoding(&self) -> Option<(u16, Box<[u32; 256]>)> {
        self.encoding.clone()
    }

    /// A bare CIDFont's glyph by CID ([`Keys::cids`]): each CID's first glyph, None
    /// for one its charset gives none, the table ending at the largest it gives. None
    /// where a glyph isn't found by CID: in a name-keyed font, and in an OpenType font.
    pub(crate) fn cids(&self) -> Option<&[Option<u16>]> {
        self.cids.as_deref()
    }

    /// What its glyphs are drawn by ([`Keys::drawn`]).
    pub(crate) fn charstrings(&self) -> &Charstrings {
        &self.drawn
    }

    /// The glyph an accented character's component of Standard Encoding code `code`
    /// is, as its drawing finds it ([`Keys::drawn`]): None where no glyph has the
    /// code's name, and for a code past 255. For the tests and the fuzz body: a
    /// drawing asks cff-font's table itself.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn seac(&self, code: i32) -> Option<u16> {
        self.drawn.component(u8::try_from(code).ok()?)
    }

    /// Whether cff-font read it past a departure from the note.
    pub(crate) fn departs(&self) -> bool {
        self.departs
    }

    /// What it holds, each table as it's kept ([`Seen`]).
    #[cfg(any(test, fuzzing))]
    pub(crate) fn seen(&self) -> Seen<'_> {
        Seen {
            keyed: self.keyed,
            names: &self.names,
            encoding: self.encoding.as_ref().map(|(id, codes)| (*id, &**codes)),
            cids: self.cids.as_deref(),
            seac: std::array::from_fn(|code| self.seac(code as i32)),
            departs: self.departs,
        }
    }
}

/// Whether PDFium makes a charmap of a name-keyed font's `encoding`, as of chromium/8152:
/// of one of the font's own, of format 0 whatever codes it gives
/// (`program-cff-keys-no-codes-padded`), and of format 1 where it has a range
/// (`-enc1-sup-notdef`), but not of no ranges (`-enc1-no-ranges-quotes`); and of a
/// predefined one where it gives a code a glyph (`-std-twice`), but not where it gives
/// none (`-std-none-latin`, `-expert-none-latin`). Where it makes none, a font's codes
/// are drawn by their glyphs' names, as for a font of no encoding.
fn charmapped(encoding: &Encoding) -> bool {
    match encoding.format() {
        EncodingFormat::Format0 => true,
        EncodingFormat::Format1 => encoding.entries() > 0,
        _ => (0..=u8::MAX).any(|code| encoding.gid(code).is_some()),
    }
}

/// Whether `font`'s encoding, read from a CFF of `len` bytes, is of format 0 of no codes
/// and no supplements, and ends it, its count of codes the last byte: of which PDFium
/// reads no program where its file ends there, as of chromium/8152
/// (`program-cff-keys-no-codes`, and in an OpenType font whose `CFF ` table is its
/// file's last, `-otto-no-codes-last`), and reads one with a byte after it
/// (`-no-codes-padded`, `-otto-no-codes-last-padded`) or a table after it
/// (`-otto-no-codes`).
fn ends_the_file(font: &Font<'_>, len: usize) -> bool {
    let Some(encoding) = font.encoding() else {
        return false;
    };
    let at = font.top_dict().integer(Operator::Encoding);
    let at = at.and_then(|at| usize::try_from(at).ok());
    encoding.format() == EncodingFormat::Format0
        && encoding.entries() == 0
        && !encoding.has_supplements()
        && at.and_then(|at| at.checked_add(2)) == Some(len)
}

/// Glyph `gid` of `font`'s name, read from `cff`: a name-keyed font's by its SID, a
/// CIDFont's by its CID read as one. None where the charset names none, or the SID
/// names no string.
fn name(cff: &[u8], font: &Font<'_>, gid: u16) -> Option<Name> {
    let charset = font.charset();
    let sid = match font.is_cid() {
        true => Sid::new(charset.cid(gid)?),
        false => charset.sid(gid)?,
    };
    if sid.standard().is_some() {
        return Some(Name::Standard(sid));
    }
    let string = font.string(sid)?;
    let at = (string.as_ptr() as usize).checked_sub(cff.as_ptr() as usize)?;
    cff.get(at..at.checked_add(string.len())?)?;
    Some(Name::At {
        at,
        len: string.len(),
    })
}

/// How long a name is.
fn len(name: Name) -> usize {
    match name {
        Name::Standard(sid) => sid.standard().map_or(0, <[u8]>::len),
        Name::At { len, .. } => len,
    }
}
