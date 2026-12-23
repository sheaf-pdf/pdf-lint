//! A real number a DICT writes (Technical Note #5176, §4, Table 5), kept as
//! the exact decimal its nibbles give.

use core::fmt;

/// A real number a DICT writes (§4, Table 5), as the exact decimal its nibbles
/// give: a sign, a significand and a power of ten, the value ±significand ×
/// 10^exponent.
///
/// A real's nibbles are decimal digits, which an `f64` holds only as the
/// nearest binary fraction: 0.039625 isn't one. A `Decimal` keeps the digits,
/// so that a writer can write a real back as the font wrote it, and a reader
/// that rounds it a way of its own, to a fixed-point number say, rounds the
/// digits and not an `f64` already rounded. [`Decimal::to_f64`] gives the
/// nearest `f64`, and `Display` writes the digits as the Technical Note prints
/// a real.
///
/// It's normalized when it's made ([`Decimal::new`]): its significand's
/// trailing zeros are moved into its exponent, and zero has no sign and the
/// exponent 0, so that two `Decimal`s of one value are equal and hash alike.
///
/// ```
/// use cff_font::dict::Decimal;
///
/// // Table 5's second example, 0.140541E−3: 140541 × 10^−9.
/// let real = Decimal::new(false, 140_541, -9);
/// assert_eq!(real.to_string(), "0.000140541");
/// assert_eq!(real.to_f64(), 0.140541E-3);
///
/// // 2.50 and 2.5 are one value, 25 × 10^−1.
/// let written = Decimal::new(true, 250, -2);
/// assert_eq!(written, Decimal::new(true, 25, -1));
/// assert_eq!((written.significand(), written.exponent()), (25, -1));
/// assert_eq!(written.to_string(), "-2.5");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Decimal {
    /// Whether the value is below zero; never for zero.
    negative: bool,
    /// The value's digits, with no trailing zero but where the exponent is
    /// `i32::MAX`; 0 for zero.
    significand: u64,
    /// The power of ten the significand is multiplied by; 0 for zero.
    exponent: i32,
}

impl Decimal {
    /// The decimal ±`significand` × 10^`exponent`, below zero where
    /// `negative` and the significand isn't 0, normalized: the significand's
    /// trailing zeros are moved into the exponent, as far as `i32::MAX`, and
    /// zero is made unsigned, with the exponent 0. Any sign, significand and
    /// exponent make a decimal, the one of their value.
    #[must_use]
    pub const fn new(negative: bool, significand: u64, exponent: i32) -> Decimal {
        if significand == 0 {
            return Decimal {
                negative: false,
                significand: 0,
                exponent: 0,
            };
        }
        let (mut significand, mut exponent) = (significand, exponent);
        // At most 19 turns: a u64 below 10^20 has at most 19 trailing zeros.
        while significand % 10 == 0 && exponent < i32::MAX {
            significand /= 10;
            exponent += 1;
        }
        Decimal {
            negative,
            significand,
            exponent,
        }
    }

    /// Whether the decimal is below zero.
    #[must_use]
    pub const fn is_negative(self) -> bool {
        self.negative
    }

    /// The decimal's significand: its digits, with no trailing zero (but
    /// where its exponent is `i32::MAX`), and 0 for zero.
    #[must_use]
    pub const fn significand(self) -> u64 {
        self.significand
    }

    /// The power of ten the significand is multiplied by, 0 for zero.
    #[must_use]
    pub const fn exponent(self) -> i32 {
        self.exponent
    }

    /// The `f64` nearest the decimal, a tie to the even one, as `core`'s own
    /// parse of its digits gives it: infinity where it rounds past
    /// `f64::MAX`, and zero where it rounds below the least `f64` above zero,
    /// each with the decimal's sign.
    #[must_use]
    pub fn to_f64(self) -> f64 {
        let mut text = Text::new();
        let magnitude = match text.scientific(self) {
            Ok(()) => text.as_str().parse::<f64>().unwrap_or(f64::NAN),
            // Not reached: `Text` holds the longest form.
            Err(fmt::Error) => f64::NAN,
        };
        if self.negative { -magnitude } else { magnitude }
    }
}

/// The zeros a plain form may add to a decimal's digits, after them or
/// between the point and them; a decimal that needs more is written in Table
/// 5's E form.
const PLAIN_ZEROS: i64 = 20;

