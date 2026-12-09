//! A DICT's tokens (Technical Note #5176, §4): its operands, Table 3's
//! integers and Table 5's reals, and its operators, of one byte or two.

use super::{Decimal, ESCAPE, Number};
use crate::limits::DECIMAL_DIGITS;

/// One token of a DICT, as its first byte begins it (§4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    /// An operand, and whether a digit past [`DECIMAL_DIGITS`] that isn't 0
    /// was dropped from it: only a real's can be.
    Operand(Number, bool),
    /// A real whose nibbles don't write a number (Table 5).
    Unreadable,
    /// An operator's code, as [`Operator::code`](super::Operator::code) gives
    /// one: a byte from 0 to 21, or the escape and a second byte.
    Operator(u16),
    /// A byte the format reserves: 22 to 27, 31 and 255.
    Reserved(u8),
}

/// The token at `at` in `bytes`, and where the next begins; `None` where it
/// runs past their end, or `at` is at it.
///
/// It reads each byte once: a real is read to the byte whose nibble ends it,
/// whatever its nibbles before it are, so that what follows it is read where
/// it begins.
pub(crate) fn token(bytes: &[u8], at: usize) -> Option<(Token, usize)> {
    let b0 = *bytes.get(at)?;
    let byte = |i: usize| bytes.get(at.checked_add(i)?).copied();
    let integer = |value: i32| Token::Operand(Number::Integer(value), false);
    Some(match b0 {
        // An operator, but for the escape: Appendix H gives every byte to 21
        // a one-byte operator.
        0..=11 | 13..=21 => (Token::Operator(u16::from(b0)), at + 1),
        ESCAPE => {
            let b1 = byte(1)?;
            (Token::Operator(u16::from_be_bytes([ESCAPE, b1])), at + 2)
        }
        // Table 3: three bytes, a 16-bit integer.
        28 => {
            let value = i16::from_be_bytes([byte(1)?, byte(2)?]);
            (integer(i32::from(value)), at + 3)
        }
        // Table 3: five bytes, a 32-bit integer.
        29 => {
            let value = i32::from_be_bytes([byte(1)?, byte(2)?, byte(3)?, byte(4)?]);
            (integer(value), at + 5)
        }
        30 => real(bytes, at + 1)?,
        // Table 3: one byte, -107 to 107.
        32..=246 => (integer(i32::from(b0) - 139), at + 1),
        // Table 3: two bytes, 108 to 1131.
        247..=250 => {
            let value = (i32::from(b0) - 247) * 256 + i32::from(byte(1)?) + 108;
            (integer(value), at + 2)
        }
        // Table 3: two bytes, -1131 to -108.
        251..=254 => {
            let value = -(i32::from(b0) - 251) * 256 - i32::from(byte(1)?) - 108;
            (integer(value), at + 2)
        }
        22..=27 | 31 | 255 => (Token::Reserved(b0), at + 1),
    })
}

/// The most the written power of ten is counted to: past it, no point and no
/// digits dropped can bring the power within an `i32`, as a DICT of fewer
/// than 2^32 bytes has fewer than 2^33 nibbles.
const EXPONENT_CEILING: i64 = 1 << 40;

/// The real whose nibbles begin at `at`, after its first byte, 30, and where
/// the next token begins; `None` where no nibble ends it before the bytes do.
///
/// Table 5's nibbles are read as a number: a minus first, if any; digits,
/// with at most one point among them, or before or after them all; then at
/// most one exponent, `E` or `E−`, with at least one digit; and the end, `f`.
/// The other nibble of the byte the end is in pads the byte, and isn't read.
/// Anything else is [`Token::Unreadable`]. The significand keeps the first
/// [`DECIMAL_DIGITS`] significant digits and drops the rest, toward zero; the
/// power of ten is the written one, less the fraction's digits kept, plus the
/// whole part's digits dropped, summed in an `i64` and held to an `i32`.
fn real(bytes: &[u8], at: usize) -> Option<(Token, usize)> {
    let mut real = Real::default();
    let mut end = None;
    for (i, &byte) in bytes.get(at..)?.iter().enumerate() {
        if real.nibble(byte >> 4) || real.nibble(byte & 0x0F) {
            end = Some(at + i + 1);
            break;
        }
    }
    Some((real.token(), end?))
}

