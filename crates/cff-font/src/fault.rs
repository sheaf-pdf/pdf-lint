//! What a reader reads past, where in CFF data it's found, and the sink a
//! reader's faults go to.

use alloc::vec::Vec;
use core::fmt;

use crate::charstring;
use crate::dict::Operator;
use crate::error::Refusal;
use crate::strings::Sid;

/// A departure from Technical Note #5176, or from #5177 in a charstring,
/// that the reader reads past, given to the call's [`Sink`] with its
/// [`Place`]. Each variant's docs say what the reader makes of it; none is a
/// guess at what the font meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// The header's offSize, the size of offsets counted from the data's first
    /// byte (§6, Table 8), is outside 1 to 4, the sizes an offset may be
    /// (Table 2). No field of the format is sized by it (a DICT's offsets are
    /// DICT numbers), so nothing reads it, and the reader reads on; but a
    /// font of data whose offSize is past 4 is refused by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium)
    /// ([`Malformed::OffsetSize`](crate::Malformed::OffsetSize)), as PDFium
    /// loads no program of it. Placed at the field.
    #[error("the header's offset size is {0}, outside 1 to 4")]
    HeaderOffsetSize(u8),
    /// A name in the Name INDEX sorts before the one before it, where the names
    /// are sorted by their bytes, a name before any it's a prefix of (§7). A
    /// deleted font's name, whose first byte is NUL, is left out, as §7 has a
    /// search skip it. The reader reads on; it checks only where the sink
    /// wants faults. Placed at the name's first byte.
    #[error("a font's name sorts before the one before it")]
    NamesUnsorted,
    /// The Name INDEX and the Top DICT INDEX hold different counts, where they
    /// match "in both order and number" (§8). The set's fonts are the lesser
    /// count's ([`FontSet::font_count`](crate::FontSet::font_count)). Placed
    /// at the Top DICT INDEX.
    #[error("{names} names and {top_dicts} Top DICTs, where each font has one of each")]
    FontCount {
        /// The Name INDEX's count.
        names: usize,
        /// The Top DICT INDEX's count.
        top_dicts: usize,
    },

    // A DICT's faults (§4), each at a byte of the DICT: an entry's first,
    // where it's about the entry, and an operand's first, where it's about
    // the operand.
    /// A byte the DICT format reserves (22 to 27, 31 or 255, §4), where an
    /// operand or an operator begins. The entry it's in is set aside whole,
    /// the operands before it and after it up to and with the next operator,
    /// as reading on with the operands left would give the operator a value
    /// the font never wrote. Placed at the byte.
    #[error("a reserved byte, {0}, in a DICT")]
    Reserved(u8),
    /// A DICT's last operand or operator runs past the DICT's end (§4): the
    /// rest of the DICT, its last entry included, is set aside. Placed at
    /// the operand or operator.
    #[error("a DICT ends inside an operand or an operator")]
    DictTruncated,
    /// A DICT ends with operands no operator follows (§4): they're set aside.
    /// Placed at the first.
    #[error("operands with no operator at a DICT's end")]
    TrailingOperands,
    /// An operator Appendix H reserves, by its code (as
    /// [`Operator::code`](crate::dict::Operator::code) gives one): among them
    /// `lenIV` (12 16) and `ForceBoldThreshold` (12 15), which the note's
    /// revision of 16 March 2000 removed, and the multiple master operators.
    /// The entry is set aside. Placed at the entry.
    #[error("a reserved operator, {0:#06x}")]
    UnknownOperator(u16),
    /// An operator follows more operands than
    /// [`DICT_OPERANDS`](crate::DICT_OPERANDS), 48 (§4): the entry is set
    /// aside. Placed at the entry.
    #[error("{count} operands, where an operator takes 48 at most")]
    TooManyOperands {
        /// How many operands the operator follows.
        count: usize,
    },
    /// An operator's operands aren't what it takes (Table 6; Tables 9, 10
    /// and 23): a count it doesn't take
    /// ([`Operator::takes`](crate::dict::Operator::takes)), a real where it
    /// takes an integer (a SID, an offset, a size, a count, an index or a
    /// charstring type), a boolean other than 0 or 1, a SID outside 0 to
    /// 65,535, or a negative offset, size, count, index or charstring type.
    /// The entry is set aside, as though the DICT lacked it, so its default
    /// applies where it has one; but a Top DICT's `ROS` or `SyntheticBase`
    /// set aside still says the kind of font (§§17, 18):
    /// [`Font::is_cid`](crate::Font::is_cid), and
    /// [`Error::Synthetic`](crate::Error::Synthetic); and an offset to a
    /// structure the font's read reads (`charset`, `Encoding`, `CharStrings`,
    /// `Private`, `FDArray`, `FDSelect`, `Subrs`) set aside is an error,
    /// [`Malformed::Offset`](crate::Malformed::Offset), as a default there
    /// would read a structure the font didn't give. Placed at the entry.
    #[error("operands {} doesn't take", .0.name())]
    Operands(Operator),
    /// An operator given twice in one DICT: the later entry is kept, as the
    /// later of two keys is read in a Type 1 font's dictionary; an entry set
    /// aside for a fault of its own displaces none. Placed at the later
    /// entry.
    #[error("{} given twice in a DICT", .0.name())]
    Repeated(Operator),
    /// An operator of another DICT: a Private DICT's (Table 23) in a Top
    /// DICT or a CIDFont's Font DICT, a Top DICT's or a CIDFont's (Tables 9
    /// and 10) in a Private DICT (`PostScript` among them, Appendix F), or a
    /// CIDFont's (Table 10) in a font whose Top DICT has no `ROS` (§18). The
    /// entry is set aside. Placed at the entry.
    #[error("{} in a DICT it isn't given for", .0.name())]
    Misplaced(Operator),
    /// `OtherBlues` before `BlueValues`, or `FamilyOtherBlues` before
    /// `FamilyBlues`, in a Private DICT, where each must come after the other
    /// (§15). Both are kept. Placed at the first.
    #[error("{} before the operator it must come after", .0.name())]
    Order(Operator),
    /// A real number's nibbles (§4, Table 5) that don't write a number: a
    /// reserved nibble, a minus that isn't the first, a second point or
    /// exponent, a point after the exponent, no digit before the exponent or
    /// the end, an exponent with no digit, or a power of ten past an `i32`.
    /// The entry is set aside. Placed at the real.
    #[error("a real number that Table 5's nibbles don't write")]
    Real,
    /// A real number with more significant digits than
    /// [`DECIMAL_DIGITS`](crate::DECIMAL_DIGITS), 19, one of those past it
    /// not 0: the first 19 are kept, and the rest dropped, toward zero.
    /// Placed at the real.
    #[error("a real number of more than 19 significant digits")]
    DecimalDigits,
    /// A SID past 64,999, the largest Table 2 gives a string, the rest being
    /// an implementation's own (§10), in a DICT, a name-keyed font's charset
    /// (never a CIDFont's, whose names are CIDs) or an encoding's supplement.
    /// It's kept, and its string is looked up as any SID's, and a
    /// supplement's glyph by it as any SID's. Placed at the operand, at the
    /// charset's entry or range that names the glyph, or at the supplement.
    #[error("SID {}, past the 64,999 the format gives strings", .0.get())]
    SidPastMax(Sid),
    /// A SID that names no string: past the standard strings and the String
    /// INDEX's (§10), in a DICT, a name-keyed font's charset or an
    /// encoding's supplement. It's kept, and its string is `None`. Placed as
    /// [`Fault::SidPastMax`] is.
    #[error("SID {}, which names no string", .0.get())]
    NoString(Sid),
    /// `ROS` or `SyntheticBase` isn't the Top DICT's first operator, which
    /// it is in a CIDFont's or a synthetic font's (§9). It's kept: the kind
    /// of font is read from the operator's being there. Placed at the entry.
    #[error("{} isn't the Top DICT's first operator", .0.name())]
    NotFirst(Operator),

    // A font's faults.
    /// The font is a synthetic font (§17): its Top DICT writes a
    /// `SyntheticBase` operator. Told by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium), which reads the font by
    /// its own entries, whatever its base is, as PDFium draws it; the strict
    /// reading refuses it ([`Error::Synthetic`](crate::Error::Synthetic)).
    /// Placed at the entry.
    #[error("a synthetic font, read by its own entries")]
    Synthetic,
    /// A name-keyed font's Top DICT, or a CIDFont's Font DICT, has no
    /// `Private`, where each has a Private DICT, of a length of 0 at the
    /// least (§§15, 18): it's read as one of a length of 0, whose operators
    /// take their defaults. Placed at the Top DICT or the Font DICT.
    #[error("a font without a Private DICT")]
    NoPrivate,

    // A CIDFont's faults (§§18, 19).
    /// A CIDFont's Font DICT INDEX holds more Font DICTs than
    /// [`FONT_DICTS`](crate::FONT_DICTS), 256, the most FDSelect's one-byte
    /// index can give a glyph (§19): the first 256 are read, and the rest,
    /// which no glyph can take, are left. Placed at the INDEX.
    #[error("{count} Font DICTs, where a glyph can take one of the first 256")]
    FontDicts {
        /// How many Font DICTs the INDEX holds.
        count: usize,
    },
    /// An FDSelect of format 3's first range begins after GID 0, at this
    /// GID, where it begins at 0 (§19). Told by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium), which gives the glyphs
    /// before it the first Font DICT, as PDFium draws them; the strict
    /// reading refuses it
    /// ([`Malformed::FirstRange`](crate::Malformed::FirstRange)). Placed at
    /// the range.
    #[error("an FDSelect's first range begins at glyph {0}, not at 0")]
    FirstRange(u16),
    /// A range of an FDSelect of format 3 covers no glyph: its first GID is
    /// the next range's, or the sentinel's (§19). It's read as covering none,
    /// and its Font DICT isn't held to the font's. Placed at the range.
    #[error("an FDSelect range of no glyph")]
    EmptyRange,
    /// An FDSelect of format 3's sentinel is past the font's glyph count,
    /// where it's the count (§19): the ranges, or the parts of them, past the
    /// last glyph are left, and their Font DICTs aren't held to the font's.
    /// Placed at the sentinel.
    #[error("an FDSelect sentinel past the font's glyphs")]
    SentinelPastGlyphs,
    /// A CIDFont's Top DICT has no `FDSelect`, which it includes (§18), and
    /// one Font DICT: every glyph takes it, the one there is. (Of more than
    /// one, which each glyph takes can't be read, and that's
    /// [`Error::Missing`](crate::Error::Missing); and so is one of a single
    /// Font DICT read by [`Reading::Pdfium`](crate::Reading::Pdfium), as
    /// PDFium loads no program of a CIDFont without FDSelect.) Placed at the
    /// Top DICT.
    #[error("a CIDFont without FDSelect")]
    NoFdSelect,

    // A charset's faults (§§11, 13).
    /// A CIDFont's charset is a predefined one, by its ID or by the default,
    /// ISOAdobe, of a Top DICT without `charset`, where a CIDFont's is its
    /// own (§13): it's read as given, its SIDs taken as CIDs. Placed at the
    /// Top DICT's `charset` entry, or at the Top DICT where it has none.
    #[error("a CIDFont of a predefined charset")]
    CidFontPredefinedCharset,
    /// A predefined charset names fewer glyphs than the font has, where a
    /// font may use one only where it names each of the font's glyphs
    /// (§13): the glyphs past those it names are unnamed; read by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium), the font is refused
    /// after it ([`Error::CharsetShort`](crate::Error::CharsetShort)).
    /// Placed as [`Fault::CidFontPredefinedCharset`] is.
    #[error("a charset of {named} glyphs for a font of {glyphs}")]
    CharsetShort {
        /// How many glyphs the charset names, `.notdef` among them.
        named: usize,
        /// How many the font has.
        glyphs: usize,
    },
    /// A charset of format 1 or 2's last range names glyphs past the
    /// font's last, where its ranges cover the font's glyphs (§13): what it
    /// names past them is set aside. Placed at the range.
    #[error("a charset range past the font's glyphs")]
    CharsetLong,
    /// A charset of format 1 or 2's range would name glyphs of the font
    /// past SID or CID 65,535, the last its Card16 holds (Tables 19, 21):
    /// those glyphs are unnamed, and the range still counts them, so the
    /// glyphs of the ranges after it are the format's; read by
    /// [`Reading::Pdfium`](crate::Reading::Pdfium), the range ends at
    /// 65,535 and the next names the glyph after. Placed at the range.
    #[error("a charset range past SID or CID 65,535")]
    CharsetRange,
    /// A SID or a CID the charset gives a glyph that it gave a glyph before
    /// it, where each glyph's is its own (§11), `.notdef`'s 0 among them.
    /// Both are named by it, and the glyph it names is the first, the lower
    /// GID ([`Charset::sid_to_gid`](crate::Charset::sid_to_gid),
    /// [`Charset::cid_to_gid`](crate::Charset::cid_to_gid)). Placed at the
    /// later glyph's entry or range.
    #[error("SID or CID {0} given to a glyph before")]
    RepeatedGlyph(u16),
    /// A CIDFont's charset gives a glyph a CID at or past its Top DICT's
    /// `CIDCount` (Table 10; 8,720 by default), the number of CIDs its
    /// character collection has. It's kept. Placed at the charset's entry
    /// or range that gives it.
    #[error("CID {0}, at or past the CIDFont's CIDCount")]
    CidPastCount(u16),

    // An encoding's faults (§§11, 12, 18).
    /// A CIDFont's Top DICT has `Encoding`, where a CIDFont has none, and
    /// the Standard Encoding, the operator's default, isn't applied to one
    /// (§18): the entry is set aside, and the font has no encoding. Placed at
    /// the entry.
    #[error("a CIDFont with an Encoding operator")]
    CidFontEncoding,
    /// An encoding of the font's own codes glyphs past the font's last, where
    /// its entries or ranges code the font's glyphs in order from GID 1
    /// (§12): the codes it gives glyphs the font hasn't are set aside.
    /// Placed at the first entry or range that does.
    #[error("an encoding of glyphs past the font's")]
    CodePastGlyphs,
    /// A code an encoding gives a glyph that it gave a glyph before, where
    /// a code shows one glyph (§12): in format 0's entries or format 1's
    /// ranges, or a supplement's code the main table or a supplement before
    /// it gave. The first is kept. Placed at the later entry, range or
    /// supplement.
    #[error("code {0} given to a glyph before")]
    RepeatedCode(u8),
    /// A range of an encoding of format 1 would give glyphs of the font codes
    /// past 255, the last its Card8 holds (Table 13): those glyphs are
    /// unencoded, and the range still counts them, so the glyphs of the
    /// ranges after it are the format's. Placed at the range.
    #[error("an encoding range past code 255")]
    CodeRange,
    /// A supplement names its glyph by a SID the font's charset names no
    /// glyph by, or by `.notdef`'s, which no code shows (§§11, 12): the
    /// supplement is set aside. Placed at the supplement.
    #[error("a supplement of SID {}, which names no glyph a code may show", .0.get())]
    UnknownGlyph(Sid),

    // A charstring's faults (Technical Note #5177), each in a glyph's
    // analysis (`Font::glyph`), placed with the glyph.
    /// Bytes after a program's `endchar` or `return`, which end it (§§2.3,
    /// 4.2): never run. A subroutine's after its `return`, and the bytes
    /// after an `endchar` in its program. Placed at the first. (After a call
    /// whose subroutine's `endchar` ended the glyph, a calling program's own
    /// last operator alone is read with no fault, and other bytes are
    /// refused: [`Refusal::AfterEndingCall`](crate::Refusal::AfterEndingCall).)
    #[error("bytes after a program's endchar or return")]
    AfterEnd,
    /// A program that ends without its last operator, where a subroutine
    /// ends with `return` or `endchar` (§2.3) and a glyph's charstring with
    /// `endchar` (§3.1): a subroutine returns where its bytes end, and a
    /// glyph's program ends as if `endchar` were its last operator, the
    /// stack's arguments `endchar`'s. So a charstring of no bytes is read, as
    /// `endchar` alone. Placed one past the program's last byte.
    #[error("a program that ends without its endchar or return")]
    NoEnd,
    /// `div` by 0, whose quotient §4.4 leaves undefined: read as 0. Placed
    /// at the operator.
    #[error("a division by zero, read as 0")]
    DivideByZero,
    /// `sqrt` of a negative number, whose root §4.4 leaves undefined: read
    /// as 0. Placed at the operator.
    #[error("the square root of a negative number, read as 0")]
    NegativeSqrt,
    /// `get` of an element of the transient array no `put` stored, whose
    /// value §4.5 leaves undefined: read as 0. Placed at the operator.
    #[error("a transient array element got before it was put, read as 0")]
    TransientUnset,
    /// A stack-clearing operator given a count of arguments its pattern
    /// doesn't take (§§4.1-4.3), the width aside where the operator gives it
    /// (§4.1, Note 4): `rmoveto` 2; `hmoveto` and `vmoveto` 1; `rlineto` 2k;
    /// `hlineto` and `vlineto` k; `rrcurveto` 6k; `hhcurveto` and
    /// `vvcurveto` 4k or 4k+1; `hvcurveto` and `vhcurveto` 4+8k or 5+8k, k
    /// from 0, or 8k or 8k+1; `rcurveline` 6k+2; `rlinecurve` 2k+6; `hflex`
    /// 7, `flex` 13, `hflex1` 9 and `flex1` 11; `hstem`, `vstem`, `hstemhm`
    /// and `vstemhm` 2k; a mask's implicit `vstem`s 2k, k from 0; and
    /// `endchar` 0 or 4 (Appendix C); k from 1 where it isn't said. The
    /// operator clears the stack all the same, and a hint operator or a mask
    /// declares half its arguments' stems, rounded down, as every other
    /// does, so that the masks after it are read as another reader reads
    /// them; and an `endchar` of more than four reads its last four as a
    /// `seac`'s, as other readers do
    /// ([`Glyph::components`](crate::charstring::Glyph::components)). Placed
    /// at the operator; for an `endchar` a glyph's program ends without,
    /// one past its last byte.
    #[error("{operator} given {count} arguments, a count it doesn't take")]
    Arguments {
        /// The operator.
        operator: charstring::Operator,
        /// The count it was given, the width aside.
        count: u8,
    },
    /// A path operator before the glyph's first moveto (§3.1): its path,
    /// and the glyph's, must begin with `rmoveto`, `hmoveto` or `vmoveto`,
    /// which is also where a hintless glyph's width is found. The operator
    /// is run all the same, and it decides no width. Placed at the
    /// operator.
    #[error("a path operator before the glyph's first moveto")]
    NoMoveto,
    /// A hint operator out of §3.1's order: a stem hint operator, or a mask
    /// with arguments, its implicit `vstem`s, after a mask or a path
    /// operator; or `hstem` or `hstemhm` after `vstem` or `vstemhm`. Its stems
    /// are declared all the same. Placed at the operator.
    #[error("{operator} out of the hints' order")]
    HintOrder {
        /// The operator.
        operator: charstring::Operator,
    },
    /// A mask, `hintmask` or `cntrmask`, in a glyph that has declared no
    /// stem hints (§3.1): it's read as a mask of no bytes. Placed at the
    /// operator.
    #[error("a mask before any stem hint is declared")]
    MaskWithoutStems,
    /// A mask whose bits past its stems, the last byte's low bits, aren't
    /// zero (§4.3). Placed at the mask's last byte.
    #[error("a mask's bits past its stems that aren't zero")]
    MaskBits,
    /// What the note's reading refuses and PDFium, as of chromium/8152,
    /// reads past: told by a drawing of a font read as PDFium reads one
    /// ([`Reading::Pdfium`](crate::Reading::Pdfium), whose docs say how
    /// each is read on), with the refusal every other run of the glyph
    /// gives there. A reserved operator
    /// ([`Refusal::Reserved`](crate::Refusal::Reserved)); `random`
    /// ([`Refusal::Random`](crate::Refusal::Random)); `index` of an
    /// element below the stack and `roll` of a count below 0
    /// ([`Refusal::OutOfRange`](crate::Refusal::OutOfRange)); a `put` or
    /// a `get` outside the transient array
    /// ([`Refusal::TransientIndex`](crate::Refusal::TransientIndex)); a call
    /// nested past ten deep ([`Refusal::TooDeep`](crate::Refusal::TooDeep));
    /// a program past 65,535 bytes
    /// ([`Refusal::TooLong`](crate::Refusal::TooLong)); a number, an
    /// escape or a mask its program's end cuts short
    /// ([`Refusal::Truncated`](crate::Refusal::Truncated)); bytes after a
    /// call whose subroutine ended the glyph
    /// ([`Refusal::AfterEndingCall`](crate::Refusal::AfterEndingCall)); and
    /// a `seac`'s code the Standard Encoding doesn't encode, or one in a
    /// CIDFont ([`Refusal::SeacCode`](crate::Refusal::SeacCode),
    /// [`Refusal::SeacInCidFont`](crate::Refusal::SeacInCidFont)). Placed
    /// where the refusal is.
    #[error("read past as PDFium reads it: {0}")]
    ReadPast(Refusal),
    /// A coordinate of a glyph's outline past what a 16.16 number holds: a
    /// sum of the path's numbers (§4.1), or of a point and a `seac`'s
    /// accent's offset (Appendix C), that wraps, as a
    /// [`Fixed`](charstring::Fixed)'s sums do. The point is told as it
    /// wrapped. A drawing's alone ([`Font::outline`](crate::Font::outline)),
    /// told once a glyph, after its run and its components', however many
    /// sums wrapped. Placed at the first byte of the glyph's charstring.
    #[error("an outline's coordinate past what 16.16 holds, wrapped")]
    Coordinate,
}

