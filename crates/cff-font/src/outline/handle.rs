//! A font's charstrings kept to draw without the font: where its
//! CharStrings and Subr INDEXes are, the Font DICT each glyph takes, what
//! a glyph takes of each Private DICT, and the glyph each `seac` component
//! code names, read once from a [`Font`] and charged, and drawn from over
//! the data the caller gives again at each call.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use super::Path;
use super::draw::outline;
use crate::PredefinedEncoding;
use crate::charstring::{Glyph, Programs, Taken};
use crate::dict::Number;
use crate::error::Error;
use crate::fault::{Fault, Sink};
use crate::font::{Font, Private, SubrsPlace};
use crate::index::IndexPlace;
use crate::limits::{Budget, Caps};
use crate::reading::Reading;
use crate::strings::Sid;

/// The glyph each of the 256 codes a `seac`'s component may have names:
/// `None` where it names none.
type Components = [Option<u16>; 256];

/// A font's charstrings as a drawing needs them, read once
/// ([`Font::outlines`]): where its CharStrings INDEX and its Subr INDEXes
/// are in the data, the Font DICT each glyph takes, each Private DICT's
/// `defaultWidthX` and `nominalWidthX`, and the glyph each code of a
/// `seac`'s components names. It borrows nothing: [`Outlines::draw`] is
/// given the data it was read from, and draws a glyph as
/// [`Font::outline`] does, by the same code.
///
/// It's for a caller that owns a font's bytes and can't keep a [`Font`],
/// which borrows them, beside them: it keeps this, and gives its bytes at
/// each drawing. No Private DICT is read again for a glyph: what a glyph
/// takes of one was read once, here.
///
/// It holds no byte of the data: places, counts, the two widths of each
/// Private DICT, and tables it made, at most a byte a glyph (a CIDFont's
/// Font DICTs, [`FONT_DICTS`](crate::FONT_DICTS) entries at most) and the
/// 256 codes' glyphs, some 90 KiB for the largest font. That's working
/// memory [`Font::outlines`] charged to its budget, [`Outlines::held`]:
/// [`Outlines::release`] gives it back to a budget that's used again, and
/// one dropped without it leaves it charged. So it isn't `Clone`. Its
/// `Debug` gives its places and its tables, the table of a byte a glyph by
/// its length.
#[derive(Debug)]
#[must_use = "a handle holds working memory charged to its budget until `Outlines::release`"]
pub struct Outlines {
    /// The length of the data the font was read from, in bytes.
    len: usize,
    /// The font's `CharstringType`.
    charstring_type: i32,
    /// Where its CharStrings INDEX is.
    charstrings: IndexPlace,
    /// Where the set's Global Subr INDEX is, with the font's bias.
    global: SubrsPlace,
    /// Whether it's a CIDFont.
    cid: bool,
    /// The reading the font was read by.
    reading: Reading,
    /// The caps its set was read under.
    caps: Caps,
    /// Each glyph's Font DICT, by GID; empty where every glyph takes the
    /// first.
    fds: Rows,
    /// What a glyph takes of each Font DICT's Private DICT, by Font DICT:
    /// one, a name-keyed font's own.
    privates: Vec<Kept>,
    /// The glyph each `seac` component code names, by the font's reading.
    components: Box<Components>,
    /// The working memory its tables hold.
    held: usize,
}

/// A table of a byte a glyph, each glyph's Font DICT. Its `Debug` gives its
/// length, by the rule that unbounded data prints as one: it's as long as
/// the font has glyphs, and a format 0 FDSelect's is the data's own bytes.
struct Rows(Vec<u8>);

impl fmt::Debug for Rows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} rows", self.0.len())
    }
}

/// What a glyph's run takes of a Private DICT (Technical Note #5176, §§15,
/// 16), kept without the data: where its Local Subr INDEX is, with its
/// bias, and its two widths.
#[derive(Clone, Copy, Debug)]
struct Kept {
    /// Where its Local Subrs are, where it has them.
    local: Option<SubrsPlace>,
    /// Its `defaultWidthX`.
    default_width: Number,
    /// Its `nominalWidthX`.
    nominal_width: Number,
}

