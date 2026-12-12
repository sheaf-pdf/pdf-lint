//! Why a call fails.

use crate::charstring::{self, SubrRef};
use crate::dict::Operator;
use crate::fault::Place;
use crate::limits::Exhausted;
use crate::strings::Sid;

/// Why a call failed: what stopped it before it could give what it was asked
/// for. Damage a reader reads past isn't an error but a fault, given to the
/// call's [`Sink`](crate::Sink).
///
/// Damage is an error where it leaves a structure the font is read by
/// unreadable: an offset or a count that doesn't fit the data or the format.
/// Such an error names the structure and the offset ([`Place`]).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call's budget ran out: never the data's fault as such, so that with
    /// more ([`Limits`](crate::Limits)) the same call may go through.
    #[error(transparent)]
    Exhausted(#[from] Exhausted),
    /// The header's major version isn't 1, the one Technical Note #5176
    /// gives (§6): a reader of version 1 rejects a version it doesn't know
    /// rather than guess at its layout. Any minor version is read, as one
    /// adds only what a reader of an older one needn't see.
    #[error("CFF version {major}.{minor}, where this reader reads major version 1")]
    Version {
        /// The header's major version.
        major: u8,
        /// The header's minor version.
        minor: u8,
    },
    /// The data ends inside a structure. `place` is the structure and where
    /// the field or object begins that the data ends before the end of: the
    /// header's first missing byte, an INDEX's count, offSize or first offset
    /// past the end, or the first of its objects its offsets reach past the
    /// end with; a Private DICT that runs past the end, at its first byte;
    /// a charset's or an FDSelect's format byte, count, first entry or
    /// range, or sentinel that the data ends inside; or an encoding's format
    /// byte, its count of codes or ranges, its first entry or range, its
    /// count of supplements, or its first supplement that the data ends
    /// inside. And in a handle's drawing over other bytes than its font was
    /// read from ([`Outlines::draw`](crate::Outlines::draw)), a glyph's
    /// charstring whose offsets no longer give bytes of the data: the
    /// CharStrings INDEX, where the first of its two offsets is written,
    /// with the glyph.
    #[error("the data ends inside the {place}")]
    Truncated {
        /// The structure, and where the field or object begins that the data
        /// ends inside.
        place: Place,
    },
    /// A structure the format can't read: `why` says what's wrong, `place`
    /// where.
    #[error("malformed {place}: {why}")]
    Malformed {
        /// The structure, and the field that's wrong.
        place: Place,
        /// What's wrong.
        why: Malformed,
    },
    /// The font set has no font: its Name INDEX or its Top DICT INDEX is
    /// empty, where a set holds at least one font (§7).
    #[error("the font set has no font: its Name INDEX or Top DICT INDEX is empty")]
    NoFont,
    /// The font asked for ([`FontSet::font`](crate::FontSet::font)) isn't
    /// one of the set's ([`FontSet::font_count`](crate::FontSet::font_count)).
    #[error("font {font} of a set of {fonts}")]
    NoSuchFont {
        /// The font asked for, from 0.
        font: usize,
        /// How many fonts the set holds.
        fonts: usize,
    },
    /// The font's CharStrings INDEX is empty, where a font has a glyph at
    /// least, `.notdef` (§14). Placed at the INDEX.
    #[error("the font has no glyph: its {place} is empty")]
    NoGlyphs {
        /// The CharStrings INDEX.
        place: Place,
    },
    /// A DICT writes no entry of an operator the font can't be read without:
    /// a Top DICT's `CharStrings` (§14), where the font's glyphs are; a
    /// CIDFont's `FDArray` (§18), where its Font DICTs are; or the `FDSelect`
    /// (§19) of a CIDFont of more than one Font DICT, which says which each
    /// glyph takes. One it writes and set aside for a fault is
    /// [`Malformed::Offset`].
    #[error("the font has no {}, which it can't be read without", operator.name())]
    Missing {
        /// The operator lacking.
        operator: Operator,
    },
    /// A CIDFont's Font DICT INDEX is empty, where each of its glyphs takes
    /// a Font DICT (§§18, 19). Placed at the INDEX.
    #[error("the CIDFont has no Font DICT: its {place} is empty")]
    NoFontDicts {
        /// The Font DICT INDEX.
        place: Place,
    },
    /// The font's charset is a predefined one that names fewer glyphs than
    /// the font has (§13: a font may use one only where it names each of its
    /// glyphs), read by [`Reading::Pdfium`](crate::Reading::Pdfium), as
    /// PDFium loads no program of such a font; [`Reading::Strict`](crate::Reading::Strict)
    /// reads past it with [`Fault::CharsetShort`](crate::Fault::CharsetShort),
    /// which this reading tells first. Placed as that fault is.
    #[error("a predefined charset of {named} glyphs for a font of {glyphs}, at the {place}")]
    CharsetShort {
        /// The Top DICT's `charset` entry, or the Top DICT where it has none.
        place: Place,
        /// How many glyphs the charset names, `.notdef` among them.
        named: usize,
        /// How many the font has.
        glyphs: usize,
    },
    /// An entry of a DICT has fewer operands than PDFium reads its operator
    /// with (§4, Tables 9, 10 and 23), read by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium), as PDFium loads no
    /// program of such a font: a Top DICT's, a Private DICT's, or a Font
    /// DICT's of a CIDFont of no more Font DICTs than
    /// [`FONT_DICTS`](crate::FONT_DICTS). [`Reading::Strict`](crate::Reading::Strict)
    /// sets the entry aside with [`Fault::Operands`](crate::Fault::Operands),
    /// or with the fault of whatever else is wrong with it; this reading
    /// tells the faults of the DICT's entries first. Placed at the entry.
    #[error(
        "{operands} operands for the operator {operator:#06x}, read with {takes} at the least, at the {place}"
    )]
    Operands {
        /// The entry: its first byte.
        place: Place,
        /// The operator's code, as
        /// [`Operator::code`](crate::dict::Operator::code) gives one.
        operator: u16,
        /// How many operands come before it: each number, one a real's
        /// nibbles don't write and the reserved byte 27 among them, since
        /// the last operator or other reserved byte.
        operands: usize,
        /// The fewest PDFium reads the operator with.
        takes: usize,
    },
    /// The font is a synthetic font (§17), a base font of the set seen
    /// through another matrix or encoding, which this reader doesn't read: its
    /// Top DICT writes a `SyntheticBase` operator, whose being there says the
    /// kind of font, its entry kept or set aside for a fault.
    /// [`Reading::Pdfium`](crate::Reading::Pdfium) reads the font by its own
    /// entries instead ([`Fault::Synthetic`](crate::Fault::Synthetic)).
    #[error("a synthetic font{}, which this reader doesn't read", Base(*.base))]
    Synthetic {
        /// The base font's index among the set's, as its `SyntheticBase`
        /// gives it; `None` where the entry was set aside for a fault
        /// ([`Fault::Operands`](crate::Fault::Operands), say).
        base: Option<i32>,
    },
    /// A glyph's charstring the analyzer refuses ([`Font::glyph`](crate::Font::glyph)):
    /// a program whose bytes have no reading Technical Note #5177 gives, or
    /// one past where the note stops; `why` says which. It names the glyph
    /// whose analysis met it, the subroutine where it's in one, and the byte
    /// it's at in its structure, the CharStrings INDEX or a Subr INDEX: the
    /// operator, or the token that runs out. Its message names the glyph
    /// once, first, and the place by its structure and offset.
    #[error("glyph {glyph}'s charstring{}: {why}, at the {}", In(*.subr), At(*.place))]
    Charstring {
        /// The glyph whose analysis met it, by GID; `place.glyph` too.
        glyph: u16,
        /// The subroutine it's in; `None` where it's in the glyph's own
        /// program.
        subr: Option<SubrRef>,
        /// The structure and the byte it's at, and the glyph.
        place: Place,
        /// What's refused.
        why: Refusal,
    },
    /// A glyph PDFium draws nothing of: a drawing of a font read as PDFium
    /// reads one ([`Reading::Pdfium`](crate::Reading::Pdfium), by
    /// [`Font::outline`](crate::Font::outline) or
    /// [`Outlines::draw`](crate::Outlines::draw)) met, in the glyph's
    /// charstring or a `seac`'s component's, what PDFium, as of
    /// chromium/8152, fails the glyph at; `why` says what. So a caller that
    /// draws beside PDFium is told a glyph PDFium leaves undrawn by an error
    /// of its own, where the note's drawing gives [`Error::Charstring`],
    /// which such a drawing gives for none: a number, an escape or a mask
    /// its program's end cuts short, the note's [`Refusal::Truncated`], it
    /// reads as PDFium does. Its fields are [`Error::Charstring`]'s.
    #[error(
        "glyph {glyph}'s charstring{}: {why}, at the {}; PDFium draws nothing of it",
        In(*.subr),
        At(*.place)
    )]
    Undrawn {
        /// The glyph whose drawing met it, by GID; `place.glyph` too.
        glyph: u16,
        /// The subroutine it's in; `None` where it's in the glyph's own
        /// program.
        subr: Option<SubrRef>,
        /// The structure and the byte it's at, and the glyph.
        place: Place,
        /// What PDFium fails the glyph at.
        why: Refusal,
    },
    /// The font's charstrings aren't Type 2's, its Top DICT's
    /// `CharstringType` (Technical Note #5176, §14) other than 2: Type 1
    /// charstrings are another language (Adobe's Type 1 book), which this
    /// analyzer doesn't read. The font itself reads; its charstrings are
    /// bytes ([`Font::charstring`](crate::Font::charstring)).
    #[error("charstrings of type {found}, where this analyzer reads Type 2's")]
    CharstringType {
        /// The font's `CharstringType`.
        found: i32,
    },
    /// The glyph asked for isn't one of the font's
    /// ([`Font::glyph_count`](crate::Font::glyph_count)).
    #[error("glyph {glyph} of a font of {glyphs}")]
    NoSuchGlyph {
        /// The glyph asked for, by GID.
        glyph: u16,
        /// How many glyphs the font has.
        glyphs: usize,
    },
    /// The data given to a handle's drawing
    /// ([`Outlines::draw`](crate::Outlines::draw)) isn't as long as the
    /// data its font was read from, whose places it kept: other data.
    /// Refused before a byte of it is read, with nothing charged.
    #[error("data of {found} bytes, where the font was read from data of {expected}")]
    OtherData {
        /// How long the data the font was read from is, in bytes.
        expected: usize,
        /// How long the data given is.
        found: usize,
    },
    /// A subset ([`Font::subset`](crate::Font::subset)) would be more bytes
    /// than the format can place, [`OUTPUT_BYTES`](crate::OUTPUT_BYTES), the
    /// largest offset a DICT writes, or than the caller's buffer can grow
    /// by. Found from its size before a byte of it is written, so nothing
    /// was.
    #[error("a subset of {bytes} bytes, more than can be written")]
    TooLarge {
        /// The subset's size, saturating at `usize::MAX`.
        bytes: usize,
    },
    /// A subset under its source's keying ([`Keying::Source`](crate::Keying::Source))
    /// keeps a glyph it has no name to write for: a name-keyed font's glyph
    /// its charset names by no SID ([`Fault::CharsetShort`](crate::Fault::CharsetShort),
    /// [`Fault::CharsetRange`](crate::Fault::CharsetRange)) or by a SID past
    /// 64,999 or naming no string ([`Fault::SidPastMax`](crate::Fault::SidPastMax),
    /// [`Fault::NoString`](crate::Fault::NoString)), or a CIDFont's glyph it
    /// gives no CID. Written `.notdef`, it would be a second glyph of that
    /// name.
    #[error("glyph {glyph} has no name a subset can write")]
    Unkeyed {
        /// The glyph, by its GID in the source.
        glyph: u16,
    },
    /// A subset keyed by a map of CIDs ([`Cids::Map`](crate::Cids::Map))
    /// whose map gives fewer CIDs than the font has glyphs, where it gives
    /// one for each, by GID. Refused before the subset's closure is made.
    #[error("a map of {cids} CIDs for a font of {glyphs} glyphs")]
    CidMap {
        /// How many CIDs the map gives.
        cids: usize,
        /// How many glyphs the font has.
        glyphs: usize,
    },
    /// A subset keyed by a map of CIDs ([`Cids::Map`](crate::Cids::Map))
    /// whose map gives `.notdef`, glyph 0, a CID other than 0, a CIDFont's
    /// `.notdef`'s (Technical Note #5176, §18). Refused before the subset's
    /// closure is made.
    #[error("a map of CIDs that gives .notdef CID {cid}, where its CID is 0")]
    NotdefCid {
        /// The CID it gives.
        cid: u16,
    },
    /// A subset keyed by a map of CIDs ([`Cids::Map`](crate::Cids::Map))
    /// whose map gives two of the glyphs it keeps one CID, which names one
    /// glyph of a CIDFont: `.notdef`'s 0 among them. Found as the glyphs
    /// are put in the order of their CIDs.
    #[error("glyphs {} and {} kept of one CID, {cid}", .glyphs[0], .glyphs[1])]
    CidTwice {
        /// The CID.
        cid: u16,
        /// The two glyphs, by their GIDs in the font, ascending.
        glyphs: [u16; 2],
    },
}