/// One of the structures CFF data is laid out in, as Technical Note #5176's
/// Table 1 lists them.
///
/// The Table lists one more, "Copyright and Trademark Notices", which nothing
/// in the format points at: the section that described it was taken out of the
/// Technical Note in its revision of 16 March 2000, so it has no variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Structure {
    /// The header, at the data's first byte.
    Header,
    /// The Name INDEX: the fonts' names.
    NameIndex,
    /// The Top DICT INDEX: each font's Top DICT.
    TopDictIndex,
    /// The String INDEX: the strings past the standard ones.
    StringIndex,
    /// The Global Subr INDEX: the subroutines every font's charstrings may
    /// call.
    GlobalSubrIndex,
    /// A font's encoding: which glyph each code shows.
    Encoding,
    /// A font's charset: each glyph's name, or a CIDFont's CID.
    Charset,
    /// A CIDFont's FDSelect: which Font DICT each glyph takes.
    FdSelect,
    /// A font's CharStrings INDEX: its glyphs' charstrings.
    CharStringsIndex,
    /// A CIDFont's Font DICT INDEX: its Font DICTs.
    FontDictIndex,
    /// A Private DICT: a font's, or one of a CIDFont's Font DICTs'.
    PrivateDict,
    /// A Local Subr INDEX: the subroutines of the glyphs one Private DICT
    /// serves.
    LocalSubrIndex,
}

