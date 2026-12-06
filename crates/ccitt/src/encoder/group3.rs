//! Group 3's rows and framing (T.4, 4.1 and 4.2): [`one_dimensional`], a
//! row coded alone, which the fuzz bodies' writer shares; and the
//! [`super::Encoder`]'s Group 3 row and end, over the framing
//! [`super::Encoder::new`] works out once from the parameters.

use alloc::vec::Vec;

use super::{put, run, two_dimensional};
use crate::bits::Writer;
use crate::line::{self, Line};
use crate::params::{Align, Coding, Params};
use crate::scratch::Scratch;
use crate::tables::END_OF_LINE;

/// How a Group 3 block is framed, as the parameters say it: worked out by
/// [`super::Encoder::new`] once, for one of the framings it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Framing {
    /// An end-of-line code before each row ([`Params::end_of_line`]).
    pub(super) codes: bool,
    /// Zeros before each code so that it ends on a byte
    /// ([`Align::EndOfLine`]).
    pub(super) filled: bool,
    /// Zeros after each row's data so that what follows starts on a byte
    /// ([`Align::RowStart`]).
    pub(super) padded: bool,
    /// The mixed coding's cadence, 1 or more; 0 in the one-dimensional
    /// coding, whose rows have no tag bit.
    pub(super) k: u32,
}

impl Framing {
    /// The framing `params` say, where it's one the encoder writes: in
    /// Group 3's one-dimensional coding, no end-of-line codes with
    /// [`Align::Unaligned`] or [`Align::RowStart`], or codes with
    /// [`Align::Unaligned`] or [`Align::EndOfLine`]; in the mixed coding, a
    /// `k` of 1 or more and codes, with [`Align::Unaligned`] or
    /// [`Align::EndOfLine`]. `None` for the rest, and for Group 4, whose
    /// framing isn't this.
    pub(crate) const fn of(params: &Params) -> Option<Framing> {
        let k = match params.coding {
            Coding::Group3 => 0,
            Coding::Group3Mixed { k } if k > 0 && params.end_of_line => k,
            Coding::Group3Mixed { .. } | Coding::Group4 => return None,
        };
        let (filled, padded) = match (params.align, params.end_of_line) {
            (Align::Unaligned, _) => (false, false),
            (Align::RowStart, false) => (false, true),
            (Align::EndOfLine, true) => (true, false),
            (Align::RowStart, true) | (Align::EndOfLine, false) => return None,
        };
        Some(Framing {
            codes: params.end_of_line,
            filled,
            padded,
            k,
        })
    }
}

/// Codes a row alone, `line`, `columns` wide: its runs from white by the
/// run coder, white and black in turn, a white run of none first where it
/// starts black (T.4, 4.1.1). A row is coded alone the same in either of
/// Group 3's codings (4.2.1.2).
pub(crate) fn one_dimensional(line: &Line, columns: u32, writer: &mut Writer, out: &mut Vec<u8>) {
    let mut a0 = 0;
    let mut white = true;
    for &change in &line.with_sentinels()[..line.len()] {
        run(white, change - a0, writer, out);
        (a0, white) = (change, !white);
    }
    run(white, columns - a0, writer, out);
}

/// Puts an end-of-line code (T.4, 4.1.2), where `filled` after the zeros
/// that end it on a byte: the fill and the code one word of 12 to 19 bits,
/// eleven to eighteen zeros and a one, so that no put is of no bits.
fn end_of_line(filled: bool, writer: &mut Writer, out: &mut Vec<u8>) {
    if filled {
        let len = u32::from(END_OF_LINE.len);
        let place = writer.place_in_byte();
        let fill = (place + len).next_multiple_of(8) - place - len;
        writer.put(END_OF_LINE.bits.into(), len + fill, out);
    } else {
        put(END_OF_LINE, writer, out);
    }
}

/// Codes `row`, a packed row's bytes, as `framing` says: its end-of-line code,
/// where the data has codes; its tag bit, in the mixed coding, 1 where it's
/// coded alone by the cadence; its data; and the pad to the byte, where rows
/// start on one.
///
/// Out of line, so that the push it's called from compiles Group 4's loop as
/// it would with no Group 3 row beside it: inlined there, it made Group 4's
/// rows slower.
#[inline(never)]
pub(super) fn code_row(
    framing: Framing,
    row: &[u8],
    params: &Params,
    scratch: &mut Scratch,
    writer: &mut Writer,
    before_alone: &mut u32,
    out: &mut Vec<u8>,
) {
    let Params {
        columns, polarity, ..
    } = *params;
    if framing.codes {
        end_of_line(framing.filled, writer, out);
    }
    line::find(row, columns, polarity, &mut scratch.coding);
    if framing.k == 0 {
        one_dimensional(&scratch.coding, columns, writer, out);
    } else {
        // Counted down from `k - 1` after each row coded alone, so that
        // the first row and every `k`th after it are.
        let alone = *before_alone == 0;
        writer.put(u32::from(alone), 1, out);
        if alone {
            *before_alone = framing.k - 1;
            one_dimensional(&scratch.coding, columns, writer, out);
        } else {
            *before_alone -= 1;
            two_dimensional(&scratch.reference, &scratch.coding, columns, writer, out);
        }
        core::mem::swap(&mut scratch.reference, &mut scratch.coding);
    }
    if framing.padded {
        writer.pad(out);
    }
}

/// Like [`code_row`], taking an already-decoded [`Line`] (`Encoder::push_row`)
/// without running `line::find`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn code_line(
    framing: Framing,
    line: &Line,
    columns: u32,
    reference: &mut Line,
    writer: &mut Writer,
    before_alone: &mut u32,
    last_row: bool,
    out: &mut Vec<u8>,
) {
    if framing.codes {
        end_of_line(framing.filled, writer, out);
    }
    if framing.k == 0 {
        one_dimensional(line, columns, writer, out);
    } else {
        let alone = *before_alone == 0;
        writer.put(u32::from(alone), 1, out);
        if alone {
            *before_alone = framing.k - 1;
            one_dimensional(line, columns, writer, out);
        } else {
            *before_alone -= 1;
            two_dimensional(reference, line, columns, writer, out);
        }
        if !last_row && *before_alone > 0 {
            reference.copy_from(line, columns);
        }
    }
    if framing.padded {
        writer.pad(out);
    }
}

/// Ends a Group 3 block: the return to control where asked, six end-of-line
/// codes one after another, the first the last row's own, filled as any code
/// is and the five after it with none, in the mixed coding each with a tag of
/// 1 (T.4, 4.1.4 and 4.2.4); then zero bits to a whole byte (ISO 32000-2,
/// 7.4.6).
pub(super) fn end(framing: Framing, end_of_block: bool, writer: &mut Writer, out: &mut Vec<u8>) {
    if end_of_block {
        for code in 0..6 {
            end_of_line(framing.filled && code == 0, writer, out);
            if framing.k > 0 {
                writer.put(1, 1, out);
            }
        }
    }
    writer.pad(out);
}

#[cfg(test)]
pub(crate) mod tests {
    extern crate std;

    use std::collections::BTreeSet;
    use std::format;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::Encoder;
    use crate::fuzz::{Frame, OnByte, RowCoding, group3_framed, noise};
    use crate::params::Polarity;
    use crate::pdf::DecodeParms;
    use crate::reference::{self, Layout, Tags};
    use crate::{
        Decoded, Fault, Options, Unencodable, decode_into_with, encode, max_encoded_len, scan_with,
        witnesses,
    };