/// The subroutine an error is in, for [`Error::Charstring`]'s message: `, in
/// global subroutine 3`, or nothing in a glyph's own program.
struct In(Option<SubrRef>);

impl core::fmt::Display for In {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(subr) => write!(f, ", in {subr}"),
            None => Ok(()),
        }
    }
}

/// What the charstring analyzer refuses in a glyph's program
/// ([`Error::Charstring`]): bytes that have no reading Technical Note #5177
/// gives, so that reading on would be a guess, or a program past where the
/// note stops (Appendix B). Each is refused at the byte it's at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    /// A number, the escape and its second byte, or a mask runs past its
    /// program's end (§§3.2, 3.3, 4.3). Placed at the token's first byte, a
    /// mask's at its operator.
    #[error("a number, an escape or a mask runs past the program's end")]
    Truncated,
    /// An operator Appendix A reserves, whose behaviour "is unspecified"
    /// (§3.3): a one-byte code of 0, 2, 9, 13, 15, 16 or 17 (CFF2's `blend`
    /// and `vsindex` among them), or after the escape 1, 2, 6, 7, 8, 13, 16,
    /// 17, 19, 25, 31 to 33 or 38 to 255. Placed at the operator's first
    /// byte, the escape's for an escaped one.
    #[error("a reserved operator, {}{code}", if *.escaped { "12 " } else { "" })]
    Reserved {
        /// Whether it's written after the escape, 12.
        escaped: bool,
        /// Its byte, after the escape for an escaped one.
        code: u8,
    },
    /// A glyph's program or a subroutine longer than
    /// [`CHARSTRING_BYTES`](crate::CHARSTRING_BYTES), 65,535 (Appendix B):
    /// refused when it's first read, or, by [`Font::subset`](crate::Font::subset),
    /// where its calls' numbers, written anew, would take it past them, its
    /// `bytes` then its length written so, the glyph the first whose run
    /// reached it. Placed at its first byte in the font.
    #[error("a program of {bytes} bytes, past the 65,535 a charstring may be")]
    TooLong {
        /// How long it is.
        bytes: usize,
    },
    /// A number pushed onto a full stack, or a result an operator pushes
    /// there: the stack holds [`ARGUMENT_STACK`](crate::ARGUMENT_STACK), 48
    /// (§3, Appendix B). Placed at the number or the operator.
    #[error("an argument past the 48 the stack holds")]
    StackOverflow,
    /// An operator that takes more arguments than the stack holds: an
    /// arithmetic, storage or conditional operator (§§4.4-4.6), or a call
    /// on an empty stack, which has no subroutine number. Placed at the
    /// operator.
    #[error("{operator} takes more arguments than the stack holds")]
    StackUnderflow {
        /// The operator.
        operator: charstring::Operator,
    },
    /// A call that would nest calls past
    /// [`SUBR_DEPTH`](crate::SUBR_DEPTH), 10 deep, the glyph's own program
    /// at 0 (§4.7, Appendix B). Placed at the call.
    #[error("calls nested past the 10 deep a charstring may nest them")]
    TooDeep,
    /// A `callsubr` or `callgsubr` whose subroutine number isn't the number
    /// written just before it in the same program: computed at run time,
    /// after the operator `by` (an arithmetic, storage or conditional one; a
    /// call, whose subroutine left it; or `dotsection`, which leaves the
    /// stack, so the number before it was written for another operator), or
    /// carried in from the program's caller, where the call is its
    /// program's first token (`by` is `None`). A subsetter renumbers a font's
    /// subroutines by rewriting the number before each call it keeps, so a
    /// number the bytes don't write there can't be renumbered. (After an
    /// operator that clears the stack, a call has no number at all:
    /// [`Refusal::StackUnderflow`].) Placed at the call. A drawing
    /// ([`Font::outline`](crate::Font::outline)) rewrites nothing, and
    /// calls the subroutine the number names.
    #[error("a subroutine number computed at run time, {}", By(*.by))]
    ComputedSubr {
        /// The token before the call: an operator, or `None` where the call
        /// is its program's first.
        by: Option<charstring::Operator>,
    },
    /// A `callsubr` or `callgsubr` after a number of the 255 form that has
    /// a fraction, where a subroutine's number is an integer (§4.7). Placed
    /// at the call. A drawing ([`Font::outline`](crate::Font::outline))
    /// calls the subroutine its integer part names.
    #[error("a subroutine number with a fraction")]
    FractionalSubr,
    /// A call of a subroutine its INDEX hasn't: `number` with the bias past
    /// either of its ends, or a `callsubr` of a glyph whose Private DICT has
    /// no Local Subrs ("undefined results", §4.7); and in a handle's drawing
    /// over other bytes than its font was read from
    /// ([`Outlines::draw`](crate::Outlines::draw)), one whose offsets no
    /// longer give bytes of the data. Placed at the call.
    #[error("subroutine number {number}, which names no subroutine")]
    NoSuchSubr {
        /// The number the charstring calls it by, before the bias.
        number: i32,
    },
    /// A `put` or `get` of an element outside the transient array, which
    /// holds [`TRANSIENT_ARRAY`](crate::TRANSIENT_ARRAY), 32 (§4.5,
    /// Appendix B). Placed at the operator.
    #[error("element {index}, outside the transient array")]
    TransientIndex {
        /// The element, its operand's integer part.
        index: i32,
    },
    /// An `index` of an element past the stack's, or a `roll` of a negative
    /// count or of more elements than the stack holds (§4.4: "undefined").
    /// Placed at the operator.
    #[error("{operator} of elements the stack hasn't")]
    OutOfRange {
        /// The operator, `index` or `roll`.
        operator: charstring::Operator,
    },
    /// `random` (§4.4), whose number the note leaves to the interpreter, so
    /// that what's computed from it is a guess; and a reader that doesn't
    /// run it clears the stack there, so that the stems a later hint
    /// operator declares, and with them the bytes a mask is read as, would
    /// be that reader's and not this one's. Placed at the operator.
    #[error("random, whose number is the interpreter's own")]
    Random,
    /// `return` in a glyph's own program, which no call made (§4.7): one
    /// reader ends the glyph there and another reads on, so neither reading
    /// is the note's. Placed at the operator.
    #[error("return in a glyph's own program")]
    ReturnInGlyph,
    /// Bytes after a call whose subroutine's `endchar` ended the glyph
    /// (§4.2, Note 6), in the program that made the call or in one that
    /// called it, other than that program's own last operator alone:
    /// `endchar`, or in a subroutine `return`, as §§2.3 and 3.1 ask a
    /// program to end, which is read with no fault. The note never runs
    /// them, and a reader that ends only the subroutine at its `endchar`
    /// returns to the caller and runs them, so that a subset cut by one
    /// reading would lack what the other calls. Placed at the first, in the
    /// program it's in.
    #[error("bytes after a call whose subroutine ended the glyph")]
    AfterEndingCall,
    /// Stem hints declared past [`STEM_HINTS`](crate::STEM_HINTS), 96
    /// (Appendix B), by a hint operator or a mask's implicit `vstem`s.
    /// Placed at the operator.
    #[error("{stems} stem hints, past the 96 a charstring may declare")]
    TooManyStems {
        /// How many the operator brings the count to.
        stems: usize,
    },
    /// An `endchar` of `seac`'s four arguments (Appendix C) whose glyphs
    /// are named by CID: in a CIDFont, or, by
    /// [`Font::subset`](crate::Font::subset), in a name-keyed font a subset
    /// keys by CIDs ([`Keying::Cid`](crate::Keying::Cid)). The Standard
    /// Encoding's names, by which its codes find its components, name none
    /// of them. Placed at the `endchar`.
    #[error("a seac-style endchar where glyphs are named by CID, not by name")]
    SeacInCidFont,
    /// A `seac`'s `bchar` or `achar` (Appendix C) that isn't an integer of 0
    /// to 255 the Standard Encoding encodes (Technical Note #5176, Appendix
    /// B), so that it names no glyph. Placed at the `endchar`.
    #[error("a seac code, {code}, that the Standard Encoding doesn't encode")]
    SeacCode {
        /// The code, as the charstring gives it.
        code: charstring::Fixed,
    },
    /// A `seac`'s component whose name, the Standard Encoding's for its
    /// code, is a SID the font's charset gives no glyph (Technical Note
    /// #5176, §13): the font hasn't the glyph. Placed at the `endchar`.
    #[error("a seac component, SID {}, that names no glyph of the font", .sid.get())]
    SeacGlyph {
        /// The component's name, by SID.
        sid: Sid,
    },
    /// A `seac`'s component that is itself a `seac`, which Appendix C says
    /// "may not be nested": [`Font::closure`](crate::Font::closure)'s,
    /// which analyses the components, and
    /// [`Font::outline`](crate::Font::outline)'s, which draws them, where
    /// [`Font::glyph`](crate::Font::glyph) names them. Placed at the
    /// `endchar` of the glyph whose component it is.
    #[error("a seac component, glyph {component}, that is itself a seac")]
    SeacNested {
        /// The component, by GID.
        component: u16,
    },
    /// An operator given a count of arguments at which PDFium, as of
    /// chromium/8152, draws nothing of the glyph, so that no reading of
    /// the glyph is one that renderer shares: fewer than a moveto takes
    /// (`rmoveto` 2, `hmoveto` and `vmoveto` 1); an odd count for
    /// `rlineto`; one for `hhcurveto`, `vvcurveto`, `hvcurveto` or
    /// `vhcurveto`; no two left after `rcurveline`'s curves of six; for
    /// `rlinecurve` an odd count, or one to five; fewer than a flex draws
    /// by (`flex` 12, `hflex` 7, `hflex1` 9, `flex1` 11); and two or three
    /// for `endchar`, or left where a glyph's program ends without one.
    /// Every other count a pattern doesn't take is read past
    /// ([`Fault::Arguments`](crate::Fault::Arguments)). Placed at the
    /// operator, or one past the program's last byte.
    #[error("{operator} given {count} arguments, of which PDFium draws nothing")]
    Arguments {
        /// The operator.
        operator: charstring::Operator,
        /// The arguments on the stack, the width among them.
        count: u8,
    },
    /// A stem hint operator after the glyph's first `hintmask` or first
    /// moveto, or a mask given two or more arguments, its implicit
    /// `vstem`s, after either (§3.1 has the stems first). The note's count
    /// declares them, so the masks after are longer; PDFium, as of
    /// chromium/8152, declares none, and reads no byte of such a mask: the
    /// two cut the bytes after it otherwise, so the glyph is refused.
    /// Hints out of order where the two count alike are read past
    /// ([`Fault::HintOrder`](crate::Fault::HintOrder)). Placed at the
    /// operator. (A drawing as PDFium draws reads on as PDFium does, with
    /// that fault.)
    #[error("{operator} declares stem hints after the glyph's first hintmask or moveto")]
    HintOrder {
        /// The operator.
        operator: charstring::Operator,
    },
    /// An operator given a number that isn't written as an integer where
    /// PDFium, as of chromium/8152, asks for one: one of §3.2's four
    /// integer forms that no operator has touched since, not the 255
    /// form's 16.16 number, whole or not, and not a number an operator
    /// left. `callsubr`'s and `callgsubr`'s subroutine number, `index`'s
    /// element, `roll`'s two, `put`'s and `get`'s element, and the two
    /// codes of an `endchar` that is a `seac`'s. PDFium draws nothing of
    /// the glyph. A drawing's as PDFium draws, alone. Placed at the
    /// operator.
    #[error("{operator} given a number that isn't written as an integer")]
    Operand {
        /// The operator.
        operator: charstring::Operator,
    },
    /// A glyph of as many numbers and operators as PDFium, as of
    /// chromium/8152, stops at, 20,000,000, each number one and each
    /// operator one, through every call: PDFium draws nothing of it. A
    /// drawing's as PDFium draws, alone, each `seac`'s component counted
    /// apart. Placed at the 20,000,000th.
    #[error("a glyph of 20,000,000 numbers and operators, where PDFium stops")]
    TooManyOperations,
    /// A subroutine whose own bytes hold a mask (§4.3) read at two widths
    /// in bytes, by the stems of two calls: its bytes are two programs, and
    /// a subsetter that rewrites the subroutine numbers in it can't serve
    /// both. [`Font::closure`](crate::Font::closure)'s alone, which keeps
    /// the width each subroutine's masks are read at;
    /// [`Font::glyph`](crate::Font::glyph) reads a mask at the width each
    /// call gives it. Placed at the mask read at the second width.
    #[error("a subroutine's mask read at {first} bytes and then at {then}")]
    MaskWidths {
        /// The width it was read at first, in bytes.
        first: u8,
        /// The width it's read at now.
        then: u8,
    },
}