/// The most bytes [`Text`] holds, a decimal's longest text without its sign:
/// `0.`, 20 zeros and 20 digits, the most a `u64` has.
const TEXT: usize = 42;

/// Writes the decimal exactly: plainly where that adds no more than 20 zeros
/// to its digits, after them or between the point and them (`2`, `1500`,
/// `-2.25`, `0.039625`), and otherwise in Table 5's E form, its first digit,
/// a point and the rest where there are any, `E` and the power of ten
/// (`1E21`, `1.5E25`, `-1.23E-28`). So no decimal's text, its sign included
/// and no width asked for, is longer than 43 bytes, and its text parsed as an
/// `f64` is [`Decimal::to_f64`].
///
/// The formatter's width, fill, alignment and its `+` and `0` flags apply as
/// to an integer; a precision doesn't, as the decimal is written whole.
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = Text::new();
        text.decimal(*self)?;
        f.pad_integral(!self.negative, "", text.as_str())
    }
}

/// A decimal's text as it's made, ASCII, its sign apart: at most [`TEXT`]
/// bytes, a write past which is an error.
struct Text {
    bytes: [u8; TEXT],
    len: usize,
}

impl Text {
    const fn new() -> Text {
        Text {
            bytes: [0; TEXT],
            len: 0,
        }
    }

    /// What's written: ASCII alone, so never `""` but where nothing is.
    fn as_str(&self) -> &str {
        let written = self.bytes.get(..self.len).unwrap_or_default();
        core::str::from_utf8(written).unwrap_or_default()
    }

    /// Appends `bytes`, or errs without a change where they don't fit.
    fn push(&mut self, bytes: &[u8]) -> fmt::Result {
        let end = self.len.checked_add(bytes.len()).ok_or(fmt::Error)?;
        let slot = self.bytes.get_mut(self.len..end).ok_or(fmt::Error)?;
        slot.copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }

    /// Appends `count` zeros.
    fn zeros(&mut self, count: i64) -> fmt::Result {
        for _ in 0..count {
            self.push(b"0")?;
        }
        Ok(())
    }

    /// Appends `n` in decimal, after a `-` where it's below zero.
    fn integer(&mut self, n: i64) -> fmt::Result {
        if n < 0 {
            self.push(b"-")?;
        }
        let mut buffer = [0; 20];
        self.push(digits(n.unsigned_abs(), &mut buffer))
    }

    /// Appends the digits of `decimal`'s significand, `E` and its exponent,
    /// a text `core` parses it from: at most 32 bytes.
    fn scientific(&mut self, decimal: Decimal) -> fmt::Result {
        let mut buffer = [0; 20];
        self.push(digits(decimal.significand, &mut buffer))?;
        self.push(b"E")?;
        self.integer(i64::from(decimal.exponent))
    }

    /// Appends `decimal` as `Display` writes it, its sign apart.
    fn decimal(&mut self, decimal: Decimal) -> fmt::Result {
        let mut buffer = [0; 20];
        let significand = digits(decimal.significand, &mut buffer);
        // 1 to 20: a u64 has no more digits.
        let count = significand.len() as i64;
        let exponent = i64::from(decimal.exponent);
        if (0..=PLAIN_ZEROS).contains(&exponent) {
            // An integer: the digits and the exponent's zeros after them.
            self.push(significand)?;
            self.zeros(exponent)
        } else if exponent < 0 && -exponent < count {
            // The point among the digits, as many after it as the exponent
            // says.
            let point = (count + exponent) as usize;
            let (whole, fraction) = significand.split_at_checked(point).ok_or(fmt::Error)?;
            self.push(whole)?;
            self.push(b".")?;
            self.push(fraction)
        } else if exponent < 0 && -exponent - count <= PLAIN_ZEROS {
            // Below 1: the point, then zeros up to the digits.
            self.push(b"0.")?;
            self.zeros(-exponent - count)?;
            self.push(significand)
        } else {
            // Table 5's E form: the first digit, then the rest after a point,
            // where there are any. Only a significand whose exponent is
            // i32::MAX has trailing zeros, which the E form's exponent counts.
            let (first, rest) = significand.split_at_checked(1).ok_or(fmt::Error)?;
            let end = (rest.iter())
                .rposition(|&digit| digit != b'0')
                .map_or(0, |last| last + 1);
            self.push(first)?;
            if let Some(rest @ [_, ..]) = rest.get(..end) {
                self.push(b".")?;
                self.push(rest)?;
            }
            self.push(b"E")?;
            self.integer(exponent + count - 1)
        }
    }
}

