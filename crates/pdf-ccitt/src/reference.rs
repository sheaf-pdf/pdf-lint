//! A second Group 4 coder, slow on purpose and written apart from the
//! crate's own, straight from T.6 (2.2.2 to 2.2.5, and T.4's 4.2.1.3 for
//! the definitions T.6 gives as a figure): rows of pixels as `bool`s, black
//! `true`; a0, a1, a2, b1 and b2 each found by its definition, by a scan of
//! the pixels from the row's start; each code word found by a scan of
//! `codes`' rows and put a bit at a time. It shares nothing with the
//! crate's coder but the code list, which two witnesses hold, so that the
//! two agreeing byte for byte is evidence for each.
//!
//! Each element found scans the row again, and a row is a `bool` a pixel:
//! it's for rows of a few hundred thousand pixels at most.

use alloc::vec::Vec;

use crate::codes::{self, Mode};

/// The color of `row`'s pixel at `at`, black `true`. Before the first
/// pixel, where a0 starts, it's white (T.6, 2.2.5.1).
fn color(row: &[bool], at: i64) -> bool {
    at >= 0 && row[at as usize]
}

/// Whether the pixel of `row` at `at` is a changing element: its color
/// isn't the color of the one before it (T.6, 2.2.2).
fn changes_at(row: &[bool], at: usize) -> bool {
    row[at] != color(row, at as i64 - 1)
}

/// The first changing element of `row` to the right of `after`, of the
/// color `colored` where it's given, found by a scan from the row's start.
/// Where there's none, the imaginary changing element just after the last
/// pixel, the row's width (T.6, 2.2.5.2).
fn first_change(row: &[bool], after: i64, colored: Option<bool>) -> usize {
    (0..row.len())
        .find(|&at| {
            at as i64 > after && changes_at(row, at) && colored.is_none_or(|c| row[at] == c)
        })
        .unwrap_or(row.len())
}

/// Puts a code word's digits, as `codes` has them, a bit at a time.
fn put(digits: &[u8], bits: &mut Vec<bool>) {
    bits.extend(digits.iter().map(|&digit| digit == b'1'));
}

