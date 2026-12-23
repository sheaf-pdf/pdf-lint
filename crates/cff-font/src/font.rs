//! A font of a set (Technical Note #5176, §§9-19): its Top DICT, its
//! CharStrings INDEX, its charset, and its encoding, Private DICT and Local
//! Subrs, or a CIDFont's Font DICTs, theirs and its FDSelect, each read
//! whole, once, at the read; and its glyphs' charstrings analysed
//! (Technical Note #5177), one at a call.

use core::fmt;
use core::ops::Range;

use crate::charstring::{
    Closure, Glyph, Machine, Marker, NoMarker, NoOutline, Outline, Programs, Run, Summaries,
};
use crate::dict::{self, Context, Dict, Kind, Number, Operator};
use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::index::{Index, IndexPlace};
use crate::limits::{Budget, Caps};
use crate::reading::Reading;
use crate::set::FontSet;
use crate::strings::Sid;

mod charset;
mod cid;
mod encoding;

#[cfg(any(test, cff_font_fuzzing))]
pub(crate) use charset::ROW_BYTES as CHARSET_ROW_BYTES;
pub use charset::{Charset, CharsetFormat};
use cid::Cid;
#[cfg(any(test, cff_font_fuzzing))]
pub(crate) use cid::FONT_DICT_BYTES;
pub use encoding::{Encoding, EncodingFormat};

/// One font of a [`FontSet`], read whole by [`FontSet::font`], or by
/// [`FontSet::font_as`] by the [`Reading`] it gives: its Top DICT
/// (§9), its CharStrings INDEX (§14), its [`Charset`], which names each glyph
/// (§13), and a name-keyed font's [`Encoding`], which gives each code its
/// glyph (§12), and its Private DICT and Local Subrs (§§15-16), or a
/// CIDFont's (§18) Font DICTs, each with its Private DICT and Local Subrs,
/// and its FDSelect, which gives each glyph its Font DICT (§19).
///
/// Every structure was read and held to the format once, at the read, so its
/// lookups are `&self`, can't fail, and cost a step a lookup whatever the
/// font says: an index, or a slice of what the read decoded. A glyph's
/// charstring is analysed at a call of its own, [`Font::glyph`].
///
/// It holds working memory the read charged to its budget, [`Font::held`]:
/// [`Font::release`] gives it back to a budget that's used again, and a font
/// dropped without it leaves it charged. So it isn't `Clone`. Its `Debug`
/// gives its counts and where things are, never a byte of the data: its name
/// by its length.
#[must_use = "a font holds working memory charged to its budget until `Font::release`"]
pub struct Font<'a> {
    /// The font's index in its set.
    index: usize,
    /// Its name, as the Name INDEX stores it.
    name: &'a [u8],
    /// Its Top DICT.
    top: Dict<'a>,
    /// Whether its Top DICT writes `ROS` (§18).
    cid: bool,
    /// Its CharStrings INDEX.
    charstrings: Index<'a>,
    /// The set's Global Subr INDEX, with the font's bias.
    global_subrs: Subrs<'a>,
    /// The set's String INDEX.
    strings: Index<'a>,
    /// A name-keyed font's Private DICT, or a CIDFont's Font DICTs.
    privates: Privates<'a>,
    /// Its charset.
    charset: Charset,
    /// A name-keyed font's encoding; `None` for a CIDFont's.
    encoding: Option<Encoding>,
    /// The reading it was read by.
    reading: Reading,
    /// The working memory its tables hold.
    held: usize,
    /// The caps its set was read under, which its charstrings are analysed
    /// under.
    caps: Caps,
}

/// Where a font's Private DICTs are, by what its glyphs are keyed by (§18):
/// its own, or its Font DICTs'.
// One a font, held in it: a name-keyed font's Private DICT inline, its size
// a `Dict`'s slot for each operator, is no more than the font held before.
#[allow(clippy::large_enum_variant)]
enum Privates<'a> {
    /// A name-keyed font's: its own Private DICT, which every glyph takes.
    Name(Private<'a>),
    /// A CIDFont's: its Font DICTs, and which each glyph takes.
    Cid(Cid<'a>),
}

/// A CIDFont's registry, ordering and supplement (§18, Table 10's `ROS`),
/// which name the character collection its CIDs are of: `Adobe`, `Japan1`
/// and 6 for Adobe-Japan1-6, say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Ros {
    /// The registry's SID, whose string ([`Font::string`]) is its name.
    pub registry: Sid,
    /// The ordering's SID.
    pub ordering: Sid,
    /// The supplement: a number, an integer in every font that keeps to the
    /// CIDFont specifications, read as the DICT gives it.
    pub supplement: Number,
}