/// Where in CFF data a fault was found: the structure it's in, its offset,
/// and, in a charstring, the glyph whose analysis met it.
///
/// One number places a fault anywhere in the data, a charstring or a
/// subroutine included: its offset from the data's first byte, whatever the
/// format's own offset to the structure counts from (an INDEX's offsets count
/// from the byte before its data, a Private DICT's Subrs from the DICT). A
/// subroutine's bytes are the same whichever glyph calls it, so a fault in
/// one names the glyph too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Place {
    /// The structure the fault is in.
    pub structure: Structure,
    /// Its offset in bytes from the CFF data's first byte, the byte its header
    /// opens with.
    pub offset: usize,
    /// The glyph, by GID, whose charstring's analysis
    /// ([`Font::glyph`](crate::Font::glyph)) met it; `None` where a font's
    /// read met it.
    pub glyph: Option<u16>,
}

impl Place {
    /// The place `offset` bytes from the data's first byte, in `structure`,
    /// of no glyph.
    #[must_use]
    pub const fn new(structure: Structure, offset: usize) -> Place {
        Place {
            structure,
            offset,
            glyph: None,
        }
    }

    /// The same place, met in the analysis of glyph `gid`.
    #[must_use]
    pub const fn with_glyph(self, gid: u16) -> Place {
        Place {
            glyph: Some(gid),
            ..self
        }
    }
}

