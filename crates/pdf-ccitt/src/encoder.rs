//! The Group 4 encoder: each row coded against the row above it by T.6's
//! two-dimensional coding (2.2.4), over the two rows' changing elements.

use alloc::vec::Vec;

use crate::bits::Writer;
use crate::codes::Code;
use crate::line::Line;
use crate::tables::{BLACK_ENCODE, HORIZONTAL, PASS, VERTICAL, WHITE_ENCODE};

/// Puts `code` into `writer`.
#[inline]
fn put(code: Code, writer: &mut Writer, out: &mut Vec<u8>) {
    writer.put(code.bits.into(), code.len.into(), out);
}

/// Codes a row, `coding`, against the row above it, `reference` (for a
/// page's first row, the imaginary white row: T.6, 2.2.1), both `columns`
/// wide, by T.6's coding procedure (2.2.4): a mode for each changing element
/// until the imaginary one just after the last pixel, at the width, has been
/// coded as a1 or a2 (2.2.5.2).
///
/// With b2 left of a1 it's pass mode (2.2.3.1: not where b2 is just above
/// a1), and a0 goes under b2; else with a1 within 3 of b1 it's vertical mode,
/// and a0 goes to a1; else horizontal mode, the runs a0a1 and a1a2 each by
/// its code, and a0 goes to a2. a0 starts at 0 for the place just before the
/// first pixel, white, so that the first run, `a1 - a0`, is a0a1 - 1
/// (2.2.5.1): a row that starts black codes a white run of none first.
///
/// One cursor walks each line. b1 is the first change right of a0 on the
/// row above of the color a0 isn't, and changes to black are a line's even
/// indices, so b1 is a change to black while a0 is white and to white while
/// it's black: the cursor moves two at a time. Where a vertical code turns
/// a0's color, the cursor steps back one before it searches forward, since
/// the new b1 can be the change just before the old one: a1 left of b1 by up
/// to 3 with a change of the row above between them (T.4, 4.2.1.3.1, b1's
/// definition). It never otherwise moves back.
///
/// With `n` changes the coding line is read no further than index `n + 1`
/// and the row above's no further than `n + 2`, inside the four sentinels:
/// a1 stops at the first sentinel and a2 is the one after it; b1 stops at
/// the first sentinel or the next, by its parity, and b2 is the one after.
/// In safe code a fault in that is a panic, not a read outside the line,
/// and a debug assertion holds it.
pub(crate) fn two_dimensional(
    reference: &Line,
    coding: &Line,
    columns: u32,
    writer: &mut Writer,
    out: &mut Vec<u8>,
) {
    let a = coding.with_sentinels();
    let b = reference.with_sentinels();
    let (mut ai, mut bi) = (0, 0);
    let mut a0 = 0;
    let mut white = true;
    loop {
        debug_assert!(
            ai <= coding.len() && bi <= reference.len() + 1,
            "a cursor past the line's bound"
        );
        let a1 = a[ai];
        let b1 = b[bi];
        let b2 = b[bi + 1];
        if b2 < a1 {
            put(PASS, writer, out);
            a0 = b2;
            bi += 2;
            continue;
        }
        let a1b1 = i64::from(a1) - i64::from(b1);
        if (-3..=3).contains(&a1b1) {
            put(VERTICAL[(a1b1 + 3) as usize], writer, out);
            a0 = a1;
            ai += 1;
            white = !white;
            if a0 >= columns {
                break;
            }
            bi = if bi > 0 { bi - 1 } else { 1 };
        } else {
            let a2 = a[ai + 1];
            put(HORIZONTAL, writer, out);
            run(white, a1 - a0, writer, out);
            run(!white, a2 - a1, writer, out);
            a0 = a2;
            ai += 2;
            if a0 >= columns {
                break;
            }
        }
        while b[bi] <= a0 {
            bi += 2;
        }
    }
}

