//! Type 2 charstrings (Technical Note #5177): the numbers and operators a
//! glyph's program is written in, and what [`Font::glyph`](crate::Font::glyph)
//! tells of a glyph by running it.
//!
//! A Type 2 charstring is a program of a stack machine: each number it writes
//! is pushed onto an argument stack, and each operator takes its arguments
//! from it (§3). A number is one of §3.2's five forms, each a [`Fixed`], 16.16
//! fixed point; an operator is one byte, or the escape, 12, and a second
//! (§3.3), one of Appendix A's 48 [`Operator`]s. A program may call a
//! subroutine, a program of a Subr INDEX, local or global, by a number written
//! before the call, biased by the INDEX's count (§4.7): a [`SubrRef`] names
//! one. [`Font::glyph`](crate::Font::glyph) runs a glyph's program and every
//! subroutine it calls, on the note's machine, and gives what it tells, a
//! [`Glyph`]: its stem hints, its advance width, a [`Width`], and where its
//! `endchar` is a `seac`'s (Appendix C), the glyphs it's drawn of,
//! [`Components`]. [`Font::closure`](crate::Font::closure) runs a set of
//! glyphs and their components so, each once, and gives a [`Closure`]: what
//! a subset that keeps them keeps of the font's charstrings.
//!
//! ```
//! use cff_font::charstring::{Fixed, Operator, Width};
//! use cff_font::dict::Number;
//!
//! // 10 is a subroutine call, 12 26 a square root; 12 0 is `dotsection`,
//! // and 0 and 12 1 are reserved.
//! assert_eq!(Operator::from_byte(10), Some(Operator::Callsubr));
//! assert_eq!(Operator::from_escaped(26), Some(Operator::Sqrt));
//! assert_eq!(Operator::Dotsection.name(), "dotsection");
//! assert_eq!(Operator::from_byte(0), None);
//! assert_eq!(Operator::from_escaped(1), None);
//!
//! // A number of the 255 form is 16.16: 0x00018000 is 1.5.
//! let half = Fixed::from_bits(0x0001_8000);
//! assert_eq!(half.to_string(), "1.5");
//! assert_eq!(half.integer(), None);
//! assert_eq!(Fixed::from_i16(-3).integer(), Some(-3));
//!
//! // A width a charstring gives is its number with `nominalWidthX`.
//! let nominal = Number::Integer(120);
//! let width = Width::Stated { nominal, delta: half };
//! assert_eq!(width.to_f64(), 121.5);
//! ```

use core::fmt;

use crate::dict::Number;

mod closure;
mod machine;
mod outline;
mod programs;
mod summary;
mod token;

#[cfg(test)]
mod tests;

pub use closure::Closure;
pub(crate) use closure::{Marker, NoMarker, Site};
pub(crate) use machine::{Machine, Mode, Run};
#[cfg(any(test, cff_font_fuzzing))]
pub(crate) use outline::{Heard, Recording};
pub(crate) use outline::{NoOutline, Outline};
pub(crate) use programs::{Programs, Taken};
pub(crate) use summary::Summaries;

/// A Type 2 number (Technical Note #5177, §3.2): 16.16 fixed point, a signed
/// number with 16 bits of fraction, as the 255 form writes one. Each of the
/// other four forms writes an integer of -32,768 to 32,767, which it holds
/// exactly.
///
/// The arithmetic operators (§4.4) work on it as the analyzer reads them: a
/// sum, a difference, a negation and an absolute value wrap as an `i32`'s do;
/// a product and a quotient are worked exactly and rounded to the nearest
/// unit, a half away from zero, then wrap; and a square root is the floor of
/// the exact one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Fixed(i32);

impl Fixed {
    /// 0.
    pub const ZERO: Fixed = Fixed(0);

    /// 1.
    pub const ONE: Fixed = Fixed(1 << 16);

    /// The number whose 16.16 bits are `bits`: `0x0001_8000` is 1.5.
    #[must_use]
    pub const fn from_bits(bits: i32) -> Fixed {
        Fixed(bits)
    }