/// The structure as Technical Note #5176 names it: `Name INDEX`, `Private
/// DICT`, `charset`.
impl fmt::Display for Structure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Structure::Header => "header",
            Structure::NameIndex => "Name INDEX",
            Structure::TopDictIndex => "Top DICT INDEX",
            Structure::StringIndex => "String INDEX",
            Structure::GlobalSubrIndex => "Global Subr INDEX",
            Structure::Encoding => "encoding",
            Structure::Charset => "charset",
            Structure::FdSelect => "FDSelect",
            Structure::CharStringsIndex => "CharStrings INDEX",
            Structure::FontDictIndex => "Font DICT INDEX",
            Structure::PrivateDict => "Private DICT",
            Structure::LocalSubrIndex => "Local Subr INDEX",
        })
    }
}

/// The structure and the offset, and the glyph where it has one: `Name INDEX
/// at offset 4`, `Local Subr INDEX at offset 210, glyph 3`.
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at offset {}", self.structure, self.offset)?;
        match self.glyph {
            Some(gid) => write!(f, ", glyph {gid}"),
            None => Ok(()),
        }
    }
}

/// Where a reader's faults go: each departure from the format it reads past,
/// with its [`Place`].
///
/// `F` is what a reader says of a fault, its own type. A caller picks the sink:
/// `()` wants none; an `Option<(Place, F)>` keeps the first; a
/// `Vec<(Place, F)>` keeps every one; or a sink of its own, which a `&mut`
/// lends. Whatever the sink, a reader reads the data the same and gives the
/// same answer.
pub trait Sink<F> {
    /// Takes `fault`, found at `at`.
    fn fault(&mut self, at: Place, fault: F);

    /// Whether the sink wants faults now: where it doesn't, a reader skips the
    /// work it would do only to find or to say one. `true` unless a sink says
    /// otherwise.
    #[must_use]
    fn wants(&self) -> bool {
        true
    }
}

/// Wants no fault, so a reader skips the work done only for one.
impl<F> Sink<F> for () {
    #[inline]
    fn fault(&mut self, _: Place, _: F) {}

    #[inline]
    fn wants(&self) -> bool {
        false
    }
}

/// Lends a sink, `dyn` or not, to a reader.
impl<F, S: Sink<F> + ?Sized> Sink<F> for &mut S {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        (**self).fault(at, fault);
    }

    #[inline]
    fn wants(&self) -> bool {
        (**self).wants()
    }
}

/// Keeps the first fault, and wants none once it has it: a caller asking
/// whether there was any fault costs a reader nothing after the first.
impl<F> Sink<F> for Option<(Place, F)> {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        if self.is_none() {
            *self = Some((at, fault));
        }
    }

    #[inline]
    fn wants(&self) -> bool {
        self.is_none()
    }
}