/// A place without its glyph, for [`Error::Charstring`]'s message, which
/// names the glyph first: `Local Subr INDEX at offset 210`.
struct At(Place);

impl core::fmt::Display for At {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Place {
            structure, offset, ..
        } = self.0;
        write!(f, "{structure} at offset {offset}")
    }
}

/// What a computed subroutine number came from, for
/// [`Refusal::ComputedSubr`]'s message.
struct By(Option<charstring::Operator>);

impl core::fmt::Display for By {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(operator) => write!(f, "by {operator}"),
            None => f.write_str("carried in from the caller"),
        }
    }
}

/// A synthetic font's base, for [`Error::Synthetic`]'s message: `, of base
/// font 0`, or nothing where the base can't be read.
struct Base(Option<i32>);

impl core::fmt::Display for Base {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(base) => write!(f, ", of base font {base}"),
            None => Ok(()),
        }
    }
}

/// What's wrong with a structure the format can't read
/// ([`Error::Malformed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Malformed {
    /// The header's hdrSize is less than the header's own four bytes (§6,
    /// Table 8), so it can't say where the Name INDEX begins. Placed at the
    /// field.
    #[error("a header size of {0}, less than the header's own 4 bytes")]
    HeaderSize(u8),
    /// An INDEX's offSize is outside 1 to 4 (§5, Table 7; Table 2), so its
    /// offsets can't be read. And by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium), the header's is more
    /// than 4 (§6, Table 8), as PDFium loads no program of such a font;
    /// [`Reading::Strict`](crate::Reading::Strict) reads past it, as no
    /// field is sized by it
    /// ([`Fault::HeaderOffsetSize`](crate::Fault::HeaderOffsetSize)). Placed
    /// at the field.
    #[error("an offset size of {0}, outside 1 to 4")]
    OffsetSize(u8),
    /// An INDEX's first offset isn't 1, which it always is, its offsets
    /// counting from the byte before its objects (§5). Placed at the offset.
    #[error("a first offset of {0}, where it's always 1")]
    FirstOffset(u32),
    /// One of an INDEX's offsets is less than the one before it, so an object
    /// would end before it begins (§5). Placed at the offset.
    #[error("an offset less than the one before it")]
    Offsets,
    /// A DICT's offset to a structure (a Top DICT's `CharStrings`,
    /// `charset`, `Encoding`, `Private`, `FDArray` or `FDSelect`, a Font DICT's
    /// `Private`, a Private DICT's `Subrs`) reaches past the data's end; or
    /// its entry, `Private`'s size with its offset, was set aside for a fault
    /// of its own ([`Fault::Operands`](crate::Fault::Operands): a real, a
    /// negative number, a count the operator doesn't take; a reserved byte,
    /// an unreadable real, too many operands), where the operator's default,
    /// or its lacking, would read a structure the font didn't give. Placed
    /// at the DICT entry that gives it, or of an entry set aside, the last.
    #[error("an offset past the data's end, or one set aside for a fault")]
    Offset,
    /// A structure's format byte is one Technical Note #5176 doesn't give
    /// it: a charset's past 2 (§13); an encoding's past 1, its high bit,
    /// which says it has supplements, aside (§12), given as the byte is; or
    /// an FDSelect's other than 0 and 3 (§19; format 4 is CFF2's). Placed at
    /// the byte.
    #[error("format {0}, which the format doesn't give the structure")]
    Format(u8),
    /// An FDSelect of format 3's first range doesn't begin at GID 0, so the
    /// glyphs before it take no Font DICT (§19).
    /// [`Reading::Pdfium`](crate::Reading::Pdfium) reads on, giving them the
    /// first ([`Fault::FirstRange`](crate::Fault::FirstRange)). Placed at
    /// the range.
    #[error("a first range at GID {0}, where it's at GID 0")]
    FirstRange(u16),
    /// An FDSelect of format 3's ranges don't cover the font's glyphs (§19):
    /// it has none; a range's first GID is less than the one before it; or
    /// the sentinel, one past the last glyph the ranges cover, is less than
    /// the font's glyph count. Placed at the range count where there's no
    /// range, and else at the range or the sentinel that's less.
    #[error("FDSelect ranges that don't cover the font's glyphs")]
    Ranges,
    /// A glyph's Font DICT, as FDSelect gives it (§19), is past the Font
    /// DICTs the font has, or past the [`FONT_DICTS`](crate::FONT_DICTS)
    /// read. Placed at the byte that gives it.
    #[error("a glyph's Font DICT {0}, past those the font has")]
    FontDict(u8),
    /// A DICT's last byte is an escape, 12, the first of an operator's two
    /// bytes (§4), read by [`Reading::Pdfium`](crate::Reading::Pdfium), as
    /// PDFium loads no program of such a font: a Top DICT, a Private DICT,
    /// or a Font DICT of a CIDFont of no more Font DICTs than
    /// [`FONT_DICTS`](crate::FONT_DICTS).
    /// [`Reading::Strict`](crate::Reading::Strict) sets the byte aside
    /// ([`Fault::DictTruncated`](crate::Fault::DictTruncated)), which this
    /// reading tells first. Placed at the byte.
    #[error("a DICT that ends inside an operator, at its escape byte")]
    Escape,
    /// A CIDFont's Font DICTs give Private DICTs (§18) of more bytes in all
    /// than the data has, one shared by several counted once: so they
    /// overlap, which no font's do but one made to cost its reader each
    /// byte many times. Placed at the `Private` entry of the Font DICT whose
    /// Private DICT goes past.
    #[error("Private DICTs of more bytes in all than the data has, overlapping")]
    Privates,
}