    /// Its 16.16 bits.
    #[must_use]
    pub const fn to_bits(self) -> i32 {
        self.0
    }

    /// `n`, a whole number: §3.2's integers are all within an `i16`.
    #[must_use]
    pub const fn from_i16(n: i16) -> Fixed {
        Fixed((n as i32) << 16)
    }

    /// The whole number it is, or `None` where it has a fraction.
    #[must_use]
    pub const fn integer(self) -> Option<i32> {
        match self.0 & 0xFFFF {
            0 => Some(self.0 >> 16),
            _ => None,
        }
    }

    /// It as an `f64`, exactly: every 16.16 number is one.
    #[must_use]
    pub fn to_f64(self) -> f64 {
        f64::from(self.0) / 65_536.0
    }

    /// Its integer part, toward zero: what `index`, `roll`, `put` and `get`
    /// take of an operand (§§4.4, 4.5).
    pub(crate) const fn trunc(self) -> i32 {
        // Division of an `i32` rounds toward zero.
        self.0 / 65_536
    }

    /// Whether it isn't 0: what §4.6's conditions ask of a number.
    pub(crate) const fn is_nonzero(self) -> bool {
        self.0 != 0
    }

    /// The sum, wrapping (§4.4's `add`).
    pub(crate) const fn wrapping_add(self, other: Fixed) -> Fixed {
        Fixed(self.0.wrapping_add(other.0))
    }

    /// The difference, wrapping (`sub`).
    pub(crate) const fn wrapping_sub(self, other: Fixed) -> Fixed {
        Fixed(self.0.wrapping_sub(other.0))
    }

    /// The negation, wrapping (`neg`): the least number is its own.
    pub(crate) const fn wrapping_neg(self) -> Fixed {
        Fixed(self.0.wrapping_neg())
    }

    /// The absolute value, wrapping (`abs`): the least number is its own.
    pub(crate) const fn wrapping_abs(self) -> Fixed {
        Fixed(self.0.wrapping_abs())
    }

    /// The negation, held at the most a number is for the least, whose
    /// own is one unit past it: PDFium's `neg`.
    pub(crate) const fn saturating_neg(self) -> Fixed {
        Fixed(self.0.saturating_neg())
    }

    /// The absolute value, held at the most a number is for the least:
    /// PDFium's `abs`.
    pub(crate) const fn saturating_abs(self) -> Fixed {
        Fixed(self.0.saturating_abs())
    }

    /// The product (`mul`), worked in an `i64`, rounded to the nearest unit,
    /// a half away from zero, then wrapping: a product too small for a unit
    /// is 0, as §4.4 has it.
    pub(crate) const fn wrapping_mul(self, other: Fixed) -> Fixed {
        // Two 16.16 numbers make a 32.32 product: 2^62 at the most, so no
        // step here overflows.
        let product = (self.0 as i64) * (other.0 as i64);
        let units = rounded(product.unsigned_abs(), 1 << 16);
        Fixed(signed(units, product < 0) as i32)
    }

    /// The quotient (`div`), worked in an `i64`, rounded to the nearest
    /// unit, a half away from zero, then wrapping; `None` where `other` is 0,
    /// whose quotient §4.4 leaves undefined.
    pub(crate) const fn checked_div(self, other: Fixed) -> Option<Fixed> {
        if other.0 == 0 {
            return None;
        }
        // The dividend in 32.32, 2^47 at the most, over the divisor's units.
        let dividend = self.0.unsigned_abs() as u64;
        let divisor = other.0.unsigned_abs() as u64;
        let units = rounded(dividend << 16, divisor);
        Some(Fixed(signed(units, (self.0 < 0) != (other.0 < 0)) as i32))
    }