/// Keeps every fault, in the order they're found. It grows an entry a fault,
/// a [`Place`] (16 bytes on a 64-bit target) and the fault, 40 bytes in all
/// for this crate's [`Fault`] on a 64-bit target: each fault
/// a reader finds follows work it charged to the call's budget, so
/// [`Limits::work`](crate::Limits::work) bounds how many there may be.
///
/// **Hazard:** the sink's memory is the caller's, and isn't counted in
/// [`Limits::working`](crate::Limits::working). At
/// [`Limits::DEFAULT`](crate::Limits::DEFAULT)'s 2^26 units of work, a call
/// that faults at every unit fills it with 2.5 GiB of entries on a 64-bit
/// target, and more while it grows. How many there are is bounded by the
/// work, not by the data. A font's read faults a byte at a time at the
/// most: a DICT of a reserved byte repeated gives a fault a byte, so data
/// of 60 MiB may come to forty times as much. But a charstring's analysis
/// runs a subroutine that computes each time it's called, and gives its
/// faults each time, so a font of a few hundred bytes, of subroutines that
/// call each other, gives the same fault at the same place as many times as
/// the work allows: one of 302 bytes gave 20 million, 800 MB of entries,
/// before the default work stopped it. On untrusted data, give a reader
/// `()`, an `Option<(Place, F)>`, or a sink of the caller's own that keeps
/// no more faults than it chooses.
impl<F> Sink<F> for Vec<(Place, F)> {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        self.push((at, fault));
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Odd {
        First,
        Second,
        Third,
    }

    fn at(offset: usize) -> Place {
        Place::new(Structure::Charset, offset)
    }

    /// What a reader does with its sink: asks whether it wants faults, and
    /// gives each one it finds.
    fn read<S: Sink<Odd>>(mut sink: S) -> S {
        for (offset, fault) in [(4, Odd::First), (9, Odd::Second), (12, Odd::Third)] {
            if sink.wants() {
                sink.fault(at(offset), fault);
            }
        }
        sink
    }

    /// Whether a sink wants faults, taken by value as a reader takes it.
    fn wants<S: Sink<Odd>>(sink: S) -> bool {
        sink.wants()
    }

    /// Each fault's number, by a match with no wildcard arm: a variant added
    /// without one doesn't build, and the test below holds each number to a
    /// fixture that makes its fault.
    fn variant(fault: &Fault) -> usize {
        match fault {
            Fault::HeaderOffsetSize(_) => 0,
            Fault::NamesUnsorted => 1,
            Fault::FontCount { .. } => 2,
            Fault::Reserved(_) => 3,
            Fault::DictTruncated => 4,
            Fault::TrailingOperands => 5,
            Fault::UnknownOperator(_) => 6,
            Fault::TooManyOperands { .. } => 7,
            Fault::Operands(_) => 8,
            Fault::Repeated(_) => 9,
            Fault::Misplaced(_) => 10,
            Fault::Order(_) => 11,
            Fault::Real => 12,
            Fault::DecimalDigits => 13,
            Fault::SidPastMax(_) => 14,
            Fault::NoString(_) => 15,
            Fault::NotFirst(_) => 16,
            Fault::NoPrivate => 17,
            Fault::FontDicts { .. } => 18,
            Fault::EmptyRange => 19,
            Fault::SentinelPastGlyphs => 20,
            Fault::NoFdSelect => 21,
            Fault::CidFontPredefinedCharset => 22,
            Fault::CharsetShort { .. } => 23,
            Fault::CharsetLong => 24,
            Fault::CharsetRange => 25,
            Fault::RepeatedGlyph(_) => 26,
            Fault::CidPastCount(_) => 27,
            Fault::CidFontEncoding => 28,
            Fault::CodePastGlyphs => 29,
            Fault::RepeatedCode(_) => 30,
            Fault::CodeRange => 31,
            Fault::UnknownGlyph(_) => 32,
            Fault::AfterEnd => 33,
            Fault::NoEnd => 34,
            Fault::DivideByZero => 35,
            Fault::NegativeSqrt => 36,
            Fault::TransientUnset => 37,
            Fault::Arguments { .. } => 38,
            Fault::NoMoveto => 39,
            Fault::HintOrder { .. } => 40,
            Fault::MaskWithoutStems => 41,
            Fault::MaskBits => 42,
            Fault::Coordinate => 43,
            Fault::ReadPast(_) => 44,
            Fault::Synthetic => 45,
            Fault::FirstRange(_) => 46,
        }
    }

    /// How many [`variant`] numbers.
    const FAULTS: usize = 47;

    /// Each fault, made by a fixture of its own, at the place the builder
    /// says: the set's read, then its first font's where the fixture is a
    /// font's, and each fault the two give.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn every_fault_is_made_at_its_place() {
        use crate::dict::Operator;
        use crate::fixture::{self, Font, Set, entry, int, op, real};
        let header = Font {
            set: Set {
                offset_size: Some(9),
                ..Font::default().set
            },
            ..Font::default()
        }
        .build();
        let unsorted = Font {
            names: vec![b"Fixture-B".to_vec(), b"Fixture-A".to_vec()],
            ..Font::default()
        }
        .build();
        let counts = Set {
            names: vec![b"A".to_vec(), b"B".to_vec()],
            top_dicts: vec![Vec::new()],
            ..Set::default()
        }
        .build();
        // A font of the default's, with `entries` after its Top DICT's or its
        // Private DICT's own.
        let top = |entries: &[Vec<u8>]| {
            let mut font = Font::default();
            font.top.extend_from_slice(entries);
            font.build()
        };
        let private = |entries: &[Vec<u8>]| {
            let mut font = Font::default();
            font.private.extend_from_slice(entries);
            font.build()
        };
        let private_dict = |offset: usize| Place::new(Structure::PrivateDict, offset);
        let top_dict = |offset: usize| Place::new(Structure::TopDictIndex, offset);