impl<'a> Font<'a> {
    /// The font's index in its set, from 0.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// The font's name, its PostScript FontName or CIDFontName, as the Name
    /// INDEX stores it ([`FontSet::name`]).
    #[must_use]
    pub const fn name(&self) -> &'a [u8] {
        self.name
    }

    /// The font's Top DICT (§9).
    #[must_use]
    pub const fn top_dict(&self) -> &Dict<'a> {
        &self.top
    }

    /// Whether it's a CIDFont: its Top DICT writes `ROS` (§18), whether its
    /// entry was kept or set aside for a fault, as the operator's being there
    /// says the kind of font.
    #[must_use]
    pub const fn is_cid(&self) -> bool {
        self.cid
    }

    /// A CIDFont's registry, ordering and supplement, its Top DICT's `ROS`
    /// (§18); `None` for a name-keyed font, which has none, and for a CIDFont
    /// whose `ROS` entry was set aside for a fault ([`Fault::Operands`], say),
    /// whose registry and ordering can't be read.
    #[must_use]
    pub fn ros(&self) -> Option<Ros> {
        match *self.top.get(Operator::Ros)? {
            // The read held its two SIDs to 0 to 65,535.
            [
                Number::Integer(registry),
                Number::Integer(ordering),
                supplement,
            ] => Some(Ros {
                registry: Sid::new(u16::try_from(registry).ok()?),
                ordering: Sid::new(u16::try_from(ordering).ok()?),
                supplement,
            }),
            _ => None,
        }
    }

    /// The font's matrix, its Top DICT's `FontMatrix`, or Table 9's default,
    /// `0.001 0 0 0.001 0 0`.
    #[must_use]
    pub fn font_matrix(&self) -> [Number; 6] {
        self.top.array(Operator::FontMatrix).unwrap_or(FONT_MATRIX)
    }

    /// The font's bounding box, its Top DICT's `FontBBox`, or Table 9's
    /// default, `0 0 0 0`.
    #[must_use]
    pub fn font_bbox(&self) -> [Number; 4] {
        self.top.array(Operator::FontBBox).unwrap_or(FONT_BBOX)
    }

    /// The format of the font's charstrings, its Top DICT's
    /// `CharstringType`, 2 by default (§14): 2 for Type 2's, the one this
    /// crate's charstrings are, and 1 for Type 1's.
    #[must_use]
    pub fn charstring_type(&self) -> i32 {
        charstring_type(&self.top)
    }

    /// How many glyphs the font has, its CharStrings INDEX's count (§14): one
    /// at the least, `.notdef`.
    #[must_use]
    pub const fn glyph_count(&self) -> usize {
        self.charstrings.len()
    }

    /// The font's CharStrings INDEX (§14): its glyphs' charstrings, by GID.
    #[must_use]
    pub const fn charstrings(&self) -> &Index<'a> {
        &self.charstrings
    }

    /// Glyph `gid`'s charstring, its bytes, which [`Font::glyph`] analyses.
    /// `None` for a GID past the last.
    #[must_use]
    pub fn charstring(&self, gid: u16) -> Option<&'a [u8]> {
        self.charstrings.get(usize::from(gid))
    }

    /// The set's Global Subr INDEX, with the bias this font's charstrings
    /// call it with (§16).
    #[must_use]
    pub const fn global_subrs(&self) -> Subrs<'a> {
        self.global_subrs
    }

    /// The string `sid` names (§10), as [`FontSet::string`] gives it.
    #[must_use]
    pub fn string(&self, sid: Sid) -> Option<&'a [u8]> {
        match sid.standard() {
            Some(string) => Some(string),
            None => self.strings.get(usize::from(sid.string_index()?)),
        }
    }

    /// How many Font DICTs a CIDFont has (§18), each with its Private DICT,
    /// as many as its Font DICT INDEX holds up to
    /// [`FONT_DICTS`](crate::FONT_DICTS); and 1 for a name-keyed font, its
    /// one Private DICT. So [`Font::private`] gives one for each `fd` below
    /// it.
    #[must_use]
    pub fn fd_count(&self) -> usize {
        match &self.privates {
            Privates::Name(_) => 1,
            Privates::Cid(cid) => cid.fd_count(),
        }
    }

    /// The index of the Font DICT glyph `gid` takes (§19), below
    /// [`Font::fd_count`]: a CIDFont's FDSelect's, or 0 for a CIDFont of one
    /// Font DICT without one ([`Fault::NoFdSelect`]); 0 for each glyph of a
    /// name-keyed font, whose one Private DICT serves them all. `None` for a
    /// GID past the last.
    #[must_use]
    pub fn fd_index(&self, gid: u16) -> Option<u8> {
        if usize::from(gid) >= self.glyph_count() {
            return None;
        }
        match &self.privates {
            Privates::Name(_) => Some(0),
            Privates::Cid(cid) => Some(cid.fd_index(gid)),
        }
    }

    /// A CIDFont's Font DICT `fd` (§18), Table 9's and Table 10's operators
    /// for the glyphs that take it (its `FontName`, its `FontMatrix`, its
    /// `Private`); `None` for an `fd` past [`Font::fd_count`], and for a
    /// name-keyed font, which has none.
    #[must_use]
    pub fn font_dict(&self, fd: usize) -> Option<&Dict<'a>> {
        match &self.privates {
            Privates::Name(_) => None,
            Privates::Cid(cid) => cid.font_dict(fd),
        }
    }

    /// The Private DICT `fd` (§15): a CIDFont's Font DICT `fd`'s, or a
    /// name-keyed font's own at 0. `None` for an `fd` past
    /// [`Font::fd_count`].
    #[must_use]
    pub fn private(&self, fd: usize) -> Option<&Private<'a>> {
        match (&self.privates, fd) {
            (Privates::Name(private), 0) => Some(private),
            (Privates::Name(_), _) => None,
            (Privates::Cid(cid), fd) => cid.private(fd),
        }
    }

    /// The Private DICT glyph `gid` takes, its Font DICT's
    /// ([`Font::fd_index`]); `None` for a GID past the last.
    #[must_use]
    pub fn private_for(&self, gid: u16) -> Option<&Private<'a>> {
        self.private(usize::from(self.fd_index(gid)?))
    }

    /// The font's charset (§13): each glyph's SID, or a CIDFont's CID, and
    /// the glyph of each.
    #[must_use]
    pub const fn charset(&self) -> &Charset {
        &self.charset
    }

    /// The name of a name-keyed font's glyph `gid`: the string of the SID
    /// its charset names it by ([`Charset::sid`], [`Font::string`]), as
    /// bytes. `None` for a glyph the charset leaves unnamed or whose SID
    /// names no string, for a GID past the last, and for a CIDFont's glyph,
    /// which is named by CID ([`Charset::cid`]).
    #[must_use]
    pub fn glyph_name(&self, gid: u16) -> Option<&'a [u8]> {
        self.string(self.charset.sid(gid)?)
    }

    /// A name-keyed font's encoding (§12): the glyph each code shows
    /// ([`Encoding::gid`]), as its reading ([`Font::reading`]) reads it.
    /// `None` for a CIDFont, which has no encoding, and
    /// isn't given the Standard Encoding, the `Encoding` operator's default
    /// (§18), whether its Top DICT has the operator
    /// ([`Fault::CidFontEncoding`]) or not.
    #[must_use]
    pub const fn encoding(&self) -> Option<&Encoding> {
        self.encoding.as_ref()
    }

    /// The reading the font was read by: [`Reading::Strict`] by
    /// [`FontSet::font`], or the one [`FontSet::font_as`] was given.
    #[must_use]
    pub const fn reading(&self) -> Reading {
        self.reading
    }

    /// The bytes of working memory the font's tables hold, which its read
    /// charged to the budget and holds charged until [`Font::release`] gives
    /// them back.
    #[must_use]
    pub const fn held(&self) -> usize {
        self.held
    }

    /// Drops the font and gives `budget` back the working memory it holds,
    /// [`Font::held`]: `budget` is the one its read charged, or one that
    /// stands for it. It takes the font, so its memory is given back once,
    /// and not while it's held.
    pub fn release(self, budget: &mut Budget) {
        budget.release_working(self.held);
    }

    /// Glyph `gid`'s charstring analysed (Technical Note #5177): its program
    /// run on the note's machine, with every subroutine it calls, to its
    /// `endchar`, giving what it tells, a [`Glyph`]: its stem hints; its
    /// advance width ([`Glyph::width`]), the number its charstring gives
    /// first by Note 4's rule (§4.1) with its Private DICT's
    /// `nominalWidthX`, or that DICT's `defaultWidthX`; and, where its
    /// `endchar` is a `seac`'s, of four arguments past the width (Appendix
    /// C), or the last four of more, with a fault, the glyphs it's drawn of
    /// ([`Glyph::components`]), each found by its code's name in the
    /// Standard Encoding and the charset, and not analysed here.
    ///
    /// Each call's subroutine number must be the number written just before
    /// the call, in the same program, a whole number: then a subsetter that
    /// renumbers the font's subroutines rewrites it there. A number computed
    /// at run time, or carried in from the program's caller, is refused
    /// ([`Refusal::ComputedSubr`](crate::Refusal::ComputedSubr)), as is one
    /// with a fraction ([`Refusal::FractionalSubr`](crate::Refusal::FractionalSubr)).
    ///
    /// It charges a unit of work for the glyph, one for each byte its
    /// programs read (a number's, an operator's, a mask's), one for each
    /// call and one for each fault, whatever the sink wants. A subroutine's
    /// run that computes nothing (no §4.4-4.6 operator, no `endchar`, no
    /// width) is summarised, and a later call from the same state (the
    /// subroutine, the stack's depth, what of §3.1's order is read, and the
    /// stems where the run reads them) takes the summary for its unit and
    /// one for each number it left, so the work is linear in what the
    /// programs read, not in the paths through their calls: subroutines
    /// that each call the next eight times, ten deep, are 8^10 calls for a
    /// reading that runs every one, and a few hundred units here. The run's
    /// faults are given once. A run that computes is run at each call, a
    /// unit a byte, as what it leaves is a value of the glyph's, not of the
    /// bytes', so a font built of them spends the work limit and is refused
    /// there. The machine's stack, transient array and call frames are fixed
    /// arrays of Appendix B's sizes; the summaries are charged to the
    /// working memory before each is kept (a bound on its share of their
    /// table, a fifth of a node of eleven entries, some 76 bytes on a 64-bit
    /// target), and given back when the analysis ends, so it holds none
    /// after. What departs from the note and is read past is a fault, given
    /// to `faults` placed with the glyph ([`Place::glyph`]): among them an
    /// operator given a count of arguments its pattern doesn't take
    /// ([`Fault::Arguments`]) and operators out of §3.1's order
    /// ([`Fault::NoMoveto`], [`Fault::HintOrder`], [`Fault::MaskWithoutStems`]).
    ///
    /// # Errors
    ///
    /// [`Error::CharstringType`] where the font's charstrings aren't Type
    /// 2's; [`Error::NoSuchGlyph`] for a GID past the last;
    /// [`Error::Charstring`] for a program the analyzer refuses, naming the
    /// glyph, the subroutine and the byte (a `seac` among them: in a
    /// CIDFont, [`Refusal::SeacInCidFont`](crate::Refusal::SeacInCidFont); of
    /// a code the Standard Encoding doesn't encode,
    /// [`Refusal::SeacCode`](crate::Refusal::SeacCode); of a name the
    /// charset gives no glyph, [`Refusal::SeacGlyph`](crate::Refusal::SeacGlyph));
    /// and [`Error::Exhausted`] where the work or the working memory runs
    /// out.
    pub fn glyph(
        &self,
        gid: u16,
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
    ) -> Result<Glyph, Error> {
        let run = self.analyse(gid, NoOutline, budget, &mut faults);
        run.map(|run| run.glyph)
    }

    /// The closure of `glyphs` (Technical Note #5177): what a subset of the
    /// font that keeps them keeps of its charstrings. Each glyph is
    /// analysed as [`Font::glyph`] analyses it, once however often it's
    /// asked, and each of a `seac`'s components ([`Glyph::components`]) is
    /// added and analysed once too; the [`Closure`] gives the glyphs, and
    /// the global subroutines and each Private DICT's local subroutines
    /// their programs call, by their places in their INDEXes. A global
    /// subroutine whose own program makes local calls is shared where
    /// glyphs of two Font DICTs run it, as its calls are of two numberings
    /// ([`Closure::shared_global_subrs`]). It doesn't add `.notdef`.
    ///
    /// It charges the working memory of its sets before it makes them, a
    /// bit a glyph and a bit a subroutine (three a global one, a set of
    /// those called, of those shared and of those whose local calls are
    /// recorded, in `u64` words), a byte a subroutine (the width its masks
    /// are read at) and a byte a global one (the Font DICT its local calls
    /// were first made for), the table of the Private DICTs' sets, and a
    /// bit a glyph more for the glyphs that are `seac`s; and a unit of work
    /// for each eight bytes of them, a word's. The `Closure` holds its sets
    /// and its subroutines' widths ([`Closure::held`]) until
    /// [`Closure::release`] gives them back, and the rest is given back
    /// when it's made. Each glyph's analysis charges what [`Font::glyph`]'s
    /// does, its summaries shared across the glyphs, so a subroutine run
    /// from the same state by many glyphs is run once; they're given back
    /// when the closure is made or refused. Faults are given to `faults` as
    /// [`Font::glyph`] gives them, each glyph's once, and a summarised
    /// run's with the first glyph that ran it.
    ///
    /// **Hazard:** a summary is of a run for one Font DICT, whose Local
    /// Subrs the run calls, and a CIDFont's Font DICTs may share one Private
    /// DICT, and so its Local Subrs, which the font's read reads once: the
    /// closure runs the shared subroutines once for each Font DICT its
    /// glyphs take, the Font DICTs times the shared bytes in work. A font of
    /// 218,596 bytes whose 256 Font DICTs share 1,001 subroutines, read for
    /// 7,991 units of work, has a closure of its glyphs that takes
    /// 53,280,399 units, within [`Limits::DEFAULT`](crate::Limits::DEFAULT)'s
    /// work, and one of that shape of 782,596 bytes runs out of it.
    /// [`Limits::work`](crate::Limits::work) bounds it: on untrusted fonts,
    /// set it to what a closure may spend.
    ///
    /// # Errors
    ///
    /// [`Error::CharstringType`] where the font's charstrings aren't Type
    /// 2's; [`Error::NoSuchGlyph`] for a GID past the last, the first such
    /// asked; [`Error::Charstring`] for a glyph's program the analyzer
    /// refuses, as [`Font::glyph`] refuses it, and for what a subset can't
    /// keep: a `seac` whose component is a `seac` itself, which Appendix C
    /// says "may not be nested"
    /// ([`Refusal::SeacNested`](crate::Refusal::SeacNested)), and a
    /// subroutine whose masks are read at two widths in bytes, by the stems
    /// two calls give it ([`Refusal::MaskWidths`](crate::Refusal::MaskWidths)),
    /// which [`Font::glyph`] reads; and [`Error::Exhausted`] where the work
    /// or the working memory runs out. On an error it holds nothing.
    pub fn closure(
        &self,
        glyphs: &[u16],
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
    ) -> Result<Closure, Error> {
        Closure::of(self, glyphs.iter().copied(), budget, &mut faults)
    }

    /// [`Font::glyph`]'s analysis, telling `outline` what it runs, and giving
    /// what it reached too: its summaries its own, given back when it ends.
    pub(crate) fn analyse<O: Outline, S: Sink<Fault>>(
        &self,
        gid: u16,
        outline: O,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Run, Error> {
        self.analysable(gid)?;
        let mut summaries = Summaries::new();
        let run = self.run(gid, outline, NoMarker, &mut summaries, budget, faults);
        summaries.release(budget);
        run
    }

    /// Whether glyph `gid` may be analysed: [`Error::CharstringType`] where
    /// the font's charstrings aren't Type 2's, and [`Error::NoSuchGlyph`]
    /// for a GID past the last.
    pub(crate) fn analysable(&self, gid: u16) -> Result<(), Error> {
        self.programs().analysable(gid)
    }

    /// The font's programs, as a glyph's run reads them: the machine's
    /// source. Each of its lookups gives what the font has, as its read
    /// held it to the format.
    pub(crate) fn programs(&self) -> Programs<'_> {
        Programs::of(self)
    }

    /// Glyph `gid`'s run, which the caller has found analysable
    /// ([`Font::analysable`]), telling `outline` what it runs and `marker`
    /// its calls and masks, keeping and taking `summaries`, which the caller
    /// gives back: its own unit of work, so that even a charstring of no
    /// bytes is work before its fault, then its program.
    pub(crate) fn run<O: Outline, M: Marker, S: Sink<Fault>>(
        &self,
        gid: u16,
        outline: O,
        marker: M,
        summaries: &mut Summaries,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Run, Error> {
        budget.charge_work(1)?;
        // The machine is run where it's made, never moved.
        match Machine::new(self.programs(), gid, outline, marker, summaries) {
            Ok(ref mut machine) => machine.run(budget, faults),
            Err(error) => Err(error),
        }
    }

    /// The caps its set was read under.
    pub(crate) const fn caps(&self) -> Caps {
        self.caps
    }

    /// The set's String INDEX, the strings past the standard ones.
    pub(crate) const fn strings(&self) -> &Index<'a> {
        &self.strings
    }

    /// The data the font was read from, the whole of it.
    pub(crate) const fn data(&self) -> &'a [u8] {
        self.charstrings.data()
    }

    /// A CIDFont's table of each glyph's Font DICT, by GID, a byte a glyph;
    /// empty where every glyph takes the first: a CIDFont of one Font DICT
    /// without FDSelect, and a name-keyed font.
    pub(crate) fn fds(&self) -> &[u8] {
        match &self.privates {
            Privates::Name(_) => &[],
            Privates::Cid(cid) => cid.fds(),
        }
    }
}