/// A real's nibbles as they're read.
#[derive(Default)]
struct Real {
    /// A nibble has been read.
    begun: bool,
    /// A minus came first.
    negative: bool,
    /// The significant digits kept.
    significand: u64,
    /// How many digits the significand holds, its leading zeros left out.
    digits: usize,
    /// The power of ten the digits read so far put the significand at.
    scale: i64,
    /// A digit has been read before the exponent.
    digit: bool,
    /// A point has been read.
    point: bool,
    /// An exponent has begun, and whether it's negative.
    exponent: Option<bool>,
    /// The exponent's digits, up to [`EXPONENT_CEILING`].
    power: i64,
    /// The exponent has a digit.
    power_digit: bool,
    /// A digit dropped wasn't 0.
    lossy: bool,
    /// The nibbles don't write a number.
    unreadable: bool,
}

impl Real {
    /// Reads `nibble`, and says whether it ends the real.
    fn nibble(&mut self, nibble: u8) -> bool {
        let first = !self.begun;
        self.begun = true;
        match nibble {
            0..=9 if self.exponent.is_some() => {
                self.power = (self.power * 10 + i64::from(nibble)).min(EXPONENT_CEILING);
                self.power_digit = true;
            }
            0..=9 => self.digit(nibble),
            0xA if self.point || self.exponent.is_some() => self.unreadable = true,
            0xA => self.point = true,
            0xB | 0xC if self.exponent.is_some() || !self.digit => self.unreadable = true,
            0xB => self.exponent = Some(false),
            0xC => self.exponent = Some(true),
            0xE if first => self.negative = true,
            0xF => return true,
            // 0xD, reserved, and a minus that isn't first.
            _ => self.unreadable = true,
        }
        false
    }

    /// Reads a digit before the exponent.
    fn digit(&mut self, digit: u8) {
        self.digit = true;
        if self.significand == 0 && digit == 0 {
            // A leading zero: it only places a fraction's digits.
            if self.point {
                self.scale -= 1;
            }
        } else if self.digits < DECIMAL_DIGITS {
            self.significand = self.significand * 10 + u64::from(digit);
            self.digits += 1;
            if self.point {
                self.scale -= 1;
            }
        } else {
            // Past the digits kept: a whole part's digit still counts a power
            // of ten, and a fraction's is below the last kept.
            if !self.point {
                self.scale += 1;
            }
            self.lossy |= digit != 0;
        }
    }