        let reserved = private(&[[int(40), vec![22], op(Operator::StdHw)].concat()]);
        let truncated = private(&[vec![28, 1]]);
        let trailing = private(&[int(7)]);
        let unknown = private(&[[int(4), vec![12, 16]].concat()]);
        let too_many = private(&[entry(&[1; 49], Operator::StemSnapH)]);
        let operands = top(&[entry(&[1, 0, 0, 1, 0], Operator::FontMatrix)]);
        let repeated = private(&[entry(&[41], Operator::StdHw)]);
        let misplaced = top(&[entry(&[40], Operator::StdHw)]);
        let order = {
            let mut font = Font::default();
            font.private
                .insert(0, entry(&[-250, -240], Operator::OtherBlues));
            font.build()
        };
        let unreadable = private(&[[real("1.2.3"), op(Operator::StdHw)].concat()]);
        let lossy = private(&[[real("12345678901234567891"), op(Operator::BlueScale)].concat()]);
        let past_max = top(&[entry(&[65_000], Operator::Notice)]);
        let no_string = top(&[entry(&[400], Operator::Copyright)]);
        let not_first = {
            let mut font = Font::cid();
            font.top.swap(0, 1);
            font.build()
        };
        let no_private = Font {
            private_entry: false,
            ..Font::default()
        }
        .build();
        // A CIDFont of the default's, its Font DICTs and FDSelect changed.
        let cid = |change: &dyn Fn(&mut fixture::Cid)| {
            let mut font = Font::cid();
            change(font.cid.as_mut().unwrap());
            font.build()
        };
        let font_dicts = cid(&|cid| {
            cid.font_dicts = vec![fixture::FontDict::of(Vec::new(), Vec::new()); 257];
            cid.fd_select = Some(fixture::fd_select_0(&[0, 1, 255, 2]));
        });
        let empty_range = cid(&|cid| {
            cid.fd_select = Some(fixture::fd_select_3(&[(0, 0), (2, 0), (2, 1)], 4));
        });
        let sentinel = cid(&|cid| {
            cid.fd_select = Some(fixture::fd_select_3(&[(0, 0), (2, 1), (4, 9)], 9));
        });
        let no_fd_select = cid(&|cid| {
            cid.font_dicts.truncate(1);
            cid.fd_select = None;
        });
        let fd_select = |font: &fixture::FontAt, offset: usize| {
            Place::new(Structure::FdSelect, font.fd_select.unwrap() + offset)
        };
        // A font of `font`'s, changed.
        let changed = |mut font: Font, change: &dyn Fn(&mut Font)| {
            change(&mut font);
            font.build()
        };
        let cid_predefined = changed(Font::cid(), &|font| font.charset = None);
        let short = changed(Font::default(), &|font| {
            font.charstrings = vec![vec![14]; 230];
        });
        let long = changed(Font::default(), &|font| {
            font.charset = Some(fixture::charset_1(&[(1, 5)]));
        });
        let range = changed(Font::cid(), &|font| {
            font.top[1] = entry(&[65_536], Operator::CidCount);
            font.charset = Some(fixture::charset_2(&[(65_534, 2)]));
        });
        let repeated_glyph = changed(Font::cid(), &|font| {
            font.charset = Some(fixture::charset_0(&[1, 1, 3]));
        });
        let past_count = changed(Font::cid(), &|font| {
            font.charset = Some(fixture::charset_0(&[1, 2, 4]));
        });
        let charset = |font: &fixture::FontAt, offset: usize| {
            Place::new(Structure::Charset, font.charset.unwrap() + offset)
        };
        let cid_encoding = changed(Font::cid(), &|font| {
            font.top.push(entry(&[0], Operator::Encoding));
        });
        // A font of the default's of `glyphs` glyphs, with `encoding`.
        let encoded = |glyphs: usize, encoding: Vec<u8>| {
            changed(Font::default(), &|font| {
                font.charstrings = vec![vec![14]; glyphs];
                font.encoding = Some(encoding.clone());
            })
        };
        let code_past = encoded(2, fixture::encoding_0(&[65, 66]));
        let repeated_code = encoded(3, fixture::encoding_0(&[65, 65]));
        let code_range = encoded(3, fixture::encoding_1(&[(255, 1)]));
        let unknown_glyph = encoded(
            2,
            fixture::supplemented(&fixture::encoding_0(&[65]), &[(66, 2)]),
        );
        let encoding = |font: &fixture::FontAt, offset: usize| {
            Place::new(Structure::Encoding, font.encoding.unwrap() + offset)
        };

        let last = |entries: &[usize]| *entries.last().unwrap();
        // Each fixture's data, whether it's a font's, and the faults it gives.
        type Made = (Vec<u8>, bool, Vec<(Place, Fault)>);
        let made: Vec<Made> = vec![
            (
                header.data,
                true,
                vec![(
                    Place::new(Structure::Header, fixture::OFFSET_SIZE),
                    Fault::HeaderOffsetSize(9),
                )],
            ),
            (
                unsorted.data,
                true,
                vec![(
                    Place::new(Structure::NameIndex, unsorted.set.names.objects[1]),
                    Fault::NamesUnsorted,
                )],
            ),
            (
                counts.data,
                false,
                vec![(
                    top_dict(counts.top_dicts.start),
                    Fault::FontCount {
                        names: 2,
                        top_dicts: 1,
                    },
                )],
            ),
            (
                reserved.data.clone(),
                true,
                vec![(
                    private_dict(last(&reserved.private_entries) + 1),
                    Fault::Reserved(22),
                )],
            ),
            (
                truncated.data.clone(),
                true,
                vec![(
                    private_dict(last(&truncated.private_entries)),
                    Fault::DictTruncated,
                )],
            ),
            (
                trailing.data.clone(),
                true,
                vec![(
                    private_dict(last(&trailing.private_entries)),
                    Fault::TrailingOperands,
                )],
            ),
            (
                unknown.data.clone(),
                true,
                vec![(
                    private_dict(last(&unknown.private_entries)),
                    Fault::UnknownOperator(0x0c10),
                )],
            ),
            (
                too_many.data.clone(),
                true,
                vec![(
                    private_dict(last(&too_many.private_entries)),
                    Fault::TooManyOperands { count: 49 },
                )],
            ),
            (
                operands.data.clone(),
                true,
                vec![(
                    top_dict(operands.top_entries[5]),
                    Fault::Operands(Operator::FontMatrix),
                )],
            ),
            (
                repeated.data.clone(),
                true,
                vec![(
                    private_dict(last(&repeated.private_entries)),
                    Fault::Repeated(Operator::StdHw),
                )],
            ),
            (
                misplaced.data.clone(),
                true,
                vec![(
                    top_dict(misplaced.top_entries[5]),
                    Fault::Misplaced(Operator::StdHw),
                )],
            ),
            (
                order.data.clone(),
                true,
                vec![(
                    private_dict(order.private_entries[0]),
                    Fault::Order(Operator::OtherBlues),
                )],
            ),
            (
                unreadable.data.clone(),
                true,
                vec![(private_dict(last(&unreadable.private_entries)), Fault::Real)],
            ),
            (
                lossy.data.clone(),
                true,
                vec![(
                    private_dict(last(&lossy.private_entries)),
                    Fault::DecimalDigits,
                )],
            ),
            (
                past_max.data.clone(),
                true,
                vec![
                    (
                        top_dict(past_max.top_entries[5]),
                        Fault::SidPastMax(Sid::new(65_000)),
                    ),
                    (
                        top_dict(past_max.top_entries[5]),
                        Fault::NoString(Sid::new(65_000)),
                    ),
                ],
            ),
            (
                no_string.data.clone(),
                true,
                vec![(
                    top_dict(no_string.top_entries[5]),
                    Fault::NoString(Sid::new(400)),
                )],
            ),
            (
                not_first.data.clone(),
                true,
                vec![(
                    top_dict(not_first.top_entries[1]),
                    Fault::NotFirst(Operator::Ros),
                )],
            ),
            (
                no_private.data.clone(),
                true,
                vec![(top_dict(no_private.top), Fault::NoPrivate)],
            ),
            (
                font_dicts.data.clone(),
                true,
                vec![(
                    Place::new(
                        Structure::FontDictIndex,
                        font_dicts.fd_array.as_ref().unwrap().start,
                    ),
                    Fault::FontDicts { count: 257 },
                )],
            ),
            (
                empty_range.data.clone(),
                true,
                vec![(fd_select(&empty_range, 3 + 3), Fault::EmptyRange)],
            ),
            (
                sentinel.data.clone(),
                true,
                vec![(fd_select(&sentinel, 3 + 9), Fault::SentinelPastGlyphs)],
            ),
            (
                no_fd_select.data.clone(),
                true,
                vec![(top_dict(no_fd_select.top), Fault::NoFdSelect)],
            ),
            (
                cid_predefined.data.clone(),
                true,
                vec![(
                    top_dict(cid_predefined.top),
                    Fault::CidFontPredefinedCharset,
                )],
            ),
            (
                short.data.clone(),
                true,
                vec![(
                    top_dict(short.top),
                    Fault::CharsetShort {
                        named: 229,
                        glyphs: 230,
                    },
                )],
            ),
            (
                long.data.clone(),
                true,
                vec![(charset(&long, 1), Fault::CharsetLong)],
            ),
            (
                range.data.clone(),
                true,
                vec![(charset(&range, 1), Fault::CharsetRange)],
            ),
            (
                repeated_glyph.data.clone(),
                true,
                vec![(charset(&repeated_glyph, 1 + 2), Fault::RepeatedGlyph(1))],
            ),
            (
                past_count.data.clone(),
                true,
                vec![(charset(&past_count, 1 + 4), Fault::CidPastCount(4))],
            ),
            (
                cid_encoding.data.clone(),
                true,
                vec![(
                    top_dict(cid_encoding.top_entries[3]),
                    Fault::CidFontEncoding,
                )],
            ),
            (
                code_past.data.clone(),
                true,
                vec![(encoding(&code_past, 2 + 1), Fault::CodePastGlyphs)],
            ),
            (
                repeated_code.data.clone(),
                true,
                vec![(encoding(&repeated_code, 2 + 1), Fault::RepeatedCode(65))],
            ),
            (
                code_range.data.clone(),
                true,
                vec![(encoding(&code_range, 2), Fault::CodeRange)],
            ),
            (
                unknown_glyph.data.clone(),
                true,
                vec![(
                    encoding(&unknown_glyph, 2 + 1 + 1),
                    Fault::UnknownGlyph(Sid::new(2)),
                )],
            ),
        ];
        let mut made_each = [false; FAULTS];
        for (data, font, expected) in made {
            let mut faults = Vec::new();
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read(&data, &mut budget, &mut faults).unwrap();
            if font {
                let _ = set.font(0, &mut budget, &mut faults).unwrap();
            }
            assert_eq!(faults, expected);
            for (_, fault) in &expected {
                made_each[variant(fault)] = true;
            }
        }