/// The row of `table` whose run is `run`, by a scan of its rows.
fn row_of(table: &[(u16, &'static [u8])], run: u64) -> Option<&'static [u8]> {
    (table.iter())
        .find(|&&(each, _)| u64::from(each) == run)
        .map(|&(_, digits)| digits)
}

/// The make-up code whose run is the longest not longer than `left`, of
/// the color's own make-up codes and those both colors share, by a scan of
/// their rows: its run and its digits.
fn make_up(left: u64, white: bool) -> (u64, &'static [u8]) {
    let own = if white {
        codes::WHITE_MAKE_UP
    } else {
        codes::BLACK_MAKE_UP
    };
    (own.iter().chain(codes::SHARED_MAKE_UP))
        .filter(|&&(run, _)| u64::from(run) <= left)
        .max_by_key(|&&(run, _)| run)
        .map(|&(run, digits)| (u64::from(run), digits))
        .expect("a make-up code for a run of 64 or more")
}

/// Puts the code words of a run of `len` pixels, white or black, as T.6's
/// 2.2.4 (step 2, iii) has them: a run of 0 to 63 by its terminating code;
/// 64 to 2623 by the make-up code nearest it and not longer, then the
/// terminating code of what's left; 2624 or more by the make-up code of
/// 2560, again while 2560 or more is left, then what's left as above.
pub(crate) fn run(len: u32, white: bool, bits: &mut Vec<bool>) {
    let terminating = if white {
        codes::WHITE_TERMINATING
    } else {
        codes::BLACK_TERMINATING
    };
    let mut left = u64::from(len);
    if left >= 2624 {
        let of_2560 = row_of(codes::SHARED_MAKE_UP, 2560).expect("the code of 2560");
        put(of_2560, bits);
        left -= 2560;
        while left >= 2560 {
            put(of_2560, bits);
            left -= 2560;
        }
    }
    if left >= 64 {
        let (made_up, digits) = make_up(left, white);
        put(digits, bits);
        left -= made_up;
    }
    put(row_of(terminating, left).expect("a terminating code"), bits);
}

/// Puts the code word of `mode`, by a scan of the mode codes' rows (T.6,
/// Table 1).
pub(crate) fn mode(mode: Mode, bits: &mut Vec<bool>) {
    let (_, digits) = (codes::MODES.iter())
        .find(|&&(each, _)| each == mode)
        .expect("a mode in Table 1");
    put(digits, bits);
}

/// Codes `coding` against `reference`, the row above it and as wide, by
/// T.6's coding procedure (2.2.4), until the imaginary changing element
/// after the last pixel has been coded, as a1 or as a2 (2.2.5.2).
pub(crate) fn row(reference: &[bool], coding: &[bool], bits: &mut Vec<bool>) {
    assert_eq!(reference.len(), coding.len(), "rows of two widths");
    let width = coding.len();
    // a0 starts just before the first pixel (2.2.5.1).
    let mut a0: i64 = -1;
    while a0 != width as i64 {
        let a0_white = !color(coding, a0);
        // a1, the next changing element right of a0 on the coding row; b1,
        // the first on the row above right of a0 and of the other color;
        // b2, the next on the row above right of b1 (T.4, 4.2.1.3.1).
        let a1 = first_change(coding, a0, None);
        let b1 = first_change(reference, a0, Some(a0_white));
        let b2 = first_change(reference, b1 as i64, None);
        if b2 < a1 {
            // Step 1: pass mode, b2 left of a1 (2.2.3.1); a0 goes to the
            // pixel under b2.
            mode(Mode::Pass, bits);
            a0 = b2 as i64;
        } else if a1.abs_diff(b1) <= 3 {
            // Step 2, ii: vertical mode, a1 relative to b1; a0 goes to a1.
            let a1b1 = i8::try_from(a1 as i64 - b1 as i64).expect("within 3");
            mode(Mode::Vertical(a1b1), bits);
            a0 = a1 as i64;
        } else {
            // Step 2, iii: horizontal mode, the runs a0a1 and a1a2, the
            // first of a0's color; a0 goes to a2.
            let a2 = first_change(coding, a1 as i64, None);
            let mut a0a1 = a1 as i64 - a0;
            if a0 < 0 {
                // The first run on a row is a0a1 - 1 (2.2.5.1).
                a0a1 -= 1;
            }
            let a1a2 = a2 - a1;
            mode(Mode::Horizontal, bits);
            run(u32::try_from(a0a1).expect("a run"), a0_white, bits);
            run(u32::try_from(a1a2).expect("a run"), !a0_white, bits);
            a0 = a2 as i64;
        }
    }
}

/// The bits of `bits` as bytes, the first the high bit of the first byte,
/// the last byte begun filled with zeros (T.6, 2.4.1.2).
pub(crate) fn bytes(bits: &[bool]) -> Vec<u8> {
    (bits.chunks(8))
        .map(|byte| {
            (0..8).fold(0, |b, i| {
                b << 1 | u8::from(byte.get(i).copied().unwrap_or(false))
            })
        })
        .collect()
}

/// A page of `rows`, each `width` pixels: each row coded against the one
/// above it, the first against an imaginary white row (T.6, 2.2.1); then,
/// where `end_of_block` is true, the end-of-facsimile block, T.4's EOL
/// code twice (2.4.1.1); then zeros to a whole byte (2.4.1.2).
pub(crate) fn page(width: usize, rows: &[&[bool]], end_of_block: bool) -> Vec<u8> {
    let white = alloc::vec![false; width];
    let mut bits = Vec::new();
    let mut above: &[bool] = &white;
    for &coding in rows {
        row(above, coding, &mut bits);
        above = coding;
    }
    if end_of_block {
        put(codes::END_OF_LINE, &mut bits);
        put(codes::END_OF_LINE, &mut bits);
    }
    bytes(&bits)
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;

    /// `bits` as the digits a table prints.
    fn digits(bits: &[bool]) -> Vec<u8> {
        bits.iter()
            .map(|&bit| if bit { b'1' } else { b'0' })
            .collect()
    }

    /// The row of `pattern`, `#` black and `.` white.
    fn pixels(pattern: &str) -> Vec<bool> {
        pattern.bytes().map(|pixel| pixel == b'#').collect()
    }

    /// A run's code words, by the clause's three ranges: a terminating code
    /// alone; the make-up code nearest and not longer, then the rest; 2560
    /// again while 2560 or more is left, from 2624.
    #[test]
    fn a_run_is_its_make_up_codes_then_a_terminating_code() {
        let cases: [(u32, bool, &[&str]); 8] = [
            (0, true, &["00110101"]),
            (63, false, &["000001100111"]),
            // 64, then 0.
            (64, true, &["11011", "00110101"]),
            // White's own longest, 1728, then 63.
            (1791, true, &["010011011", "00110100"]),
            // 1792, which both colors share, then 0.
            (1792, false, &["00000001000", "0000110111"]),
            // Under 2624: 2560, the nearest, then 63.
            (2623, true, &["000000011111", "00110100"]),
            // 2560, then 64, then 0.
            (2624, true, &["000000011111", "11011", "00110101"]),
            // 2560 twice, then 0.
            (5120, false, &["000000011111", "000000011111", "0000110111"]),
        ];
        for (len, white, codes) in cases {
            let mut bits = Vec::new();
            run(len, white, &mut bits);
            assert_eq!(digits(&bits), codes.concat().as_bytes(), "{len} {white}");
        }
    }

    /// Rows whose modes are worked out by hand from the clause: a black row
    /// under white is one run from a white run of none; a row like the one
    /// above it is `V(0)` at each change; pass where b2 is left of a1, and
    /// not where it's just above.
    #[test]
    fn rows_code_as_the_procedure_has_them() {
        let white = pixels("........");
        let cases: [(&str, &str, &[&str]); 6] = [
            // a1 at 0, b1 at the end, 8 apart: H, white 0 and black 8.
            ("........", "########", &["001", "00110101", "000101"]),
            // a1 and b1 both at the end: V(0).
            ("........", "........", &["1"]),
            // The row above again: V(0) at 2, at 5 and at the end.
            ("..###...", "..###...", &["1", "1", "1"]),
            // b1 at 2 and b2 at 4, left of a1 at 6: pass. Then a1 is 6 and
            // b1 the end, VL(2), and a1 and b1 the end, V(0).
            ("..##....", "......##", &["0001", "000010", "1"]),
            // b2 at 4, just above a1 at 4: not pass, and a1 is two right of
            // b1, VR(2). Then b1 is right of a0, at the end with a1: V(0).
            ("..##....", "....####", &["000011", "1"]),
            // a1 at the end, 5 right of b1: H, white 8 and black 0, as a2 is
            // at the end too.
            ("...#####", "........", &["001", "10011", "0000110111"]),
        ];
        for (above, coding, codes) in cases {
            let mut bits = Vec::new();
            row(&pixels(above), &pixels(coding), &mut bits);
            assert_eq!(digits(&bits), codes.concat().as_bytes(), "{above} {coding}");
        }
        // A page of one white row, V(0): then the end-of-facsimile block and
        // the pad.
        let page = page(8, &[&white], true);
        assert_eq!(page, [0x80, 0x08, 0x00, 0x80]);
        assert_eq!(bytes(&[true; 9]), vec![0xff, 0x80]);
    }
}