#[cfg(test)]
mod tests {
    use core::error::Error as _;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    /// Each error's number, by a match with no wildcard arm: a variant added
    /// without one doesn't build, and the test below holds each number to a
    /// fixture that makes its error.
    fn variant(error: &Error) -> usize {
        match error {
            Error::Exhausted(_) => 0,
            Error::Version { .. } => 1,
            Error::Truncated { .. } => 2,
            Error::Malformed { .. } => 3,
            Error::NoFont => 4,
            Error::NoSuchFont { .. } => 5,
            Error::NoGlyphs { .. } => 6,
            Error::Missing { .. } => 7,
            Error::Synthetic { .. } => 8,
            Error::NoFontDicts { .. } => 9,
            Error::Charstring { .. } => 10,
            Error::CharstringType { .. } => 11,
            Error::NoSuchGlyph { .. } => 12,
            Error::TooLarge { .. } => 13,
            Error::Unkeyed { .. } => 14,
            Error::CidMap { .. } => 15,
            Error::NotdefCid { .. } => 16,
            Error::CidTwice { .. } => 17,
            Error::CharsetShort { .. } => 18,
            Error::OtherData { .. } => 19,
            Error::Undrawn { .. } => 20,
            Error::Operands { .. } => 21,
        }
    }

    /// How many [`variant`] numbers.
    const ERRORS: usize = 22;