    /// The end-of-line code's digits (T.4, 4.1.2).
    const EOL: &str = "000000000001";

    /// One of the framings the encoder writes in Group 3: its number in the
    /// table of twelve, the parameters that ask for it, and the reference
    /// writer's framing of the same block.
    struct Framed {
        n: u8,
        params: Params,
        framing: reference::Framing,
    }

    /// The twelve framings, `columns` wide, of `polarity`, the mixed
    /// coding's by a cadence of `k`: in the one-dimensional coding (1 to 8)
    /// the rows one after another, each on a byte, each after a code, and
    /// each after a code ending on a byte; in the mixed coding (9 to 12)
    /// the last two; each without the return to control, then with it.
    fn twelve(columns: u32, polarity: Polarity, k: u32) -> Vec<Framed> {
        let forms = [
            (false, Align::Unaligned, Layout::Unaligned),
            (false, Align::RowStart, Layout::PadFirst),
            (true, Align::Unaligned, Layout::Unaligned),
            (true, Align::EndOfLine, Layout::CodeToByte),
        ];
        let mut all = Vec::new();
        for coding in [Coding::Group3, Coding::Group3Mixed { k }] {
            let mixed = coding != Coding::Group3;
            for &(codes, align, layout) in &forms {
                if mixed && !codes {
                    continue;
                }
                for end_of_block in [false, true] {
                    let params = Params::new(coding, columns, polarity)
                        .with_end_of_line(codes)
                        .with_align(align)
                        .with_end_of_block(end_of_block);
                    let framing = reference::Framing {
                        before: codes,
                        tags: if mixed { Tags::Cadence(k) } else { Tags::None },
                        pattern: if end_of_block {
                            vec![true; 6]
                        } else {
                            Vec::new()
                        },
                        // T.4's six consecutive codes: only the first of
                        // them filled, where codes are.
                        pattern_filled: false,
                        layout,
                        ..reference::Framing::bare()
                    };
                    let n = all.len() as u8 + 1;
                    all.push(Framed { n, params, framing });
                }
            }
        }
        assert_eq!(all.len(), 12);
        all
    }

    /// Framing `n` of [`twelve`].
    fn framed(n: u8, columns: u32, polarity: Polarity, k: u32) -> Framed {
        let mut all = twelve(columns, polarity, k);
        all.swap_remove(usize::from(n) - 1)
    }

    /// The parameters of the twelve framings, `columns` wide, of
    /// `polarity`, the mixed coding's at `k`, in the table's order. The
    /// witnesses' tests take the table from here.
    pub(crate) fn every_framing(columns: u32, polarity: Polarity, k: u32) -> Vec<Params> {
        (twelve(columns, polarity, k).into_iter())
            .map(|framed| framed.params)
            .collect()
    }

    /// A row of `columns` pixels held in the low bits of `pixels`, the first
    /// pixel the highest of them, black `true`.
    fn row_of(pixels: u32, columns: u32) -> Vec<bool> {
        (0..columns)
            .map(|x| pixels >> (columns - 1 - x) & 1 == 1)
            .collect()
    }

    /// Rows of pixels packed under `polarity`, the bits past the width 0.
    fn packed(rows: &[Vec<bool>], polarity: Polarity) -> Vec<u8> {
        let mut out = Vec::new();
        for row in rows {
            for byte in row.chunks(8) {
                let bits = (byte.iter().enumerate()).fold(0u8, |b, (i, &black)| {
                    b | u8::from(black == (polarity == Polarity::BlackIs1)) << (7 - i)
                });
                out.push(bits);
            }
        }
        out
    }

    /// Packed rows as their pixels, black `true`.
    fn unpacked(pixels: &[u8], columns: u32, polarity: Polarity) -> Vec<Vec<bool>> {
        let stride = (columns as usize).div_ceil(8);
        (pixels.chunks(stride))
            .map(|row| {
                (0..columns as usize)
                    .map(|x| {
                        (row[x / 8] >> (7 - x % 8) & 1 == 1) == (polarity == Polarity::BlackIs1)
                    })
                    .collect()
            })
            .collect()
    }

    /// A row's changes, a pixel at a time.
    fn changes(row: &[bool]) -> Vec<u32> {
        (0..row.len())
            .filter(|&x| row[x] != (x > 0 && row[x - 1]))
            .map(|x| x as u32)
            .collect()
    }

    /// The reference writer's block of `rows` framed as `framing`, padded.
    fn by_reference(rows: &[Vec<bool>], framing: &reference::Framing) -> Vec<u8> {
        let width = rows.first().map_or(0, Vec::len);
        let rows: Vec<&[bool]> = rows.iter().map(Vec::as_slice).collect();
        reference::bytes(&reference::group3(width, &rows, framing))
    }

    /// `digits`, code words one after another, as the bytes they fill, the
    /// last filled with zeros.
    fn bytes_of(digits: &[&str]) -> Vec<u8> {
        let bits: Vec<bool> = digits.concat().bytes().map(|d| d == b'1').collect();
        reference::bytes(&bits)
    }

    /// `coded`, written under `written`, read back by the decoder: `pixels`,
    /// its rows with the bits past the width 0, every row, every byte, no
    /// fault, complete.
    fn reads_back(coded: &[u8], written: &Params, pixels: &[u8], what: &str) {
        let mut ours = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let decoded = decode_into_with(coded, written, &Options::DEFAULT, &mut ours, &mut faults)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let stride = written.stride().max(1);
        assert_eq!(faults, [], "{what}");
        assert!(decoded.is_complete(), "{what}: {decoded:?}");
        assert_eq!(decoded.rows as usize, pixels.len() / stride, "{what}");
        assert_eq!(decoded.read, coded.len(), "{what}: the bytes read");
        assert!(ours == pixels, "{what}: the rows");
    }

    /// What a PDF's dictionary says of `written` makes the same parameters
    /// field by field, but fill that ends each code on a byte, which is no
    /// alignment to a decoder, and no rows stated, which is rows not known.
    fn the_dictionary_says(written: &Params, what: &str) {
        let back = Params::from(DecodeParms::from_params(written));
        assert_eq!(back.coding, written.coding, "{what}");
        assert_eq!(back.columns, written.columns, "{what}");
        assert_eq!(back.rows, written.rows.filter(|&rows| rows > 0), "{what}");
        assert_eq!(back.polarity, written.polarity, "{what}");
        assert_eq!(back.end_of_line, written.end_of_line, "{what}");
        let align = match written.align {
            Align::EndOfLine => Align::Unaligned,
            align => align,
        };
        assert_eq!(back.align, align, "{what}");
        assert_eq!(back.end_of_block, written.end_of_block, "{what}");
    }