/// Its place in its set, its name's length, its kind and counts, and the
/// memory it holds: never a byte of the data.
impl fmt::Debug for Font<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Font")
            .field("index", &self.index)
            .field("name_len", &self.name.len())
            .field("cid", &self.cid)
            .field("top", &self.top)
            .field("charstrings", &self.charstrings)
            .field("global_subrs", &self.global_subrs)
            .field("privates", &self.privates)
            .field("charset", &self.charset)
            .field("encoding", &self.encoding.as_ref().map(Encoding::format))
            .field("reading", &self.reading)
            .field("held", &self.held)
            .finish()
    }
}

/// A name-keyed font's Private DICT, or a CIDFont's Font DICTs: never a
/// byte of the data, as theirs don't give one.
impl fmt::Debug for Privates<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Privates::Name(private) => f.debug_tuple("Name").field(private).finish(),
            Privates::Cid(cid) => f.debug_tuple("Cid").field(cid).finish(),
        }
    }
}

/// A Private DICT (§15), and the Local Subr INDEX its `Subrs` gives (§16).
///
/// It isn't `Clone`: its DICT holds working memory its font's read charged.
/// Its `Debug` holds no byte of the data, as its DICT's and INDEX's don't.
#[derive(Debug)]
pub struct Private<'a> {
    /// The DICT.
    dict: Dict<'a>,
    /// Its Local Subrs, where it has `Subrs`.
    local_subrs: Option<Subrs<'a>>,
}

