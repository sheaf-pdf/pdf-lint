//! The operators a CFF DICT names its entries by, as Technical Note #5176
//! gives them (§4; Tables 9, 10 and 23; Appendix H), and a DICT a font's read
//! gives, a [`Dict`].
//!
//! A DICT is a font's key-value pairs, each written as its value's operands,
//! numbers, followed by its key, an operator (§4). An operator is one byte,
//! 0 to 21 but 12, or two, 12 and a second byte; a byte of 28, 29, 30 or 32 to
//! 254 begins an operand, and 22 to 27, 31 and 255 are reserved. Each of the
//! 52 operators is given in one of three tables ([`Table`]): the Top DICT's
//! (Table 9), those a CIDFont adds to them (Table 10), and the Private DICT's
//! (Table 23). Each takes operands of one kind ([`Operands`]), and 24 of them
//! have a default, which a DICT without the operator implies ([`Number`]s: an
//! integer, or a real as the exact [`Decimal`] it's written as).
//!
//! A [`Dict`] is a DICT read ([`Font::top_dict`](crate::Font::top_dict),
//! [`Private::dict`](crate::Private::dict)): each operator's operands, where
//! the DICT gives them and they're what the operator takes
//! ([`Operator::takes`]), decoded once, at the read.
//!
//! ```
//! use cff_font::dict::{Decimal, Number, Operands, Operator, Table};
//!
//! // 12 7, the Top DICT's FontMatrix: an array, 0.001 0 0 0.001 0 0 by default.
//! let matrix = Operator::from_code(0x0C07).unwrap();
//! assert_eq!(matrix, Operator::FontMatrix);
//! assert_eq!((matrix.name(), matrix.table()), ("FontMatrix", Table::TopDict));
//! assert_eq!(matrix.operands(), Operands::Array);
//! let default = matrix.default_operands().unwrap();
//! assert_eq!(default.len(), 6);
//! assert_eq!(default[0], Number::Real(Decimal::new(false, 1, -3)));
//! assert_eq!(default[0].to_string(), "0.001");
//! assert_eq!(default[1], Number::Integer(0));
//!
//! // 12 alone is the escape to a two-byte operator, 28 begins a number, and
//! // 12 15 is reserved.
//! assert_eq!(Operator::from_code(12), None);
//! assert_eq!(Operator::from_code(28), None);
//! assert_eq!(Operator::from_code(0x0C0F), None);
//! ```

use core::fmt;

use Number::{Integer, Real};

mod decimal;
mod read;
mod token;

pub use decimal::Decimal;
pub use read::Dict;
pub(crate) use read::{Context, Kind};
#[cfg(any(test, kani))]
pub(crate) use token::{Token, token};

