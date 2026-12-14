//! What a glyph's run reads of its font: the machine's source. A font gives
//! one of itself ([`Font`]), and a handle that kept where a font's
//! charstrings are gives one of the data it's given again
//! ([`Outlines`]), so that one machine runs a glyph for either.

use super::Fixed;
use crate::PredefinedEncoding;
use crate::dict::Number;
use crate::error::{Error, Refusal};
use crate::fault::{Place, Structure};
use crate::font::{Font, Subrs};
use crate::index::Index;
use crate::limits::Caps;
use crate::outline::{self, Outlines};
use crate::reading::Reading;
use crate::strings::Sid;

/// A font's programs, as a glyph's run reads them: its CharStrings INDEX,
/// the Font DICT each glyph takes, each Private DICT's Local Subrs and
/// widths, the Global Subrs, the glyph a `seac`'s component code names, and
/// the caps the run is held to.
///
/// A [`Font`]'s was held to the format at its read, so each lookup of it
/// gives what the font has. A handle's ([`Outlines`]) is over data it's
/// given at the call, which may be other bytes than it was read from: each
/// lookup reads its offsets checked, and one that no longer lies in the
/// data gives none. It has no `Debug`: its INDEXes hold the data, and
/// nothing prints it.
#[derive(Clone, Copy)]
pub(crate) struct Programs<'d> {
    /// The font's `CharstringType`.
    charstring_type: i32,
    /// Its CharStrings INDEX.
    charstrings: Index<'d>,
    /// The set's Global Subrs, with the font's bias.
    global: Subrs<'d>,
    /// Whether it's a CIDFont, whose glyphs have no names.
    cid: bool,
    /// The caps its set was read under.
    caps: Caps,
    /// Where its Private DICTs and its glyphs' names are.
    tables: Tables<'d>,
}

/// Where a font's Private DICTs and its glyphs' names are found.
#[derive(Clone, Copy)]
enum Tables<'d> {
    /// In the font.
    Font(&'d Font<'d>),
    /// In a handle, which kept where they are, over the data it's given.
    Kept(&'d Outlines, &'d [u8]),
}

/// What a glyph's run takes of its Private DICT (Technical Note #5176,
/// §§15, 16).
#[derive(Clone, Copy)]
pub(crate) struct Taken<'d> {
    /// Its Local Subrs, where it has them.
    pub(crate) local: Option<Subrs<'d>>,
    /// Its `defaultWidthX`.
    pub(crate) default_width: Number,
    /// Its `nominalWidthX`.
    pub(crate) nominal_width: Number,
}