impl<'a> Private<'a> {
    /// The DICT (§15): of no bytes, at offset 0, for a font without one
    /// ([`Fault::NoPrivate`]).
    #[must_use]
    pub const fn dict(&self) -> &Dict<'a> {
        &self.dict
    }

    /// The Local Subr INDEX its `Subrs` gives, with the bias its glyphs'
    /// charstrings call it with (§16); `None` where it has no `Subrs`, as a
    /// font without local subrs has none.
    #[must_use]
    pub const fn local_subrs(&self) -> Option<Subrs<'a>> {
        self.local_subrs
    }

    /// The width a glyph of it has where its charstring gives none, its
    /// `defaultWidthX`, 0 by default (§15).
    #[must_use]
    pub fn default_width_x(&self) -> Number {
        self.dict
            .number(Operator::DefaultWidthX)
            .unwrap_or(Number::Integer(0))
    }

    /// What a glyph's charstring's width is added to, its `nominalWidthX`, 0
    /// by default (§15).
    #[must_use]
    pub fn nominal_width_x(&self) -> Number {
        self.dict
            .number(Operator::NominalWidthX)
            .unwrap_or(Number::Integer(0))
    }

    /// The working memory its DICT holds.
    const fn held(&self) -> usize {
        self.dict.held()
    }
}

/// A Subr INDEX (§16), local or global, with the bias a charstring's
/// `callsubr` or `callgsubr` operand is added to, to number its subroutine.
///
/// Its `Debug` gives its INDEX's place and counts, and its bias, never a byte
/// of the data.
#[derive(Clone, Copy, Debug)]
pub struct Subrs<'a> {
    /// The INDEX.
    index: Index<'a>,
    /// Its bias.
    bias: u16,
}

impl<'a> Subrs<'a> {
    /// `index`, with the bias §16 gives its count for charstrings of
    /// `charstring_type`: 0 for Type 1's, and otherwise 107 for fewer than
    /// 1,240 subroutines, 1,131 for fewer than 33,900, and 32,768 for more.
    pub(crate) const fn new(index: Index<'a>, charstring_type: i32) -> Subrs<'a> {
        let bias = if charstring_type == 1 {
            0
        } else {
            bias(index.len())
        };
        Subrs { index, bias }
    }

    /// The INDEX, by the subroutines' own indexes.
    #[must_use]
    #[inline]
    pub const fn index(&self) -> &Index<'a> {
        &self.index
    }

    /// The bias (§16): for Type 2 charstrings, 107 for an INDEX of fewer
    /// than 1,240 subroutines, 1,131 for fewer than 33,900, and 32,768 for
    /// more; for Type 1's, 0.
    #[must_use]
    #[inline]
    pub const fn bias(&self) -> u16 {
        self.bias
    }

    /// The subroutine a charstring calls by `number`, its `callsubr` or
    /// `callgsubr` operand: the INDEX's object at `number` and the bias.
    /// `None` where that's past either end.
    #[must_use]
    pub fn get(&self, number: i32) -> Option<&'a [u8]> {
        let i = i64::from(number) + i64::from(self.bias);
        self.index.get(usize::try_from(i).ok()?)
    }
}

impl Subrs<'_> {
    /// Where it is, and its bias, without its data ([`SubrsPlace`]).
    pub(crate) const fn place(&self) -> SubrsPlace {
        SubrsPlace {
            index: self.index.place(),
            bias: self.bias,
        }
    }
}

/// Where a Subr INDEX is, and its bias, without the data it's in: what a
/// [`Subrs`] keeps but the bytes, for a handle that's given the data again
/// at each call ([`Outlines`](crate::Outlines)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SubrsPlace {
    /// Where the INDEX is.
    index: IndexPlace,
    /// Its bias.
    bias: u16,
}

impl SubrsPlace {
    /// The Subr INDEX there in `data`, with its bias: the one it was taken
    /// from where `data` is the data that was read, and over other bytes
    /// one whose every lookup is checked ([`IndexPlace::over`]).
    pub(crate) const fn over(self, data: &[u8]) -> Subrs<'_> {
        Subrs {
            index: self.index.over(data),
            bias: self.bias,
        }
    }
}

/// The bias of a Subr INDEX of `count` subroutines called from Type 2
/// charstrings (§16): 107 for fewer than 1,240, 1,131 for fewer than 33,900,
/// and 32,768 for more.
pub(crate) const fn bias(count: usize) -> u16 {
    if count < 1240 {
        107
    } else if count < 33_900 {
        1131
    } else {
        32_768
    }
}

/// Table 9's `FontMatrix`, `0.001 0 0 0.001 0 0`.
const FONT_MATRIX: [Number; 6] = {
    let thousandth = Number::Real(dict::Decimal::new(false, 1, -3));
    let zero = Number::Integer(0);
    [thousandth, zero, zero, thousandth, zero, zero]
};

/// Table 9's `FontBBox`, `0 0 0 0`.
const FONT_BBOX: [Number; 4] = [Number::Integer(0); 4];

/// `top`'s `CharstringType`, or its default, 2: an integer, as the read holds
/// it to one.
fn charstring_type(top: &Dict<'_>) -> i32 {
    top.integer(Operator::CharstringType).unwrap_or(2)
}

/// Reads `set`'s font `index` by `reading`, giving back the working memory
/// it charged where it fails.
pub(crate) fn read<'a, S: Sink<Fault>>(
    set: &FontSet<'a>,
    index: usize,
    reading: Reading,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Font<'a>, Error> {
    let before = budget.working_used();
    let font = read_font(set, index, reading, budget, faults);
    if font.is_err() {
        // What the call charged and holds no more, as what it made is dropped.
        let charged = budget.working_used().saturating_sub(before);
        budget.release_working(charged);
    }
    font
}

/// [`read`]'s reading, which may fail with working memory still charged.
fn read_font<'a, S: Sink<Fault>>(
    set: &FontSet<'a>,
    index: usize,
    reading: Reading,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Font<'a>, Error> {
    let data = set.data();
    let fonts = set.font_count();
    let (Some(name), Some(top), Some(offset)) = (
        set.name(index),
        set.top_dicts().get(index),
        set.top_dicts().offset(index),
    ) else {
        return Err(Error::NoSuchFont { font: index, fonts });
    };
    // PDFium loads no program of data whose header's offSize is past 4,
    // though no field is sized by it.
    let offset_size = set.header().offset_size;
    if reading == Reading::Pdfium && offset_size > 4 {
        return Err(Error::Malformed {
            place: Place::new(Structure::Header, 3),
            why: Malformed::OffsetSize(offset_size),
        });
    }
    let context = Context {
        caps: set.caps(),
        strings: set.strings().len(),
        reading,
    };
    let place = Place::new(Structure::TopDictIndex, offset);
    let top = Dict::read(top, place, Kind::Top, context, budget, faults)?;
    // The kind of font is its operator's being there (§§17, 18), its entry
    // kept or set aside for a fault. PDFium reads a synthetic font by its
    // own entries, whatever its base.
    if let Some(entry) = top.written(Operator::SyntheticBase) {
        match reading {
            Reading::Strict => {
                let base = match top.get(Operator::SyntheticBase) {
                    Some(&[Number::Integer(base)]) => Some(base),
                    _ => None,
                };
                return Err(Error::Synthetic { base });
            }
            Reading::Pdfium => faults.fault(entry, Fault::Synthetic),
        }
    }
    let cid = top.written(Operator::Ros).is_some();

    let Some(charstrings) = offset_operand(&top, Operator::CharStrings)? else {
        let operator = Operator::CharStrings;
        return Err(Error::Missing { operator });
    };
    let at = offset_in(data, charstrings, &top, Operator::CharStrings)?;
    let charstrings = Index::read(data, at, Structure::CharStringsIndex, budget)?;
    if charstrings.is_empty() {
        let place = Place::new(Structure::CharStringsIndex, charstrings.start());
        return Err(Error::NoGlyphs { place });
    }
    let charstring_type = charstring_type(&top);
    let global_subrs = Subrs::new(*set.global_subrs(), charstring_type);

    // A name-keyed font's Private DICT is its Top DICT's; a CIDFont's are
    // its Font DICTs' (§18).
    let privates = match cid {
        false => {
            let private = private(data, &top, charstring_type, context, budget, faults)?;
            Privates::Name(private)
        }
        true => {
            let glyphs = charstrings.len();
            let cid = Cid::read(data, &top, glyphs, charstring_type, context, budget, faults)?;
            Privates::Cid(cid)
        }
    };
    let glyphs = charstrings.len();
    let strings = context.strings;
    let charset = Charset::read(data, &top, glyphs, cid, strings, reading, budget, faults)?;
    // A CIDFont has no encoding (§18): its Top DICT's read set aside any
    // `Encoding` it has.
    let encoding = match cid {
        true => None,
        false => Some(Encoding::read(
            data, &top, &charset, strings, reading, budget, faults,
        )?),
    };
    let held = top.held()
        + charset.held()
        + match &privates {
            Privates::Name(private) => private.held(),
            Privates::Cid(cid) => cid.held(),
        };
    Ok(Font {
        index,
        name,
        top,
        cid,
        charstrings,
        global_subrs,
        strings: *set.strings(),
        privates,
        charset,
        encoding,
        reading,
        held,
        caps: context.caps,
    })
}