    /// The token the nibbles read make.
    fn token(&self) -> Token {
        if self.unreadable || !self.digit || (self.exponent.is_some() && !self.power_digit) {
            return Token::Unreadable;
        }
        let power = match self.exponent {
            Some(true) => -self.power,
            _ => self.power,
        };
        match i32::try_from(self.scale + power) {
            Ok(exponent) => {
                let decimal = Decimal::new(self.negative, self.significand, exponent);
                Token::Operand(Number::Real(decimal), self.lossy)
            }
            Err(_) => Token::Unreadable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::Number::Integer;

    /// The one token `bytes` hold, whole.
    fn one(bytes: &[u8]) -> Token {
        let (token, next) = token(bytes, 0).unwrap();
        assert_eq!(next, bytes.len(), "{bytes:x?}");
        token
    }

    fn decimal(negative: bool, significand: u64, exponent: i32) -> Token {
        Token::Operand(
            Number::Real(Decimal::new(negative, significand, exponent)),
            false,
        )
    }

    /// Table 4's nine examples, exactly.
    #[test]
    fn table_4s_integers() {
        let examples: [(i32, &[u8]); 9] = [
            (0, &[0x8b]),
            (100, &[0xef]),
            (-100, &[0x27]),
            (1000, &[0xfa, 0x7c]),
            (-1000, &[0xfe, 0x7c]),
            (10000, &[0x1c, 0x27, 0x10]),
            (-10000, &[0x1c, 0xd8, 0xf0]),
            (100_000, &[0x1d, 0x00, 0x01, 0x86, 0xa0]),
            (-100_000, &[0x1d, 0xff, 0xfe, 0x79, 0x60]),
        ];
        for (value, bytes) in examples {
            assert_eq!(one(bytes), Token::Operand(Integer(value), false), "{value}");
        }
    }

    /// Each of Table 3's forms at both ends of its range.
    #[test]
    fn every_integer_form_at_its_ends() {
        let ends: [(i32, &[u8]); 10] = [
            (-107, &[32]),
            (107, &[246]),
            (108, &[247, 0]),
            (1131, &[250, 255]),
            (-108, &[251, 0]),
            (-1131, &[254, 255]),
            (-32768, &[28, 0x80, 0]),
            (32767, &[28, 0x7f, 0xff]),
            (i32::MIN, &[29, 0x80, 0, 0, 0]),
            (i32::MAX, &[29, 0x7f, 0xff, 0xff, 0xff]),
        ];
        for (value, bytes) in ends {
            assert_eq!(one(bytes), Token::Operand(Integer(value), false), "{value}");
        }
    }

    /// Table 5's two examples, exactly: −2.25 is 225 × 10^−2, and
    /// 0.140541E−3 is 140541 × 10^−9.
    #[test]
    fn table_5s_reals() {
        assert_eq!(one(&[0x1e, 0xe2, 0xa2, 0x5f]), decimal(true, 225, -2));
        assert_eq!(
            one(&[0x1e, 0x0a, 0x14, 0x05, 0x41, 0xc3, 0xff]),
            decimal(false, 140_541, -9)
        );
    }

    /// A real's nibbles, as the tests write them: `.` a point, `E` and `e` an
    /// exponent and a negative one, `-` a minus, `d` the reserved nibble,
    /// then the end and a pad.
    fn nibbles(text: &str) -> std::vec::Vec<u8> {
        let mut nibbles: std::vec::Vec<u8> = (text.bytes())
            .map(|c| match c {
                b'0'..=b'9' => c - b'0',
                b'.' => 0xA,
                b'E' => 0xB,
                b'e' => 0xC,
                b'd' => 0xD,
                b'-' => 0xE,
                _ => panic!("{c}"),
            })
            .collect();
        nibbles.extend([0xF, 0xF]);
        let mut bytes = std::vec![30];
        bytes.extend(
            nibbles
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[high, low]| high << 4 | low),
        );
        bytes
    }

    fn read(text: &str) -> Token {
        let bytes = nibbles(text);
        // The pad nibble may be the end's second, a byte of its own past it.
        let (token, next) = token(&bytes, 0).unwrap();
        assert!(next == bytes.len() || next == bytes.len() - 1, "{text}");
        token
    }

    #[test]
    fn a_point_needs_no_digit_on_one_side() {
        assert_eq!(read(".5"), decimal(false, 5, -1));
        assert_eq!(read("5."), decimal(false, 5, 0));
        assert_eq!(read("-.5"), decimal(true, 5, -1));
        assert_eq!(read("0.05"), decimal(false, 5, -2));
        assert_eq!(read("000120"), decimal(false, 12, 1));
        assert_eq!(read("1.5E25"), decimal(false, 15, 24));
        assert_eq!(read("2.5e3"), decimal(false, 25, -4));
        assert_eq!(read("-0"), decimal(false, 0, 0));
        assert_eq!(read("0e99"), decimal(false, 0, 0));
    }

    #[test]
    fn nibbles_that_write_no_number_are_unreadable() {
        for text in [
            "", "-", ".", "E5", "1E", "1e", "1.2.3", "1E2E3", "1E2e3", "1E-2", "5-", "--5", "1d",
            "1E2.5", "-.", ".E1",
        ] {
            assert_eq!(read(text), Token::Unreadable, "{text:?}");
        }
    }

    /// The real is read to the byte its end is in, whatever is wrong before
    /// it, and the pad beside the end isn't read.
    #[test]
    fn a_real_ends_at_the_byte_its_end_is_in() {
        let bytes = [30, 0xd1, 0x2f, 0x8b];
        assert_eq!(token(&bytes, 0), Some((Token::Unreadable, 3)));
        assert_eq!(token(&[30, 0x1f, 0x8b], 0), Some((decimal(false, 1, 0), 2)));
        assert_eq!(token(&[30, 0xf3, 0x8b], 0), Some((Token::Unreadable, 2)));
        // No end before the bytes', and nothing after the 30.
        assert_eq!(token(&[30, 0x12, 0x34], 0), None);
        assert_eq!(token(&[30], 0), None);
    }

    /// A 20-digit real keeps 19 and drops the last, toward zero; zeros past
    /// 19 only move the point.
    #[test]
    fn a_real_keeps_19_digits() {
        assert_eq!(
            read("12345678901234567891"),
            Token::Operand(
                Number::Real(Decimal::new(false, 1_234_567_890_123_456_789, 1)),
                true
            )
        );
        assert_eq!(
            read("0.12345678901234567899"),
            Token::Operand(
                Number::Real(Decimal::new(false, 1_234_567_890_123_456_789, -19)),
                true
            )
        );
        assert_eq!(
            read("1234567890123456789"),
            decimal(false, 1_234_567_890_123_456_789, 0)
        );
        assert_eq!(read("100000000000000000000000"), decimal(false, 1, 23));
        assert_eq!(read("0.0000000000000000000000001"), decimal(false, 1, -25));
    }

    /// The power of ten is held to an `i32`, after the point's place and the
    /// digits dropped: 1E2147483647 is read, and 1E2147483648 isn't.
    #[test]
    fn a_power_of_ten_past_an_i32_is_unreadable() {
        assert_eq!(read("1E2147483647"), decimal(false, 1, i32::MAX));
        assert_eq!(read("1E2147483648"), Token::Unreadable);
        assert_eq!(read("1.5E2147483648"), decimal(false, 15, i32::MAX));
        assert_eq!(read("1e2147483648"), decimal(false, 1, i32::MIN));
        assert_eq!(read("1e2147483649"), Token::Unreadable);
        assert_eq!(read("0.1e2147483648"), Token::Unreadable);
        assert_eq!(read("1E99999999999999999999999"), Token::Unreadable);
    }

    #[test]
    fn operators_are_one_byte_or_the_escape_and_one() {
        for byte in (0..=21).filter(|&byte| byte != 12) {
            assert_eq!(one(&[byte]), Token::Operator(u16::from(byte)));
        }
        assert_eq!(one(&[12, 9]), Token::Operator(0x0C09));
        assert_eq!(one(&[12, 255]), Token::Operator(0x0CFF));
        assert_eq!(token(&[12], 0), None);
    }

    #[test]
    fn the_reserved_bytes_are_their_own_tokens() {
        for byte in [22, 23, 24, 25, 26, 27, 31, 255] {
            assert_eq!(one(&[byte]), Token::Reserved(byte));
        }
    }

    #[test]
    fn a_token_cut_by_the_end_is_none() {
        for bytes in [&[28, 1][..], &[29, 1, 2, 3], &[247], &[254], &[12], &[]] {
            assert_eq!(token(bytes, 0), None, "{bytes:?}");
        }
        assert_eq!(token(&[139], 1), None);
        assert_eq!(token(&[139], usize::MAX), None);
    }
}
