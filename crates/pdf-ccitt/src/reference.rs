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
//!
//! Beside it, a Group 3 writer, as slow and as apart: a row coded alone
//! from its pixels (T.4, 4.1.1), mixed rows by the coder above, and a
//! block's framing given as plain values, the forms T.4 has (4.1.2 to
//! 4.1.4, 4.2.2 to 4.2.4) and forms it doesn't, so that a test can set out
//! each one a reader may meet. The tests hold the encoder's Group 3 bytes
//! to it, and so does the fuzz body of its Group 3 promises, which takes
//! the framings the encoder writes and none of the others.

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

/// Puts the code words of `pixels`, a row coded alone, as T.4's 4.1.1 has
/// a line of data: runs of white and black in turn, each its code words
/// ([`run`]), the first a white run, of no pixels where the row starts
/// black. Each run is counted a pixel at a time.
pub(crate) fn one_dimensional(pixels: &[bool], bits: &mut Vec<bool>) {
    // The color of the run being counted, black `true`, and its pixels.
    let mut black = false;
    let mut len = 0;
    for &pixel in pixels {
        if pixel != black {
            run(len, !black, bits);
            black = pixel;
            len = 0;
        }
        len += 1;
    }
    run(len, !black, bits);
}

/// How each row of a [`group3`] block is coded, and the tag bit that says
/// it (T.4, 4.2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Tags {
    /// No tag bits: every row coded alone, the one-dimensional coding
    /// (T.4, 4.1).
    None,
    /// The mixed coding by T.4's cadence (4.2.1.1): the first row coded
    /// alone, then `k - 1` against the row above, and again. `k` is 1 or
    /// more.
    Cadence(u32),
    /// The mixed coding, each row's tag given: `true`, T.4's 1, for a row
    /// coded alone, and `false` for one coded against the row above, the
    /// first row against a white row, as T.6 has above a page (2.2.1).
    /// The tests' alone: the encoder tags by its cadence.
    #[cfg_attr(not(test), allow(dead_code))]
    Rows(Vec<bool>),
}

/// Where a [`group3`] block's zero bits put its coded rows on a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// Nowhere.
    Unaligned,
    /// Zeros to the byte after each row's data where anything follows it,
    /// so that what comes next, a code, a tag or a row, begins on a byte:
    /// a row, the pad, a code, a row.
    PadFirst,
    /// Zeros before each end-of-line code, after the fill, so that the
    /// code ends on a byte, and in the one-dimensional coding the row after
    /// it begins on one: a row, fill, a code, a row.
    CodeToByte,
    /// Zeros to the byte just before each row's data, after the code and
    /// the tag before it: a row, a code, the pad, a row. T.4 puts fill only
    /// between a row's data and the code after it (4.1.3, 4.2.3), so this
    /// isn't a form it has, and the tests' alone: the encoder doesn't write
    /// it.
    #[cfg_attr(not(test), allow(dead_code))]
    PadAfter,
}

/// How [`group3`] frames a block's rows, each part a plain value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Framing {
    /// An end-of-line code before each row, the first among them. T.4 has
    /// one before a page's first row and one after each row (4.1.2): these,
    /// and one code of `pattern`.
    pub(crate) before: bool,
    /// An end-of-line code after each row, the last among them.
    pub(crate) after: bool,
    /// The zeros before each end-of-line code, the fill (T.4, 4.1.3).
    pub(crate) fill: u32,
    /// How each row is coded, and its tag.
    pub(crate) tags: Tags,
    /// The end-of-line codes after the last row, and after the one `after`
    /// puts there. With `before`, six are T.4's return to control (4.1.4),
    /// the first the last row's own code (4.1.2). In the mixed coding, each
    /// one's tag, 1 in the return to control (4.2.4); in the
    /// one-dimensional coding no tag is written, and only the count counts.
    pub(crate) pattern: Vec<bool>,
    /// In the mixed coding, whether the last end-of-line code after the
    /// last row has its tag.
    pub(crate) last_tag: bool,
    /// Whether the end-of-line codes after the last row but the first of
    /// them take the zeros before them that every other code takes, the
    /// fill and the layout's: where not, they follow one another with
    /// none, as T.4's return to control is six consecutive codes (4.1.4).
    pub(crate) pattern_filled: bool,
    /// Where zero bits put rows on a byte.
    pub(crate) layout: Layout,
}