/// `n`'s decimal digits, written into the end of `buffer`: `0` for zero.
fn digits(mut n: u64, buffer: &mut [u8; 20]) -> &[u8] {
    let mut start = buffer.len();
    for slot in buffer.iter_mut().rev() {
        // A digit, below 10.
        *slot = b'0' + (n % 10) as u8;
        n /= 10;
        start -= 1;
        if n == 0 {
            break;
        }
    }
    &buffer[start..]
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::ToString;

    use super::*;

    /// A plain generator: what's drawn only has to vary, and a seed gives the
    /// same draws each run.
    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn new_moves_trailing_zeros_to_the_exponent_and_makes_zero_unsigned() {
        let one = Decimal::new(false, 1000, -3);
        assert_eq!(one, Decimal::new(false, 1, 0));
        assert_eq!(
            (one.is_negative(), one.significand(), one.exponent()),
            (false, 1, 0)
        );
        let written = Decimal::new(true, 1500, 5);
        assert_eq!(
            (
                written.is_negative(),
                written.significand(),
                written.exponent()
            ),
            (true, 15, 7)
        );
        // 10^19, the most trailing zeros a u64 holds.
        let most = Decimal::new(false, 10_000_000_000_000_000_000, -19);
        assert_eq!((most.significand(), most.exponent()), (1, 0));
        assert_eq!(most, Decimal::new(false, 1, 0));

        // Zero, with any sign and exponent, is zero: unsigned, exponent 0.
        let zero = Decimal::new(false, 0, 0);
        assert_eq!(
            (zero.is_negative(), zero.significand(), zero.exponent()),
            (false, 0, 0)
        );
        for negative in [false, true] {
            for exponent in [i32::MIN, -7, -1, 0, 1, 7, i32::MAX] {
                assert_eq!(Decimal::new(negative, 0, exponent), zero, "{exponent}");
            }
        }

        // The exponent stops at i32::MAX, and the zeros it can't take stay.
        let top = Decimal::new(false, 100, i32::MAX - 1);
        assert_eq!((top.significand(), top.exponent()), (10, i32::MAX));
        assert_eq!(top, Decimal::new(false, 10, i32::MAX));
        assert_ne!(top, Decimal::new(false, 1, i32::MAX));

        // A sign or a digit apart is another value.
        assert_ne!(Decimal::new(true, 25, -1), Decimal::new(false, 25, -1));
        assert_ne!(Decimal::new(false, 25, -1), Decimal::new(false, 26, -1));
        assert_ne!(Decimal::new(false, 25, -1), Decimal::new(false, 25, -2));

        // Made in a constant.
        const SIX_HUNDREDTHS: Decimal = Decimal::new(false, 600, -4);
        assert_eq!(
            (SIX_HUNDREDTHS.significand(), SIX_HUNDREDTHS.exponent()),
            (6, -2)
        );
    }

    #[test]
    fn display_writes_the_tables_reals_as_printed() {
        // Tables 9 and 23's three, and §4's two examples, −2.25 and
        // 0.140541E−3.
        let written = [
            (Decimal::new(false, 1, -3), "0.001"),
            (Decimal::new(false, 39625, -6), "0.039625"),
            (Decimal::new(false, 6, -2), "0.06"),
            (Decimal::new(true, 225, -2), "-2.25"),
            (Decimal::new(false, 140_541, -9), "0.000140541"),
        ];
        for (decimal, text) in written {
            assert_eq!(decimal.to_string(), text, "{decimal:?}");
        }
    }

    #[test]
    fn display_writes_an_integral_real_as_an_integer() {
        let written = [
            (Decimal::new(false, 2, 0), "2"),
            (Decimal::new(true, 2, 0), "-2"),
            (Decimal::new(false, 20, -1), "2"),
            (Decimal::new(false, 15, 2), "1500"),
            (Decimal::new(true, 0, 9), "0"),
            (Decimal::new(false, 0, 0), "0"),
        ];
        for (decimal, text) in written {
            assert_eq!(decimal.to_string(), text, "{decimal:?}");
        }
    }

    #[test]
    fn display_writes_the_e_form_past_20_zeros() {
        let written = [
            // 20 zeros after the digits, then 21.
            (Decimal::new(false, 1, 20), "100000000000000000000"),
            (Decimal::new(false, 1, 21), "1E21"),
            (Decimal::new(false, 15, 24), "1.5E25"),
            // 20 zeros between the point and the digits, then 21.
            (Decimal::new(false, 1, -21), "0.000000000000000000001"),
            (Decimal::new(false, 1, -22), "1E-22"),
            (Decimal::new(true, 123, -30), "-1.23E-28"),
            (Decimal::new(false, 12, -22), "0.0000000000000000000012"),
            (Decimal::new(false, 12, -23), "1.2E-22"),
        ];
        for (decimal, text) in written {
            assert_eq!(decimal.to_string(), text, "{decimal:?}");
        }
    }

    /// A real below 1 whose digits are as many as its places after the
    /// point is written with a 0 before the point, as one of fewer is.
    #[test]
    fn display_writes_a_zero_before_a_point_its_digits_follow() {
        let written = [
            (Decimal::new(false, 5, -1), "0.5"),
            (Decimal::new(true, 75, -2), "-0.75"),
            (Decimal::new(false, 125, -3), "0.125"),
            (Decimal::new(false, 125, -4), "0.0125"),
            (Decimal::new(false, 125, -2), "1.25"),
        ];
        for (decimal, text) in written {
            assert_eq!(decimal.to_string(), text, "{decimal:?}");
        }
    }

    #[test]
    fn display_writes_the_ends_within_43_bytes() {
        let written = [
            (Decimal::new(false, u64::MAX, 0), "18446744073709551615"),
            (
                Decimal::new(false, u64::MAX, 20),
                "1844674407370955161500000000000000000000",
            ),
            (
                Decimal::new(true, u64::MAX, -40),
                "-0.0000000000000000000018446744073709551615",
            ),
            (
                Decimal::new(true, u64::MAX, -41),
                "-1.8446744073709551615E-22",
            ),
            (
                Decimal::new(false, u64::MAX, i32::MAX),
                "1.8446744073709551615E2147483666",
            ),
            (
                Decimal::new(true, u64::MAX, i32::MIN),
                "-1.8446744073709551615E-2147483629",
            ),
            (Decimal::new(false, 1, i32::MIN), "1E-2147483648"),
            (Decimal::new(false, 1, i32::MAX), "1E2147483647"),
            // The zero i32::MAX can't take is the E form's.
            (Decimal::new(false, 10, i32::MAX), "1E2147483648"),
            (Decimal::new(true, 120, i32::MAX - 1), "-1.2E2147483648"),
        ];
        for (decimal, text) in written {
            assert_eq!(decimal.to_string(), text, "{decimal:?}");
        }
        // The longest, 43 bytes: 20 digits below 1 by 20 zeros, and a sign.
        let longest = Decimal::new(true, u64::MAX, -40).to_string();
        assert_eq!(longest.len(), 43);
        assert_eq!(longest.len(), TEXT + 1);
        for negative in [false, true] {
            for significand in [1, 9, 11, u64::MAX / 10, u64::MAX - 4, u64::MAX] {
                for exponent in [i32::MIN, -41, -40, -21, -1, 0, 1, 20, 21, i32::MAX] {
                    let decimal = Decimal::new(negative, significand, exponent);
                    let text = decimal.to_string();
                    assert!(text.len() <= 43, "{decimal:?}: {text}");
                    assert_eq!(
                        text.parse::<f64>().map(f64::to_bits),
                        Ok(decimal.to_f64().to_bits())
                    );
                }
            }
        }
    }

    #[test]
    fn display_takes_the_formatters_width_and_sign_not_its_precision() {
        let real = Decimal::new(true, 225, -2);
        assert_eq!(format!("{real:>8}"), "   -2.25");
        assert_eq!(format!("{real:<8}|"), "-2.25   |");
        assert_eq!(format!("{real:08}"), "-0002.25");
        assert_eq!(format!("{real:.1}"), "-2.25");
        assert_eq!(format!("{:+}", Decimal::new(false, 6, -2)), "+0.06");
    }

    /// 10^`n` as an `f64`, by multiplying 1 by 10 `n` times: exact up to
    /// 10^22, as each product is an `f64`.
    fn power_of_ten(n: u32) -> f64 {
        assert!(n <= 22);
        (0..n).fold(1.0, |power, _| power * 10.0)
    }

    /// The `f64` nearest ±`significand` × 10^`exponent` by IEEE's one
    /// rounding: a product or quotient of two `f64`s each exact, as the
    /// significand is below 2^53 and the power at most 10^22.
    fn by_arithmetic(negative: bool, significand: u64, exponent: i32) -> f64 {
        assert!(significand < 1 << 53 && (-22..=22).contains(&exponent));
        // Below 2^53: an f64 holds it exactly.
        let significand = significand as f64;
        let power = power_of_ten(exponent.unsigned_abs());
        let magnitude = match exponent < 0 {
            true => significand / power,
            false => significand * power,
        };
        if negative { -magnitude } else { magnitude }
    }

    #[test]
    fn to_f64_is_the_one_ieee_rounding_of_the_exact_product() {
        let mut state = 0x0cff_dec1_3a15_0004_u64;
        for draw in 0..20_000 {
            let bits = xorshift(&mut state);
            // A significand of any length up to 53 bits, so short ones too.
            let significand = xorshift(&mut state) >> (11 + bits % 53);
            let exponent = ((bits >> 8) % 45) as i32 - 22;
            let negative = bits & 0x80 != 0;
            let decimal = Decimal::new(negative, significand, exponent);
            let expected = by_arithmetic(negative && significand != 0, significand, exponent);
            assert_eq!(
                decimal.to_f64().to_bits(),
                expected.to_bits(),
                "draw {draw}: {decimal:?}"
            );
        }
        // The ends: the largest significand, the largest powers, and one.
        let largest = (1 << 53) - 1;
        for (significand, exponent) in [
            (largest, 0),
            (largest, 22),
            (largest, -22),
            (1, 22),
            (1, -22),
        ] {
            for negative in [false, true] {
                let decimal = Decimal::new(negative, significand, exponent);
                let expected = by_arithmetic(negative, significand, exponent);
                assert_eq!(
                    decimal.to_f64().to_bits(),
                    expected.to_bits(),
                    "{decimal:?}"
                );
            }
        }
    }

    #[test]
    fn to_f64_gives_the_tables_reals_and_the_notes_examples() {
        let values = [
            (Decimal::new(false, 1, -3), 0.001),
            (Decimal::new(false, 39625, -6), 0.039625),
            (Decimal::new(false, 6, -2), 0.06),
            (Decimal::new(true, 225, -2), -2.25),
            (Decimal::new(false, 140_541, -9), 0.140541E-3),
            (Decimal::new(false, 2, 0), 2.0),
        ];
        for (decimal, value) in values {
            assert_eq!(
                decimal.to_f64().to_bits(),
                f64::to_bits(value),
                "{decimal:?}"
            );
        }
    }

    #[test]
    fn to_f64_past_an_f64s_range_is_infinity_or_zero() {
        // The largest and least f64s, and just past each.
        let largest = Decimal::new(false, 17_976_931_348_623_157, 292);
        assert_eq!(largest.to_f64(), f64::MAX);
        assert_eq!(Decimal::new(false, 18, 307).to_f64(), f64::INFINITY);
        let least = Decimal::new(false, 5, -324);
        assert_eq!(least.to_f64(), f64::from_bits(1));
        assert_eq!(Decimal::new(false, 2, -324).to_f64().to_bits(), 0);

        for significand in [1, u64::MAX] {
            for exponent in [400, i32::MAX] {
                assert_eq!(
                    Decimal::new(false, significand, exponent).to_f64(),
                    f64::INFINITY
                );
                assert_eq!(
                    Decimal::new(true, significand, exponent).to_f64(),
                    f64::NEG_INFINITY
                );
            }
            for exponent in [-400, i32::MIN] {
                let positive = Decimal::new(false, significand, exponent).to_f64();
                assert_eq!(positive.to_bits(), 0.0_f64.to_bits());
                let negative = Decimal::new(true, significand, exponent).to_f64();
                assert_eq!(negative.to_bits(), (-0.0_f64).to_bits());
            }
        }
        assert_eq!(Decimal::new(true, 0, i32::MAX).to_f64().to_bits(), 0);
    }
}