    /// The square root (`sqrt`): the floor of the exact root, in 16.16; `None`
    /// for a negative number, whose root §4.4 leaves undefined.
    pub(crate) const fn checked_sqrt(self) -> Option<Fixed> {
        if self.0 < 0 {
            return None;
        }
        // sqrt(bits / 2^16) × 2^16 is sqrt(bits × 2^16): 2^47 at the most
        // under the root, so 2^23.5 over it, which an `i32` holds.
        let root = ((self.0 as u64) << 16).isqrt();
        Some(Fixed(root as i32))
    }

    /// The square root to the nearest unit, where [`Fixed::checked_sqrt`]
    /// cuts the exact root down: PDFium's `sqrt`. `None` for a negative
    /// number.
    pub(crate) const fn nearest_sqrt(self) -> Option<Fixed> {
        if self.0 < 0 {
            return None;
        }
        let square = (self.0 as u64) << 16;
        let root = square.isqrt();
        // The exact root is past root + ½ where the square is past
        // root² + root: (root + ½)² is root² + root + ¼.
        let up = square - root * root > root;
        Some(Fixed((root + up as u64) as i32))
    }
}

/// `numerator / denominator` rounded to the nearest whole number, a half up:
/// `(2n + d) / 2d`. Neither is past 2^62 where it's called, so nothing
/// overflows.
const fn rounded(numerator: u64, denominator: u64) -> u64 {
    (2 * numerator + denominator) / (2 * denominator)
}

/// `magnitude` with a sign, as an `i64`: a magnitude past 2^62 isn't given.
const fn signed(magnitude: u64, negative: bool) -> i64 {
    let magnitude = magnitude as i64;
    if negative { -magnitude } else { magnitude }
}

/// Its exact decimal: `-1.5`, `0.0000152587890625`, `7`.
impl fmt::Display for Fixed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let magnitude = u64::from(self.0.unsigned_abs());
        let sign = if self.0 < 0 { "-" } else { "" };
        let (whole, fraction) = (magnitude >> 16, magnitude & 0xFFFF);
        if fraction == 0 {
            return write!(f, "{sign}{whole}");
        }
        // A fraction of 2^16ths is one of 10^16ths: f / 2^16 = f × 5^16 /
        // 10^16, under 2^16 × 5^16, which a `u64` holds.
        let mut digits = fraction * 5_u64.pow(16);
        let mut width = 16;
        while digits.is_multiple_of(10) {
            digits /= 10;
            width -= 1;
        }
        write!(f, "{sign}{whole}.{digits:0width$}")
    }
}