/// Defines `Operator` as written, and `VARIANTS`, every variant in their
/// order, so that the build holds every variant to a row: a variant added
/// without one makes `VARIANTS` longer than `ROWS`, and a lookup by its
/// discriminant can't be made past the rows.
macro_rules! operators {
    (
        $(#[$meta:meta])*
        pub enum Operator {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident,
            )*
        }
    ) => {
        $(#[$meta])*
        pub enum Operator {
            $(
                $(#[$variant_meta])*
                $variant,
            )*
        }

        /// Every operator, in the variants' order.
        pub(crate) const VARIANTS: &[Operator] = &[$(Operator::$variant),*];
    };
}

operators! {
/// An operator of a CFF DICT: one of the 52 Technical Note #5176 gives in its
/// Tables 9, 10 and 23, with its code ([`Operator::code`]), its name
/// ([`Operator::name`]), the kind of operands it takes
/// ([`Operator::operands`]), the table that gives it ([`Operator::table`]) and
/// its default ([`Operator::default_operands`]).
///
/// The variants are in the Tables' order, and each says its name and code as
/// the Tables print them, a two-byte operator's as `12` and its second byte.
/// Table 23's names are, where they can be, Type 1's keys (§15), and their
/// docs say what each is in Type 1's terms.
/// A code Appendix H reserves has no variant: among them are the two
/// operators the note's 16 March 2000 revision removed from Table 23, and its
/// multiple master operators (Appendix I).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operator {
    // Table 9, the Top DICT's operators.
    /// `version`, 0: the font's version (a FontInfo key). A SID.
    Version,
    /// `Notice`, 1: the font's notice (a FontInfo key). A SID.
    Notice,
    /// `Copyright`, 12 0: the font's copyright notice (a FontInfo key). A SID.
    Copyright,
    /// `FullName`, 2: the font's full name (a FontInfo key). A SID.
    FullName,
    /// `FamilyName`, 3: the font's family name (a FontInfo key). A SID.
    FamilyName,
    /// `Weight`, 4: the font's weight (a FontInfo key). A SID.
    Weight,
    /// `isFixedPitch`, 12 1: whether the font's glyphs all have one width (a
    /// FontInfo key). A boolean, 0 (false) by default.
    IsFixedPitch,
    /// `ItalicAngle`, 12 2: the font's italic angle (a FontInfo key). A
    /// number, 0 by default.
    ItalicAngle,
    /// `UnderlinePosition`, 12 3: where the font's underline is drawn (a
    /// FontInfo key). A number, -100 by default.
    UnderlinePosition,
    /// `UnderlineThickness`, 12 4: how thick the font's underline is drawn (a
    /// FontInfo key). A number, 50 by default.
    UnderlineThickness,
    /// `PaintType`, 12 5: how the font's glyphs are painted. A number, 0 by
    /// default.
    PaintType,
    /// `CharstringType`, 12 6: the format of the font's charstrings, 2 for
    /// Type 2's (§14). A number, 2 by default.
    CharstringType,
    /// `FontMatrix`, 12 7: the font's matrix. An array, 0.001 0 0 0.001 0 0 by
    /// default.
    FontMatrix,
    /// `UniqueID`, 13: the font's unique ID. A number.
    UniqueId,
    /// `FontBBox`, 5: the font's bounding box. An array, 0 0 0 0 by default.
    FontBBox,
    /// `StrokeWidth`, 12 8: the width a stroked font's glyphs are drawn with.
    /// A number, 0 by default.
    StrokeWidth,
    /// `XUID`, 14: the font's extended unique ID. An array.
    Xuid,
    /// `charset`, 15: the offset of the font's charset from the data's first
    /// byte (§13), or the ID of a predefined charset. A number, 0 by default,
    /// the ISOAdobe charset's ID.
    Charset,
    /// `Encoding`, 16: the offset of the font's encoding from the data's
    /// first byte (§12), or the ID of a predefined encoding; a CIDFont has
    /// none, and no default applies to one (§18). A number, 0 by default, the
    /// Standard Encoding's ID.
    Encoding,
    /// `CharStrings`, 17: the offset of the font's CharStrings INDEX from the
    /// data's first byte (§14). A number.
    CharStrings,
    /// `Private`, 18: the size of the font's Private DICT and its offset from
    /// the data's first byte (§15), which each of a CIDFont's Font DICTs has
    /// too (§18). Two numbers.
    Private,
    /// `SyntheticBase`, 12 20: a synthetic font's base font, by its index
    /// among the data's fonts; a synthetic font's Top DICT begins with it
    /// (§17). A number.
    SyntheticBase,
    /// `PostScript`, 12 21: embedded PostScript language code (Appendix F). A
    /// SID.
    PostScript,
    /// `BaseFontName`, 12 22: a multiple master instance's original font's
    /// FontName. A SID.
    BaseFontName,
    /// `BaseFontBlend`, 12 23: the User Design Vector a multiple master
    /// instance was computed with. A delta.
    BaseFontBlend,

    // Table 10, the operators a CIDFont's Top DICT adds.
    /// `ROS`, 12 30: a CIDFont's registry, ordering and supplement; a
    /// CIDFont's Top DICT begins with it (§18). Two SIDs and a number.
    Ros,
    /// `CIDFontVersion`, 12 31: the CIDFont's version. A number, 0 by default.
    CidFontVersion,
    /// `CIDFontRevision`, 12 32: the CIDFont's revision. A number, 0 by
    /// default.
    CidFontRevision,
    /// `CIDFontType`, 12 33: the CIDFont's type. A number, 0 by default.
    CidFontType,
    /// `CIDCount`, 12 34: how many CIDs the CIDFont has. A number, 8720 by
    /// default.
    CidCount,
    /// `UIDBase`, 12 35: the CIDFont's base unique ID. A number.
    UidBase,
    /// `FDArray`, 12 36: the offset of the CIDFont's Font DICT INDEX from the
    /// data's first byte (§18). A number.
    FdArray,
    /// `FDSelect`, 12 37: the offset of the CIDFont's FDSelect from the
    /// data's first byte (§19). A number.
    FdSelect,
    /// `FontName`, 12 38: a Font DICT's FontName. A SID.
    FontName,

    // Table 23, the Private DICT's operators.
    /// `BlueValues`, 6: the font's alignment zones. A delta.
    BlueValues,
    /// `OtherBlues`, 7: the font's further bottom alignment zones, after
    /// `BlueValues` in the DICT (§15). A delta.
    OtherBlues,
    /// `FamilyBlues`, 8: the alignment zones of the font's family. A delta.
    FamilyBlues,
    /// `FamilyOtherBlues`, 9: the further bottom alignment zones of the
    /// font's family, after `FamilyBlues` in the DICT (§15). A delta.
    FamilyOtherBlues,
    /// `BlueScale`, 12 9: the size below which overshoots are suppressed. A
    /// number, 0.039625 by default.
    BlueScale,
    /// `BlueShift`, 12 10: the least overshoot still shown at the sizes
    /// where overshoots are suppressed. A number, 7 by default.
    BlueShift,
    /// `BlueFuzz`, 12 11: how far an alignment zone reaches past its edges. A
    /// number, 1 by default.
    BlueFuzz,
    /// `StdHW`, 10: the font's dominant horizontal stem width. A number.
    StdHw,
    /// `StdVW`, 11: the font's dominant vertical stem width. A number.
    StdVw,
    /// `StemSnapH`, 12 12: the font's common horizontal stem widths. A delta.
    StemSnapH,
    /// `StemSnapV`, 12 13: the font's common vertical stem widths. A delta.
    StemSnapV,
    /// `ForceBold`, 12 14: whether the font's stems are thickened at small
    /// sizes, as a bold font's are. A boolean, false by default.
    ForceBold,
    /// `LanguageGroup`, 12 17: the font's language group. A number, 0 by
    /// default.
    LanguageGroup,
    /// `ExpansionFactor`, 12 18: how far a glyph's counters may be widened,
    /// in language group 1. A number, 0.06 by default.
    ExpansionFactor,
    /// `initialRandomSeed`, 12 19: the seed of the font's random numbers. A
    /// number, 0 by default.
    InitialRandomSeed,
    /// `Subrs`, 19: the offset of the font's Local Subr INDEX from the
    /// Private DICT's first byte (§15, §16). A number.
    Subrs,
    /// `defaultWidthX`, 20: the width a glyph has when its charstring gives
    /// none (§15). A number, 0 by default.
    DefaultWidthX,
    /// `nominalWidthX`, 21: what a charstring's width is added to (§15). A
    /// number, 0 by default.
    NominalWidthX,
}
}

/// The kind of operands an operator takes: Table 6's five, and the two lists
/// `ROS` and `Private` take. An array's or a delta's length is how many
/// operands come before the operator (§4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operands {
    /// A number, an integer or a real.
    Number,
    /// An integer, 0 for false and 1 for true.
    Boolean,
    /// A string's [`Sid`](crate::Sid) (§10).
    Sid,
    /// One or more numbers.
    Array,
    /// A number, or an array of numbers each after the first written as its
    /// difference from the one before it.
    Delta,
    /// Two SIDs and a number: `ROS`'s registry, ordering and supplement
    /// (Table 10).
    SidSidNumber,
    /// Two numbers: `Private`'s size and offset (Table 9).
    NumberNumber,
}

impl Operands {
    /// Whether an entry of `count` operands has as many as the kind takes:
    /// one for a number, a boolean or a SID; one or more for an array or a
    /// delta, whose length is their count (§4); three for `ROS`'s
    /// `SidSidNumber` and two for `Private`'s `NumberNumber`. None takes none.
    ///
    /// The count alone: [`DICT_OPERANDS`](crate::DICT_OPERANDS) caps every
    /// entry's apart, and an operator may take fewer than its kind does
    /// ([`Operator::takes`]).
    #[must_use]
    pub const fn takes(self, count: usize) -> bool {
        match self {
            Operands::Number | Operands::Boolean | Operands::Sid => count == 1,
            Operands::Array | Operands::Delta => count >= 1,
            Operands::SidSidNumber => count == 3,
            Operands::NumberNumber => count == 2,
        }
    }
}