/// Reads the Private DICT `dict`'s `Private` gives (§15), a name-keyed
/// font's Top DICT or a CIDFont's Font DICT, and the Local Subrs its `Subrs`
/// gives (§16), with the bias for the font's `charstring_type`; one of no
/// bytes where `dict` writes no `Private`, with [`Fault::NoPrivate`]; and
/// [`Malformed::Offset`] at the entry where it wrote one and set it aside
/// ([`offset_operand`]).
fn private<'a, S: Sink<Fault>>(
    data: &'a [u8],
    dict: &Dict<'a>,
    charstring_type: i32,
    context: Context,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Private<'a>, Error> {
    let range = private_range(data, dict)?;
    let (dict, subrs) = private_in(data, dict, range, context, budget, faults)?;
    let local_subrs = match subrs {
        None => None,
        Some(at) => Some(local_subrs(data, at, charstring_type, budget)?),
    };
    Ok(Private { dict, local_subrs })
}

/// Reads the Local Subr INDEX at `at` in `data` (§16), with the bias for
/// charstrings of `charstring_type`.
fn local_subrs<'a>(
    data: &'a [u8],
    at: usize,
    charstring_type: i32,
    budget: &mut Budget,
) -> Result<Subrs<'a>, Error> {
    let index = Index::read(data, at, Structure::LocalSubrIndex, budget)?;
    Ok(Subrs::new(index, charstring_type))
}

/// Where the Private DICT `dict`'s `Private` gives is (§15): its first byte
/// and one past its last, a range of `data`; `None` where `dict` writes no
/// `Private`; [`Malformed::Offset`] at the entry where it wrote one and set
/// it aside ([`offset_operand`]), or its offset is past the data's end; and
/// [`Error::Truncated`] where its size is.
fn private_range(data: &[u8], dict: &Dict<'_>) -> Result<Option<Range<usize>>, Error> {
    let given = match (dict.get(Operator::Private), dict.written(Operator::Private)) {
        (Some(&[Number::Integer(size), Number::Integer(offset)]), _) => Some((size, offset)),
        (_, None) => None,
        (_, Some(place)) => {
            let why = Malformed::Offset;
            return Err(Error::Malformed { place, why });
        }
    };
    let Some((size, offset)) = given else {
        return Ok(None);
    };
    let start = offset_in(data, offset, dict, Operator::Private)?;
    let truncated = Error::Truncated {
        place: Place::new(Structure::PrivateDict, start),
    };
    // The size is a whole number, as the offset is: the read holds both.
    let size = usize::try_from(size).map_err(|_| truncated.clone())?;
    let end = start.checked_add(size).ok_or(truncated.clone())?;
    match end <= data.len() {
        true => Ok(Some(start..end)),
        false => Err(truncated),
    }
}

/// Reads the Private DICT at `range` of `data`, as [`private_range`] gave
/// it for `dict`, as [`private`] does, and says where its `Subrs` gives its
/// Local Subr INDEX, from the data's first byte and no further than its
/// end, for its caller to read ([`local_subrs`]); `None` where it has none.
fn private_in<'a, S: Sink<Fault>>(
    data: &'a [u8],
    dict: &Dict<'a>,
    range: Option<Range<usize>>,
    context: Context,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<(Dict<'a>, Option<usize>), Error> {
    let Some(range) = range else {
        faults.fault(dict.place(), Fault::NoPrivate);
        let dict = Dict::empty(Place::new(Structure::PrivateDict, 0));
        return Ok((dict, None));
    };
    let start = range.start;
    let place = Place::new(Structure::PrivateDict, start);
    let bytes = data.get(range).ok_or(Error::Truncated { place })?;
    let private = Dict::read(bytes, place, Kind::Private, context, budget, faults)?;
    let Some(subrs) = offset_operand(&private, Operator::Subrs)? else {
        return Ok((private, None));
    };
    // An offset from the Private DICT's first byte (§15).
    let at = usize::try_from(subrs)
        .ok()
        .and_then(|subrs| start.checked_add(subrs))
        .filter(|&at| at <= data.len());
    let Some(at) = at else {
        let place = private.entry(Operator::Subrs).unwrap_or(place);
        let why = Malformed::Offset;
        return Err(Error::Malformed { place, why });
    };
    Ok((private, Some(at)))
}

/// `dict`'s `operator`, an offset or a size its read held to an integer of
/// 0 or more: `None` where `dict` writes no entry of it; and
/// [`Malformed::Offset`] at its entry where it wrote one and set it aside for
/// a fault of its own (a real or negative operand, a reserved byte), as the
/// operator's default, or its lacking, would read a structure the font
/// didn't give, as one past the data's end would ([`offset_in`]).
pub(super) fn offset_operand(dict: &Dict<'_>, operator: Operator) -> Result<Option<i32>, Error> {
    match (dict.get(operator), dict.written(operator)) {
        (Some(&[Number::Integer(offset)]), _) => Ok(Some(offset)),
        (_, None) => Ok(None),
        (_, Some(place)) => {
            let why = Malformed::Offset;
            Err(Error::Malformed { place, why })
        }
    }
}

/// `offset`, `dict`'s `operator`'s, from the data's first byte, where it's
/// no further than the data's end; or [`Malformed::Offset`] at the entry.
fn offset_in(
    data: &[u8],
    offset: i32,
    dict: &Dict<'_>,
    operator: Operator,
) -> Result<usize, Error> {
    match usize::try_from(offset) {
        Ok(at) if at <= data.len() => Ok(at),
        _ => {
            let place = dict.entry(operator).unwrap_or(dict.place());
            let why = Malformed::Offset;
            Err(Error::Malformed { place, why })
        }
    }
}

#[cfg(test)]
mod opens;

#[cfg(test)]
mod tests {
    use core::mem::size_of;
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::dict::Decimal;
    use crate::fixture::{self, Font as Built, FontAt, entry, int5};
    use crate::limits::{Caps, Exhausted, Limits};

    /// Reads `data`'s set, then its font `font`, on one budget of `limits`:
    /// the font or its error, the faults of both, and the budget after.
    fn read_font(
        data: &[u8],
        font: usize,
        limits: Limits,
    ) -> (Result<Font<'_>, Error>, Vec<(Place, Fault)>, Budget) {
        let mut budget = Budget::new(limits);
        let mut faults = Vec::new();
        let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
        let font = set.font(font, &mut budget, &mut faults);
        (font, faults, budget)
    }