/// A Type 2 charstring operator (Technical Note #5177, Appendix A): one of
/// the 23 of one byte, or of the 25 of the escape, 12, and a second byte,
/// `dotsection` (12 0, Appendix C) among them, in the Appendix's order.
///
/// Appendix A reserves the rest: one byte of 0, 2, 9, 13, 15, 16 or 17
/// (`blend` and `vsindex` of CFF2 among them), and after the escape 1, 2, 6,
/// 7, 8, 13, 16, 17, 19, 25, 31 to 33 and 38 to 255 (`store` and `load`,
/// which the note's revision of 16 March 2000 removed, among them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operator {
    /// `hstem` (1): horizontal stem hints (§4.3).
    Hstem,
    /// `vstem` (3): vertical stem hints (§4.3).
    Vstem,
    /// `vmoveto` (4): a move, vertical (§4.1).
    Vmoveto,
    /// `rlineto` (5): lines (§4.1).
    Rlineto,
    /// `hlineto` (6): lines, horizontal first (§4.1).
    Hlineto,
    /// `vlineto` (7): lines, vertical first (§4.1).
    Vlineto,
    /// `rrcurveto` (8): curves (§4.1).
    Rrcurveto,
    /// `callsubr` (10): a call of a local subroutine (§4.7).
    Callsubr,
    /// `return` (11): the end of a subroutine (§4.7).
    Return,
    /// `endchar` (14): the end of a glyph (§4.2; and Appendix C's
    /// deprecated four-argument form).
    Endchar,
    /// `hstemhm` (18): horizontal stem hints in a glyph with masks (§4.3).
    Hstemhm,
    /// `hintmask` (19): which stem hints are active, a mask of bytes after it
    /// (§4.3).
    Hintmask,
    /// `cntrmask` (20): which counters are controlled, a mask of bytes after
    /// it (§4.3).
    Cntrmask,
    /// `rmoveto` (21): a move (§4.1).
    Rmoveto,
    /// `hmoveto` (22): a move, horizontal (§4.1).
    Hmoveto,
    /// `vstemhm` (23): vertical stem hints in a glyph with masks (§4.3).
    Vstemhm,
    /// `rcurveline` (24): curves and a line (§4.1).
    Rcurveline,
    /// `rlinecurve` (25): lines and a curve (§4.1).
    Rlinecurve,
    /// `vvcurveto` (26): curves, vertical at both ends (§4.1).
    Vvcurveto,
    /// `hhcurveto` (27): curves, horizontal at both ends (§4.1).
    Hhcurveto,
    /// `callgsubr` (29): a call of a global subroutine (§4.7).
    Callgsubr,
    /// `vhcurveto` (30): curves, vertical then horizontal (§4.1).
    Vhcurveto,
    /// `hvcurveto` (31): curves, horizontal then vertical (§4.1).
    Hvcurveto,
    /// `dotsection` (12 0): deprecated, a no-op (Appendix C).
    Dotsection,
    /// `and` (12 3): 1 where both numbers aren't 0, else 0 (§4.6).
    And,
    /// `or` (12 4): 1 where either number isn't 0, else 0 (§4.6).
    Or,
    /// `not` (12 5): 1 where the number is 0, else 0 (§4.6).
    Not,
    /// `abs` (12 9): the absolute value (§4.4).
    Abs,
    /// `add` (12 10): the sum (§4.4).
    Add,
    /// `sub` (12 11): the difference (§4.4).
    Sub,
    /// `div` (12 12): the quotient (§4.4).
    Div,
    /// `neg` (12 14): the negation (§4.4).
    Neg,
    /// `eq` (12 15): 1 where the two numbers are equal, else 0 (§4.6).
    Eq,
    /// `drop` (12 18): the top of the stack removed (§4.4).
    Drop,
    /// `put` (12 20): a number stored in the transient array (§4.5).
    Put,
    /// `get` (12 21): a number of the transient array pushed (§4.5).
    Get,
    /// `ifelse` (12 22): one of two numbers, by a comparison of two more
    /// (§4.6).
    Ifelse,
    /// `random` (12 23): a number in (0, 1] (§4.4), which the analysis
    /// refuses ([`Refusal::Random`](crate::Refusal::Random)).
    Random,
    /// `mul` (12 24): the product (§4.4).
    Mul,
    /// `sqrt` (12 26): the square root (§4.4).
    Sqrt,
    /// `dup` (12 27): the top of the stack pushed again (§4.4).
    Dup,
    /// `exch` (12 28): the top two of the stack exchanged (§4.4).
    Exch,
    /// `index` (12 29): an element of the stack pushed again (§4.4).
    Index,
    /// `roll` (12 30): elements of the stack rotated (§4.4).
    Roll,
    /// `hflex` (12 34): a flex, horizontal (§4.1).
    Hflex,
    /// `flex` (12 35): a flex (§4.1).
    Flex,
    /// `hflex1` (12 36): a flex, horizontal at its ends (§4.1).
    Hflex1,
    /// `flex1` (12 37): a flex (§4.1).
    Flex1,
}

/// Every operator, in Appendix A's order, the variants'.
#[cfg(test)]
pub(crate) const OPERATORS: [Operator; 48] = {
    use Operator::*;
    [
        Hstem, Vstem, Vmoveto, Rlineto, Hlineto, Vlineto, Rrcurveto, Callsubr, Return, Endchar,
        Hstemhm, Hintmask, Cntrmask, Rmoveto, Hmoveto, Vstemhm, Rcurveline, Rlinecurve, Vvcurveto,
        Hhcurveto, Callgsubr, Vhcurveto, Hvcurveto, Dotsection, And, Or, Not, Abs, Add, Sub, Div,
        Neg, Eq, Drop, Put, Get, Ifelse, Random, Mul, Sqrt, Dup, Exch, Index, Roll, Hflex, Flex,
        Hflex1, Flex1,
    ]
};