/// The table of Technical Note #5176 that gives an operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Table {
    /// Table 9, the Top DICT's operators. A CIDFont's Font DICTs have its
    /// `Private` too (§18).
    TopDict,
    /// Table 10, the operators a CIDFont's Top DICT adds to Table 9's; its
    /// `FontName` is a Font DICT's.
    CidFont,
    /// Table 23, the Private DICT's operators.
    PrivateDict,
}

/// A DICT operand's value (§4): an integer, which Table 3's five encodings
/// write in one, two, three or five bytes, or a real number, which Table 5's
/// nibbles write, kept as the exact decimal they give.
///
/// Two numbers are equal where they're of one kind and one value: an
/// integer is never equal to a real, even an integral one, as a DICT that
/// writes one hasn't written the other. `Display` writes an integer as such,
/// and a real exactly, as [`Decimal`]'s `Display` does: so the Tables'
/// `0.001`, `0.039625` and `0.06` are written as printed, and a real with no
/// fraction as an integer would be.
///
/// ```
/// use cff_font::dict::{Decimal, Number};
///
/// assert_eq!(Number::Integer(-100).to_string(), "-100");
/// let blue_scale = Number::Real(Decimal::new(false, 39625, -6));
/// assert_eq!(blue_scale.to_string(), "0.039625");
/// assert_eq!(blue_scale.to_f64(), 0.039625);
/// assert_eq!(blue_scale.integer(), None);
/// assert_eq!(Number::Integer(-100).integer(), Some(-100));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Number {
    /// An integer, from −2^31 to 2^31 − 1 (Table 3).
    Integer(i32),
    /// A real number (Table 5), as the exact decimal it's written as.
    Real(Decimal),
}

impl Number {
    /// The number as an `f64`: an integer exactly, and a real as the `f64`
    /// nearest it ([`Decimal::to_f64`]).
    #[must_use]
    pub fn to_f64(self) -> f64 {
        match self {
            Integer(n) => f64::from(n),
            Real(decimal) => decimal.to_f64(),
        }
    }

    /// The integer, where the number is one; `None` for a real, even one
    /// with no fraction, as where the format asks for an integer (an
    /// offset, a SID, a count) a real isn't one.
    #[must_use]
    pub const fn integer(self) -> Option<i32> {
        match self {
            Integer(n) => Some(n),
            Real(_) => None,
        }
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Integer(n) => fmt::Display::fmt(n, f),
            Real(decimal) => fmt::Display::fmt(decimal, f),
        }
    }
}

impl Operator {
    /// The operator `code` names: a one-byte operator's byte, or `0x0C00` and
    /// a two-byte operator's second byte, the bytes `12 b1` read big-endian
    /// (Appendix H), as [`Operator::code`] gives them.
    ///
    /// `None` for a code Appendix H reserves (22 to 27, 31 and 255; 12 15,
    /// 12 16, 12 24 to 12 29, and 12 39 on), for 12 alone, the escape, for a
    /// byte that begins a number (28, 29, 30 and 32 to 254), and for any code
    /// whose first byte is neither 0 nor 12.
    #[must_use]
    pub const fn from_code(code: u16) -> Option<Operator> {
        let [first, second] = code.to_be_bytes();
        let second = second as usize;
        match first {
            0 if second < ONE_BYTE.len() => ONE_BYTE[second],
            ESCAPE if second < TWO_BYTE.len() => TWO_BYTE[second],
            _ => None,
        }
    }

    /// The operator's code: a one-byte operator's byte, from 0 to 21, or
    /// `0x0C00` and a two-byte operator's second byte, so that `BlueScale`,
    /// `12 9`, is `0x0C09`.
    #[must_use]
    pub const fn code(self) -> u16 {
        ROWS[self as usize].code
    }

    /// The operator's name as the Tables print it, such as `version`,
    /// `isFixedPitch` or `BlueScale`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        ROWS[self as usize].name
    }

    /// The kind of operands the operator takes.
    #[must_use]
    pub const fn operands(self) -> Operands {
        ROWS[self as usize].operands
    }

    /// Whether the operator takes an entry of `count` operands: its kind's
    /// count ([`Operands::takes`]), but six for `FontMatrix` and four for
    /// `FontBBox`, a matrix and a box as PostScript has them, which their
    /// defaults are (Table 9), where Table 6 says only "one or more" of an
    /// array.
    ///
    /// ```
    /// use cff_font::dict::Operator;
    ///
    /// assert!(Operator::FontMatrix.takes(6));
    /// assert!(!Operator::FontMatrix.takes(5));
    /// assert!(Operator::Xuid.takes(5));
    /// assert!(Operator::BlueValues.takes(1) && !Operator::BlueValues.takes(0));
    /// assert!(Operator::Private.takes(2) && !Operator::Private.takes(1));
    /// ```
    #[must_use]
    pub const fn takes(self, count: usize) -> bool {
        match self {
            Operator::FontMatrix => count == 6,
            Operator::FontBBox => count == 4,
            _ => self.operands().takes(count),
        }
    }

    /// The table that gives the operator.
    #[must_use]
    pub const fn table(self) -> Table {
        let i = self as usize;
        if i < TOP_DICT.len() {
            Table::TopDict
        } else if i < TOP_DICT.len() + CID_FONT.len() {
            Table::CidFont
        } else {
            Table::PrivateDict
        }
    }

    /// The operands a DICT without the operator implies, as its table gives
    /// them: `Some` for 24 of the 52 operators, and `None` where the table
    /// gives no default. A boolean's default is an integer, 0 for false.
    ///
    /// A default is the Technical Note's: what a reader makes of an
    /// operator a DICT lacks, such as a CIDFont's `Encoding`, is the reader's,
    /// and a [`Dict`]'s getters give it for the DICT's own operators alone.
    #[must_use]
    pub const fn default_operands(self) -> Option<&'static [Number]> {
        ROWS[self as usize].default
    }
}

/// The byte a two-byte operator begins with (§4, Appendix H).
const ESCAPE: u8 = 12;

/// One operator's row of its table.
#[derive(Clone, Copy)]
struct Row {
    operator: Operator,
    code: u16,
    name: &'static str,
    operands: Operands,
    default: Option<&'static [Number]>,
}

/// A row as its table prints it: its operator, its value (one byte, or the
/// escape and a second), its name, its operands' kind and its default.
const fn row(
    operator: Operator,
    value: &[u8],
    name: &'static str,
    operands: Operands,
    default: Option<&'static [Number]>,
) -> Row {
    let code = match *value {
        [byte] => byte as u16,
        [ESCAPE, byte] => (ESCAPE as u16) << 8 | byte as u16,
        _ => panic!("an operator's value isn't one byte or the escape and one"),
    };
    Row {
        operator,
        code,
        name,
        operands,
        default,
    }
}