    /// `rows` as one block in framing `framed`, through the public calls:
    /// `encode`'s bytes are the reference writer's; the parameters given
    /// back are those asked with the rows counted, and the dictionary's are
    /// the same field by field; the decoder reads them back under those
    /// given, every row and every byte with no fault; an `Encoder` given a
    /// row a push writes the same bytes; and hayro-ccitt, strict, reads the
    /// same rows and every byte.
    fn round_trips(framed: &Framed, rows: &[Vec<bool>]) {
        let Framed { n, params, framing } = framed;
        let what = format!("framing {n}, {} wide, {} rows", params.columns, rows.len());
        let pixels = packed(rows, params.polarity);
        let mut coded = Vec::new();
        let written = encode(&pixels, params, &mut coded).unwrap();
        assert_eq!(written, params.with_rows(rows.len() as u32), "{what}");
        let bound = max_encoded_len(params, rows.len() as u32).unwrap();
        assert!(
            coded.len() <= bound,
            "{what}: {} bytes > max_encoded_len {bound}",
            coded.len()
        );
        assert!(
            coded == by_reference(rows, framing),
            "{what}: the reference's bytes"
        );
        the_dictionary_says(&written, &what);
        reads_back(&coded, &written, &pixels, &what);

        let mut encoder = Encoder::new(params).unwrap();
        let mut pushed = Vec::new();
        for row in pixels.chunks(params.stride()) {
            encoder.push(row, &mut pushed).unwrap();
        }
        assert_eq!(encoder.finish(&mut pushed).unwrap(), written, "{what}");
        assert!(pushed == coded, "{what}: a row a push");

        let (theirs, used) =
            witnesses::decoded(&coded, &written).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(used, coded.len(), "{what}: the bytes hayro-ccitt read");
        let want: Vec<Vec<u32>> = rows.iter().map(|row| changes(row)).collect();
        assert!(theirs == want, "{what}: hayro-ccitt's rows");
    }

    /// Every row of `columns` pixels, in order.
    fn every_row(columns: u32) -> Vec<Vec<bool>> {
        (0..1u32 << columns).map(|p| row_of(p, columns)).collect()
    }

    /// Every row of 1 to 16 pixels, 131,070 rows, each width's as one block
    /// in framing `n` of the one-dimensional coding, round trips. In the
    /// first framing, where the block is the rows' bits and no more, each
    /// row is held to a bound on its bits, 4.5 a pixel and 8 more (twice
    /// them at most 9 a pixel and 16), which a row of alternate pixels from
    /// black meets at every even width: white 1 is 6 bits, black 1 is 3,
    /// and the white run of none 8.
    fn every_row_to_16_wide(n: u8) {
        for columns in 1..=16 {
            let rows = every_row(columns);
            round_trips(&framed(n, columns, Polarity::BlackIs1, 2), &rows);
            if n == 1 {
                let mut bits = Vec::new();
                for row in &rows {
                    bits.clear();
                    reference::one_dimensional(row, &mut bits);
                    assert!(
                        2 * bits.len() <= 9 * columns as usize + 16,
                        "{columns} {row:?}: {} bits",
                        bits.len()
                    );
                }
            }
        }
    }

    #[test]
    fn every_row_to_16_wide_one_after_another_round_trips() {
        every_row_to_16_wide(1);
    }

    #[test]
    fn every_row_to_16_wide_one_after_another_then_the_return_to_control_round_trips() {
        every_row_to_16_wide(2);
    }

    #[test]
    fn every_row_to_16_wide_each_on_a_byte_round_trips() {
        every_row_to_16_wide(3);
    }

    #[test]
    fn every_row_to_16_wide_each_on_a_byte_then_the_return_to_control_round_trips() {
        every_row_to_16_wide(4);
    }

    #[test]
    fn every_row_to_16_wide_after_a_code_round_trips() {
        every_row_to_16_wide(5);
    }

    #[test]
    fn every_row_to_16_wide_after_a_code_then_the_return_to_control_round_trips() {
        every_row_to_16_wide(6);
    }

    #[test]
    fn every_row_to_16_wide_after_a_code_ending_on_a_byte_round_trips() {
        every_row_to_16_wide(7);
    }

    #[test]
    fn every_row_to_16_wide_after_a_code_ending_on_a_byte_then_the_return_to_control_round_trips() {
        every_row_to_16_wide(8);
    }

    /// Every pair of rows to 8 pixels wide, 87,380 pairs, each width's
    /// pairs one after another as one block in framing `n` of the mixed
    /// coding, round trips: by a cadence of 1, each row coded alone, and of
    /// 2, each pair's first row coded alone and its second against it. In
    /// the first of the four framings each second row is held to the bound
    /// the Group 4 tests hold a row coded against the row above to, 7 bits
    /// a pixel and 7 more.
    fn every_pair_to_8_wide(n: u8) {
        for columns in 1..=8 {
            let each = every_row(columns);
            let mut rows = Vec::with_capacity(each.len() * each.len() * 2);
            for first in &each {
                for second in &each {
                    rows.push(first.clone());
                    rows.push(second.clone());
                }
            }
            for k in [1, 2] {
                round_trips(&framed(n, columns, Polarity::BlackIs1, k), &rows);
            }
            if n == 9 {
                let mut bits = Vec::new();
                for pair in rows.chunks(2) {
                    bits.clear();
                    reference::row(&pair[0], &pair[1], &mut bits);
                    assert!(bits.len() <= 7 * columns as usize + 7, "{columns} {pair:?}");
                }
            }
        }
    }

    #[test]
    fn every_pair_of_rows_to_8_wide_mixed_after_a_code_round_trips() {
        every_pair_to_8_wide(9);
    }

    #[test]
    fn every_pair_of_rows_to_8_wide_mixed_after_a_code_then_the_return_to_control_round_trips() {
        every_pair_to_8_wide(10);
    }

    #[test]
    fn every_pair_of_rows_to_8_wide_mixed_after_a_code_ending_on_a_byte_round_trips() {
        every_pair_to_8_wide(11);
    }

    #[test]
    fn every_pair_of_rows_to_8_wide_mixed_after_a_code_ending_on_a_byte_then_the_return_to_control_round_trips()
     {
        every_pair_to_8_wide(12);
    }

    /// Rows `columns` wide from `seed`: noise, rows of a few runs, white
    /// rows and black ones, and rows like the row above.
    fn seeded_rows(seed: &mut u64, columns: u32, rows: usize) -> Vec<Vec<bool>> {
        let mut out: Vec<Vec<bool>> = Vec::new();
        for y in 0..rows {
            let marks = noise(seed, columns as usize + 1);
            let row = match marks[columns as usize] % 6 {
                0 => vec![false; columns as usize],
                1 => vec![true; columns as usize],
                2 if y > 0 => out[y - 1].clone(),
                3 => marks
                    .iter()
                    .take(columns as usize)
                    .map(|m| m % 9 == 0)
                    .collect(),
                _ => marks
                    .iter()
                    .take(columns as usize)
                    .map(|m| m & 1 == 1)
                    .collect(),
            };
            out.push(row);
        }
        out
    }