impl Framing {
    /// Rows coded alone one after another: no end-of-line code, no tag,
    /// nothing after the last row, no pad.
    pub(crate) fn bare() -> Framing {
        Framing {
            before: false,
            after: false,
            fill: 0,
            tags: Tags::None,
            pattern: Vec::new(),
            last_tag: true,
            pattern_filled: true,
            layout: Layout::Unaligned,
        }
    }
}

/// Zero bits to the end of the byte `bits` has begun, if it has.
fn pad(bits: &mut Vec<bool>) {
    bits.resize(bits.len().next_multiple_of(8), false);
}

/// Puts an end-of-line code (T.4, 4.1.2) as `framing` has codes put: where
/// `filled`, its fill before it, and under [`Layout::CodeToByte`] the zeros
/// after the fill that end it on a byte; else the code alone.
fn end_of_line(framing: &Framing, filled: bool, bits: &mut Vec<bool>) {
    if filled {
        bits.resize(bits.len() + framing.fill as usize, false);
        if framing.layout == Layout::CodeToByte {
            let end = bits.len() + codes::END_OF_LINE.len();
            bits.resize(end.next_multiple_of(8) - codes::END_OF_LINE.len(), false);
        }
    }
    put(codes::END_OF_LINE, bits);
}

/// A Group 3 block of `rows`, each `width` pixels, framed as `framing`
/// says, as bits. Before each row's data come, in this order: the code
/// after the row before it, the code before it, its tag. In the mixed
/// coding every end-of-line code has a tag bit after it: the tag of the
/// row that follows it, where one does at once; 1 where another code does,
/// as each of the return to control's six has (4.2.4); `pattern`'s own for
/// its codes; and the last code after the last row has one only where
/// `last_tag` says. A row with no code just before it has its tag alone. A
/// row coded alone is [`one_dimensional`], and one coded against the row
/// above is [`row`] against it, the first against a white row.
pub(crate) fn group3(width: usize, rows: &[&[bool]], framing: &Framing) -> Vec<bool> {
    let mixed = framing.tags != Tags::None;
    let alone = |i: usize| match &framing.tags {
        Tags::None => true,
        Tags::Cadence(k) => {
            assert!(*k > 0, "a cadence of no rows");
            i.is_multiple_of(*k as usize)
        }
        Tags::Rows(tags) => tags[i],
    };
    let white = alloc::vec![false; width];
    let mut bits = Vec::new();
    let mut above: &[bool] = &white;
    for (i, &coding) in rows.iter().enumerate() {
        assert_eq!(coding.len(), width, "rows of two widths");
        let after = framing.after && i > 0;
        if after {
            end_of_line(framing, true, &mut bits);
            if mixed {
                bits.push(framing.before || alone(i));
            }
        }
        if framing.before {
            end_of_line(framing, true, &mut bits);
        }
        if mixed && (framing.before || !after) {
            bits.push(alone(i));
        }
        if framing.layout == Layout::PadAfter {
            pad(&mut bits);
        }
        if alone(i) {
            one_dimensional(coding, &mut bits);
        } else {
            row(above, coding, &mut bits);
        }
        above = coding;
        let more = i + 1 < rows.len() || framing.after || !framing.pattern.is_empty();
        if framing.layout == Layout::PadFirst && more {
            pad(&mut bits);
        }
    }
    // The codes after the last row, each with its tag.
    let mut tail = Vec::new();
    if framing.after && !rows.is_empty() {
        tail.push(true);
    }
    tail.extend_from_slice(&framing.pattern);
    for (j, &tag) in tail.iter().enumerate() {
        end_of_line(framing, j == 0 || framing.pattern_filled, &mut bits);
        if mixed && (j + 1 < tail.len() || framing.last_tag) {
            bits.push(tag);
        }
    }
    bits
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

    /// `len` pixels of a color, black `true`.
    fn of(len: usize, black: bool) -> Vec<bool> {
        vec![black; len]
    }

    /// Rows coded alone, their code words worked out by hand from T.4's
    /// 4.1.1 and Tables 2, 3a and 3b: a white row is one run; a row that
    /// starts black opens with white 0; white and black runs alternate; a
    /// run of 64 is its make-up code, then the terminating code of 0; a
    /// shared make-up code in either color; a run of 2624 or more repeats
    /// the code of 2560 (the note to Table 3b).
    #[test]
    fn rows_coded_alone_are_their_runs_code_words() {
        let cases: [(Vec<bool>, &[&str]); 8] = [
            (pixels("........"), &["10011"]),
            (pixels("#"), &["00110101", "010"]),
            (pixels("##......"), &["00110101", "11", "1110"]),
            (pixels("..##..##"), &["0111", "11", "0111", "11"]),
            (of(64, false), &["11011", "00110101"]),
            (of(64, true), &["00110101", "0000001111", "0000110111"]),
            (
                [of(1792, false), of(1, true)].concat(),
                &["00000001000", "00110101", "010"],
            ),
            (
                of(5125, true),
                &["00110101", "000000011111", "000000011111", "0011"],
            ),
        ];
        for (row, codes) in cases {
            let mut bits = Vec::new();
            one_dimensional(&row, &mut bits);
            assert_eq!(digits(&bits), codes.concat().as_bytes(), "{}", row.len());
        }
    }

    /// The end-of-line code's digits (T.4, 4.1.2).
    const EOL: &str = "000000000001";

    /// Two rows 4 wide and their codes: all white, `1011` coded alone
    /// (white 4), `1` against a white row (`V(0)`) or against itself, and
    /// `001 1011 0000110111` against black (`H`, white 4, black 0, as b1 is
    /// at 0); all black, `00110101 011` coded alone (white 0, black 4),
    /// `001 00110101 011` against a white row (`H`, white 0, black 4, as b1
    /// is at the end) and `11` against itself (`V(0)` twice).
    fn white_and_black() -> (Vec<bool>, Vec<bool>) {
        (pixels("...."), pixels("####"))
    }

    /// Each part of a framing, the codes before and after the rows, fill,
    /// the pattern after them, the tags by a cadence and row by row, a first
    /// row tagged 0, and the last code's tag there or not: each block's
    /// bits as written out by hand, a code word at a time.
    #[test]
    fn a_block_is_framed_as_each_part_says() {
        let (w, b) = white_and_black();
        let w_alone = "1011";
        let b_alone = "00110101011";
        let b_on_w = "00100110101011";
        let bare = Framing::bare();
        let mixed = |tags| Framing {
            tags,
            ..Framing::bare()
        };
        // The rows, how they're framed, and the code words written.
        type Case<'c> = (&'c [&'c [bool]], Framing, &'c [&'c str]);
        let cases: [Case<'_>; 12] = [
            (&[&w, &b], bare.clone(), &[w_alone, b_alone]),
            (
                &[&w, &b],
                Framing {
                    before: true,
                    ..bare.clone()
                },
                &[EOL, w_alone, EOL, b_alone],
            ),
            (
                &[&w, &b],
                Framing {
                    after: true,
                    ..bare.clone()
                },
                &[w_alone, EOL, b_alone, EOL],
            ),
            (
                &[&w, &b],
                Framing {
                    before: true,
                    after: true,
                    ..bare.clone()
                },
                &[EOL, w_alone, EOL, EOL, b_alone, EOL],
            ),
            (
                &[&w, &b],
                Framing {
                    before: true,
                    fill: 3,
                    ..bare.clone()
                },
                &["000", EOL, w_alone, "000", EOL, b_alone],
            ),
            // T.4's return to control: the row's own code and five more.
            (
                &[&w],
                Framing {
                    before: true,
                    pattern: vec![true; 6],
                    ..bare.clone()
                },
                &[EOL, w_alone, EOL, EOL, EOL, EOL, EOL, EOL],
            ),
            // The mixed coding by a cadence of 2: a row coded alone, the
            // next against it, a row alone again, each after its code and
            // tag.
            (
                &[&w, &b, &b],
                Framing {
                    before: true,
                    ..mixed(Tags::Cadence(2))
                },
                &[EOL, "1", w_alone, EOL, "0", b_on_w, EOL, "1", b_alone],
            ),
            // The first row tagged 0, coded against a white row; no codes,
            // so the tags alone.
            (
                &[&b, &w],
                mixed(Tags::Rows(vec![false, true])),
                &["0", b_on_w, "1", w_alone],
            ),
            // A code after each row, each tag after the code before its
            // row, the first row's alone; the last code's tag there.
            (
                &[&w, &w],
                Framing {
                    after: true,
                    ..mixed(Tags::Cadence(1))
                },
                &["1", w_alone, EOL, "1", w_alone, EOL, "1"],
            ),
            // The same with no tag after the last code.
            (
                &[&w, &w],
                Framing {
                    after: true,
                    last_tag: false,
                    ..mixed(Tags::Cadence(1))
                },
                &["1", w_alone, EOL, "1", w_alone, EOL],
            ),
            // A pattern with a tag of 0 inside it, the last code with no
            // tag.
            (
                &[&w],
                Framing {
                    before: true,
                    pattern: vec![true, true, false, true, true, true],
                    last_tag: false,
                    ..mixed(Tags::Cadence(1))
                },
                &[
                    EOL, "1", w_alone, EOL, "1", EOL, "1", EOL, "0", EOL, "1", EOL, "1", EOL,
                ],
            ),
            // Codes before and after: the code after a row and before
            // another has a tag of 1, the row's tag after the code before
            // it.
            (
                &[&w, &b],
                Framing {
                    before: true,
                    after: true,
                    ..mixed(Tags::Rows(vec![true, false]))
                },
                &[EOL, "1", w_alone, EOL, "1", EOL, "0", b_on_w, EOL, "1"],
            ),
        ];
        for (rows, framing, codes) in cases {
            let bits = group3(4, rows, &framing);
            assert_eq!(digits(&bits), codes.concat().as_bytes(), "{framing:?}");
        }
        // A row against itself, coded as the row above it in the mixed
        // coding: white `1`, black `11`.
        let framing = mixed(Tags::Rows(vec![true, false, true, false]));
        let bits = group3(4, &[&w, &w, &b, &b], &framing);
        let codes = ["1", w_alone, "0", "1", "1", b_alone, "0", "11"];
        assert_eq!(digits(&bits), codes.concat().as_bytes());
        // T.4's return to control is a code before each row and six after,
        // or a code after each and five more: the same bits.
        let before = Framing {
            before: true,
            pattern: vec![true; 6],
            ..bare.clone()
        };
        let after = Framing {
            after: true,
            pattern: vec![true; 5],
            ..bare.clone()
        };
        let mut both_rows = group3(4, &[&w, &b], &before);
        both_rows.drain(..12);
        assert_eq!(both_rows, group3(4, &[&w, &b], &after));
    }

    /// Each layout of rows on a byte, the bytes written out by hand: the
    /// pad after a row's data, so that the code after it begins on a byte;
    /// fill that ends each code on a byte, the codes of the pattern
    /// among them; the pad after a code, before its row; and rows on a
    /// byte with no codes, in each coding, the tag after the pad or before
    /// it.
    #[test]
    fn each_layout_puts_its_zeros_where_it_says() {
        let (w, b) = white_and_black();
        let with = |layout, before, tags, pattern: &[bool]| Framing {
            before,
            tags,
            pattern: pattern.to_vec(),
            layout,
            ..Framing::bare()
        };
        let alone = || Tags::Rows(vec![true, true]);
        let cases: [(Framing, &[u8]); 11] = [
            // 000000000001 00110101011 000000000001 1011: 39 bits, padded.
            (
                with(Layout::Unaligned, true, Tags::None, &[]),
                &[0x00, 0x13, 0x56, 0x00, 0x36],
            ),
            // A zero after black's 11 bits, the second code from bit 24.
            (
                with(Layout::PadFirst, true, Tags::None, &[]),
                &[0x00, 0x13, 0x56, 0x00, 0x1b],
            ),
            // Four zeros before the first code and one before the second,
            // each ending at a byte's end.
            (
                with(Layout::CodeToByte, true, Tags::None, &[]),
                &[0x00, 0x01, 0x35, 0x60, 0x01, 0xb0],
            ),
            // Four zeros after the first code and one after the second,
            // each row's data from a byte.
            (
                with(Layout::PadAfter, true, Tags::None, &[]),
                &[0x00, 0x10, 0x35, 0x60, 0x02, 0xb0],
            ),
            // No codes: black, five zeros, white, each row from a byte.
            (
                with(Layout::PadFirst, false, Tags::None, &[]),
                &[0x35, 0x60, 0xb0],
            ),
            (
                with(Layout::PadAfter, false, Tags::None, &[]),
                &[0x35, 0x60, 0xb0],
            ),
            // No codes, each row's tag from a byte and its data after it.
            (
                with(Layout::PadFirst, false, alone(), &[]),
                &[0x9a, 0xb0, 0xd8],
            ),
            // No codes, each row's tag, then the pad, then its data from a
            // byte.
            (
                with(Layout::PadAfter, false, alone(), &[]),
                &[0x80, 0x35, 0x70, 0xb0],
            ),
            // The mixed coding, fill that ends each code on a byte: the tag
            // after it, the row from its second bit.
            (
                with(Layout::CodeToByte, true, alone(), &[]),
                &[0x00, 0x01, 0x9a, 0xb0, 0x01, 0xd8],
            ),
            // The pattern's codes after the last row, which ends on a byte:
            // the first from it, the second straight after.
            (
                with(Layout::PadFirst, true, Tags::None, &[true, true]),
                &[0x00, 0x13, 0x56, 0x00, 0x1b, 0x00, 0x10, 0x01],
            ),
            // Each code of the pattern ending on a byte too.
            (
                with(Layout::CodeToByte, true, Tags::None, &[true, true]),
                &[0x00, 0x01, 0x35, 0x60, 0x01, 0xb0, 0x01, 0x00, 0x01],
            ),
        ];
        for (framing, want) in cases {
            let got = bytes(&group3(4, &[&b, &w], &framing));
            assert_eq!(got, want, "{framing:?}");
        }
        // The pad after the last row where codes follow it: black's 11 bits,
        // a zero, then a code of the pattern from bit 24; and with no code
        // before the row, five zeros, then its own code from bit 16.
        let framing = with(Layout::PadFirst, true, Tags::None, &[true]);
        let got = bytes(&group3(4, &[&b], &framing));
        assert_eq!(got, [0x00, 0x13, 0x56, 0x00, 0x10]);
        let framing = Framing {
            after: true,
            ..with(Layout::PadFirst, false, Tags::None, &[])
        };
        let got = bytes(&group3(4, &[&b], &framing));
        assert_eq!(got, [0x35, 0x60, 0x00, 0x10]);
    }

    /// The codes after the last row but the first with no fill, where
    /// that's asked: each follows the one before it at once, under fill
    /// and where each code is otherwise ended on a byte, in each coding;
    /// the first is filled as any code is, and where a code follows each
    /// row it's the last row's own. Written out by hand, a code word at a
    /// time.
    #[test]
    fn the_codes_after_the_last_row_but_the_first_go_unfilled_where_asked() {
        let (w, b) = white_and_black();
        let w_alone = "1011";
        let b_alone = "00110101011";
        let unfilled = |framing: Framing| Framing {
            pattern_filled: false,
            ..framing
        };
        type Case<'c> = (&'c [&'c [bool]], Framing, &'c [&'c str]);
        let cases: [Case<'_>; 4] = [
            (
                &[&w],
                unfilled(Framing {
                    before: true,
                    fill: 3,
                    pattern: vec![true; 3],
                    ..Framing::bare()
                }),
                &["000", EOL, w_alone, "000", EOL, EOL, EOL],
            ),
            (
                &[&w, &b],
                unfilled(Framing {
                    after: true,
                    fill: 3,
                    pattern: vec![true; 2],
                    ..Framing::bare()
                }),
                &[w_alone, "000", EOL, b_alone, "000", EOL, EOL, EOL],
            ),
            // Four zeros before the first code, one before the second; the
            // row ends at bit 44 and its code at 56; the next follows.
            (
                &[&b, &w],
                unfilled(Framing {
                    before: true,
                    pattern: vec![true; 2],
                    layout: Layout::CodeToByte,
                    ..Framing::bare()
                }),
                &["0000", EOL, b_alone, "0", EOL, w_alone, EOL, EOL],
            ),
            // The mixed coding: the row ends at bit 21, seven zeros end its
            // code on a byte, and the next code follows the tag at once.
            (
                &[&w],
                unfilled(Framing {
                    before: true,
                    tags: Tags::Cadence(1),
                    pattern: vec![true; 2],
                    layout: Layout::CodeToByte,
                    ..Framing::bare()
                }),
                &["0000", EOL, "1", w_alone, "0000000", EOL, "1", EOL, "1"],
            ),
        ];
        for (rows, framing, codes) in cases {
            let bits = group3(4, rows, &framing);
            assert_eq!(digits(&bits), codes.concat().as_bytes(), "{framing:?}");
            let filled = group3(
                4,
                rows,
                &Framing {
                    pattern_filled: true,
                    ..framing.clone()
                },
            );
            assert!(filled.len() > bits.len(), "{framing:?}");
        }
        // The two rows' bytes beside the filled pattern's, in the layout
        // test above: the second code from bit 56 at once, not after four
        // zeros.
        let framing = Framing {
            before: true,
            pattern: vec![true; 2],
            layout: Layout::CodeToByte,
            pattern_filled: false,
            ..Framing::bare()
        };
        let got = bytes(&group3(4, &[&b, &w], &framing));
        assert_eq!(got, [0x00, 0x01, 0x35, 0x60, 0x01, 0xb0, 0x01, 0x00, 0x10]);
    }

    /// hayro-ccitt, strict, reads the blocks of T.4's framings to their
    /// rows, every byte: rows coded alone bare, with a code before each and
    /// with fill, with the return to control, rows on a byte with no codes
    /// and with each code ended on a byte; and the mixed coding by
    /// cadences and row by row, with the return to control, and with each
    /// code ended on a byte. So the blocks are T.4's as an outside reader
    /// has them.
    #[test]
    fn an_outside_decoder_reads_the_blocks_of_t4s_framings_to_their_rows() {
        use crate::params::{Align, Coding, Params, Polarity};
        let width = 37;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut page: Vec<Vec<bool>> = (0..9)
            .map(|_| {
                (0..width)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        seed % 5 < 2
                    })
                    .collect()
            })
            .collect();
        // A white row, a black one, and one like the row above it.
        page[3] = vec![false; width];
        page[4] = vec![true; width];
        page[7] = page[6].clone();
        let rows: Vec<&[bool]> = page.iter().map(Vec::as_slice).collect();
        let want: Vec<Vec<u32>> = (page.iter())
            .map(|row| {
                (0..width)
                    .filter(|&x| row[x] != (x > 0 && row[x - 1]))
                    .map(|x| x as u32)
                    .collect()
            })
            .collect();
        let alone = Framing::bare();
        let before = Framing {
            before: true,
            ..Framing::bare()
        };
        let framings = [
            alone.clone(),
            before.clone(),
            Framing {
                fill: 9,
                ..before.clone()
            },
            Framing {
                pattern: vec![true; 6],
                ..before.clone()
            },
            Framing {
                layout: Layout::PadFirst,
                ..alone.clone()
            },
            Framing {
                layout: Layout::CodeToByte,
                ..before.clone()
            },
            Framing {
                tags: Tags::Cadence(2),
                ..before.clone()
            },
            Framing {
                tags: Tags::Cadence(4),
                pattern: vec![true; 6],
                ..before.clone()
            },
            Framing {
                tags: Tags::Rows(vec![
                    true, false, false, true, true, false, false, false, true,
                ]),
                ..before.clone()
            },
            Framing {
                tags: Tags::Cadence(3),
                layout: Layout::CodeToByte,
                ..before.clone()
            },
        ];
        for framing in framings {
            let data = bytes(&group3(width, &rows, &framing));
            let coding = if framing.tags == Tags::None {
                Coding::Group3
            } else {
                Coding::Group3Mixed { k: 4 }
            };
            let align = if framing.layout == Layout::Unaligned {
                Align::Unaligned
            } else {
                Align::RowStart
            };
            let params = Params::new(coding, width as u32, Polarity::BlackIs1)
                .with_rows(rows.len() as u32)
                .with_end_of_line(framing.before)
                .with_align(align)
                .with_end_of_block(framing.pattern.len() == 6);
            let (got, used) = crate::witnesses::decoded(&data, &params)
                .unwrap_or_else(|e| panic!("{framing:?}: {e}"));
            assert_eq!(got, want, "{framing:?}");
            assert_eq!(used, data.len(), "{framing:?}: the bytes read");
        }
    }
}