/// Every operator's row, in the Tables' order, which is the variants': an
/// operator's row is at its discriminant.
static ROWS: [Row; 52] = {
    let mut rows = [TOP_DICT[0]; 52];
    let mut i = 0;
    while i < rows.len() {
        rows[i] = if i < TOP_DICT.len() {
            TOP_DICT[i]
        } else if i < TOP_DICT.len() + CID_FONT.len() {
            CID_FONT[i - TOP_DICT.len()]
        } else {
            PRIVATE_DICT[i - TOP_DICT.len() - CID_FONT.len()]
        };
        i += 1;
    }
    rows
};

/// The one-byte operators by their byte, 0 to 21; 12, the escape, is none.
static ONE_BYTE: [Option<Operator>; 22] = by_code(0);

/// The two-byte operators by their second byte, 0 to 38; 39 on are reserved.
static TWO_BYTE: [Option<Operator>; 39] = by_code(ESCAPE);

/// The operators whose code's first byte is `first`, by its second, each at
/// one place.
const fn by_code<const N: usize>(first: u8) -> [Option<Operator>; N] {
    let mut operators = [None; N];
    let mut i = 0;
    while i < ROWS.len() {
        let [high, low] = ROWS[i].code.to_be_bytes();
        if high == first {
            let low = low as usize;
            assert!(low < N, "an operator's code is past its table's");
            assert!(operators[low].is_none(), "two operators have one code");
            operators[low] = Some(ROWS[i].operator);
        }
        i += 1;
    }
    operators
}

// Each row's operator is the variant at its place, and every variant has a
// row (`VARIANTS`), so a lookup is by the discriminant and never past the
// rows; each code is a one-byte operator's (0 to 21, but the escape) or the
// escape and a second byte, and no two rows have one (`by_code`), so that the
// one-byte operators are Appendix H's 21 and the two-byte ones its 31; and a
// default is one its operands' kind allows: one number, a boolean's 0 or 1,
// an array's one or more, and none of another kind.
const _: () = {
    assert!(VARIANTS.len() == ROWS.len(), "an operator has no row");
    let mut i = 0;
    while i < ROWS.len() {
        let row = &ROWS[i];
        assert!(
            row.operator as usize == i,
            "an operator's row isn't its place"
        );
        assert!(
            VARIANTS[i] as usize == i,
            "an operator isn't at its place among the variants"
        );
        let [first, second] = row.code.to_be_bytes();
        assert!(
            (first == 0 && second <= 21 && second != ESCAPE) || first == ESCAPE,
            "an operator's code isn't one byte of 0 to 21 or the escape and one"
        );
        match (row.operands, row.default) {
            (_, None) => {}
            (Operands::Number, Some(default)) => {
                assert!(default.len() == 1, "a number's default isn't one number");
            }
            (Operands::Boolean, Some(default)) => {
                assert!(
                    matches!(default, [Integer(0 | 1)]),
                    "a boolean's default isn't 0 or 1"
                );
            }
            (Operands::Array, Some(default)) => {
                assert!(!default.is_empty(), "an array's default is empty");
            }
            (_, Some(_)) => panic!("an operator of a kind with no default has one"),
        }
        i += 1;
    }
    assert!(count(&ONE_BYTE) == 21, "Appendix H's one-byte operators");
    assert!(count(&TWO_BYTE) == 31, "Appendix H's two-byte operators");
};

// No operator takes no operand, so a DICT's slot of no operands is one it
// lacks; and each operator takes its default's count.
const _: () = {
    let mut i = 0;
    while i < VARIANTS.len() {
        let operator = VARIANTS[i];
        assert!(!operator.takes(0), "an operator takes no operand");
        if let Some(default) = operator.default_operands() {
            assert!(operator.takes(default.len()), "an operator's default");
        }
        i += 1;
    }
};

/// How many places of a code table hold an operator.
const fn count(operators: &[Option<Operator>]) -> usize {
    let mut count = 0;
    let mut i = 0;
    while i < operators.len() {
        if operators[i].is_some() {
            count += 1;
        }
        i += 1;
    }
    count
}

/// Table 9, the Top DICT's operators, typed as printed, one row a line: the
/// operator, its value, its name, its operands and its default, "–" as
/// `None`. FontBBox's default is `0 0 0 0`, which the 15 October 1997
/// revision set.
#[rustfmt::skip]
const TOP_DICT: [Row; 25] = [
    row(Operator::Version,            &[0],      "version",            Operands::Sid,          None),
    row(Operator::Notice,             &[1],      "Notice",             Operands::Sid,          None),
    row(Operator::Copyright,          &[12, 0],  "Copyright",          Operands::Sid,          None),
    row(Operator::FullName,           &[2],      "FullName",           Operands::Sid,          None),
    row(Operator::FamilyName,         &[3],      "FamilyName",         Operands::Sid,          None),
    row(Operator::Weight,             &[4],      "Weight",             Operands::Sid,          None),
    row(Operator::IsFixedPitch,       &[12, 1],  "isFixedPitch",       Operands::Boolean,      Some(&[Integer(0)])),
    row(Operator::ItalicAngle,        &[12, 2],  "ItalicAngle",        Operands::Number,       Some(&[Integer(0)])),
    row(Operator::UnderlinePosition,  &[12, 3],  "UnderlinePosition",  Operands::Number,       Some(&[Integer(-100)])),
    row(Operator::UnderlineThickness, &[12, 4],  "UnderlineThickness", Operands::Number,       Some(&[Integer(50)])),
    row(Operator::PaintType,          &[12, 5],  "PaintType",          Operands::Number,       Some(&[Integer(0)])),
    row(Operator::CharstringType,     &[12, 6],  "CharstringType",     Operands::Number,       Some(&[Integer(2)])),
    row(Operator::FontMatrix,         &[12, 7],  "FontMatrix",         Operands::Array,        Some(&[Real(Decimal::new(false, 1, -3)), Integer(0), Integer(0), Real(Decimal::new(false, 1, -3)), Integer(0), Integer(0)])),
    row(Operator::UniqueId,           &[13],     "UniqueID",           Operands::Number,       None),
    row(Operator::FontBBox,           &[5],      "FontBBox",           Operands::Array,        Some(&[Integer(0), Integer(0), Integer(0), Integer(0)])),
    row(Operator::StrokeWidth,        &[12, 8],  "StrokeWidth",        Operands::Number,       Some(&[Integer(0)])),
    row(Operator::Xuid,               &[14],     "XUID",               Operands::Array,        None),
    row(Operator::Charset,            &[15],     "charset",            Operands::Number,       Some(&[Integer(0)])),
    row(Operator::Encoding,           &[16],     "Encoding",           Operands::Number,       Some(&[Integer(0)])),
    row(Operator::CharStrings,        &[17],     "CharStrings",        Operands::Number,       None),
    row(Operator::Private,            &[18],     "Private",            Operands::NumberNumber, None),
    row(Operator::SyntheticBase,      &[12, 20], "SyntheticBase",      Operands::Number,       None),
    row(Operator::PostScript,         &[12, 21], "PostScript",         Operands::Sid,          None),
    row(Operator::BaseFontName,       &[12, 22], "BaseFontName",       Operands::Sid,          None),
    row(Operator::BaseFontBlend,      &[12, 23], "BaseFontBlend",      Operands::Delta,        None),
];