    /// A path that keeps nothing of what it's told.
    struct Nowhere;

    impl crate::Path for Nowhere {
        fn move_to(&mut self, _: crate::Point) {}
        fn line_to(&mut self, _: crate::Point) {}
        fn curve_to(&mut self, _: crate::Point, _: crate::Point, _: crate::Point) {}
        fn close(&mut self) {}
    }

    /// Each malformation's number, as [`variant`] is each error's.
    fn malformation(why: &Malformed) -> usize {
        match why {
            Malformed::HeaderSize(_) => 0,
            Malformed::OffsetSize(_) => 1,
            Malformed::FirstOffset(_) => 2,
            Malformed::Offsets => 3,
            Malformed::Offset => 4,
            Malformed::Format(_) => 5,
            Malformed::FirstRange(_) => 6,
            Malformed::Ranges => 7,
            Malformed::FontDict(_) => 8,
            Malformed::Privates => 9,
            Malformed::Escape => 10,
        }
    }

    /// How many [`malformation`] numbers.
    const MALFORMATIONS: usize = 11;

    /// Reads `data`'s set under `limits`, and then its font `font` where
    /// there's one to read, for the error.
    fn error(data: &[u8], limits: crate::Limits, font: Option<usize>) -> Error {
        let mut budget = crate::Budget::new(limits);
        let set = crate::FontSet::read(data, &mut budget, ());
        match (set, font) {
            (Err(error), _) => error,
            (Ok(set), Some(font)) => set.font(font, &mut budget, ()).unwrap_err(),
            (Ok(_), None) => panic!("the set reads, and no font is asked for"),
        }
    }