        // A charstring's, each in glyph 1's analysis, at its byte.
        use crate::charstring::Operator as O;
        use crate::fixture::charstring::{T, program};
        let glyph = |tokens: &[T]| {
            let glyphs = vec![vec![14], program(tokens)];
            let font = fixture::charstring::font(glyphs, Vec::new(), Vec::new()).build();
            let at = font.charstrings.objects[1];
            (font.data, at)
        };
        let (n, op) = (T::N, T::Op);
        // Each program, with the faults it makes at their offsets in it: a
        // program without `endchar` ends with `NoEnd` too.
        let analysed = [
            (vec![op(O::Endchar), n(0)], vec![(1, Fault::AfterEnd)]),
            (vec![n(0)], vec![(1, Fault::NoEnd)]),
            (
                vec![n(1), n(0), op(O::Div)],
                vec![(2, Fault::DivideByZero), (4, Fault::NoEnd)],
            ),
            (
                vec![n(-1), op(O::Sqrt)],
                vec![(1, Fault::NegativeSqrt), (3, Fault::NoEnd)],
            ),
            (
                vec![n(0), op(O::Get)],
                vec![(1, Fault::TransientUnset), (3, Fault::NoEnd)],
            ),
            (
                vec![
                    n(0),
                    n(0),
                    op(O::Rmoveto),
                    n(1),
                    n(2),
                    n(3),
                    op(O::Hmoveto),
                    op(O::Endchar),
                ],
                vec![(
                    6,
                    Fault::Arguments {
                        operator: O::Hmoveto,
                        count: 3,
                    },
                )],
            ),
            (
                vec![n(1), n(2), op(O::Rlineto), op(O::Endchar)],
                vec![(2, Fault::NoMoveto)],
            ),
            (
                vec![
                    n(0),
                    n(0),
                    op(O::Vstem),
                    n(1),
                    n(2),
                    op(O::Hstem),
                    op(O::Endchar),
                ],
                vec![(5, Fault::HintOrder { operator: O::Hstem })],
            ),
            (
                vec![op(O::Hintmask), op(O::Endchar)],
                vec![(0, Fault::MaskWithoutStems)],
            ),
            (
                vec![
                    n(1),
                    n(2),
                    op(O::Hstem),
                    op(O::Hintmask),
                    T::Raw(vec![0x81]),
                    op(O::Endchar),
                ],
                vec![(4, Fault::MaskBits)],
            ),
        ];
        for (tokens, made) in analysed {
            let (data, at) = glyph(&tokens);
            let mut faults = Vec::new();
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read(&data, &mut budget, &mut faults).unwrap();
            let font = set.font(0, &mut budget, &mut faults).unwrap();
            font.glyph(1, &mut budget, &mut faults).unwrap();
            let place = |offset| Place::new(Structure::CharStringsIndex, at + offset).with_glyph(1);
            let expected: Vec<(Place, Fault)> = (made.iter())
                .map(|&(offset, fault)| (place(offset), fault))
                .collect();
            assert_eq!(faults, expected);
            made_each[variant(&made[0].1)] = true;
        }