    /// Reads `data`'s first font under the default limits, with no fault.
    fn clean(data: &[u8]) -> Font<'_> {
        let (font, faults, _) = read_font(data, 0, Limits::DEFAULT);
        assert_eq!(faults, []);
        font.unwrap()
    }

    /// The default fixture with `subrs` local subrs.
    fn with_subrs(subrs: Vec<Vec<u8>>) -> FontAt {
        Built {
            subrs,
            ..Built::default()
        }
        .build()
    }

    /// The bytes of the five-byte offset at `at`, the second operand of the
    /// Private entry or the first of another, set to `value`.
    fn set_int5(data: &mut [u8], at: usize, value: usize) {
        let value = i32::try_from(value).unwrap();
        data[at..at + 5].copy_from_slice(&int5(value));
    }

    #[test]
    fn the_default_font_reads_whole() {
        let built = Built::default().build();
        let font = clean(&built.data);
        assert_eq!((font.index(), font.name()), (0, Built::NAME));
        assert!(!font.is_cid());
        assert_eq!(font.top_dict().offset(), built.top);
        assert_eq!(font.top_dict().bytes(), &built.top_dict[..]);
        assert_eq!(font.glyph_count(), 2);
        assert_eq!(font.charstrings().start(), built.charstrings.start);
        assert_eq!(font.charstring(0), Some(&[14][..]));
        assert_eq!(font.charstring(1), Some(&[14][..]));
        assert_eq!(font.charstring(2), None);
        assert_eq!(font.charstring_type(), 2);
        let thousandth = Number::Real(Decimal::new(false, 1, -3));
        let zero = Number::Integer(0);
        assert_eq!(
            font.font_matrix(),
            [thousandth, zero, zero, thousandth, zero, zero]
        );
        assert_eq!(font.font_bbox(), [-50, -200, 650, 800].map(Number::Integer));
        assert_eq!(font.string(Sid::new(391)), Some(Built::STRINGS[0]));
        assert_eq!(font.string(Sid::new(0)), Some(&b".notdef"[..]));
        assert_eq!(font.string(Sid::new(394)), None);
        let global = font.global_subrs();
        assert_eq!((global.index().len(), global.bias()), (0, 107));

        assert_eq!(font.fd_count(), 1);
        assert_eq!(font.fd_index(0), Some(0));
        assert_eq!(font.fd_index(1), Some(0));
        assert_eq!(font.fd_index(2), None);
        assert!(font.private(1).is_none());
        assert!(font.private_for(2).is_none());
        let private = font.private_for(1).unwrap();
        assert_eq!(private.dict().offset(), built.private);
        assert_eq!(private.dict().integer(Operator::StdHw), Some(40));
        assert_eq!(private.default_width_x(), Number::Integer(300));
        assert_eq!(private.nominal_width_x(), Number::Integer(0));
        assert!(private.local_subrs().is_none());
        // The Top DICT keeps 11 operands, the Private 7.
        assert_eq!(font.held(), 18 * size_of::<Number>());
    }

    /// The Private DICT's Subrs is an offset from its own first byte (§15).
    #[test]
    fn local_subrs_are_read_from_the_private_dicts_offset() {
        let subrs = vec![vec![11], vec![139, 11], vec![140, 140, 11]];
        let built = with_subrs(subrs.clone());
        let font = clean(&built.data);
        let local = font.private(0).unwrap().local_subrs().unwrap();
        assert_eq!(local.index().start(), built.subrs.as_ref().unwrap().start);
        assert_eq!((local.index().len(), local.bias()), (3, 107));
        // Both ends of the biased range, and past each.
        assert_eq!(local.get(-107), Some(&subrs[0][..]));
        assert_eq!(local.get(-105), Some(&subrs[2][..]));
        assert_eq!(local.get(-108), None);
        assert_eq!(local.get(-104), None);
        assert_eq!(local.get(i32::MIN), None);
        assert_eq!(local.get(i32::MAX), None);
    }

    /// An INDEX of `count` subrs, each of no bytes.
    fn subrs_of(count: usize) -> Vec<u8> {
        let mut data = Vec::new();
        fixture::index(&mut data, &vec![&[][..]; count], 1);
        data
    }

    /// §16's bias, at each edge of its counts, and 0 for Type 1
    /// charstrings.
    #[test]
    fn the_bias_is_section_16s_at_each_edge() {
        let edges = [
            (0, 107),
            (1, 107),
            (1239, 107),
            (1240, 1131),
            (33_899, 1131),
            (33_900, 32_768),
            (65_535, 32_768),
        ];
        for (count, bias) in edges {
            let data = subrs_of(count);
            let index = Index::read(&data, 0, Structure::LocalSubrIndex, &mut Budget::default());
            let index = index.unwrap();
            assert_eq!(Subrs::new(index, 2).bias(), bias, "{count} subrs");
            assert_eq!(Subrs::new(index, 1).bias(), 0, "{count} Type 1 subrs");
            // The first subr is the bias's negative, and the last the count
            // less the bias and 1.
            let subrs = Subrs::new(index, 2);
            let bias = i32::from(bias);
            let count = i32::try_from(count).unwrap();
            assert_eq!(subrs.get(-bias).is_some(), count > 0);
            assert_eq!(subrs.get(-bias - 1), None);
            assert_eq!(subrs.get(count - bias - 1).is_some(), count > 0);
            assert_eq!(subrs.get(count - bias), None);
        }
    }

    /// The bias through a font: its local subrs' count, and its global
    /// subrs' count with its `CharstringType`.
    #[test]
    fn a_fonts_bias_is_its_subrs_counts_and_its_charstring_type() {
        let font = with_subrs(vec![vec![11]; 1240]);
        let local = clean(&font.data).private(0).unwrap().local_subrs().unwrap();
        assert_eq!((local.index().len(), local.bias()), (1240, 1131));
        assert_eq!(local.get(-1131), Some(&[11][..]));
        assert_eq!(local.get(108), Some(&[11][..]));
        assert_eq!(local.get(109), None);
        let font = with_subrs(vec![vec![11]; 1239]);
        let local = clean(&font.data).private(0).unwrap().local_subrs().unwrap();
        assert_eq!(local.bias(), 107);

        let type_1 = Built {
            top: vec![entry(&[1], Operator::CharstringType)],
            subrs: vec![vec![11]],
            set: fixture::Set {
                global_subrs: vec![vec![11]; 1240],
                ..Built::default().set
            },
            ..Built::default()
        }
        .build();
        let font = clean(&type_1.data);
        assert_eq!(font.charstring_type(), 1);
        assert_eq!(font.global_subrs().bias(), 0);
        assert_eq!(font.private(0).unwrap().local_subrs().unwrap().bias(), 0);
        assert_eq!(font.global_subrs().get(0), Some(&[11][..]));

        // A CIDFont's Font DICTs' local subrs take its Top DICT's type: the
        // fixture's second Font DICT has two, a bias of 107 under Type 2's
        // and of 0 under Type 1's.
        let local = |built: &FontAt| {
            let font = clean(&built.data);
            let local = font.private(1).unwrap().local_subrs().unwrap();
            (font.charstring_type(), local.index().len(), local.bias())
        };
        assert_eq!(local(&Built::cid().build()), (2, 2, 107));
        let mut type_1 = Built::cid();
        type_1.top.push(entry(&[1], Operator::CharstringType));
        assert_eq!(local(&type_1.build()), (1, 2, 0));
    }

    /// A name-keyed font without `Private` reads one of no bytes, with the
    /// defaults; one of a length of 0 is no fault.
    #[test]
    fn a_missing_or_empty_private_dict_gives_the_defaults() {
        let none = Built {
            private_entry: false,
            ..Built::default()
        }
        .build();
        let (font, faults, _) = read_font(&none.data, 0, Limits::DEFAULT);
        let font = font.unwrap();
        assert_eq!(
            faults,
            [(
                Place::new(Structure::TopDictIndex, none.top),
                Fault::NoPrivate
            )]
        );
        let private = font.private(0).unwrap();
        assert_eq!(
            (private.dict().offset(), private.dict().bytes()),
            (0, &[][..])
        );
        assert_eq!(private.default_width_x(), Number::Integer(0));
        assert!(private.local_subrs().is_none());

        let empty = Built {
            private: Vec::new(),
            ..Built::default()
        }
        .build();
        let font = clean(&empty.data);
        let private = font.private(0).unwrap();
        assert_eq!(
            (private.dict().offset(), private.dict().bytes().len()),
            (empty.private, 0)
        );
        assert_eq!(private.default_width_x(), Number::Integer(0));
    }

    /// Each font of a set reads apart, its own index its own.
    #[test]
    fn each_font_of_a_set_reads() {
        let built = Built {
            names: vec![b"Fixture-A".to_vec(), b"Fixture-B".to_vec()],
            ..Built::default()
        }
        .build();
        let (second, faults, _) = read_font(&built.data, 1, Limits::DEFAULT);
        assert_eq!(faults, []);
        let second = second.unwrap();
        assert_eq!((second.index(), second.name()), (1, &b"Fixture-B"[..]));
        assert_eq!(second.top_dict().offset(), built.set.top_dicts.objects[1]);
    }

    /// The work a font's read used under an ample budget is a limit it reads
    /// at, and one unit less refuses; so too the working memory it holds.
    #[test]
    fn work_and_working_at_their_limits_exactly_and_one_short() {
        let built = with_subrs(vec![vec![11], vec![11]]);
        let (font, _, budget) = read_font(&built.data, 0, Limits::DEFAULT);
        let held = font.unwrap().held();
        let work = budget.work_used();
        assert_eq!(budget.working_used(), held);

        let exact = Limits::DEFAULT.with_work(work).with_working(held);
        let (font, _, budget) = read_font(&built.data, 0, exact);
        assert_eq!(font.map(|font| font.held()), Ok(held));
        assert_eq!((budget.work_used(), budget.working_used()), (work, held));

        let (font, _, budget) = read_font(&built.data, 0, exact.with_work(work - 1));
        assert!(matches!(
            font,
            Err(Error::Exhausted(Exhausted::Work { .. }))
        ));
        assert_eq!(budget.working_used(), 0, "what it charged is given back");

        let (font, _, budget) = read_font(&built.data, 0, exact.with_working(held - 1));
        assert!(matches!(
            font,
            Err(Error::Exhausted(Exhausted::Working { .. }))
        ));
        assert_eq!(budget.working_used(), 0);
    }

    /// `release` gives back what the font holds, as the budget had it before
    /// the read, whatever else the budget holds.
    #[test]
    fn release_gives_back_what_the_font_holds() {
        let built = with_subrs(vec![vec![11]]);
        let mut budget = Budget::default();
        let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
        let first = set.font(0, &mut budget, ()).unwrap();
        let held = first.held();
        assert_eq!(budget.working_used(), held);
        let second = set.font(0, &mut budget, ()).unwrap();
        assert_eq!(budget.working_used(), 2 * held);
        first.release(&mut budget);
        assert_eq!(budget.working_used(), held);
        second.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
    }

    /// A call that fails part-way, with DICTs read and charged, gives back
    /// what it charged before it returns its error, and nothing else.
    #[test]
    fn a_call_that_fails_part_way_gives_back_what_it_charged() {
        let built = with_subrs(vec![vec![11]]);
        let private_entry = built.top_entries[6];
        let subrs_entry = *built.private_entries.last().unwrap();
        let len = built.data.len();
        let mut private_past = built.data.clone();
        set_int5(&mut private_past, private_entry + 5, len + 1);
        let mut private_cut = built.data.clone();
        set_int5(&mut private_cut, private_entry, len - built.private + 1);
        let mut subrs_past = built.data.clone();
        let past = len - built.private + 1;
        set_int5(&mut subrs_past, subrs_entry, past);
        let subrs_cut = built.data[..len - 1].to_vec();
        let cases = [
            (
                private_past,
                Error::Malformed {
                    place: Place::new(Structure::TopDictIndex, private_entry),
                    why: Malformed::Offset,
                },
            ),
            (
                private_cut,
                Error::Truncated {
                    place: Place::new(Structure::PrivateDict, built.private),
                },
            ),
            (
                subrs_past,
                Error::Malformed {
                    place: Place::new(Structure::PrivateDict, subrs_entry),
                    why: Malformed::Offset,
                },
            ),
            (
                subrs_cut,
                Error::Truncated {
                    place: Place::new(Structure::LocalSubrIndex, built.subrs.unwrap().objects[0]),
                },
            ),
        ];
        let good = Built::default().build();
        for (data, error) in cases {
            let mut budget = Budget::default();
            let kept = FontSet::read(&good.data, &mut budget, ()).unwrap();
            let kept = kept.font(0, &mut budget, ()).unwrap();
            let before = budget.working_used();
            assert_eq!(before, kept.held());
            let set = FontSet::read(&data, &mut budget, ()).unwrap();
            assert_eq!(set.font(0, &mut budget, ()).unwrap_err(), error);
            assert_eq!(budget.working_used(), before, "{error}");
            kept.release(&mut budget);
            assert_eq!(budget.working_used(), 0);
        }
    }

    /// A set's fonts read under its caps: a Private DICT entry of three
    /// operands is set aside under a cap of 2.
    #[test]
    fn a_font_is_read_under_its_sets_caps() {
        let built = Built {
            top: Vec::new(),
            private: vec![entry(&[1, 2, 3], Operator::StemSnapH)],
            ..Built::default()
        }
        .build();
        let caps = Caps::DEFAULT.with_dict_operands(2);
        let mut budget = Budget::default();
        let mut faults = Vec::new();
        let set = FontSet::read_with(&built.data, caps, &mut budget, &mut faults).unwrap();
        let font = set.font(0, &mut budget, &mut faults).unwrap();
        let place = Place::new(Structure::PrivateDict, built.private_entries[0]);
        assert_eq!(faults, [(place, Fault::TooManyOperands { count: 3 })]);
        assert_eq!(
            font.private(0).unwrap().dict().get(Operator::StemSnapH),
            None
        );
        let font = clean(&built.data);
        let snap = font.private(0).unwrap().dict().get(Operator::StemSnapH);
        assert_eq!(snap.map(<[Number]>::len), Some(3));
    }

    /// A synthetic font is refused wherever its `SyntheticBase` is, and its
    /// Top DICT's memory given back; and so is one whose `SyntheticBase` is
    /// set aside for a fault, its base unread, as the operator's being there
    /// says the kind of font (§17).
    #[test]
    fn a_synthetic_font_is_refused() {
        let built = Built {
            top: vec![
                entry(&[391], Operator::Version),
                entry(&[0], Operator::SyntheticBase),
            ],
            ..Built::default()
        }
        .build();
        let (font, faults, budget) = read_font(&built.data, 0, Limits::DEFAULT);
        assert_eq!(font.unwrap_err(), Error::Synthetic { base: Some(0) });
        let place = Place::new(Structure::TopDictIndex, built.top_entries[1]);
        assert_eq!(faults, [(place, Fault::NotFirst(Operator::SyntheticBase))]);
        assert_eq!(budget.working_used(), 0);

        for base in [
            entry(&[-1], Operator::SyntheticBase),
            entry(&[0, 1], Operator::SyntheticBase),
        ] {
            let built = Built {
                top: vec![base],
                ..Built::default()
            }
            .build();
            let (font, faults, budget) = read_font(&built.data, 0, Limits::DEFAULT);
            assert_eq!(font.unwrap_err(), Error::Synthetic { base: None });
            let place = Place::new(Structure::TopDictIndex, built.top);
            let fault = Fault::Operands(Operator::SyntheticBase);
            assert_eq!(faults, [(place, fault)]);
            assert_eq!(budget.working_used(), 0);
        }
    }

    /// A CIDFont whose `ROS` is set aside for a fault (two operands, or a
    /// real registry) is read as a CIDFont all the same, as the operator's
    /// being there says it is (§18): its charset's names CIDs, its Font
    /// DICTs read, no encoding; and `ros` none, its registry unread.
    #[test]
    fn a_cidfont_whose_ros_is_set_aside_is_read_as_a_cidfont() {
        use crate::fixture::{int, op, real};
        let cases = [
            entry(&[391, 392], Operator::Ros),
            [real("391.5"), int(392), int(0), op(Operator::Ros)].concat(),
        ];
        for ros in cases {
            let mut font = Built::cid();
            font.top[0] = ros;
            let built = font.build();
            let (read, faults, _) = read_font(&built.data, 0, Limits::DEFAULT);
            let read = read.unwrap();
            let place = Place::new(Structure::TopDictIndex, built.top);
            assert_eq!(faults, [(place, Fault::Operands(Operator::Ros))]);
            assert!(read.is_cid());
            assert_eq!(read.ros(), None);
            let charset = read.charset();
            assert_eq!((charset.cid(3), charset.sid(3)), (Some(3), None));
            assert_eq!(read.glyph_name(3), None);
            assert!(read.encoding().is_none());
            assert_eq!(read.fd_count(), 2);
            assert_eq!(read.fd_index(3), Some(1));
            let std_vw = read.private(1).unwrap().dict().integer(Operator::StdVw);
            assert_eq!(std_vw, Some(90));
        }
    }

    /// `CharStrings` set aside for a fault is refused as an offset, where a
    /// later good entry doesn't take its place.
    #[test]
    fn charstrings_set_aside_is_an_offset_refused() {
        let built = Built {
            top: vec![entry(&[-1], Operator::CharStrings)],
            ..Built::default()
        }
        .build();
        let (font, faults, _) = read_font(&built.data, 0, Limits::DEFAULT);
        let place = Place::new(Structure::TopDictIndex, built.top);
        assert_eq!(faults, [(place, Fault::Operands(Operator::CharStrings))]);
        // The fixture's own CharStrings is kept: a later good entry.
        assert!(font.is_ok());
        let built = Built {
            top: Vec::new(),
            charstrings_entry: false,
            ..Built::default()
        }
        .build();
        let mut data = built.data.clone();
        // The Private entry's operator made Table 9's CharStrings: two
        // operands where it takes one.
        let private_op = built.top_entries[0] + 10;
        data[private_op] = 17;
        let (font, faults, _) = read_font(&data, 0, Limits::DEFAULT);
        let operator = Operator::CharStrings;
        let place = Place::new(Structure::TopDictIndex, built.top);
        let why = Malformed::Offset;
        assert_eq!(font.unwrap_err(), Error::Malformed { place, why });
        assert_eq!(faults, [(place, Fault::Operands(operator))]);
    }

    /// An offset to a structure the font is read by, set aside for a fault
    /// of its own, is refused at its entry, as one past the data's end is:
    /// its default would read a structure the font didn't give (ISOAdobe's
    /// names, the Standard Encoding's codes, a Private DICT of no bytes), and
    /// its lacking would be an error of another kind or no local subrs.
    #[test]
    fn an_offset_set_aside_is_refused_as_one_past_the_end_is() {
        use crate::fixture::{int, op, real};
        /// Where a case's entry is: the Top DICT's entry `i`, the Private
        /// DICT's first, or the first Font DICT's second.
        enum At {
            Top(usize),
            Private,
            FontDict,
        }
        let top = |entry: Vec<u8>| Built {
            top: vec![entry],
            ..Built::default()
        };
        let no_private = |entry: Vec<u8>| Built {
            private_entry: false,
            ..top(entry)
        };
        let mut cases = vec![
            (
                top(entry(&[-1], Operator::Charset)),
                At::Top(0),
                Operator::Charset,
            ),
            (
                top([real("1.5"), op(Operator::Charset)].concat()),
                At::Top(0),
                Operator::Charset,
            ),
            (
                top(entry(&[-7], Operator::Encoding)),
                At::Top(0),
                Operator::Encoding,
            ),
            (
                no_private(entry(&[5], Operator::Private)),
                At::Top(0),
                Operator::Private,
            ),
            (
                no_private(entry(&[-1, 10], Operator::Private)),
                At::Top(0),
                Operator::Private,
            ),
            (
                Built {
                    private: vec![entry(&[-5], Operator::Subrs)],
                    ..Built::default()
                },
                At::Private,
                Operator::Subrs,
            ),
        ];
        // A CIDFont's FDArray and FDSelect, after its three entries, and its
        // first Font DICT's Private, after its FontName.
        let mut fd_array = Built::cid();
        fd_array.cid.as_mut().unwrap().fd_array_entry = false;
        fd_array.top.push(entry(&[-1], Operator::FdArray));
        cases.push((fd_array, At::Top(3), Operator::FdArray));
        let mut fd_select = Built::cid();
        fd_select.cid.as_mut().unwrap().fd_select = None;
        let real_select = [real("1.5"), op(Operator::FdSelect)].concat();
        fd_select.top.push(real_select);
        cases.push((fd_select, At::Top(3), Operator::FdSelect));
        let mut font_private = Built::cid();
        let one = &mut font_private.cid.as_mut().unwrap().font_dicts[0];
        one.private_entry = false;
        one.entries.push(entry(&[1], Operator::Private));
        cases.push((font_private, At::FontDict, Operator::Private));

        let refused = |font: Built, at: At| {
            let built = font.build();
            let place = match at {
                At::Top(i) => Place::new(Structure::TopDictIndex, built.top_entries[i]),
                At::Private => Place::new(Structure::PrivateDict, built.private),
                At::FontDict => {
                    Place::new(Structure::FontDictIndex, built.font_dicts[0].entries[1])
                }
            };
            let (font, faults, budget) = read_font(&built.data, 0, Limits::DEFAULT);
            let why = Malformed::Offset;
            assert_eq!(font.unwrap_err(), Error::Malformed { place, why });
            assert_eq!(budget.working_used(), 0);
            (place, faults)
        };
        for (font, at, operator) in cases {
            let (place, faults) = refused(font, at);
            let fault = (place, Fault::Operands(operator));
            assert!(faults.contains(&fault), "{operator:?}: {faults:?}");
        }
        // An entry set aside for a reserved byte among its operands.
        let reserved = top([int(0), vec![22], op(Operator::Charset)].concat());
        let (place, faults) = refused(reserved, At::Top(0));
        let at = Place::new(place.structure, place.offset + int(0).len());
        assert_eq!(faults, [(at, Fault::Reserved(22))]);

        // A later good entry is kept, and the font reads.
        let later = Built {
            top: vec![
                entry(&[-1], Operator::Charset),
                entry(&[0], Operator::Charset),
            ],
            ..Built::default()
        }
        .build();
        let (font, faults, _) = read_font(&later.data, 0, Limits::DEFAULT);
        let place = Place::new(Structure::TopDictIndex, later.top);
        assert_eq!(faults, [(place, Fault::Operands(Operator::Charset))]);
        let format = font.unwrap().charset().format();
        let iso_adobe = CharsetFormat::Predefined(crate::PredefinedCharset::IsoAdobe);
        assert_eq!(format, iso_adobe);
    }

    /// The CharStrings INDEX at the data's end exactly is cut at its count.
    #[test]
    fn charstrings_at_the_datas_end_are_truncated() {
        let built = Built::default().build();
        let mut data = built.data.clone();
        let len = data.len();
        set_int5(&mut data, built.top_entries[5], len);
        let (font, _, _) = read_font(&data, 0, Limits::DEFAULT);
        let place = Place::new(Structure::CharStringsIndex, len);
        assert_eq!(font.unwrap_err(), Error::Truncated { place });
    }

    #[test]
    fn its_debug_says_where_things_are_and_never_a_byte_of_the_data() {
        let marker = b"Qz7Marker";
        let built = Built {
            names: vec![marker.to_vec()],
            set: fixture::Set {
                strings: vec![marker.to_vec(), marker.to_vec(), marker.to_vec()],
                global_subrs: vec![marker.to_vec()],
                ..Built::default().set
            },
            charstrings: vec![marker.to_vec(), marker.to_vec()],
            subrs: vec![marker.to_vec()],
            ..Built::default()
        }
        .build();
        let font = clean(&built.data);
        let private = font.private(0).unwrap();
        let subrs = private.local_subrs().unwrap();
        let texts = [
            format!("{font:?}"),
            format!("{font:#?}"),
            format!("{private:?}"),
            format!("{subrs:#?}"),
        ];
        for text in texts {
            fixture::assert_holds_no(&text, marker);
        }
        let text = format!("{font:?}");
        assert!(
            text.contains("name_len: 9") && text.contains("held"),
            "{text}"
        );
    }
}