    /// Each error, made by a fixture of its own, at the place the builder says.
    #[test]
    fn every_error_is_made_at_its_place() {
        use crate::fixture::{self, Font, Set};
        use crate::{Limits, Place, Structure};
        let font = Font::default().build();
        let mut short_header = font.data.clone();
        short_header[fixture::HEADER_SIZE] = 3;
        let version = Set {
            major: 2,
            minor: 1,
            ..Set::default()
        };
        let no_font = Set {
            names: vec![b"A".to_vec()],
            ..Set::default()
        };
        let no_glyphs = Font {
            charstrings: Vec::new(),
            ..Font::default()
        }
        .build();
        let missing = Font {
            charstrings_entry: false,
            ..Font::default()
        }
        .build();
        let synthetic = Font {
            top: vec![fixture::entry(&[0], crate::dict::Operator::SyntheticBase)],
            ..Font::default()
        }
        .build();
        let mut no_font_dicts = Font::cid();
        no_font_dicts.cid.as_mut().unwrap().font_dicts.clear();
        let no_font_dicts = no_font_dicts.build();
        let made = [
            (
                font.data.clone(),
                Limits::DEFAULT.with_work(1),
                None,
                Error::Exhausted(Exhausted::Work {
                    used: 1,
                    requested: 2,
                    limit: 1,
                }),
            ),
            (
                version.build().data,
                Limits::DEFAULT,
                None,
                Error::Version { major: 2, minor: 1 },
            ),
            (
                font.data[..3].to_vec(),
                Limits::DEFAULT,
                None,
                Error::Truncated {
                    place: Place::new(Structure::Header, 3),
                },
            ),
            (
                short_header,
                Limits::DEFAULT,
                None,
                Error::Malformed {
                    place: Place::new(Structure::Header, fixture::HEADER_SIZE),
                    why: Malformed::HeaderSize(3),
                },
            ),
            (no_font.build().data, Limits::DEFAULT, None, Error::NoFont),
            (
                font.data.clone(),
                Limits::DEFAULT,
                Some(1),
                Error::NoSuchFont { font: 1, fonts: 1 },
            ),
            (
                no_glyphs.data.clone(),
                Limits::DEFAULT,
                Some(0),
                Error::NoGlyphs {
                    place: Place::new(Structure::CharStringsIndex, no_glyphs.charstrings.start),
                },
            ),
            (
                missing.data,
                Limits::DEFAULT,
                Some(0),
                Error::Missing {
                    operator: crate::dict::Operator::CharStrings,
                },
            ),
            (
                synthetic.data,
                Limits::DEFAULT,
                Some(0),
                Error::Synthetic { base: Some(0) },
            ),
            (
                no_font_dicts.data.clone(),
                Limits::DEFAULT,
                Some(0),
                Error::NoFontDicts {
                    place: Place::new(
                        Structure::FontDictIndex,
                        no_font_dicts.fd_array.as_ref().unwrap().start,
                    ),
                },
            ),
        ];
        let mut made_each = [false; ERRORS];
        for (data, limits, font, made) in made {
            assert_eq!(error(&data, limits, font), made);
            made_each[variant(&made)] = true;
        }

        // Read as PDFium reads it: a predefined charset, ISOAdobe by no
        // `charset`, short of the font's 230 glyphs.
        let short = Font {
            charstrings: vec![vec![14]; 230],
            charset: None,
            ..Font::default()
        }
        .build();
        let mut budget = crate::Budget::default();
        let set = crate::FontSet::read(&short.data, &mut budget, ()).unwrap();
        let read = set.font_as(0, crate::Reading::Pdfium, &mut budget, ());
        let made = Error::CharsetShort {
            place: Place::new(Structure::TopDictIndex, short.top),
            named: 229,
            glyphs: 230,
        };
        assert_eq!(read.unwrap_err(), made);
        made_each[variant(&made)] = true;
        // And a `FontBBox` of three numbers, which it reads with four.
        let bbox = [fixture::int(0), fixture::int(1), fixture::int(2)].concat();
        let short = Font {
            top: vec![[bbox, fixture::op(crate::dict::Operator::FontBBox)].concat()],
            ..Font::default()
        }
        .build();
        let mut budget = crate::Budget::default();
        let set = crate::FontSet::read(&short.data, &mut budget, ()).unwrap();
        let read = set.font_as(0, crate::Reading::Pdfium, &mut budget, ());
        let made = Error::Operands {
            place: Place::new(Structure::TopDictIndex, short.top),
            operator: 5,
            operands: 3,
            takes: 4,
        };
        assert_eq!(read.unwrap_err(), made);
        made_each[variant(&made)] = true;

        // A glyph's analysis: a charstring refused, a Type 1 font's, and a
        // glyph past the font's.
        use crate::charstring::Operator as O;
        use crate::fixture::charstring::{T, program};
        let refused = fixture::charstring::font(
            vec![vec![14], program(&[T::Op(O::Return)])],
            Vec::new(),
            Vec::new(),
        )
        .build();
        let type_1 = Font {
            top: vec![fixture::entry(&[1], crate::dict::Operator::CharstringType)],
            ..Font::default()
        }
        .build();
        let analysed = [
            (
                refused.data.clone(),
                1,
                Error::Charstring {
                    glyph: 1,
                    subr: None,
                    place: Place::new(Structure::CharStringsIndex, refused.charstrings.objects[1])
                        .with_glyph(1),
                    why: Refusal::ReturnInGlyph,
                },
            ),
            (type_1.data, 0, Error::CharstringType { found: 1 }),
            (
                font.data.clone(),
                2,
                Error::NoSuchGlyph {
                    glyph: 2,
                    glyphs: 2,
                },
            ),
        ];
        for (data, gid, made) in analysed {
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read(&data, &mut budget, ()).unwrap();
            let read = set.font(0, &mut budget, ()).unwrap();
            assert_eq!(read.glyph(gid, &mut budget, ()), Err(made.clone()));
            made_each[variant(&made)] = true;
        }

        // A handle's drawing over data of another length than its font's.
        let mut budget = crate::Budget::default();
        let set = crate::FontSet::read(&font.data, &mut budget, ()).unwrap();
        let read = set.font(0, &mut budget, ()).unwrap();
        let outlines = read.outlines(&mut budget).unwrap();
        let longer = [&font.data[..], &[0]].concat();
        let made = Error::OtherData {
            expected: font.data.len(),
            found: font.data.len() + 1,
        };
        let drawn = outlines.draw(&longer, 0, &mut Nowhere, &mut budget, ());
        assert_eq!(drawn, Err(made.clone()));
        made_each[variant(&made)] = true;

        // A drawing as PDFium draws, of a glyph PDFium draws nothing of:
        // an `rlineto` of one argument, at its operator, a byte into the
        // glyph, where the analysis says a refusal of the charstring.
        let odd = fixture::charstring::program(&[T::N(1), T::Op(O::Rlineto)]);
        let odd = fixture::charstring::font(vec![odd], Vec::new(), Vec::new()).build();
        let place =
            Place::new(Structure::CharStringsIndex, odd.charstrings.objects[0] + 1).with_glyph(0);
        let why = Refusal::Arguments {
            operator: O::Rlineto,
            count: 1,
        };
        let mut budget = crate::Budget::default();
        let set = crate::FontSet::read(&odd.data, &mut budget, ()).unwrap();
        let read = set.font_as(0, crate::Reading::Pdfium, &mut budget, ());
        let read = read.unwrap();
        let (glyph, subr) = (0, None);
        let made = Error::Undrawn {
            glyph,
            subr,
            place,
            why,
        };
        let drawn = read.outline(0, &mut Nowhere, &mut budget, ());
        assert_eq!(drawn, Err(made.clone()));
        let analysed = Error::Charstring {
            glyph,
            subr,
            place,
            why,
        };
        assert_eq!(read.glyph(0, &mut budget, ()), Err(analysed));
        made_each[variant(&made)] = true;

        // A subset: one past what can be written, and a glyph kept that has
        // no name a subset can write.
        let nameless = Font {
            charset: Some(fixture::charset_0(&[999])),
            ..Font::default()
        }
        .build();
        let subset = [
            (
                font.data.clone(),
                crate::limits::Caps::DEFAULT.with_output_bytes(1),
                Error::TooLarge { bytes: 115 },
            ),
            (
                nameless.data,
                crate::limits::Caps::DEFAULT,
                Error::Unkeyed { glyph: 1 },
            ),
        ];
        for (data, caps, made) in subset {
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read_with(&data, caps, &mut budget, ()).unwrap();
            let read = set.font(0, &mut budget, ()).unwrap();
            let mut out = Vec::new();
            let subset = read.subset(&[1], crate::Keying::Source, &mut budget, (), &mut out);
            assert_eq!(subset.map(|_| ()), Err(made.clone()));
            made_each[variant(&made)] = true;
        }

        // A subset keyed by a map of CIDs: one short of the font's glyphs,
        // one that gives `.notdef` another CID, and one that gives two
        // glyphs kept one.
        let maps: [(&[u16], Error); 3] = [
            (&[0], Error::CidMap { cids: 1, glyphs: 2 }),
            (&[7, 1], Error::NotdefCid { cid: 7 }),
            (
                &[0, 0],
                Error::CidTwice {
                    cid: 0,
                    glyphs: [0, 1],
                },
            ),
        ];
        for (map, made) in maps {
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read(&font.data, &mut budget, ()).unwrap();
            let read = set.font(0, &mut budget, ()).unwrap();
            let mut out = Vec::new();
            let keying = crate::Keying::Cid {
                cids: crate::Cids::Map(map),
                collection: crate::Collection::ADOBE_IDENTITY,
            };
            let subset = read.subset(&[1], keying, &mut budget, (), &mut out);
            assert_eq!(subset.map(|_| ()), Err(made.clone()));
            made_each[variant(&made)] = true;
        }
        assert_eq!(made_each, [true; ERRORS]);
    }