impl Kept {
    /// What a glyph takes of `private`; of none, no Local Subrs and widths
    /// of 0.
    fn of(private: Option<&Private<'_>>) -> Kept {
        match private {
            Some(private) => Kept {
                local: private.local_subrs().map(|subrs| subrs.place()),
                default_width: private.default_width_x(),
                nominal_width: private.nominal_width_x(),
            },
            None => Kept {
                local: None,
                default_width: Number::Integer(0),
                nominal_width: Number::Integer(0),
            },
        }
    }
}

/// The glyph of `font` a `seac`'s component of `code` names, by the font's
/// reading ([`Outlines::component`]).
pub(crate) fn component(font: &Font<'_>, code: u8) -> Option<u16> {
    let sid = PredefinedEncoding::Standard.sid(code);
    let charset = font.charset();
    match (font.reading(), font.is_cid()) {
        // The note's: a code the Standard Encoding encodes, by its name; a
        // CIDFont's glyphs have none.
        (Reading::Strict, true) => None,
        (Reading::Strict, false) => (sid != Sid::NOTDEF)
            .then(|| charset.sid_to_gid(sid))
            .flatten(),
        // PDFium's: a code the encoding leaves out is `.notdef`'s, and a
        // CIDFont's glyph is found by the name's SID as a CID.
        (Reading::Pdfium, false) => charset.sid_to_gid(sid),
        (Reading::Pdfium, true) => charset.cid_to_gid(sid.get()),
    }
}

impl Font<'_> {
    /// The font's charstrings as a drawing needs them, kept apart from the
    /// font and from its data: an [`Outlines`], which draws a glyph over
    /// the data the caller gives it again ([`Outlines::draw`]) as
    /// [`Font::outline`] draws it.
    ///
    /// It charges a unit of work for each of the 256 codes a `seac`'s
    /// component may have, whose glyph it looks up, one for each Font
    /// DICT's Private DICT (one, a name-keyed font's), and one for each
    /// glyph's row of a CIDFont's table of Font DICTs; and the working
    /// memory of its tables, before any is allocated, which it holds
    /// ([`Outlines::held`]) until [`Outlines::release`] gives it back.
    ///
    /// # Errors
    ///
    /// [`Error::Exhausted`] where the work or the working memory runs out:
    /// then it holds nothing.
    pub fn outlines(&self, budget: &mut Budget) -> Result<Outlines, Error> {
        let fds = self.fds();
        let count = self.fd_count();
        budget.charge_work(256 + count as u64 + fds.len() as u64)?;
        // 256 Font DICTs and 65,535 glyphs at the most: no overflow.
        let held = size_of::<Components>() + count * size_of::<Kept>() + fds.len();
        budget.charge_working(held)?;
        let mut privates = Vec::with_capacity(count);
        privates.extend((0..count).map(|fd| Kept::of(self.private(fd))));
        let named = |code: usize| component(self, u8::try_from(code).ok()?);
        let components: Components = core::array::from_fn(named);
        Ok(Outlines {
            len: self.data().len(),
            charstring_type: self.charstring_type(),
            charstrings: self.charstrings().place(),
            global: self.global_subrs().place(),
            cid: self.is_cid(),
            reading: self.reading(),
            caps: self.caps(),
            fds: Rows(fds.to_vec()),
            privates,
            components: Box::new(components),
            held,
        })
    }
}

impl Outlines {
    /// Draws glyph `gid`'s outline to `path`, from `data`, the data the
    /// font it was made of was read from: what [`Font::outline`] draws of
    /// that font, the same path, glyph, faults and work, by the same code,
    /// and its errors, by the reading the font was read by
    /// ([`Outlines::reading`]): the note's drawing, or PDFium's, whose
    /// error for a glyph PDFium draws nothing of is [`Error::Undrawn`].
    ///
    /// `data` must be those bytes. Data of another length is refused,
    /// before anything is charged or told ([`Error::OtherData`]): a guard
    /// against a slip, not a proof of the same bytes. Over other bytes of
    /// the same length the drawing is as bounded as over the font's own:
    /// every offset is read from `data` as the call finds it and checked,
    /// nothing is read outside `data`, and the charstring is run within
    /// the budget as any bytes are. A glyph whose charstring no longer
    /// lies in the data is an error ([`Error::Truncated`]), never a glyph
    /// of no path; a subroutine that doesn't is one the font hasn't
    /// ([`Refusal::NoSuchSubr`](crate::Refusal::NoSuchSubr)); and other
    /// bytes that still read draw what they say.
    ///
    /// # Errors
    ///
    /// [`Error::OtherData`] for data of another length than the font's;
    /// what [`Font::outline`] gives; and, over other bytes of that length,
    /// [`Error::Truncated`] for a glyph, or a `seac`'s component, whose
    /// offsets in the CharStrings INDEX give no bytes of the data, placed
    /// at the first of the two with the glyph. On an error past the first
    /// `path` has been told what was drawn before it.
    pub fn draw<P: Path + ?Sized>(
        &self,
        data: &[u8],
        gid: u16,
        path: &mut P,
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
    ) -> Result<Glyph, Error> {
        if data.len() != self.len {
            return Err(Error::OtherData {
                expected: self.len,
                found: data.len(),
            });
        }
        let programs = Programs::kept(
            self,
            data,
            self.charstring_type,
            self.charstrings.over(data),
            self.global.over(data),
            self.cid,
            self.caps,
        );
        outline(programs, gid, path, budget, &mut faults)
    }