        // A drawing's own: a line past the largest coordinate, at the first
        // byte of glyph 1's charstring.
        struct Unseen;
        impl crate::Path for Unseen {
            fn move_to(&mut self, _: crate::Point) {}
            fn line_to(&mut self, _: crate::Point) {}
            fn curve_to(&mut self, _: crate::Point, _: crate::Point, _: crate::Point) {}
            fn close(&mut self) {}
        }
        let far = [n(32_767), n(0), op(O::Rmoveto), n(1), op(O::Hlineto)];
        let (data, at) = glyph(&[&far[..], &[op(O::Endchar)]].concat());
        let mut budget = crate::Budget::default();
        let set = crate::FontSet::read(&data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let mut faults = Vec::new();
        font.outline(1, &mut Unseen, &mut budget, &mut faults)
            .unwrap();
        let place = Place::new(Structure::CharStringsIndex, at).with_glyph(1);
        assert_eq!(faults, [(place, Fault::Coordinate)]);
        made_each[variant(&Fault::Coordinate)] = true;

        // A drawing's as PDFium draws: `random`, which every other run
        // refuses, read past at its operator, six bytes into glyph 1.
        let random = [
            n(0),
            n(0),
            op(O::Rmoveto),
            op(O::Random),
            n(0),
            op(O::Rlineto),
        ];
        let (data, at) = glyph(&[&random[..], &[op(O::Endchar)]].concat());
        let mut budget = crate::Budget::default();
        let set = crate::FontSet::read(&data, &mut budget, ()).unwrap();
        let font = set.font_as(0, crate::Reading::Pdfium, &mut budget, ());
        let mut faults = Vec::new();
        (font.unwrap())
            .outline(1, &mut Unseen, &mut budget, &mut faults)
            .unwrap();
        let place = Place::new(Structure::CharStringsIndex, at + 3).with_glyph(1);
        let made = Fault::ReadPast(Refusal::Random);
        assert_eq!(faults, [(place, made)]);
        made_each[variant(&made)] = true;

        // A font's read as PDFium reads it: a synthetic font, and an
        // FDSelect whose first range begins at glyph 1.
        let synthetic = Font {
            top: vec![entry(&[0], Operator::SyntheticBase)],
            ..Font::default()
        }
        .build();
        let mut late = Font::cid();
        if let Some(cid) = &mut late.cid {
            cid.fd_select = Some(fixture::fd_select_3(&[(1, 0)], 4));
        }
        let late = late.build();
        let first_range = Place::new(Structure::FdSelect, late.fd_select.unwrap() + 3);
        let read = [
            (&synthetic.data, top_dict(synthetic.top), Fault::Synthetic),
            (&late.data, first_range, Fault::FirstRange(1)),
        ];
        for (data, place, made) in read {
            let mut budget = crate::Budget::default();
            let set = crate::FontSet::read(data, &mut budget, ()).unwrap();
            let mut faults = Vec::new();
            let _ = (set.font_as(0, crate::Reading::Pdfium, &mut budget, &mut faults)).unwrap();
            assert_eq!(faults, [(place, made)]);
            made_each[variant(&made)] = true;
        }
        assert_eq!(made_each, [true; FAULTS]);
    }

    #[test]
    fn a_place_and_a_structure_say_themselves_as_the_note_names_them() {
        use std::string::ToString;
        let place = Place::new(Structure::GlobalSubrIndex, 77);
        assert_eq!(place.to_string(), "Global Subr INDEX at offset 77");
        assert_eq!(Structure::FdSelect.to_string(), "FDSelect");
        assert_eq!(Structure::Header.to_string(), "header");
        assert_eq!(
            Fault::HeaderOffsetSize(7).to_string(),
            "the header's offset size is 7, outside 1 to 4"
        );
    }

    #[test]
    fn a_place_is_its_structure_and_offset() {
        let place = Place::new(Structure::PrivateDict, 1234);
        assert_eq!(place.structure, Structure::PrivateDict);
        assert_eq!(place.offset, 1234);
        assert_eq!(place.glyph, None);
        assert_ne!(place, Place::new(Structure::LocalSubrIndex, 1234));
        assert_ne!(place, Place::new(Structure::PrivateDict, 1235));
    }

    /// A place met in a glyph's analysis names the glyph, and says it.
    #[test]
    fn a_place_in_a_glyphs_analysis_names_the_glyph() {
        use std::string::ToString;
        let place = Place::new(Structure::LocalSubrIndex, 210).with_glyph(3);
        assert_eq!(place.glyph, Some(3));
        assert_eq!(
            (place.structure, place.offset),
            (Structure::LocalSubrIndex, 210)
        );
        assert_ne!(place, Place::new(Structure::LocalSubrIndex, 210));
        assert_ne!(place, place.with_glyph(4));
        assert_eq!(place.to_string(), "Local Subr INDEX at offset 210, glyph 3");
    }

    /// The `Vec` sink's docs give an entry's size and what the default work
    /// limit lets them come to: a place 16 bytes, and a place and a fault
    /// 40 bytes, 2.5 GiB of them, on a 64-bit target.
    #[test]
    fn a_kept_fault_is_40_bytes_and_the_default_work_two_and_a_half_gibibytes_of_them() {
        use core::mem::size_of;
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(size_of::<Place>(), 16);
            let entry = size_of::<(Place, Fault)>() as u64;
            assert_eq!(entry, 40);
            assert_eq!(crate::Limits::DEFAULT.work * entry, 5 << 29);
        }
    }

    #[test]
    fn the_unit_sink_wants_nothing() {
        let mut sink = ();
        assert!(!Sink::<Odd>::wants(&sink));
        sink.fault(at(0), Odd::First);
        assert!(!Sink::<Odd>::wants(&sink));
        read(());
    }

    #[test]
    fn an_option_keeps_the_first_and_stops_wanting() {
        let mut sink: Option<(Place, Odd)> = None;
        assert!(sink.wants());
        sink = read(sink);
        assert_eq!(sink, Some((at(4), Odd::First)));
        assert!(!sink.wants());
        // Given one more all the same, it keeps the first.
        sink.fault(at(99), Odd::Third);
        assert_eq!(sink, Some((at(4), Odd::First)));
    }

    #[test]
    fn a_vec_keeps_every_fault_in_order() {
        let mut sink: Vec<(Place, Odd)> = Vec::new();
        assert!(sink.wants());
        sink = read(sink);
        assert_eq!(
            sink,
            vec![
                (at(4), Odd::First),
                (at(9), Odd::Second),
                (at(12), Odd::Third)
            ]
        );
        assert!(sink.wants());
    }

    #[test]
    fn a_borrowed_sink_forwards_both_calls() {
        let mut first: Option<(Place, Odd)> = None;
        read(&mut first);
        assert_eq!(first, Some((at(4), Odd::First)));
        assert!(!wants(&mut first));

        let mut every: Vec<(Place, Odd)> = Vec::new();
        read(&mut every);
        assert_eq!(every.len(), 3);
        assert!(wants(&mut every));

        let mut none = ();
        assert!(!wants(&mut none));

        // A sink of the caller's own, lent as a trait object.
        struct Counted(usize);
        impl Sink<Odd> for Counted {
            fn fault(&mut self, _: Place, _: Odd) {
                self.0 += 1;
            }
            fn wants(&self) -> bool {
                self.0 < 2
            }
        }
        let mut counted = Counted(0);
        let lent: &mut dyn Sink<Odd> = &mut counted;
        assert!(wants(&mut *lent));
        read(&mut *lent);
        assert!(!wants(lent));
        assert_eq!(counted.0, 2, "it took faults while it wanted them");
    }
}