    /// A charstring's error says the glyph, the subroutine where it's in
    /// one, what's refused and where.
    #[test]
    fn a_charstring_error_says_its_glyph_subroutine_and_place() {
        use crate::Structure;
        use crate::charstring::Operator as O;
        let error = Error::Charstring {
            glyph: 3,
            subr: Some(SubrRef::Global { index: 7 }),
            place: Place::new(Structure::GlobalSubrIndex, 210).with_glyph(3),
            why: Refusal::ComputedSubr { by: Some(O::Add) },
        };
        assert_eq!(
            error.to_string(),
            "glyph 3's charstring, in global subroutine 7: a subroutine number computed at \
             run time, by add, at the Global Subr INDEX at offset 210"
        );
        let error = Error::Charstring {
            glyph: 0,
            subr: None,
            place: Place::new(Structure::CharStringsIndex, 40).with_glyph(0),
            why: Refusal::ComputedSubr { by: None },
        };
        assert_eq!(
            error.to_string(),
            "glyph 0's charstring: a subroutine number computed at run time, carried in from \
             the caller, at the CharStrings INDEX at offset 40"
        );
        let local = SubrRef::Local { fd: 1, index: 4 };
        assert_eq!(local.to_string(), "local subroutine 4 of Private DICT 1");
        let reserved = Refusal::Reserved {
            escaped: true,
            code: 13,
        };
        assert_eq!(reserved.to_string(), "a reserved operator, 12 13");
        assert_eq!(
            Error::CharstringType { found: 1 }.to_string(),
            "charstrings of type 1, where this analyzer reads Type 2's"
        );
    }