impl Operator {
    /// The one-byte operator `code` (Appendix A): `None` for a code the
    /// Appendix reserves, for the escape (12) and for a byte that begins a
    /// number (28, and 32 to 255).
    #[must_use]
    #[inline]
    pub const fn from_byte(code: u8) -> Option<Operator> {
        use Operator::*;
        Some(match code {
            1 => Hstem,
            3 => Vstem,
            4 => Vmoveto,
            5 => Rlineto,
            6 => Hlineto,
            7 => Vlineto,
            8 => Rrcurveto,
            10 => Callsubr,
            11 => Return,
            14 => Endchar,
            18 => Hstemhm,
            19 => Hintmask,
            20 => Cntrmask,
            21 => Rmoveto,
            22 => Hmoveto,
            23 => Vstemhm,
            24 => Rcurveline,
            25 => Rlinecurve,
            26 => Vvcurveto,
            27 => Hhcurveto,
            29 => Callgsubr,
            30 => Vhcurveto,
            31 => Hvcurveto,
            _ => return None,
        })
    }

    /// The operator of the escape, 12, and `code` (Appendix A): `None` for a
    /// code the Appendix reserves.
    #[must_use]
    #[inline]
    pub const fn from_escaped(code: u8) -> Option<Operator> {
        use Operator::*;
        Some(match code {
            0 => Dotsection,
            3 => And,
            4 => Or,
            5 => Not,
            9 => Abs,
            10 => Add,
            11 => Sub,
            12 => Div,
            14 => Neg,
            15 => Eq,
            18 => Drop,
            20 => Put,
            21 => Get,
            22 => Ifelse,
            23 => Random,
            24 => Mul,
            26 => Sqrt,
            27 => Dup,
            28 => Exch,
            29 => Index,
            30 => Roll,
            34 => Hflex,
            35 => Flex,
            36 => Hflex1,
            37 => Flex1,
            _ => return None,
        })
    }

    /// Whether it's written after the escape, 12.
    #[must_use]
    pub const fn is_escaped(self) -> bool {
        use Operator::*;
        !matches!(
            self,
            Hstem
                | Vstem
                | Vmoveto
                | Rlineto
                | Hlineto
                | Vlineto
                | Rrcurveto
                | Callsubr
                | Return
                | Endchar
                | Hstemhm
                | Hintmask
                | Cntrmask
                | Rmoveto
                | Hmoveto
                | Vstemhm
                | Rcurveline
                | Rlinecurve
                | Vvcurveto
                | Hhcurveto
                | Callgsubr
                | Vhcurveto
                | Hvcurveto
        )
    }

    /// Its byte: a one-byte operator's, or an escaped one's after the
    /// escape. [`Operator::from_byte`] or [`Operator::from_escaped`], as
    /// [`Operator::is_escaped`] says, gives it back.
    #[must_use]
    pub const fn code(self) -> u8 {
        use Operator::*;
        match self {
            Hstem => 1,
            Vstem => 3,
            Vmoveto => 4,
            Rlineto => 5,
            Hlineto => 6,
            Vlineto => 7,
            Rrcurveto => 8,
            Callsubr => 10,
            Return => 11,
            Endchar => 14,
            Hstemhm => 18,
            Hintmask => 19,
            Cntrmask => 20,
            Rmoveto => 21,
            Hmoveto => 22,
            Vstemhm => 23,
            Rcurveline => 24,
            Rlinecurve => 25,
            Vvcurveto => 26,
            Hhcurveto => 27,
            Callgsubr => 29,
            Vhcurveto => 30,
            Hvcurveto => 31,
            Dotsection => 0,
            And => 3,
            Or => 4,
            Not => 5,
            Abs => 9,
            Add => 10,
            Sub => 11,
            Div => 12,
            Neg => 14,
            Eq => 15,
            Drop => 18,
            Put => 20,
            Get => 21,
            Ifelse => 22,
            Random => 23,
            Mul => 24,
            Sqrt => 26,
            Dup => 27,
            Exch => 28,
            Index => 29,
            Roll => 30,
            Hflex => 34,
            Flex => 35,
            Hflex1 => 36,
            Flex1 => 37,
        }
    }