    /// How many glyphs the font has ([`Font::glyph_count`]).
    #[must_use]
    pub const fn glyph_count(&self) -> usize {
        self.charstrings.len()
    }

    /// The reading the font was read by ([`Font::reading`]).
    #[must_use]
    pub const fn reading(&self) -> Reading {
        self.reading
    }

    /// Whether the font is a CIDFont ([`Font::is_cid`]).
    #[must_use]
    pub const fn is_cid(&self) -> bool {
        self.cid
    }

    /// The index of the Font DICT glyph `gid` takes ([`Font::fd_index`]): 0
    /// for each glyph of a name-keyed font. `None` for a GID past the last.
    #[must_use]
    pub fn fd_index(&self, gid: u16) -> Option<u8> {
        let gid = usize::from(gid);
        (gid < self.glyph_count()).then(|| self.fds.0.get(gid).copied().unwrap_or(0))
    }

    /// The glyph a `seac`'s component of `code` names (Technical Note
    /// #5177, Appendix C), by the reading the font was read by
    /// ([`Outlines::reading`]); `None` where it names none.
    ///
    /// Under [`Reading::Strict`] it's the note's: the Standard Encoding
    /// gives the code its name, a SID (Technical Note #5176, Appendix B),
    /// and the font's charset the glyph of that name, the first where it
    /// names more than one; none for a code the Standard Encoding doesn't
    /// encode, for a name the charset gives no glyph, and in a CIDFont,
    /// whose glyphs have no names. Under [`Reading::Pdfium`] it's the glyph
    /// PDFium draws, by that reading's rules.
    ///
    /// A drawing finds a `seac`'s components by it: one of a font read by
    /// [`Reading::Strict`] refuses a code that names none
    /// ([`Refusal::SeacCode`](crate::Refusal::SeacCode),
    /// [`Refusal::SeacGlyph`](crate::Refusal::SeacGlyph),
    /// [`Refusal::SeacInCidFont`](crate::Refusal::SeacInCidFont)), and one
    /// of a font read by [`Reading::Pdfium`] draws nothing of a glyph
    /// whose code names none ([`Error::Undrawn`]).
    #[must_use]
    pub fn component(&self, code: u8) -> Option<u16> {
        self.components[usize::from(code)]
    }

    /// The bytes of working memory its tables hold, which
    /// [`Font::outlines`] charged to its budget and which stay charged
    /// until [`Outlines::release`] gives them back.
    #[must_use]
    pub const fn held(&self) -> usize {
        self.held
    }

    /// Drops it and gives `budget` back the working memory it holds,
    /// [`Outlines::held`]: `budget` is the one [`Font::outlines`] charged,
    /// or one that stands for it. It takes the handle, so its memory is
    /// given back once.
    pub fn release(self, budget: &mut Budget) {
        budget.release_working(self.held);
    }

    /// What a glyph of Font DICT `fd` takes of its Private DICT, its Local
    /// Subrs over `data`; `None` for an `fd` the font hasn't.
    pub(crate) fn taken<'d>(&self, fd: u8, data: &'d [u8]) -> Option<Taken<'d>> {
        let kept = self.privates.get(usize::from(fd))?;
        Some(Taken {
            local: kept.local.map(|subrs| subrs.over(data)),
            default_width: kept.default_width,
            nominal_width: kept.nominal_width,
        })
    }
}

#[cfg(test)]
mod tests;
