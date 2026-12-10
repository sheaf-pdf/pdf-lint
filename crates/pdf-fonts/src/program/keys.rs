//! A CFF program's keys: its glyphs' names, by its charset (Adobe's Technical Note
//! #5176, §§11, 13, 18), and the glyph each code shows, by its encoding (§12), read
//! once by cff-font as the program is opened, as PDFium reads them as of chromium/8152
//! ([`Reading::Pdfium`]), and kept for the face's life, charged to the budget it was
//! opened within.
//!
//! A program cff-font refuses is no program, as PDFium reads one its FreeType doesn't
//! load: so the probes of `tests/pdfium` measured for a charset or an encoding that
//! ends short of what it gives, or of a format the note hasn't. Where its reading
//! departs from the note and goes on, the face says so ([`Keys::departs`]).

use std::mem::size_of;

use cff_font::{EncodingFormat, Error, Exhausted, Fault, Font, FontSet, Place, Reading, Sid};
use pdf_objects::limits::Budget;

use crate::cff::{charge_back, exhausted, limits, memory};
use crate::type1::Refusal;

/// What a CFF program's charset and encoding give, read once by cff-font as the
/// program is opened (Technical Note #5176, §§12, 13, 18), held for the face's life and
/// charged to the budget it was opened within.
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
    /// so this charmap, though no code show a glyph: PDFium draws `.notdef` for every
    /// code of an encoding of the font's own that gives none
    /// (`program-cff-keys-no-codes-padded`). None for a CIDFont, which has no encoding
    /// (§18).
    encoding: Option<(u16, Box<[u32; 256]>)>,
    /// Whether cff-font told a fault reading it: a departure from the note, read past.
    departs: bool,
}

/// Where a glyph's name is: a standard string, by its SID (Appendix A), or a String
/// INDEX string (§10), at its place in the program's CFF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    Standard(Sid),
    At { at: usize, len: usize },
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

impl Keys {
    /// `cff`, a CFF program, bare where `bare` says, else an OpenType font's `CFF `
    /// table, read by cff-font as PDFium reads it ([`Reading::Pdfium`]), its font 0 as
    /// FreeType opens it, within what's left of `budget`.
    ///
    /// It charges `budget`'s work what cff-font's reading does, and beside it a unit
    /// for each glyph where its glyphs are named and for each of the 256 codes of an
    /// encoding. It charges its
    /// memory what the keys keep, each table by its rows' size, and the copies a
    /// face's charmaps make of its names and its codes, each name's bytes twice, held
    /// for the face's life; while cff-font's font is held, its tables and those are
    /// held beside it within what's left of the memory.
    ///
    /// Refused as [`Refusal::Malformed`] where cff-font refuses the program, as
    /// [`Refusal::Capped`] where the work runs out, all that's left then charged, as a
    /// Type 1 program's scan does, and as [`Refusal::Budget`] where the memory does.
    /// A refusal charges no memory.
    pub(crate) fn read(cff: &[u8], bare: bool, budget: &mut Budget) -> Result<Keys, Refusal> {
        let mut within = cff_font::Budget::new(limits(budget));
        let mut first = None;
        let read = Keys::read_within(cff, bare, &mut within, &mut first);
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
        within: &mut cff_font::Budget,
        first: &mut Option<(Place, Fault)>,
    ) -> Result<(Keys, usize), Error> {
        let set = FontSet::read(cff, within, &mut *first)?;
        let font = set.font_as(0, Reading::Pdfium, within, &mut *first)?;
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
        // A bare CIDFont's glyphs aren't named by any charmap.
        let naming = !(bare && keyed);
        let named = |gid: u16| match naming {
            true => name(cff, font, gid),
            false => None,
        };
        if naming {
            within.charge_work(u64::from(glyphs))?;
        }
        let (rows, bytes) = (0..glyphs)
            .filter_map(named)
            .fold((0usize, 0usize), |(rows, bytes), name| {
                (rows + 1, bytes.saturating_add(len(name)))
            });
        let encoding = match font.encoding() {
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
        // its bytes in each, and the codes.
        let kept = rows.saturating_mul(size_of::<Row>()).saturating_add(codes);
        let copies = (rows.saturating_mul(size_of::<Named>() + size_of::<ByName>()))
            .saturating_add(bytes.saturating_mul(2))
            .saturating_add(codes);
        let held = kept.saturating_add(copies);
        within.charge_working(held)?;
        let mut names = Vec::with_capacity(rows);
        names.extend((0..glyphs).filter_map(|gid| Some((u32::from(gid), named(gid)?))));
        let keys = Keys {
            keyed,
            names: names.into_boxed_slice(),
            encoding: encoding.map(|(id, codes)| (id, Box::new(codes))),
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

    /// Whether cff-font read it past a departure from the note.
    pub(crate) fn departs(&self) -> bool {
        self.departs
    }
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