    /// Its name, as the Technical Note spells it: `hstemhm`, `callgsubr`,
    /// `dotsection`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        use Operator::*;
        match self {
            Hstem => "hstem",
            Vstem => "vstem",
            Vmoveto => "vmoveto",
            Rlineto => "rlineto",
            Hlineto => "hlineto",
            Vlineto => "vlineto",
            Rrcurveto => "rrcurveto",
            Callsubr => "callsubr",
            Return => "return",
            Endchar => "endchar",
            Hstemhm => "hstemhm",
            Hintmask => "hintmask",
            Cntrmask => "cntrmask",
            Rmoveto => "rmoveto",
            Hmoveto => "hmoveto",
            Vstemhm => "vstemhm",
            Rcurveline => "rcurveline",
            Rlinecurve => "rlinecurve",
            Vvcurveto => "vvcurveto",
            Hhcurveto => "hhcurveto",
            Callgsubr => "callgsubr",
            Vhcurveto => "vhcurveto",
            Hvcurveto => "hvcurveto",
            Dotsection => "dotsection",
            And => "and",
            Or => "or",
            Not => "not",
            Abs => "abs",
            Add => "add",
            Sub => "sub",
            Div => "div",
            Neg => "neg",
            Eq => "eq",
            Drop => "drop",
            Put => "put",
            Get => "get",
            Ifelse => "ifelse",
            Random => "random",
            Mul => "mul",
            Sqrt => "sqrt",
            Dup => "dup",
            Exch => "exch",
            Index => "index",
            Roll => "roll",
            Hflex => "hflex",
            Flex => "flex",
            Hflex1 => "hflex1",
            Flex1 => "flex1",
        }
    }
}

/// Its name: `hstemhm`.
impl fmt::Display for Operator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A subroutine (Technical Note #5177, §§2.3, 4.7): of a Local Subr INDEX
/// or the Global Subr INDEX, by its place in the INDEX, the number a
/// charstring calls it by plus the INDEX's bias.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubrRef {
    /// A local subroutine, of the Local Subr INDEX of Private DICT `fd`
    /// ([`Font::private`](crate::Font::private)): a CIDFont's Font DICT's,
    /// or a name-keyed font's own at 0.
    Local {
        /// The Private DICT whose Local Subrs it's of.
        fd: u8,
        /// Its place in the INDEX, from 0.
        index: u16,
    },
    /// A global subroutine, of the font set's Global Subr INDEX.
    Global {
        /// Its place in the INDEX, from 0.
        index: u16,
    },
}

/// `local subroutine 3 of Private DICT 0`, `global subroutine 7`.
impl fmt::Display for SubrRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SubrRef::Local { fd, index } => {
                write!(f, "local subroutine {index} of Private DICT {fd}")
            }
            SubrRef::Global { index } => write!(f, "global subroutine {index}"),
        }
    }
}