/// Puts the codes of a run of `len` pixels, white or black: the make-up
/// code of 2560 while 2560 or more is left, then the make-up code of what's
/// left where that's 64 or more, then always a terminating code, of 0 to 63
/// (T.6, 2.2.4, step 2, iii).
pub(crate) fn run(white: bool, mut len: u32, writer: &mut Writer, out: &mut Vec<u8>) {
    let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
    while len >= 2560 {
        put(codes.make_up[40], writer, out);
        len -= 2560;
    }
    if len >= 64 {
        put(codes.make_up[(len / 64) as usize], writer, out);
        len %= 64;
    }
    put(codes.terminating[len as usize], writer, out);
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::bits::Reader;
    use crate::codes::Mode;
    use crate::line::{self, Line};
    use crate::params::Polarity;
    use crate::reference;
    use crate::tables::{self, END_OF_LINE, MODE_BITS, ModeCode, RUN_BITS, RunCode};

    /// The end-of-facsimile block, two end-of-line codes (T.6, 2.4.1.1).
    fn end_of_block(writer: &mut Writer, out: &mut Vec<u8>) {
        put(END_OF_LINE, writer, out);
        put(END_OF_LINE, writer, out);
    }

    /// Packed rows coded by the row coder: each row's changes found and
    /// coded against the row above, the first against the white row; then
    /// the end-of-facsimile block, where asked, and zeros to a byte.
    fn coded(rows: &[u8], columns: u32, polarity: Polarity, eofb: bool) -> Vec<u8> {
        let stride = (columns as usize).div_ceil(8);
        let mut reference = Line::white(columns);
        let mut coding = Line::white(columns);
        let mut writer = Writer::new();
        let mut out = Vec::new();
        for row in rows.chunks(stride) {
            line::find(row, columns, polarity, &mut coding);
            two_dimensional(&reference, &coding, columns, &mut writer, &mut out);
            core::mem::swap(&mut reference, &mut coding);
        }
        if eofb {
            end_of_block(&mut writer, &mut out);
        }
        writer.pad(&mut out);
        out
    }

    /// Rows given as their changes coded by the row coder, for rows too
    /// wide to pack: as [`coded`], without the end-of-facsimile block.
    fn coded_lines(columns: u32, rows: &[&[u32]]) -> Vec<u8> {
        let mut reference = Line::white(columns);
        let mut writer = Writer::new();
        let mut out = Vec::new();
        for changes in rows {
            let coding = Line::of(columns, changes);
            two_dimensional(&reference, &coding, columns, &mut writer, &mut out);
            reference = coding;
        }
        writer.pad(&mut out);
        out
    }

    /// The changes of a row of `columns` pixels held in the low bits of
    /// `pixels`, the first pixel the highest of them, black 1, a pixel at a
    /// time.
    fn changes_of(pixels: u32, columns: u32) -> Vec<u32> {
        let mut changes = Vec::new();
        let mut before = false;
        for x in 0..columns {
            let black = pixels >> (columns - 1 - x) & 1 == 1;
            if black != before {
                changes.push(x);
                before = black;
            }
        }
        changes
    }

    /// The rows an outside decoder gives, their changes one after another.
    #[derive(Default)]
    struct Decoded {
        changes: Vec<u32>,
        ends: Vec<usize>,
    }

    impl hayro_ccitt::Decoder for Decoded {
        fn push_row(&mut self, changes: &[u32]) {
            self.changes.extend_from_slice(changes);
            self.ends.push(self.changes.len());
        }
    }

    impl Decoded {
        fn rows(&self) -> Vec<&[u32]> {
            let mut start = 0;
            (self.ends.iter())
                .map(|&end| {
                    let row = &self.changes[start..end];
                    start = end;
                    row
                })
                .collect()
        }
    }

    /// Group 4 as hayro-ccitt reads it, strict: `rows` rows `columns` wide,
    /// the end-of-facsimile block allowed.
    fn hayro(columns: u32, rows: u32) -> hayro_ccitt::DecoderContext {
        hayro_ccitt::DecoderContext::new(hayro_ccitt::DecodeSettings {
            columns,
            rows,
            end_of_block: true,
            end_of_line: false,
            rows_are_byte_aligned: false,
            encoding: hayro_ccitt::EncodingMode::Group4,
            strict: true,
        })
    }

    /// `data` decoded by hayro-ccitt in `context`, which must read it all.
    fn decoded(data: &[u8], context: &mut hayro_ccitt::DecoderContext, what: &str) -> Decoded {
        let mut rows = Decoded::default();
        let used =
            hayro_ccitt::decode(data, &mut rows, context).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(used, data.len(), "{what}: the bytes read");
        rows
    }

    /// Every pair of rows to 10 pixels wide, 1,398,100 pairs, each a page of
    /// the two rows with its end-of-facsimile block: the row coder's bytes are
    /// the reference coder's; hayro-ccitt, strict, reads every byte and gives
    /// the two rows back; and no row's coding is longer than 7 bits a pixel
    /// and 26 more.
    #[test]
    fn every_pair_of_rows_to_10_wide_codes_as_the_reference_and_decodes() {
        let mut bits = Vec::new();
        for columns in 1..=10u32 {
            let stride = (columns as usize).div_ceil(8);
            let white = vec![false; columns as usize];
            let mut context = hayro(columns, 2);
            let bools = |pixels: u32| -> Vec<bool> {
                (0..columns)
                    .map(|x| pixels >> (columns - 1 - x) & 1 == 1)
                    .collect()
            };
            let mut longest = 0;
            for first in 0..1u32 << columns {
                let above = bools(first);
                let first_changes = changes_of(first, columns);
                for second in 0..1u32 << columns {
                    let what = format!("{columns} {first:#x} {second:#x}");
                    let mut page = [0; 4];
                    let packed = |pixels: u32| pixels << (stride as u32 * 8 - columns);
                    page[..stride].copy_from_slice(&packed(first).to_be_bytes()[4 - stride..]);
                    page[stride..2 * stride]
                        .copy_from_slice(&packed(second).to_be_bytes()[4 - stride..]);
                    let ours = coded(&page[..2 * stride], columns, Polarity::BlackIs1, true);
                    let below = bools(second);
                    let theirs = reference::page(
                        columns as usize,
                        &[above.as_slice(), below.as_slice()],
                        true,
                    );
                    assert_eq!(ours, theirs, "{what}");

                    let rows = decoded(&ours, &mut context, &what);
                    let want = [first_changes.as_slice(), &changes_of(second, columns)];
                    assert_eq!(rows.rows(), want, "{what}");

                    bits.clear();
                    reference::row(&white, &above, &mut bits);
                    let one = bits.len();
                    reference::row(&above, &below, &mut bits);
                    longest = longest.max(one).max(bits.len() - one);
                }
            }
            assert!(
                longest <= 7 * columns as usize + 26,
                "{columns}: {longest} bits"
            );
        }
    }

    /// The pairs to 8 pixels wide again, each pixel the other bit value and
    /// read with the other polarity: the same bytes.
    #[test]
    fn the_complement_under_the_other_polarity_codes_the_same() {
        for columns in 1..=8u32 {
            let shift = 8 - columns;
            for first in 0..1u32 << columns {
                for second in 0..1u32 << columns {
                    let page = [(first << shift) as u8, (second << shift) as u8];
                    let complement = [!page[0], !page[1]];
                    assert_eq!(
                        coded(&page, columns, Polarity::BlackIs1, true),
                        coded(&complement, columns, Polarity::WhiteIs1, true),
                        "{columns} {first:#x} {second:#x}"
                    );
                }
            }
        }
    }

    /// A code word as the sweep's rows hold them.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Word {
        Mode(Mode),
        White(u64),
        Black(u64),
    }

    /// `words` as the reference coder writes them, its mode codes and run
    /// writer one after another, padded.
    fn by_reference(words: &[Word]) -> Vec<u8> {
        let mut bits = Vec::new();
        for &word in words {
            match word {
                Word::Mode(mode) => reference::mode(mode, &mut bits),
                Word::White(len) => reference::run(len as u32, true, &mut bits),
                Word::Black(len) => reference::run(len as u32, false, &mut bits),
            }
        }
        reference::bytes(&bits)
    }

    /// Reads `data` through the reader and the decode tables as `modes` mode
    /// codes, a white run and a black run after each horizontal one, each run
    /// its make-up codes and terminating code summed: so for rows whose
    /// horizontal codes all start white. Then nothing but the pad is left.
    fn read_back(data: &[u8], modes: usize) -> Vec<Word> {
        let mut reader = Reader::new(data);
        let mut words = Vec::new();
        for _ in 0..modes {
            let ModeCode::Mode { mode, len } = tables::mode(reader.peek(MODE_BITS)) else {
                panic!("no mode code at bit {}", reader.bits_read());
            };
            reader.consume(len.into());
            words.push(Word::Mode(mode));
            if mode == Mode::Horizontal {
                for white in [true, false] {
                    let lookup = if white {
                        tables::white_run
                    } else {
                        tables::black_run
                    };
                    let mut sum = 0u64;
                    loop {
                        match lookup(reader.peek(RUN_BITS)) {
                            RunCode::MakeUp { run, len } => {
                                sum += u64::from(run);
                                reader.consume(len.into());
                            }
                            RunCode::Terminating { run, len } => {
                                sum += u64::from(run);
                                reader.consume(len.into());
                                break;
                            }
                            RunCode::Zeros => panic!("no run code at {}", reader.bits_read()),
                        }
                    }
                    words.push(if white {
                        Word::White(sum)
                    } else {
                        Word::Black(sum)
                    });
                }
            }
        }
        assert!(reader.skip_to_byte(), "the pad's zeros");
        assert_eq!(reader.bits_read(), data.len() as u64 * 8, "the bits read");
        words
    }

    /// Rows given as their changes, coded by the row coder: the reference's
    /// words; the words read back; and where hayro-ccitt can take the width
    /// (to 2^32 - 2), the rows it gives back.
    fn holds(columns: u32, rows: &[&[u32]], words: &[Word]) {
        let what = format!("{columns} {:?}", &words[..words.len().min(6)]);
        let ours = coded_lines(columns, rows);
        assert_eq!(ours, by_reference(words), "{what}");
        let modes = words.iter().filter(|w| matches!(w, Word::Mode(_))).count();
        assert_eq!(read_back(&ours, modes), words, "{what}");
        if columns < u32::MAX {
            let mut context = hayro(columns, rows.len() as u32);
            assert_eq!(decoded(&ours, &mut context, &what).rows(), rows, "{what}");
        }
    }

    /// The run lengths the sweep codes past 10,500: about 2^16, 2^31 and
    /// the top.
    const PAST_10_500: [u64; 8] = [
        65_534,
        65_535,
        65_536,
        (1 << 31) - 1,
        1 << 31,
        (1 << 31) + 1,
        (1 << 32) - 9,
        (1 << 32) - 5,
    ];

    /// Every run of 0 to 10,500 pixels in each color, and the lengths past
    /// it to the top of a `u32`, each in a row that keeps it in horizontal
    /// mode under the white row: white `n` then 4 black is `H`, white `n`,
    /// black 4; 4 white, black `n`, then 4 white is `H`, white 4, black `n`,
    /// then `V(0)`. (A row of one run is vertical below 4: three white under
    /// a black row is `VR(3)`.)
    #[test]
    fn every_run_to_10_500_and_past_it_to_the_top_codes_as_its_length() {
        use Word::{Black, White};
        let h = Word::Mode(Mode::Horizontal);
        let v0 = Word::Mode(Mode::Vertical(0));
        for n in (0..=10_500).chain(PAST_10_500) {
            if n + 4 <= u64::from(u32::MAX) {
                let columns = (n + 4) as u32;
                holds(columns, &[&[n as u32]], &[h, White(n), Black(4)]);
            }
            if n > 0 && n + 8 <= u64::from(u32::MAX) {
                let columns = (n + 8) as u32;
                let changes = [4, (n + 4) as u32];
                holds(columns, &[&changes], &[h, White(4), Black(n), v0]);
            }
        }
    }

    /// A black run of none, and the longest runs: a row all black under the
    /// white row is `H`, white 0, black the width, and a row all white under
    /// it `H`, white the width, black 0. At 2^32 - 1 columns, where
    /// hayro-ccitt can't go, the reference and the reader hold them.
    #[test]
    fn one_run_rows_code_a_run_of_none_and_runs_to_the_top() {
        use Word::{Black, White};
        let h = Word::Mode(Mode::Horizontal);
        let widths = [
            4u32,
            5,
            63,
            64,
            65,
            2559,
            2560,
            2561,
            10_000,
            u32::MAX - 1,
            u32::MAX,
        ];
        for columns in widths {
            let n = u64::from(columns);
            let words = [h, White(0), Black(n), h, White(n), Black(0)];
            holds(columns, &[&[0], &[]], &words);
        }
    }

    /// The code words of T.6's Table 1, as the Recommendation prints them,
    /// typed here apart from the code list: V(0), VR(1) to VR(3), VL(1) to
    /// VL(3), by `a1b1 + 3`.
    const TABLE_1_VERTICAL: [&str; 7] =
        ["0000010", "000010", "010", "1", "011", "000011", "0000011"];

    /// Rows whose vertical codes cross 32,767, 65,535, 2^31 and run up to
    /// 2^32 - 4: a first row with one change, then a row for each offset from
    /// 3 left to 3 right, each change that far from the one above, then
    /// `V(0)` at the width. To 65,535 the reference coder codes the page from
    /// its pixels; past it the bits are written out, the mode codes from
    /// Table 1 typed above and the runs by the reference's run writer; and
    /// hayro-ccitt gives the rows back.
    #[test]
    fn vertical_codes_across_the_widths_where_positions_overflow_narrower_types() {
        let offsets = [3i64, -3, -2, 2, 1, -1, 0];
        for edge in [32_767u64, 65_535, 1 << 31, (1 << 32) - 4] {
            let columns = (edge + 8).min(u64::from(u32::MAX) - 1) as u32;
            // The first change, 1 left of the edge or as near it as the width
            // leaves room for: H needs 4 pixels to the width, and the change
            // 3 right of it must be left of the width.
            let first = (edge - 1).min(u64::from(columns) - 4);
            let mut at = vec![first];
            for d in offsets {
                at.push(at.last().unwrap().checked_add_signed(d).unwrap());
            }
            let rows: Vec<[u32; 1]> = at.iter().map(|&x| [x as u32]).collect();
            let rows: Vec<&[u32]> = rows.iter().map(|r| r.as_slice()).collect();
            let ours = coded_lines(columns, &rows);

            let mut bits = Vec::new();
            reference::mode(Mode::Horizontal, &mut bits);
            reference::run(first as u32, true, &mut bits);
            reference::run(columns - first as u32, false, &mut bits);
            for d in offsets {
                let digits = TABLE_1_VERTICAL[(d + 3) as usize];
                bits.extend(digits.bytes().map(|b| b == b'1'));
                bits.push(true);
            }
            assert_eq!(ours, reference::bytes(&bits), "{edge}");

            if columns <= 65_543 {
                let pixels: Vec<Vec<bool>> = (at.iter())
                    .map(|&x| (0..u64::from(columns)).map(|p| p >= x).collect())
                    .collect();
                let pixels: Vec<&[bool]> = pixels.iter().map(|r| r.as_slice()).collect();
                let theirs = reference::page(columns as usize, &pixels, false);
                assert_eq!(ours, theirs, "{edge}");
            }

            let mut context = hayro(columns, rows.len() as u32);
            assert_eq!(decoded(&ours, &mut context, "edge").rows(), rows, "{edge}");
        }
    }

    /// The make-up code of 2560 again while 2560 or more is left, then one
    /// make-up code, then a terminating code: at each boundary, the codes
    /// the run writer puts, read back by the decode tables.
    #[test]
    fn a_run_is_2560s_then_one_make_up_code_then_a_terminating_code() {
        let cases: [(u32, &[RunCode]); 6] = [
            (0, &[RunCode::Terminating { run: 0, len: 8 }]),
            (63, &[RunCode::Terminating { run: 63, len: 8 }]),
            (
                64,
                &[
                    RunCode::MakeUp { run: 64, len: 5 },
                    RunCode::Terminating { run: 0, len: 8 },
                ],
            ),
            (
                2559,
                &[
                    RunCode::MakeUp { run: 2496, len: 12 },
                    RunCode::Terminating { run: 63, len: 8 },
                ],
            ),
            (
                2560,
                &[
                    RunCode::MakeUp { run: 2560, len: 12 },
                    RunCode::Terminating { run: 0, len: 8 },
                ],
            ),
            (
                5184,
                &[
                    RunCode::MakeUp { run: 2560, len: 12 },
                    RunCode::MakeUp { run: 2560, len: 12 },
                    RunCode::MakeUp { run: 64, len: 5 },
                    RunCode::Terminating { run: 0, len: 8 },
                ],
            ),
        ];
        for (len, codes) in cases {
            let mut writer = Writer::new();
            let mut out = Vec::new();
            run(true, len, &mut writer, &mut out);
            writer.pad(&mut out);
            let mut reader = Reader::new(&out);
            for &code in codes {
                let read = tables::white_run(reader.peek(RUN_BITS));
                assert_eq!(read, code, "{len}");
                let (RunCode::MakeUp { len: bits, .. } | RunCode::Terminating { len: bits, .. }) =
                    read
                else {
                    unreachable!()
                };
                reader.consume(bits.into());
            }
            assert!(reader.skip_to_byte(), "{len}");
            assert_eq!(reader.bits_read(), out.len() as u64 * 8, "{len}");
        }
    }
}