impl<'d> Programs<'d> {
    /// `font`'s programs.
    pub(crate) fn of(font: &'d Font<'d>) -> Programs<'d> {
        Programs {
            charstring_type: font.charstring_type(),
            charstrings: *font.charstrings(),
            global: font.global_subrs(),
            cid: font.is_cid(),
            caps: font.caps(),
            tables: Tables::Font(font),
        }
    }

    /// The programs `kept` kept the places of, over `data`: the font's
    /// `CharstringType`, its CharStrings INDEX and its Global Subrs there,
    /// whether it's a CIDFont, and its caps.
    pub(crate) const fn kept(
        kept: &'d Outlines,
        data: &'d [u8],
        charstring_type: i32,
        charstrings: Index<'d>,
        global: Subrs<'d>,
        cid: bool,
        caps: Caps,
    ) -> Programs<'d> {
        Programs {
            charstring_type,
            charstrings,
            global,
            cid,
            caps,
            tables: Tables::Kept(kept, data),
        }
    }

    /// Whether glyph `gid` may be run: [`Error::CharstringType`] where the
    /// font's charstrings aren't Type 2's, and [`Error::NoSuchGlyph`] for a
    /// GID past the last.
    pub(crate) const fn analysable(&self, gid: u16) -> Result<(), Error> {
        let found = self.charstring_type;
        if found != 2 {
            return Err(Error::CharstringType { found });
        }
        let glyphs = self.charstrings.len();
        if gid as usize >= glyphs {
            return Err(Error::NoSuchGlyph { glyph: gid, glyphs });
        }
        Ok(())
    }

    /// Glyph `gid`'s charstring, a glyph the caller has found the font to
    /// have ([`Programs::analysable`]): its bytes, and where they begin
    /// from the data's first byte. A font's is always there. Over other
    /// bytes than a handle was read from, one whose offsets no longer give
    /// bytes of the data is [`Error::Truncated`], placed where the first of
    /// its two offsets is written in the CharStrings INDEX: never a
    /// charstring of no bytes, which would run as an empty glyph.
    pub(crate) fn charstring(&self, gid: u16) -> Result<(&'d [u8], usize), Error> {
        let i = usize::from(gid);
        match (self.charstrings.get(i), self.charstrings.offset(i)) {
            (Some(bytes), Some(start)) => Ok((bytes, start)),
            _ => {
                let at = self.charstrings.entry(i);
                let place = Place::new(Structure::CharStringsIndex, at);
                Err(Error::Truncated {
                    place: place.with_glyph(gid),
                })
            }
        }
    }

    /// Where glyph `gid`'s charstring begins, from the data's first byte;
    /// the CharStrings INDEX's end for one that isn't there.
    pub(crate) fn start(&self, gid: u16) -> usize {
        let start = self.charstrings.offset(usize::from(gid));
        start.unwrap_or(self.charstrings.end())
    }

    /// The Font DICT glyph `gid` takes: 0 in a name-keyed font, and for a
    /// GID past the last.
    pub(crate) fn fd(&self, gid: u16) -> u8 {
        match self.tables {
            Tables::Font(font) => font.fd_index(gid).unwrap_or(0),
            Tables::Kept(kept, _) => kept.fd_index(gid).unwrap_or(0),
        }
    }

    /// What a glyph of Font DICT `fd` takes of its Private DICT: no Local
    /// Subrs and widths of 0 for an `fd` the font hasn't.
    pub(crate) fn taken(&self, fd: u8) -> Taken<'d> {
        let taken = match self.tables {
            Tables::Font(font) => font.private(usize::from(fd)).map(|private| Taken {
                local: private.local_subrs(),
                default_width: private.default_width_x(),
                nominal_width: private.nominal_width_x(),
            }),
            Tables::Kept(kept, data) => kept.taken(fd, data),
        };
        taken.unwrap_or(Taken {
            local: None,
            default_width: Number::Integer(0),
            nominal_width: Number::Integer(0),
        })
    }

    /// The set's Global Subrs, with the font's bias.
    pub(crate) const fn global(&self) -> Subrs<'d> {
        self.global
    }

    /// The caps the font's set was read under.
    pub(crate) const fn caps(&self) -> Caps {
        self.caps
    }

    /// The reading the font was read by.
    pub(crate) const fn reading(&self) -> Reading {
        match self.tables {
            Tables::Font(font) => font.reading(),
            Tables::Kept(kept, _) => kept.reading(),
        }
    }

    /// What of the note a `seac`'s component `code` departs from, where it
    /// names a glyph by PDFium's reading alone: a code in a CIDFont, whose
    /// glyphs have no names ([`Refusal::SeacInCidFont`]), and one the
    /// Standard Encoding doesn't encode ([`Refusal::SeacCode`]). `None` for
    /// a code the note gives a name.
    pub(crate) fn departs(&self, code: Fixed) -> Option<Refusal> {
        let byte = code.integer().and_then(|code| u8::try_from(code).ok());
        let encoded =
            byte.is_some_and(|byte| PredefinedEncoding::Standard.sid(byte) != Sid::NOTDEF);
        match (self.cid, encoded) {
            (true, _) => Some(Refusal::SeacInCidFont),
            (false, false) => Some(Refusal::SeacCode { code }),
            (false, true) => None,
        }
    }

    /// The glyph a `seac`'s component `code` names (Technical Note #5177,
    /// Appendix C).
    ///
    /// As the note has it, where not `pdfium`, under either reading of the
    /// font: the Standard Encoding gives the code's name, a SID, and the
    /// font's charset its glyph, the first of that name. Refused in a
    /// CIDFont, whose glyphs have no names ([`Refusal::SeacInCidFont`]);
    /// for a code that isn't an integer the Standard Encoding encodes
    /// ([`Refusal::SeacCode`]); and for a name the charset gives no glyph
    /// ([`Refusal::SeacGlyph`]). A handle looks the glyph up in the table
    /// it kept by its font's reading ([`Outlines::component`]), which
    /// gives a name-keyed font's encoded code the note's glyph under
    /// either reading.
    ///
    /// As PDFium finds it, where `pdfium`, the run's of a font read as
    /// PDFium reads one: by that reading's table ([`Outlines::component`]),
    /// which gives a code the Standard Encoding doesn't encode glyph 0 and
    /// a CIDFont's code the glyph whose CID is its name's SID. Refused for
    /// a code that isn't an integer of 0 to 255 ([`Refusal::SeacCode`]),
    /// and for one the table gives no glyph ([`Refusal::SeacGlyph`]).
    pub(crate) fn component(&self, code: Fixed, pdfium: bool) -> Result<u16, Refusal> {
        if self.cid && !pdfium {
            return Err(Refusal::SeacInCidFont);
        }
        let byte = code.integer().and_then(|code| u8::try_from(code).ok());
        let named = byte.map(|byte| (byte, PredefinedEncoding::Standard.sid(byte)));
        let encoded = |&(_, sid): &(u8, Sid)| pdfium || sid != Sid::NOTDEF;
        let Some((byte, sid)) = named.filter(encoded) else {
            return Err(Refusal::SeacCode { code });
        };
        let gid = match self.tables {
            Tables::Font(font) if pdfium => outline::component(font, byte),
            Tables::Font(font) => font.charset().sid_to_gid(sid),
            Tables::Kept(kept, _) => kept.component(byte),
        };
        gid.ok_or(Refusal::SeacGlyph { sid })
    }
}