/// A glyph's advance width (Technical Note #5177, §4.1 Note 4; Technical
/// Note #5176, §15), in the font's units, exactly as the font writes it: its
/// Private DICT's `defaultWidthX`, or `nominalWidthX` and the number its
/// charstring gives, kept apart.
///
/// A charstring gives its width as one more argument, the first, of the
/// first of the operators Note 4 lists that it runs (`hstem`, `hstemhm`,
/// `vstem`, `vstemhm`, `cntrmask`, `hintmask`, `hmoveto`, `vmoveto`,
/// `rmoveto` and `endchar`): where that operator is given a count one more
/// than its pattern's, by parity, an odd count where the pattern's is even,
/// an even one for `hmoveto` and `vmoveto`, which take one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Width {
    /// The charstring gives none: the advance is its Private DICT's
    /// `defaultWidthX`.
    Default(Number),
    /// The charstring gives `delta`: the advance is its Private DICT's
    /// `nominalWidthX` plus it.
    Stated {
        /// The Private DICT's `nominalWidthX`.
        nominal: Number,
        /// The number the charstring gives.
        delta: Fixed,
    },
}

impl Width {
    /// The advance as an `f64`: `defaultWidthX`, or `nominalWidthX` plus
    /// the charstring's number, each as an `f64` ([`Number::to_f64`],
    /// [`Fixed::to_f64`]), summed. Exact where `nominalWidthX` is an
    /// integer, as the sum of an `i32` and a 16.16 number is.
    #[must_use]
    pub fn to_f64(self) -> f64 {
        match self {
            Width::Default(width) => width.to_f64(),
            Width::Stated { nominal, delta } => nominal.to_f64() + delta.to_f64(),
        }
    }
}

/// The components a `seac`-style `endchar` names (Technical Note #5177,
/// Appendix C): the glyph drawn as a base and an accent, two glyphs of the
/// font, the accent offset by (`adx`, `ady`). Its codes, `bchar` and
/// `achar`, are Standard Encoding codes, whose names the font's charset
/// gives the glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Components {
    /// The base glyph, by GID: `bchar`'s.
    pub base: u16,
    /// The accent glyph, by GID: `achar`'s.
    pub accent: u16,
    /// The accent's horizontal offset.
    pub adx: Fixed,
    /// The accent's vertical offset.
    pub ady: Fixed,
}

/// What a glyph's charstring tells, as [`Font::glyph`](crate::Font::glyph)
/// analyses it: the glyph, its stem hints, its advance width and the
/// components it's drawn of where it's a `seac`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Glyph {
    /// The glyph's GID.
    gid: u16,
    /// Its stem hints, horizontal and vertical.
    stems: usize,
    /// Its advance width.
    width: Width,
    /// Its `seac`'s components.
    components: Option<Components>,
}

impl Glyph {
    /// The glyph whose charstring it is, by GID.
    #[must_use]
    pub const fn gid(&self) -> u16 {
        self.gid
    }

    /// The stem hints its charstring declares, horizontal and vertical
    /// together (§4.3): half the arguments of each `hstem`, `vstem`,
    /// `hstemhm` and `vstemhm`, rounded down, and of each `hintmask` and
    /// `cntrmask` that has arguments before it, its implicit `vstem`s, the
    /// width aside. A mask is as many bytes as the stems declared before it
    /// need, a bit each, so this is what a glyph's masks are read by.
    #[must_use]
    pub const fn stems(&self) -> usize {
        self.stems
    }

    /// Its advance width: its Private DICT's `defaultWidthX`, or the number
    /// its charstring gives first, by Note 4's rule (§4.1), with
    /// `nominalWidthX` ([`Width`]).
    #[must_use]
    pub const fn width(&self) -> Width {
        self.width
    }

    /// The glyphs it's drawn of where its `endchar` is a `seac`'s, of four
    /// arguments past the width (Appendix C), or of more, whose last four
    /// are read so, as other readers read them, with
    /// [`Fault::Arguments`](crate::Fault::Arguments): a base and an accent,
    /// found by their codes' names in the Standard Encoding and the font's
    /// charset. `None` for a glyph that draws its own outline. They're
    /// glyphs of their own, which [`Font::glyph`](crate::Font::glyph)
    /// doesn't analyse here; [`Font::closure`](crate::Font::closure) does.
    #[must_use]
    pub const fn components(&self) -> Option<Components> {
        self.components
    }
}