    /// The cadences the tests take: 1 to 9, 64, and the largest.
    const CADENCES: [u32; 11] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 64, u32::MAX];

    /// The mixed coding's cadence, for each `k` of [`CADENCES`], on blocks
    /// of 0 to 30 rows 23 wide in each of its four framings: the bytes are
    /// the reference writer's by its cadence, the first row and every
    /// `k`th after it coded alone; and so they are given a row a push and
    /// in bands of one to four rows, the cadence counted over the block.
    #[test]
    fn the_cadence_codes_the_first_row_and_every_kth_alone_as_the_reference_does() {
        let mut seed = 0x8c3d_1e5a_77f0_2b49;
        let page = seeded_rows(&mut seed, 23, 30);
        for k in CADENCES {
            for framed in twelve(23, Polarity::WhiteIs1, k).into_iter().skip(8) {
                for rows in 0..=30 {
                    let what = format!("k {k}, framing {}, {rows} rows", framed.n);
                    let pixels = packed(&page[..rows], Polarity::WhiteIs1);
                    let mut coded = Vec::new();
                    encode(&pixels, &framed.params, &mut coded).unwrap();
                    let want = by_reference(&page[..rows], &framed.framing);
                    assert_eq!(coded, want, "{what}");
                    let mut encoder = Encoder::new(&framed.params).unwrap();
                    let mut out = Vec::new();
                    let mut at = 0;
                    let mut band = 0;
                    while at < rows {
                        band = band % 4 + 1;
                        let end = (at + band).min(rows);
                        encoder.push(&pixels[at * 3..end * 3], &mut out).unwrap();
                        at = end;
                    }
                    encoder.finish(&mut out).unwrap();
                    assert_eq!(out, want, "{what}: in bands");
                }
            }
        }
    }

    /// The cadence again, apart from the reference writer: blocks of white
    /// rows 8 wide, each an end-of-line code, a tag and the row, coded
    /// alone `10011` (white 8) or against the row above `1` (`V(0)`), read
    /// back a code word at a time. The tags are 1 exactly at the first row
    /// and every `k`th after it, so that no more than `k - 1` zeros follow a
    /// one, and nothing but the pad is after the last row.
    #[test]
    fn the_cadence_tags_the_first_row_and_every_kth_and_no_others() {
        for k in CADENCES {
            for rows in 0..=30usize {
                let params = Params::new(Coding::Group3Mixed { k }, 8, Polarity::BlackIs1)
                    .with_end_of_line(true)
                    .with_end_of_block(false);
                let mut coded = Vec::new();
                encode(&vec![0; rows], &params, &mut coded).unwrap();
                let bits: Vec<u8> = (coded.iter())
                    .flat_map(|byte| (0..8).map(move |i| b'0' + (byte >> (7 - i) & 1)))
                    .collect();
                let mut at = 0;
                let mut zeros = 0;
                for i in 0..rows {
                    let what = format!("k {k}, row {i} of {rows}");
                    assert_eq!(&bits[at..at + 12], EOL.as_bytes(), "{what}");
                    let tag = bits[at + 12] == b'1';
                    at += 13;
                    assert_eq!(tag, i % k as usize == 0, "{what}");
                    let row: &[u8] = if tag { b"10011" } else { b"1" };
                    assert_eq!(&bits[at..at + row.len()], row, "{what}");
                    at += row.len();
                    zeros = if tag { 0 } else { zeros + 1 };
                    assert!(zeros < k, "{what}");
                }
                assert!(bits.len() - at < 8, "k {k}, {rows} rows: the pad");
                assert!(bits[at..].iter().all(|&b| b == b'0'), "k {k}, {rows} rows");
            }
        }
    }

    /// A block by a cadence of 3, seven rows 8 wide and the return to
    /// control, written out a code word at a time as T.4's Figures 8 and 9
    /// lay a page out: each row after its end-of-line code and its tag, the
    /// first row and every third coded alone, the rest against the row
    /// above, then six codes each tagged 1.
    #[test]
    fn a_block_by_a_cadence_of_3_is_its_code_words() {
        let w = || vec![false; 8];
        let b = || vec![true; 8];
        let rows = [w(), w(), b(), b(), w(), b(), w()];
        let params =
            Params::new(Coding::Group3Mixed { k: 3 }, 8, Polarity::BlackIs1).with_end_of_line(true);
        let mut coded = Vec::new();
        let written = encode(&packed(&rows, Polarity::BlackIs1), &params, &mut coded).unwrap();
        let (eol_1, eol_0) = ("0000000000011", "0000000000010");
        let w_alone = "10011";
        let b_alone = "00110101000101";
        let words = [
            // Row 0, alone: white 8.
            eol_1,
            w_alone,
            // Row 1, white under white: V(0).
            eol_0,
            "1",
            // Row 2, black under white: H, white 0, black 8.
            eol_0,
            "001",
            b_alone,
            // Row 3, alone: white 0, black 8.
            eol_1,
            b_alone,
            // Row 4, white under black: H, white 8, black 0.
            eol_0,
            "001",
            w_alone,
            "0000110111",
            // Row 5, black under white.
            eol_0,
            "001",
            b_alone,
            // Row 6, alone.
            eol_1,
            w_alone,
            // The return to control.
            eol_1,
            eol_1,
            eol_1,
            eol_1,
            eol_1,
            eol_1,
        ];
        assert_eq!(coded, bytes_of(&words));
        assert_eq!(written.rows, Some(7));
        reads_back(&coded, &written, &packed(&rows, Polarity::BlackIs1), "k 3");
    }

    /// Each of the twelve framings on two rows 4 wide, black then white,
    /// the mixed coding by a cadence of 2: the bytes written out a code
    /// word at a time, from T.4's tables (black alone is white 0, black 4;
    /// white alone white 4; white under black `H`, white 4, black 0), and
    /// read back under the parameters given back and under the
    /// dictionary's.
    #[test]
    fn each_framing_of_two_rows_is_its_code_words() {
        let b_alone = "00110101011";
        let w_alone = "1011";
        let w_on_b = "00110110000110111";
        let rtc = [EOL; 6];
        let tagged = ["0000000000011"; 6];
        let cases: [&[&str]; 12] = [
            &[b_alone, w_alone],
            &[b_alone, w_alone, &rtc.concat()],
            // Five zeros after black's eleven bits, four after white's.
            &[b_alone, "00000", w_alone, "0000"],
            &[b_alone, "00000", w_alone, "0000", &rtc.concat()],
            &[EOL, b_alone, EOL, w_alone],
            &[EOL, b_alone, EOL, w_alone, &rtc.concat()],
            // Four zeros end the first code on a byte, one the second.
            &["0000", EOL, b_alone, "0", EOL, w_alone],
            // The row ends at bit 44 and its own code at 56, unfilled; the
            // five after it follow at once.
            &["0000", EOL, b_alone, "0", EOL, w_alone, &rtc.concat()],
            &[EOL, "1", b_alone, EOL, "0", w_on_b],
            &[EOL, "1", b_alone, EOL, "0", w_on_b, &tagged.concat()],
            // The first row ends at bit 28, its code at 40 with no fill.
            &["0000", EOL, "1", b_alone, EOL, "0", w_on_b],
            // The second ends at bit 58: two zeros end its code on a byte.
            &[
                "0000",
                EOL,
                "1",
                b_alone,
                EOL,
                "0",
                w_on_b,
                "00",
                &tagged.concat(),
            ],
        ];
        let rows = [vec![true; 4], vec![false; 4]];
        for (framed, words) in twelve(4, Polarity::BlackIs1, 2).into_iter().zip(cases) {
            let what = format!("framing {}", framed.n);
            let pixels = packed(&rows, Polarity::BlackIs1);
            let mut coded = Vec::new();
            let written = encode(&pixels, &framed.params, &mut coded).unwrap();
            assert_eq!(coded, bytes_of(words), "{what}");
            reads_back(&coded, &written, &pixels, &what);
            let dictionary = Params::from(DecodeParms::from_params(&written));
            reads_back(
                &coded,
                &dictionary,
                &pixels,
                &format!("{what}, the dictionary's"),
            );
        }
    }

    /// With no rows, each framing is nothing, or its return to control
    /// alone: six codes from bit 0, or under fill that ends each code on a
    /// byte the first after four zeros, in the mixed coding each tagged 1.
    /// Read back under the parameters given back and the dictionary's, no
    /// row and every byte, by an `Encoder` given no push too.
    #[test]
    fn a_block_of_no_rows_is_nothing_or_its_return_to_control() {
        let six = EOL.repeat(6);
        let tagged = "0000000000011".repeat(6);
        let filled = ["0000", &six].concat();
        let filled_tagged = ["0000", &tagged].concat();
        let cases: [&str; 12] = [
            "",
            &six,
            "",
            &six,
            "",
            &six,
            "",
            &filled,
            "",
            &tagged,
            "",
            &filled_tagged,
        ];
        for (framed, digits) in twelve(1728, Polarity::WhiteIs1, 4).into_iter().zip(cases) {
            let what = format!("framing {}", framed.n);
            let want = bytes_of(&[digits]);
            assert_eq!(
                want.len(),
                [0, 9, 0, 9, 0, 9, 0, 10, 0, 10, 0, 11][usize::from(framed.n) - 1]
            );
            let mut coded = Vec::new();
            let written = encode(&[], &framed.params, &mut coded).unwrap();
            assert_eq!(coded, want, "{what}");
            assert_eq!(written, framed.params.with_rows(0), "{what}");
            let mut out = Vec::new();
            let finished = Encoder::new(&framed.params)
                .unwrap()
                .finish(&mut out)
                .unwrap();
            assert_eq!((finished, &out), (written, &want), "{what}: finish");
            reads_back(&coded, &written, &[], &what);
            let dictionary = Params::from(DecodeParms::from_params(&written));
            reads_back(
                &coded,
                &dictionary,
                &[],
                &format!("{what}, the dictionary's"),
            );
        }
    }

    /// Fill that ends a code on a byte, at each of the eight places in a
    /// byte the row before the code can end at, the place that needs no
    /// zero among them, in both codings and with the return to control
    /// after: rows found whose coding ends at each place, a white row after
    /// each. The bytes are the reference writer's; the second code's last
    /// byte is `0x01` and the four bits before it zeros, so that it ends on
    /// the byte after 0 to 7 zeros of fill; and the block reads back under
    /// the parameters given back and the dictionary's.
    #[test]
    fn fill_ends_each_code_on_a_byte_from_each_place_in_a_byte() {
        for (n, tag) in [(7u8, 0usize), (8, 0), (11, 1), (12, 1)] {
            // For each place a row's coding can end at, the first such row.
            let mut found: Vec<Option<Vec<bool>>> = vec![None; 8];
            let mut bits = Vec::new();
            for columns in 1..=6 {
                for row in every_row(columns) {
                    bits.clear();
                    reference::one_dimensional(&row, &mut bits);
                    // The first code ends at bit 16, the tag after it.
                    let place = (16 + tag + bits.len()) % 8;
                    found[place].get_or_insert(row);
                }
            }
            let mut fills = BTreeSet::new();
            for (place, row) in found.into_iter().enumerate() {
                let row = row.unwrap_or_else(|| panic!("no row ends at {place}"));
                let columns = row.len() as u32;
                let framed = framed(n, columns, Polarity::BlackIs1, 2);
                let rows = [row, vec![false; columns as usize]];
                let what = format!("framing {n}, a row ending at {place}");
                let pixels = packed(&rows, Polarity::BlackIs1);
                let mut coded = Vec::new();
                let written = encode(&pixels, &framed.params, &mut coded).unwrap();
                assert_eq!(coded, by_reference(&rows, &framed.framing), "{what}");
                bits.clear();
                reference::one_dimensional(&rows[0], &mut bits);
                let fill = (0..8).find(|z| (place + z + 12) % 8 == 0).unwrap();
                let end = 16 + tag + bits.len() + fill + 12;
                assert_eq!(coded[end / 8 - 1], 0x01, "{what}");
                assert_eq!(coded[end / 8 - 2] & 0x0f, 0, "{what}");
                fills.insert(fill);
                reads_back(&coded, &written, &pixels, &what);
                let dictionary = Params::from(DecodeParms::from_params(&written));
                reads_back(&coded, &dictionary, &pixels, &what);
            }
            assert_eq!(fills, (0..8).collect(), "framing {n}");
        }
    }

    /// The run lengths past 10,500 the sweep codes, as the Group 4 sweep
    /// takes them: about 2^16, 2^31 and the top.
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

    /// A row given as its changes, coded alone by the row coder, is the
    /// reference's run writer's codes of `runs`, white first, one after
    /// another.
    fn codes_as_its_runs(columns: u32, changes: &[u32], runs: &[u64]) {
        let mut writer = Writer::new();
        let mut out = Vec::new();
        one_dimensional(&Line::of(columns, changes), columns, &mut writer, &mut out);
        writer.pad(&mut out);
        let mut bits = Vec::new();
        for (i, &len) in runs.iter().enumerate() {
            reference::run(u32::try_from(len).unwrap(), i % 2 == 0, &mut bits);
        }
        assert!(out == reference::bytes(&bits), "{columns} {changes:?}");
    }

    /// Every run of 0 to 10,500 pixels in each color, and the lengths past
    /// it to the top of a `u32`, in rows of one, two and three runs coded
    /// alone: white `n`; black `n`, after a white run of none; white `n`
    /// then black 4; white 4, black `n`, white 4. And rows `u32::MAX`
    /// pixels wide, of one run in each color and of two and three. The
    /// bytes are the reference's run writer's, one run after another.
    #[test]
    fn every_run_to_10_500_and_past_it_codes_alone_as_its_length() {
        let max = u64::from(u32::MAX);
        for n in (0..=10_500).chain(PAST_10_500) {
            if n > 0 {
                codes_as_its_runs(n as u32, &[], &[n]);
                codes_as_its_runs(n as u32, &[0], &[0, n]);
            }
            if n > 0 && n + 4 <= max {
                codes_as_its_runs((n + 4) as u32, &[n as u32], &[n, 4]);
            }
            if n > 0 && n + 8 <= max {
                let changes = [4, (n + 4) as u32];
                codes_as_its_runs((n + 8) as u32, &changes, &[4, n, 4]);
            }
        }
        codes_as_its_runs(u32::MAX, &[], &[max]);
        codes_as_its_runs(u32::MAX, &[0], &[0, max]);
        codes_as_its_runs(u32::MAX, &[u32::MAX - 1], &[max - 1, 1]);
        codes_as_its_runs(u32::MAX, &[1, u32::MAX - 1], &[1, max - 2, 1]);
    }

    // What a caller can rely on, a promise a test, in each of the twelve
    // framings: the Group 4 tests of the same promises stand beside these.

    /// A page of `rows` rows `columns` wide, packed: noise, rows thinned to
    /// a few changes, and white rows in turn, the pad bits noise too.
    fn page(seed: &mut u64, columns: u32, rows: usize) -> Vec<u8> {
        let stride = (columns as usize).div_ceil(8);
        let mut pixels = noise(seed, stride * rows);
        for (i, row) in pixels.chunks_mut(stride).enumerate() {
            match i % 3 {
                0 => {}
                1 => row.iter_mut().for_each(|b| *b &= 0x81),
                _ => row.iter_mut().for_each(|b| *b = 0),
            }
        }
        pixels
    }

    /// `pixels` coded at once under `params`.
    fn coded(pixels: &[u8], params: &Params) -> Vec<u8> {
        let mut out = Vec::new();
        encode(pixels, params, &mut out).unwrap();
        out
    }

    /// The bits past the width in each row's last byte, under every
    /// pattern of them and noise besides, change nothing, in either
    /// polarity, in every framing; and the bytes are the reference
    /// writer's.
    #[test]
    fn the_bits_past_the_width_change_nothing_in_any_framing() {
        let mut seed = 0x243f_6a88_85a3_08d3;
        for columns in (1..=17).chain([63, 65, 2551]) {
            let stride = (columns as usize).div_ceil(8);
            let pad = (stride * 8) as u32 - columns;
            let pad_mask = ((1u16 << pad) - 1) as u8;
            let mut pixels = page(&mut seed, columns, 9);
            for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                for framed in twelve(columns, polarity, 3) {
                    for row in pixels.chunks_mut(stride) {
                        row[stride - 1] &= !pad_mask;
                    }
                    let clear = coded(&pixels, &framed.params);
                    let rows = unpacked(&pixels, columns, polarity);
                    let what = format!("{columns} {polarity:?} framing {}", framed.n);
                    assert_eq!(clear, by_reference(&rows, &framed.framing), "{what}");
                    let mut patterns: Vec<u8> = (0..=pad_mask).collect();
                    patterns.push(0);
                    for pattern in patterns {
                        let marks = noise(&mut seed, pixels.len() / stride);
                        for (row, n) in pixels.chunks_mut(stride).zip(marks) {
                            let bits = if pattern == 0 { n } else { pattern };
                            row[stride - 1] = row[stride - 1] & !pad_mask | bits & pad_mask;
                        }
                        assert_eq!(coded(&pixels, &framed.params), clear, "{what} {pattern:#x}");
                    }
                }
            }
        }
    }

    /// Every bit complemented, read under the other polarity, codes the
    /// same, in every framing.
    #[test]
    fn the_complement_under_the_other_polarity_codes_the_same_in_any_framing() {
        let mut seed = 0x1319_8a2e_0370_7344;
        for columns in [1, 7, 8, 9, 37, 2550] {
            let pixels = page(&mut seed, columns, 10);
            let complement: Vec<u8> = pixels.iter().map(|b| !b).collect();
            for framed in twelve(columns, Polarity::BlackIs1, 4) {
                let other = framed.params.with_polarity(Polarity::WhiteIs1);
                let what = format!("{columns} framing {}", framed.n);
                assert_eq!(
                    coded(&pixels, &framed.params),
                    coded(&complement, &other),
                    "{what}"
                );
            }
        }
    }

    /// Each refusal of a push, in every framing, writes nothing and leaves
    /// the encoder as it was, which goes on to write what it would have
    /// without it; and a count not met refuses `finish` and `encode` with
    /// nothing written.
    #[test]
    fn a_refusal_writes_nothing_and_the_encoder_goes_on_in_any_framing() {
        let mut seed = 0xa409_3822_299f_31d0;
        let columns = 37;
        let pixels = page(&mut seed, columns, 8);
        for params in every_framing(columns, Polarity::BlackIs1, 3) {
            let params = params.with_rows(8);
            let what = format!("{params:?}");
            let want = coded(&pixels, &params);
            let mut encoder = Encoder::new(&params).unwrap();
            let mut out = vec![0xa5];
            encoder.push(&pixels[..15], &mut out).unwrap();
            let held = out.clone();
            let before = format!("{encoder:?}");
            let refusals = [
                (
                    encoder.push(&pixels[15..22], &mut out),
                    Unencodable::PartialRow { missing: 3 },
                ),
                (
                    encoder.push_strided(&pixels[15..], 4, &mut out),
                    Unencodable::Stride {
                        stride: 4,
                        least: 5,
                    },
                ),
                (
                    encoder.push(&[pixels.as_slice(), &pixels[..5]].concat(), &mut out),
                    Unencodable::Rows {
                        stated: 8,
                        given: 12,
                    },
                ),
            ];
            for (refused, error) in refusals {
                assert_eq!(refused, Err(error), "{what}");
            }
            assert_eq!(out, held, "{what}");
            assert_eq!(format!("{encoder:?}"), before, "{what}");
            encoder.push(&pixels[15..], &mut out).unwrap();
            assert_eq!(encoder.finish(&mut out).unwrap().rows, Some(8));
            assert_eq!(out[1..], want, "{what}");

            let mut encoder = Encoder::new(&params).unwrap();
            let mut out = Vec::new();
            encoder.push(&pixels[..35], &mut out).unwrap();
            let held = out.clone();
            let short = Unencodable::Rows {
                stated: 8,
                given: 7,
            };
            assert_eq!(encoder.finish(&mut out), Err(short), "{what}");
            assert_eq!(out, held, "{what}");
            let mut out = vec![0xa5];
            assert_eq!(encode(&pixels[..35], &params, &mut out), Err(short));
            assert_eq!(out, [0xa5], "{what}");
        }
    }

    /// A stated count, in every framing, is met by pushes of any sizes,
    /// and the push that brings its last row ends the block, which
    /// `finish` then leaves as it is; a push past it is refused, but one of
    /// no rows. A count of 0 has no push that brings a last row: `finish`
    /// ends it.
    #[test]
    fn a_stated_count_ends_the_block_at_its_last_row_in_any_framing() {
        let mut seed = 0x0801_f2e2_858e_fc16;
        let columns = 70;
        let stride = 9;
        let pixels = page(&mut seed, columns, 5);
        for params in every_framing(columns, Polarity::WhiteIs1, 2) {
            let what = format!("{params:?}");
            let params = params.with_rows(5);
            let want = coded(&pixels, &params);
            let mut encoder = Encoder::new(&params).unwrap();
            let mut out = Vec::new();
            encoder.push(&pixels[..2 * stride], &mut out).unwrap();
            assert!(out.len() < want.len(), "{what}");
            let past = Unencodable::Rows {
                stated: 5,
                given: 6,
            };
            assert_eq!(encoder.push(&pixels[..4 * stride], &mut out), Err(past));
            encoder.push(&pixels[2 * stride..], &mut out).unwrap();
            assert_eq!(out, want, "{what}: ended by the last push");
            assert_eq!(encoder.push(&pixels[..stride], &mut out), Err(past));
            encoder.push(&[], &mut out).unwrap();
            assert_eq!(encoder.finish(&mut out).unwrap(), params, "{what}");
            assert_eq!(out, want, "{what}: finish wrote after the block's end");

            let none = params.with_rows(0);
            let mut encoder = Encoder::new(&none).unwrap();
            let mut out = Vec::new();
            encoder.push(&[], &mut out).unwrap();
            let one = Unencodable::Rows {
                stated: 0,
                given: 1,
            };
            assert_eq!(encoder.push(&pixels[..stride], &mut out), Err(one));
            assert!(out.is_empty(), "{what}");
            assert_eq!(encoder.finish(&mut out).unwrap(), none, "{what}");
            assert_eq!(out, coded(&[], &none), "{what}");
        }
    }

    /// With no count stated, in every framing, the encoder counts, `finish`
    /// gives the count and ends the block, and the block isn't ended
    /// before it.
    #[test]
    fn with_no_count_stated_finish_counts_and_ends_the_block_in_any_framing() {
        let mut seed = 0xbe54_66cf_34e9_0c6c;
        let columns = 100;
        let pixels = page(&mut seed, columns, 7);
        for params in every_framing(columns, Polarity::BlackIs1, 4) {
            let what = format!("{params:?}");
            let mut want = Vec::new();
            assert_eq!(
                encode(&pixels, &params, &mut want).unwrap(),
                params.with_rows(7)
            );
            let mut encoder = Encoder::new(&params).unwrap();
            let mut out = Vec::new();
            for band in [&pixels[..39], &[], &pixels[39..], &[]] {
                encoder.push(band, &mut out).unwrap();
            }
            if params.end_of_block {
                assert!(out.len() < want.len(), "{what}: ended before `finish`");
            }
            assert_eq!(encoder.finish(&mut out).unwrap(), params.with_rows(7));
            assert_eq!(out, want, "{what}");
        }
    }

    /// Eight rows given in every way they can fall into bands, the count
    /// stated or not, code as the page at once in every framing, and a
    /// stated count's block is ended by the last band; and rows padded to
    /// each stride from a row's bytes to three more, the padding noise and
    /// the last row ending anywhere from its own bytes to the stride, code
    /// as the rows do packed.
    #[test]
    fn bands_and_strides_code_as_the_page_in_any_framing() {
        let mut seed = 0xc0ac_29b7_c97c_50dd;
        for columns in [7, 37, 2550] {
            let stride = (columns as usize).div_ceil(8);
            let pixels = page(&mut seed, columns, 8);
            for unstated in every_framing(columns, Polarity::BlackIs1, 3) {
                for params in [unstated, unstated.with_rows(8)] {
                    let what = format!("{params:?}");
                    let want = coded(&pixels, &params);
                    for splits in 0..1u32 << 7 {
                        let mut encoder = Encoder::new(&params).unwrap();
                        let mut out = Vec::new();
                        let mut start = 0;
                        for row in 1..=8 {
                            if row == 8 || splits >> (row - 1) & 1 == 1 {
                                let band = &pixels[start * stride..row * stride];
                                encoder.push(band, &mut out).unwrap();
                                start = row;
                            }
                        }
                        if params.rows.is_some() {
                            assert_eq!(out, want, "{what} {splits:#x}: ended by the last push");
                        }
                        assert_eq!(encoder.finish(&mut out).unwrap(), params.with_rows(8));
                        assert_eq!(out, want, "{what} {splits:#x}");
                    }
                }
                let want = coded(&pixels, &unstated);
                for padded_to in stride..=stride + 3 {
                    let mut padded = noise(&mut seed, 8 * padded_to);
                    for (to, from) in padded.chunks_mut(padded_to).zip(pixels.chunks(stride)) {
                        to[..stride].copy_from_slice(from);
                    }
                    for end in 7 * padded_to + stride..=8 * padded_to {
                        let mut encoder = Encoder::new(&unstated).unwrap();
                        let mut out = Vec::new();
                        encoder
                            .push_strided(&padded[..end], padded_to, &mut out)
                            .unwrap();
                        assert_eq!(encoder.finish(&mut out).unwrap().rows, Some(8));
                        assert_eq!(out, want, "{unstated:?} {padded_to} {end}");
                    }
                }
            }
        }
    }

    /// After each push, in every framing, every whole byte coded so far is
    /// out and fewer than 8 bits are held, none where rows start on a
    /// byte: the bytes out are the bits the reference writer codes the
    /// rows so far in, over 8, rounded up where rows start on a byte.
    #[test]
    fn fewer_than_8_bits_are_held_between_pushes_in_any_framing() {
        let mut seed = 0x9216_d5d9_8979_fb1b;
        for columns in [1, 9, 33, 129, 2550] {
            let stride = (columns as usize).div_ceil(8);
            let pixels = page(&mut seed, columns, 12);
            let rows = unpacked(&pixels, columns, Polarity::BlackIs1);
            for framed in twelve(columns, Polarity::BlackIs1, 3) {
                let mut framing = framed.framing.clone();
                framing.pattern.clear();
                let mut encoder = Encoder::new(&framed.params).unwrap();
                let mut out = Vec::new();
                for (i, row) in pixels.chunks(stride).enumerate() {
                    encoder.push(row, &mut out).unwrap();
                    let refs: Vec<&[bool]> = rows[..=i].iter().map(Vec::as_slice).collect();
                    let bits = reference::group3(columns as usize, &refs, &framing).len();
                    let whole = if framed.params.align == Align::RowStart {
                        bits.div_ceil(8)
                    } else {
                        bits / 8
                    };
                    assert_eq!(out.len(), whole, "{columns} framing {} row {i}", framed.n);
                }
            }
        }
    }

    /// The same pixels and parameters give the same bytes every time, and
    /// twice into one buffer, the block twice, in every framing.
    #[test]
    fn the_same_page_codes_the_same_twice_in_any_framing() {
        let mut seed = 0x0d95_748f_728e_b658;
        let pixels = page(&mut seed, 2550, 30);
        for params in every_framing(2550, Polarity::BlackIs1, 4) {
            let first = coded(&pixels, &params);
            assert_eq!(coded(&pixels, &params), first, "{params:?}");
            let mut both = Vec::new();
            encode(&pixels, &params, &mut both).unwrap();
            encode(&pixels, &params, &mut both).unwrap();
            assert_eq!(both, [first.as_slice(), &first].concat(), "{params:?}");
        }
    }

    /// What `encode` gives back, in every framing, is the parameters asked
    /// with the rows counted, whose `/DecodeParms` say what was written:
    /// `/K` by the coding, 0 or the cadence, `/EndOfLine` as asked,
    /// `/EncodedByteAlign` true where rows start on a byte alone, and the
    /// rest as asked; and the dictionary's parameters read the block back.
    #[test]
    fn the_params_given_back_say_what_was_written_in_any_framing() {
        let mut seed = 0x7b54_a41d_c25a_59b5;
        let pixels = page(&mut seed, 20, 6);
        for polarity in [Polarity::WhiteIs1, Polarity::BlackIs1] {
            for params in every_framing(20, polarity, 5) {
                for stated in [None, Some(6)] {
                    let mut params = params;
                    params.rows = stated;
                    let what = format!("{params:?}");
                    let mut out = Vec::new();
                    let written = encode(&pixels, &params, &mut out).unwrap();
                    assert_eq!(written, params.with_rows(6), "{what}");
                    let want = DecodeParms {
                        k: if params.coding == Coding::Group3 {
                            0
                        } else {
                            5
                        },
                        end_of_line: params.end_of_line,
                        encoded_byte_align: params.align == Align::RowStart,
                        columns: 20,
                        rows: 6,
                        end_of_block: params.end_of_block,
                        black_is_1: polarity == Polarity::BlackIs1,
                        damaged_rows_before_error: 0,
                    };
                    assert_eq!(DecodeParms::from_params(&written), want, "{what}");
                    let mut cleared = pixels.clone();
                    for row in cleared.chunks_mut(3) {
                        row[2] &= 0xf0;
                    }
                    let dictionary = Params::from(want);
                    reads_back(&out, &dictionary, &cleared, &what);
                }
            }
        }
    }

    /// A cadence past the most a signed 32-bit integer holds is written as
    /// any other and given back as asked, and its `/DecodeParms` say `/K`
    /// as 2,147,483,647, which a reader that holds integers in 32 bits
    /// takes as above 0: at 2,147,483,647, the next and the largest, in
    /// each of the mixed coding's four framings, a block of fewer rows
    /// than any of them is the same bytes, the first row alone coded
    /// alone, and the dictionary's parameters read it back.
    #[test]
    fn a_cadence_past_a_signed_32_bit_integer_is_said_as_its_most() {
        let mut seed = 0x51c0_9e2f_b6d3_a871;
        let pixels = page(&mut seed, 20, 6);
        let mut cleared = pixels.clone();
        for row in cleared.chunks_mut(3) {
            row[2] &= 0xf0;
        }
        let most = i32::MAX as u32;
        for n in 9..=12 {
            let mut first = None;
            for k in [most, most + 1, u32::MAX] {
                let params = framed(n, 20, Polarity::BlackIs1, k).params;
                let what = format!("{params:?}");
                let mut out = Vec::new();
                let written = encode(&pixels, &params, &mut out).unwrap();
                assert_eq!(written, params.with_rows(6), "{what}");
                let parms = DecodeParms::from_params(&written);
                assert_eq!(parms.k, 2_147_483_647, "{what}");
                let dictionary = Params::from(parms);
                assert_eq!(dictionary.coding, Coding::Group3Mixed { k: most }, "{what}");
                reads_back(&out, &dictionary, &cleared, &what);
                assert_eq!(first.get_or_insert(out.clone()), &out, "{what}");
            }
        }
    }

    /// Each parameter set the encoder doesn't write, in either polarity,
    /// with the end-of-block pattern and without, is refused by `new`, and
    /// by `encode` with nothing written: end-of-line codes with rows that
    /// start on a byte, in either coding; fill before codes there are
    /// none of; the mixed coding with no codes; a cadence of 0; and fill
    /// before codes in Group 4. No columns comes first, as in Group 4.
    #[test]
    fn the_group_3_parameters_it_doesnt_write_are_refused_before_a_row() {
        for polarity in [Polarity::WhiteIs1, Polarity::BlackIs1] {
            for end_of_block in [true, false] {
                let of = |coding| Params::new(coding, 8, polarity).with_end_of_block(end_of_block);
                let mixed = of(Coding::Group3Mixed { k: 2 });
                let refused = [
                    of(Coding::Group3)
                        .with_end_of_line(true)
                        .with_align(Align::RowStart),
                    mixed.with_end_of_line(true).with_align(Align::RowStart),
                    of(Coding::Group3).with_align(Align::EndOfLine),
                    mixed.with_align(Align::EndOfLine),
                    mixed,
                    mixed.with_align(Align::RowStart),
                    of(Coding::Group3Mixed { k: 0 }).with_end_of_line(true),
                    of(Coding::Group3Mixed { k: 0 })
                        .with_end_of_line(true)
                        .with_align(Align::EndOfLine),
                    of(Coding::Group4).with_align(Align::EndOfLine),
                    of(Coding::Group4)
                        .with_align(Align::EndOfLine)
                        .with_end_of_line(true),
                ];
                for params in refused {
                    for rows in [None, Some(1)] {
                        let params = Params { rows, ..params };
                        assert_eq!(
                            Encoder::new(&params).err(),
                            Some(Unencodable::Format),
                            "{params:?}"
                        );
                        let mut out = vec![0xa5];
                        assert_eq!(encode(&[0], &params, &mut out), Err(Unencodable::Format));
                        assert_eq!(out, [0xa5], "{params:?}");
                        let none = Params {
                            columns: 0,
                            ..params
                        };
                        assert_eq!(Encoder::new(&none).err(), Some(Unencodable::Columns));
                    }
                }
                for params in every_framing(8, polarity, 2) {
                    let params = params.with_end_of_block(end_of_block);
                    assert!(Encoder::new(&params).is_ok(), "{params:?}");
                }
            }
        }
        assert_eq!(
            Unencodable::Format.to_string(),
            "the parameters aren't ones it writes"
        );
    }

    /// The decoder reads fill that ends each code on a byte as no
    /// alignment: on seeded Group 3 blocks of every framing the fuzz
    /// bodies' writer has, whole, cut and with a bit flipped, on Group 4
    /// pages, and on noise, under each coding, with codes promised and
    /// not, the pattern promised and not, rows stated and not, and damaged
    /// rows tolerated and not, `decode_into_with` and `scan_with` give the
    /// same pixels, `Decoded` and faults under `Align::EndOfLine` as under
    /// `Align::Unaligned`.
    #[test]
    fn the_decoder_reads_align_end_of_line_as_unaligned() {
        let mut seed = 0x3707_3443_9f84_9a1b;
        let mut blocks = Vec::new();
        for i in 0..240u32 {
            let columns = 1 + i % 41;
            let rows = (i / 41 % 6) as usize;
            let pixels = page(&mut seed, columns, rows);
            let marks = noise(&mut seed, 4);
            let tags: Vec<bool> = (0..rows)
                .map(|r| (marks[0] >> (r % 8)) & 1 == 1 || r == 0)
                .collect();
            let frame = Frame {
                coding: match marks[1] % 3 {
                    0 => RowCoding::Alone,
                    1 => RowCoding::Tagged(tags),
                    _ => RowCoding::Above,
                },
                before: marks[2] & 1 == 1,
                after: marks[2] & 2 == 2,
                fill: u32::from(marks[2] >> 4),
                pattern: vec![true; usize::from(marks[3] % 8)],
                last_tag: marks[3] & 8 == 8,
                pattern_filled: marks[3] & 16 == 16,
                layout: [
                    OnByte::Nowhere,
                    OnByte::PadFirst,
                    OnByte::CodeToByte,
                    OnByte::PadAfter,
                ][usize::from(marks[3] >> 5 & 3)],
            };
            let block = group3_framed(&pixels, columns, Polarity::BlackIs1, &frame);
            let cut = block[..block.len() / 2].to_vec();
            let mut flipped = block.clone();
            if let Some(byte) = flipped.get_mut(usize::from(marks[0]) % block.len().max(1)) {
                *byte ^= 1 << (marks[1] % 8);
            }
            let mut group4 = Vec::new();
            encode(
                &pixels,
                &Params::group4(columns, Polarity::BlackIs1),
                &mut group4,
            )
            .unwrap();
            for data in [block, cut, flipped, group4, noise(&mut seed, 12)] {
                blocks.push((columns, rows, data));
            }
        }
        let mut compared = 0;
        for (columns, rows, data) in &blocks {
            for coding in [Coding::Group4, Coding::Group3, Coding::Group3Mixed { k: 2 }] {
                for flags in 0..8 {
                    let mut params = Params::new(coding, *columns, Polarity::BlackIs1)
                        .with_end_of_line(flags & 1 != 0)
                        .with_end_of_block(flags & 2 != 0);
                    if flags & 4 != 0 {
                        params = params.with_rows(*rows as u32);
                    }
                    let filled = params.with_align(Align::EndOfLine);
                    for damaged in [0, 2] {
                        let options = Options::DEFAULT.with_damaged_rows(damaged);
                        let read = |params: &Params| {
                            let mut pixels = Vec::new();
                            let mut faults: Vec<Fault> = Vec::new();
                            let decoded =
                                decode_into_with(data, params, &options, &mut pixels, &mut faults);
                            let mut scanned: Vec<Fault> = Vec::new();
                            let scan = scan_with(data, params, &options, &mut scanned);
                            (decoded, pixels, faults, scan, scanned)
                        };
                        let (unaligned, ours): (Decoded, _) = {
                            let (decoded, pixels, faults, scan, scanned) = read(&params);
                            (decoded.unwrap(), (pixels, faults, scan, scanned))
                        };
                        let (decoded, pixels, faults, scan, scanned) = read(&filled);
                        assert_eq!(decoded, Ok(unaligned), "{params:?} {data:02x?}");
                        assert!((pixels, faults, scan, scanned) == ours, "{params:?}");
                        compared += 1;
                    }
                }
            }
        }
        assert_eq!(compared, 1200 * 3 * 8 * 2);
    }
}