/// Table 10, the CIDFont operator extensions, typed as printed.
#[rustfmt::skip]
const CID_FONT: [Row; 9] = [
    row(Operator::Ros,                &[12, 30], "ROS",                Operands::SidSidNumber, None),
    row(Operator::CidFontVersion,     &[12, 31], "CIDFontVersion",     Operands::Number,       Some(&[Integer(0)])),
    row(Operator::CidFontRevision,    &[12, 32], "CIDFontRevision",    Operands::Number,       Some(&[Integer(0)])),
    row(Operator::CidFontType,        &[12, 33], "CIDFontType",        Operands::Number,       Some(&[Integer(0)])),
    row(Operator::CidCount,           &[12, 34], "CIDCount",           Operands::Number,       Some(&[Integer(8720)])),
    row(Operator::UidBase,            &[12, 35], "UIDBase",            Operands::Number,       None),
    row(Operator::FdArray,            &[12, 36], "FDArray",            Operands::Number,       None),
    row(Operator::FdSelect,           &[12, 37], "FDSelect",           Operands::Number,       None),
    row(Operator::FontName,           &[12, 38], "FontName",           Operands::Sid,          None),
];

/// Table 23, the Private DICT's operators, typed as printed, but for
/// ForceBold's default, printed `false`, which is a boolean's 0 (Table 6).
#[rustfmt::skip]
const PRIVATE_DICT: [Row; 18] = [
    row(Operator::BlueValues,         &[6],      "BlueValues",         Operands::Delta,        None),
    row(Operator::OtherBlues,         &[7],      "OtherBlues",         Operands::Delta,        None),
    row(Operator::FamilyBlues,        &[8],      "FamilyBlues",        Operands::Delta,        None),
    row(Operator::FamilyOtherBlues,   &[9],      "FamilyOtherBlues",   Operands::Delta,        None),
    row(Operator::BlueScale,          &[12, 9],  "BlueScale",          Operands::Number,       Some(&[Real(Decimal::new(false, 39625, -6))])),
    row(Operator::BlueShift,          &[12, 10], "BlueShift",          Operands::Number,       Some(&[Integer(7)])),
    row(Operator::BlueFuzz,           &[12, 11], "BlueFuzz",           Operands::Number,       Some(&[Integer(1)])),
    row(Operator::StdHw,              &[10],     "StdHW",              Operands::Number,       None),
    row(Operator::StdVw,              &[11],     "StdVW",              Operands::Number,       None),
    row(Operator::StemSnapH,          &[12, 12], "StemSnapH",          Operands::Delta,        None),
    row(Operator::StemSnapV,          &[12, 13], "StemSnapV",          Operands::Delta,        None),
    row(Operator::ForceBold,          &[12, 14], "ForceBold",          Operands::Boolean,      Some(&[Integer(0)])),
    row(Operator::LanguageGroup,      &[12, 17], "LanguageGroup",      Operands::Number,       Some(&[Integer(0)])),
    row(Operator::ExpansionFactor,    &[12, 18], "ExpansionFactor",    Operands::Number,       Some(&[Real(Decimal::new(false, 6, -2))])),
    row(Operator::InitialRandomSeed,  &[12, 19], "initialRandomSeed",  Operands::Number,       Some(&[Integer(0)])),
    row(Operator::Subrs,              &[19],     "Subrs",              Operands::Number,       None),
    row(Operator::DefaultWidthX,      &[20],     "defaultWidthX",      Operands::Number,       Some(&[Integer(0)])),
    row(Operator::NominalWidthX,      &[21],     "nominalWidthX",      Operands::Number,       Some(&[Integer(0)])),
];

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::format;
    use std::string::{String, ToString};
    use std::vec::Vec;

    use super::*;

    /// Every operator, by its code, in code order.
    fn every() -> Vec<Operator> {
        (0..=u16::MAX).filter_map(Operator::from_code).collect()
    }

    /// Every variant has a row, so each is a code's operator: the operators
    /// the codes give, in the variants' order, are the variants.
    #[test]
    fn every_variant_is_a_codes_operator() {
        let mut operators = every();
        operators.sort_by_key(|&operator| operator as usize);
        assert_eq!(operators, VARIANTS);
        assert_eq!(VARIANTS.len(), 52);
    }

    /// Every operator by its name, no name twice.
    fn by_name() -> BTreeMap<&'static str, Operator> {
        let operators = every();
        let names: BTreeMap<_, _> = operators.iter().map(|&op| (op.name(), op)).collect();
        assert_eq!(names.len(), operators.len(), "a name is two operators'");
        names
    }

    /// Appendix H's one-byte operators, typed from the PDF page (p. 59) as
    /// printed, Dec, Hex and Operator, with no footnote mark: the page marks
    /// 12, 28 and 247–254, and a text extraction of the PDF runs the marks
    /// into the codes (`121`, `282`).
    const ONE_BYTE_H: [(&str, &str, &str); 35] = [
        ("0", "00", "version"),
        ("1", "01", "Notice"),
        ("2", "02", "FullName"),
        ("3", "03", "FamilyName"),
        ("4", "04", "Weight"),
        ("5", "05", "FontBBox"),
        ("6", "06", "BlueValues"),
        ("7", "07", "OtherBlues"),
        ("8", "08", "FamilyBlues"),
        ("9", "09", "FamilyOtherBlues"),
        ("10", "0a", "StdHW"),
        ("11", "0b", "StdVW"),
        ("12", "0c", "escape"),
        ("13", "0d", "UniqueID"),
        ("14", "0e", "XUID"),
        ("15", "0f", "charset"),
        ("16", "10", "Encoding"),
        ("17", "11", "CharStrings"),
        ("18", "12", "Private"),
        ("19", "13", "Subrs"),
        ("20", "14", "defaultWidthX"),
        ("21", "15", "nominalWidthX"),
        ("22", "16", "-Reserved-"),
        ("23", "17", "-Reserved-"),
        ("24", "18", "-Reserved-"),
        ("25", "19", "-Reserved-"),
        ("26", "1a", "-Reserved-"),
        ("27", "1b", "-Reserved-"),
        ("28", "1c", "shortint"),
        ("29", "1d", "longint"),
        ("30", "1e", "BCD"),
        ("31", "1f", "-Reserved-"),
        ("32–246", "20–f6", "<numbers>"),
        ("247–254", "f7–fe", "<numbers>"),
        ("255", "ff", "-Reserved-"),
    ];

    /// Appendix H's two-byte operators, typed from the PDF page (p. 60) as
    /// printed.
    const TWO_BYTE_H: [(&str, &str, &str); 40] = [
        ("12 0", "0c 00", "Copyright"),
        ("12 1", "0c 01", "isFixedPitch"),
        ("12 2", "0c 02", "ItalicAngle"),
        ("12 3", "0c 03", "UnderlinePosition"),
        ("12 4", "0c 04", "UnderlineThickness"),
        ("12 5", "0c 05", "PaintType"),
        ("12 6", "0c 06", "CharstringType"),
        ("12 7", "0c 07", "FontMatrix"),
        ("12 8", "0c 08", "StrokeWidth"),
        ("12 9", "0c 09", "BlueScale"),
        ("12 10", "0c 0a", "BlueShift"),
        ("12 11", "0c 0b", "BlueFuzz"),
        ("12 12", "0c 0c", "StemSnapH"),
        ("12 13", "0c 0d", "StemSnapV"),
        ("12 14", "0c 0e", "ForceBold"),
        ("12 15", "0c 0f", "-Reserved-"),
        ("12 16", "0c 10", "-Reserved-"),
        ("12 17", "0c 11", "LanguageGroup"),
        ("12 18", "0c 12", "ExpansionFactor"),
        ("12 19", "0c 13", "initialRandomSeed"),
        ("12 20", "0c 14", "SyntheticBase"),
        ("12 21", "0c 15", "PostScript"),
        ("12 22", "0c 16", "BaseFontName"),
        ("12 23", "0c 17", "BaseFontBlend"),
        ("12 24", "0c 18", "-Reserved-"),
        ("12 25", "0c 19", "-Reserved-"),
        ("12 26", "0c 1a", "-Reserved-"),
        ("12 27", "0c 1b", "-Reserved-"),
        ("12 28", "0c 1c", "-Reserved-"),
        ("12 29", "0c 1d", "-Reserved-"),
        ("12 30", "0c 1e", "ROS"),
        ("12 31", "0c 1f", "CIDFontVersion"),
        ("12 32", "0c 20", "CIDFontRevision"),
        ("12 33", "0c 21", "CIDFontType"),
        ("12 34", "0c 22", "CIDCount"),
        ("12 35", "0c 23", "UIDBase"),
        ("12 36", "0c 24", "FDArray"),
        ("12 37", "0c 25", "FDSelect"),
        ("12 38", "0c 26", "FontName"),
        ("12 39–12 255", "0c 27–0c ff", "-Reserved-"),
    ];

    /// Appendix H's rows that name no operator.
    const NOT_OPERATORS: [&str; 6] = [
        "escape",
        "shortint",
        "longint",
        "BCD",
        "<numbers>",
        "-Reserved-",
    ];

    /// A Dec or Hex cell's first and last code, as `Operator::from_code`
    /// takes them: `12 39–12 255` is `0x0C27` to `0x0CFF`.
    fn codes(cell: &str, radix: u32) -> (u16, u16) {
        let code = |part: &str| {
            let bytes: Vec<u8> = (part.split(' '))
                .map(|byte| u8::from_str_radix(byte, radix).unwrap())
                .collect();
            match bytes[..] {
                [b0] => u16::from(b0),
                [b0, b1] => u16::from_be_bytes([b0, b1]),
                _ => panic!("cell {cell}"),
            }
        };
        match cell.split_once('–') {
            Some((first, last)) => (code(first), code(last)),
            None => (code(cell), code(cell)),
        }
    }

    #[test]
    fn appendix_h_names_every_code_and_from_code_agrees() {
        let mut named = BTreeMap::new();
        for (rows, first) in [(&ONE_BYTE_H[..], 0x0000_u16), (&TWO_BYTE_H[..], 0x0C00)] {
            // The rows cover their 256 codes, each once and in order, and a
            // row's Hex is its Dec.
            let mut next = first;
            for &(dec, hex, name) in rows {
                let (from, to) = codes(dec, 10);
                assert_eq!(codes(hex, 16), (from, to), "{dec}'s Hex");
                assert_eq!(from, next, "{dec}");
                assert!(from <= to, "{dec}");
                if !NOT_OPERATORS.contains(&name) {
                    assert_eq!(from, to, "{dec} names a range");
                    assert_eq!(named.insert(from, name), None, "{dec}");
                }
                next = to + 1;
            }
            assert_eq!(next, first + 0x100, "the table's codes");
        }
        let one_byte = named.keys().filter(|&&code| code < 0x100).count();
        assert_eq!((one_byte, named.len() - one_byte), (21, 31));
        for code in 0..=u16::MAX {
            assert_eq!(
                Operator::from_code(code).map(Operator::name),
                named.get(&code).copied(),
                "code {code:#06x}"
            );
        }
    }

    #[test]
    fn an_operators_code_leads_back_to_it() {
        let operators = every();
        assert_eq!(operators.len(), 52);
        for &operator in &operators {
            assert_eq!(
                Operator::from_code(operator.code()),
                Some(operator),
                "{operator:?}"
            );
        }
        let codes: BTreeSet<u16> = operators.iter().map(|op| op.code()).collect();
        assert_eq!(codes.len(), 52);
        assert_eq!(Operator::BlueScale.code(), 0x0C09);
        assert_eq!(Operator::Version.code(), 0);
        assert_eq!(Operator::NominalWidthX.code(), 21);
        assert_eq!(Operator::FontName.code(), 0x0C26);
    }

    #[test]
    fn the_tables_have_25_9_and_18_operators_and_no_name_twice() {
        let mut counts = BTreeMap::new();
        for operator in every() {
            *counts.entry(format!("{:?}", operator.table())).or_insert(0) += 1;
        }
        let counts: Vec<(&str, i32)> = counts.iter().map(|(t, &n)| (t.as_str(), n)).collect();
        assert_eq!(
            counts,
            [("CidFont", 9), ("PrivateDict", 18), ("TopDict", 25)]
        );
        assert_eq!(by_name().len(), 52);
    }

    #[test]
    fn a_variant_is_its_operators_name() {
        // The variants are the Tables' names in Rust's case: `UniqueId` is
        // `UniqueID`, `IsFixedPitch` is `isFixedPitch`.
        for operator in every() {
            let variant = format!("{operator:?}");
            assert!(
                variant.eq_ignore_ascii_case(operator.name()),
                "{variant} is {}",
                operator.name()
            );
        }
    }

    /// The 24 defaults, typed from Tables 9, 10 and 23's PDF pages apart from
    /// the rows, as the Tables print them but for three: isFixedPitch's
    /// `0 (false)` and ForceBold's `false` are a boolean's 0 (Table 6), and
    /// UnderlinePosition's `–100` has a hyphen-minus. FontBBox's is
    /// `0 0 0 0`, which a text extraction of the PDF runs together as `0000`.
    const DEFAULTS: [(&str, &str); 24] = [
        ("isFixedPitch", "0"),
        ("ItalicAngle", "0"),
        ("UnderlinePosition", "-100"),
        ("UnderlineThickness", "50"),
        ("PaintType", "0"),
        ("CharstringType", "2"),
        ("FontMatrix", "0.001 0 0 0.001 0 0"),
        ("FontBBox", "0 0 0 0"),
        ("StrokeWidth", "0"),
        ("charset", "0"),
        ("Encoding", "0"),
        ("CIDFontVersion", "0"),
        ("CIDFontRevision", "0"),
        ("CIDFontType", "0"),
        ("CIDCount", "8720"),
        ("BlueScale", "0.039625"),
        ("BlueShift", "7"),
        ("BlueFuzz", "1"),
        ("ForceBold", "0"),
        ("LanguageGroup", "0"),
        ("ExpansionFactor", "0.06"),
        ("initialRandomSeed", "0"),
        ("defaultWidthX", "0"),
        ("nominalWidthX", "0"),
    ];

    #[test]
    fn the_defaults_are_the_tables() {
        let names = by_name();
        let typed: BTreeMap<&str, &str> = DEFAULTS.into_iter().collect();
        assert_eq!(typed.len(), 24, "a default typed twice");
        for name in typed.keys() {
            assert!(names.contains_key(name), "{name} is no operator's");
        }
        for (name, operator) in names {
            let default = operator.default_operands().map(|numbers| {
                // A number is a real where the Table prints a decimal point.
                for number in numbers {
                    let printed = number.to_string();
                    match number {
                        Integer(_) => assert!(!printed.contains('.'), "{name}"),
                        Real(_) => assert!(printed.contains('.'), "{name}"),
                    }
                }
                let printed: Vec<String> = numbers.iter().map(Number::to_string).collect();
                printed.join(" ")
            });
            assert_eq!(
                default.as_deref(),
                typed.get(name).copied(),
                "{name}'s default"
            );
        }
    }

    /// The 23 operators whose operands aren't a number, typed from Tables 9,
    /// 10 and 23's PDF pages apart from the rows.
    const NOT_A_NUMBER: [(&str, Operands); 23] = [
        ("version", Operands::Sid),
        ("Notice", Operands::Sid),
        ("Copyright", Operands::Sid),
        ("FullName", Operands::Sid),
        ("FamilyName", Operands::Sid),
        ("Weight", Operands::Sid),
        ("isFixedPitch", Operands::Boolean),
        ("FontMatrix", Operands::Array),
        ("FontBBox", Operands::Array),
        ("XUID", Operands::Array),
        ("Private", Operands::NumberNumber),
        ("PostScript", Operands::Sid),
        ("BaseFontName", Operands::Sid),
        ("BaseFontBlend", Operands::Delta),
        ("ROS", Operands::SidSidNumber),
        ("FontName", Operands::Sid),
        ("BlueValues", Operands::Delta),
        ("OtherBlues", Operands::Delta),
        ("FamilyBlues", Operands::Delta),
        ("FamilyOtherBlues", Operands::Delta),
        ("StemSnapH", Operands::Delta),
        ("StemSnapV", Operands::Delta),
        ("ForceBold", Operands::Boolean),
    ];

    #[test]
    fn the_operand_kinds_are_the_tables() {
        let names = by_name();
        let typed: BTreeMap<&str, Operands> = NOT_A_NUMBER.into_iter().collect();
        assert_eq!(typed.len(), 23, "a kind typed twice");
        for name in typed.keys() {
            assert!(names.contains_key(name), "{name} is no operator's");
        }
        let mut counts = BTreeMap::new();
        for (name, operator) in names {
            let kind = typed.get(name).copied().unwrap_or(Operands::Number);
            assert_eq!(operator.operands(), kind, "{name}'s operands");
            *counts.entry(format!("{kind:?}")).or_insert(0) += 1;
        }
        let counts: Vec<(&str, i32)> = counts.iter().map(|(k, &n)| (k.as_str(), n)).collect();
        assert_eq!(
            counts,
            [
                ("Array", 3),
                ("Boolean", 2),
                ("Delta", 7),
                ("Number", 29),
                ("NumberNumber", 1),
                ("Sid", 9),
                ("SidSidNumber", 1),
            ]
        );
    }

    /// Table 10's nine operators and Table 23's eighteen, typed from their
    /// PDF pages apart from the rows.
    const CID_FONT_NAMES: [&str; 9] = [
        "ROS",
        "CIDFontVersion",
        "CIDFontRevision",
        "CIDFontType",
        "CIDCount",
        "UIDBase",
        "FDArray",
        "FDSelect",
        "FontName",
    ];
    const PRIVATE_DICT_NAMES: [&str; 18] = [
        "BlueValues",
        "OtherBlues",
        "FamilyBlues",
        "FamilyOtherBlues",
        "BlueScale",
        "BlueShift",
        "BlueFuzz",
        "StdHW",
        "StdVW",
        "StemSnapH",
        "StemSnapV",
        "ForceBold",
        "LanguageGroup",
        "ExpansionFactor",
        "initialRandomSeed",
        "Subrs",
        "defaultWidthX",
        "nominalWidthX",
    ];

    #[test]
    fn the_tables_are_the_notes() {
        let names = by_name();
        let mut typed = BTreeMap::new();
        for (table, list) in [
            (Table::CidFont, &CID_FONT_NAMES[..]),
            (Table::PrivateDict, &PRIVATE_DICT_NAMES[..]),
        ] {
            for &name in list {
                assert!(names.contains_key(name), "{name} is no operator's");
                assert_eq!(typed.insert(name, table), None, "{name} typed twice");
            }
        }
        assert_eq!(typed.len(), 27);
        for (name, operator) in names {
            let table = typed.get(name).copied().unwrap_or(Table::TopDict);
            assert_eq!(operator.table(), table, "{name}'s table");
        }
    }

    #[test]
    fn a_number_is_written_as_the_tables_print_it() {
        let written = [
            (Integer(0), "0"),
            (Integer(-100), "-100"),
            (Integer(8720), "8720"),
            (Integer(i32::MIN), "-2147483648"),
            (Integer(i32::MAX), "2147483647"),
            (Real(Decimal::new(false, 1, -3)), "0.001"),
            (Real(Decimal::new(false, 39625, -6)), "0.039625"),
            (Real(Decimal::new(false, 6, -2)), "0.06"),
            // §4's examples of a real, -2.25 and 0.140541E-3.
            (Real(Decimal::new(true, 225, -2)), "-2.25"),
            (Real(Decimal::new(false, 140_541, -9)), "0.000140541"),
            (Real(Decimal::new(false, 2, 0)), "2"),
        ];
        for (number, text) in written {
            assert_eq!(number.to_string(), text, "{number:?}");
        }
    }

    /// The Tables' three reals are their decimals, not the `f64`s nearest
    /// them, and give those `f64`s.
    #[test]
    fn the_real_defaults_are_the_tables_decimals() {
        let real = |operator: Operator, i: usize| operator.default_operands().unwrap()[i];
        let reals = [
            (real(Operator::FontMatrix, 0), (1, -3), 0.001),
            (real(Operator::FontMatrix, 3), (1, -3), 0.001),
            (real(Operator::BlueScale, 0), (39625, -6), 0.039625),
            (real(Operator::ExpansionFactor, 0), (6, -2), 0.06),
        ];
        for (number, (significand, exponent), value) in reals {
            let Real(decimal) = number else {
                panic!("{number:?} isn't a real");
            };
            assert!(!decimal.is_negative());
            assert_eq!(
                (decimal.significand(), decimal.exponent()),
                (significand, exponent)
            );
            assert_eq!(number.to_f64(), value);
            assert_eq!(number.integer(), None);
        }
        let reals = (every().into_iter())
            .filter_map(Operator::default_operands)
            .flatten()
            .filter(|number| number.integer().is_none())
            .count();
        assert_eq!(reals, 4);
    }

    #[test]
    fn a_number_is_an_f64_and_an_integer_is_an_integer() {
        for n in [i32::MIN, -100, 0, 1, 8720, i32::MAX] {
            assert_eq!(Integer(n).to_f64(), f64::from(n));
            assert_eq!(Integer(n).integer(), Some(n));
        }
        let two = Real(Decimal::new(false, 2, 0));
        assert_eq!(two.to_f64(), 2.0);
        assert_eq!(two.integer(), None);
        assert_ne!(two, Integer(2));
        assert_eq!(Real(Decimal::new(true, 225, -2)).to_f64(), -2.25);
        // Of one value, one number: 2.50 is 2.5.
        assert_eq!(
            Real(Decimal::new(false, 250, -2)),
            Real(Decimal::new(false, 25, -1))
        );
    }

    #[test]
    fn the_escape_a_numbers_byte_and_a_reserved_code_are_no_operator() {
        for code in [12, 22, 27, 28, 29, 30, 31, 32, 139, 246, 247, 254, 255] {
            assert_eq!(Operator::from_code(code), None, "{code}");
        }
        for second in [15, 16, 24, 29, 39, 255] {
            assert_eq!(Operator::from_code(0x0C00 | second), None, "12 {second}");
        }
        for code in [0x0100, 0x0B00, 0x0D00, 0x0D09, 0xFF00, u16::MAX] {
            assert_eq!(Operator::from_code(code), None, "{code:#06x}");
        }
    }

    /// Each kind takes the counts Table 6 and §4 give it, typed here as
    /// lists apart from `takes`' match: one number, boolean or SID; one or
    /// more of an array or a delta; three for `ROS` and two for `Private`.
    #[test]
    fn each_kind_takes_its_counts() {
        let kinds: [(Operands, &[usize]); 7] = [
            (Operands::Number, &[1]),
            (Operands::Boolean, &[1]),
            (Operands::Sid, &[1]),
            (Operands::SidSidNumber, &[3]),
            (Operands::NumberNumber, &[2]),
            (
                Operands::Array,
                &[1, 2, 3, 4, 5, 6, 7, 47, 48, 49, usize::MAX],
            ),
            (
                Operands::Delta,
                &[1, 2, 3, 4, 5, 6, 7, 47, 48, 49, usize::MAX],
            ),
        ];
        for (kind, takes) in kinds {
            for count in [0, 1, 2, 3, 4, 5, 6, 7, 47, 48, 49, usize::MAX] {
                assert_eq!(
                    kind.takes(count),
                    takes.contains(&count),
                    "{kind:?} of {count}"
                );
            }
        }
    }

    /// Each operator takes its kind's counts, but `FontMatrix` six and
    /// `FontBBox` four; and each default is a count its operator takes.
    #[test]
    fn each_operator_takes_its_kinds_counts_but_the_matrix_and_the_box() {
        for operator in every() {
            for count in 0..=49 {
                let takes = match operator {
                    Operator::FontMatrix => count == 6,
                    Operator::FontBBox => count == 4,
                    _ => operator.operands().takes(count),
                };
                assert_eq!(
                    operator.takes(count),
                    takes,
                    "{} of {count}",
                    operator.name()
                );
            }
            if let Some(default) = operator.default_operands() {
                assert!(
                    operator.takes(default.len()),
                    "{}'s default",
                    operator.name()
                );
            }
        }
        assert!(Operator::Xuid.takes(1) && Operator::Xuid.takes(48));
        assert!(Operator::StemSnapH.takes(12));
        assert!(Operator::Ros.takes(3) && !Operator::Ros.takes(2));
        assert!(!Operator::FontBBox.takes(3) && !Operator::FontBBox.takes(5));
        assert!(!Operator::FontMatrix.takes(5) && !Operator::FontMatrix.takes(7));
    }
}