    /// Each malformation, made by a fixture of its own, at the place the
    /// builder says.
    #[test]
    fn every_malformation_is_made_at_its_place() {
        use crate::fixture::{self, Font};
        use crate::{Limits, Place, Structure};
        let font = Font::default().build();
        let set = &font.set;
        let changed = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut data = font.data.clone();
            change(&mut data);
            data
        };
        let made = [
            (
                changed(&|data| data[fixture::HEADER_SIZE] = 2),
                Place::new(Structure::Header, fixture::HEADER_SIZE),
                Malformed::HeaderSize(2),
            ),
            (
                changed(&|data| data[set.names.offset_size] = 0),
                Place::new(Structure::NameIndex, set.names.offset_size),
                Malformed::OffsetSize(0),
            ),
            (
                changed(&|data| fixture::set_offset(data, &set.top_dicts, 0, 2)),
                Place::new(Structure::TopDictIndex, set.top_dicts.offsets[0]),
                Malformed::FirstOffset(2),
            ),
            (
                changed(&|data| fixture::set_offset(data, &set.strings, 2, 2)),
                Place::new(Structure::StringIndex, set.strings.offsets[2]),
                Malformed::Offsets,
            ),
            (
                // The CharStrings entry's five-byte offset, one past the end.
                changed(&|data| {
                    let at = font.top_entries[5];
                    let past = i32::try_from(data.len() + 1).unwrap();
                    data[at..at + 5].copy_from_slice(&fixture::int5(past));
                }),
                Place::new(Structure::TopDictIndex, font.top_entries[5]),
                Malformed::Offset,
            ),
        ];
        // A CIDFont of four glyphs and two Font DICTs, its FDSelect's bytes
        // `fd_select`, and the place `offset` bytes into it.
        let cid = |fd_select: Vec<u8>, offset: usize| {
            let mut font = Font::cid();
            font.cid.as_mut().unwrap().fd_select = Some(fd_select);
            let font = font.build();
            let at = font.fd_select.unwrap() + offset;
            (font.data, Place::new(Structure::FdSelect, at), ())
        };
        let cids = [
            (cid(vec![4, 0, 1, 0, 0, 0, 0, 4], 0), Malformed::Format(4)),
            (
                cid(fixture::fd_select_3(&[(1, 0)], 4), 3),
                Malformed::FirstRange(1),
            ),
            (
                cid(fixture::fd_select_3(&[(0, 0), (2, 1)], 3), 3 + 6),
                Malformed::Ranges,
            ),
            (
                cid(fixture::fd_select_0(&[0, 0, 1, 2]), 1 + 3),
                Malformed::FontDict(2),
            ),
        ];
        // A CIDFont whose second Font DICT's Private DICT is the whole data,
        // past the bytes the first's leaves.
        let privates = {
            let font = Font::cid().build();
            let mut data = font.data.clone();
            let at = *font.font_dicts[1].entries.last().unwrap();
            let len = i32::try_from(data.len()).unwrap();
            let entry = [fixture::int5(len), fixture::int5(0)].concat();
            data[at..at + 10].copy_from_slice(&entry);
            (
                data,
                Place::new(Structure::FontDictIndex, at),
                Malformed::Privates,
            )
        };
        let made = made.into_iter().chain(
            cids.into_iter()
                .map(|((data, place, ()), why)| (data, place, why))
                .chain([privates]),
        );
        let mut made_each = [false; MALFORMATIONS];
        for (data, place, why) in made {
            assert_eq!(
                error(&data, Limits::DEFAULT, Some(0)),
                Error::Malformed { place, why }
            );
            made_each[malformation(&why)] = true;
        }

        // Read as PDFium reads it: a Top DICT that ends in an escape byte,
        // and a header whose offSize is 5.
        let escape = Font::default().build();
        let top_end = escape.top + escape.top_dict.len();
        let mut escape = escape.data.clone();
        escape[top_end - 1] = 12;
        let header = Font {
            set: fixture::Set {
                offset_size: Some(5),
                ..Font::default().set
            },
            ..Font::default()
        }
        .build();
        let read = [
            (
                escape,
                Place::new(Structure::TopDictIndex, top_end - 1),
                Malformed::Escape,
            ),
            (
                header.data,
                Place::new(Structure::Header, 3),
                Malformed::OffsetSize(5),
            ),
        ];
        for (data, place, why) in read {
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read(&data, &mut budget, ()).unwrap();
            let read = set.font_as(0, crate::Reading::Pdfium, &mut budget, ());
            assert_eq!(read.unwrap_err(), Error::Malformed { place, why });
            made_each[malformation(&why)] = true;
        }
        assert_eq!(made_each, [true; MALFORMATIONS]);
    }

    /// A synthetic font's error says its base where it was read.
    #[test]
    fn a_synthetic_fonts_error_says_its_base_where_it_has_one() {
        let error = Error::Synthetic { base: Some(3) };
        let text = "a synthetic font, of base font 3, which this reader doesn't read";
        assert_eq!(error.to_string(), text);
        let error = Error::Synthetic { base: None };
        let text = "a synthetic font, which this reader doesn't read";
        assert_eq!(error.to_string(), text);
    }

    #[test]
    fn a_refused_charge_is_an_error_that_says_it() {
        let refused = Exhausted::Work {
            used: 2,
            requested: 3,
            limit: 4,
        };
        let error = Error::from(refused);
        assert_eq!(error, Error::Exhausted(refused));
        assert_eq!(error.to_string(), refused.to_string());
        assert!(error.source().is_none(), "the refusal is the error itself");

        let working = Exhausted::Working {
            used: 5,
            requested: 6,
            limit: 7,
        };
        let from: Error = working.into();
        assert_eq!(from, Error::Exhausted(working));
    }

    #[test]
    fn a_charge_refused_inside_a_call_comes_out_by_the_question_mark() {
        fn spend(budget: &mut crate::Budget, units: u64) -> Result<(), Error> {
            budget.charge_work(units)?;
            Ok(())
        }
        let mut budget = crate::Budget::new(crate::Limits::DEFAULT.with_work(1));
        assert_eq!(spend(&mut budget, 1), Ok(()));
        assert_eq!(
            spend(&mut budget, 1),
            Err(Error::Exhausted(Exhausted::Work {
                used: 1,
                requested: 1,
                limit: 1
            }))
        );
    }
}
