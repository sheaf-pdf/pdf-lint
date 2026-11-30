//! The Group 3 framing: what comes between and around the rows of T.4's two
//! codings, the one-dimensional (4.1) and the mixed (4.2). End-of-line
//! codes, their fill and, in the mixed coding, the tag bit after each; the
//! return to control; rows that start on a byte; and what's read after the
//! last row stated. The rows are the row decoders': a row coded alone the
//! one-dimensional decoder's, one coded against the row above the
//! two-dimensional decoder's, as Group 4's are.

use crate::bits::Reader;
use crate::params::{Align, Coding};

use super::row::{self, Stop};
use super::runs;
use super::{
    Cap, Decoder, END_OF_LINE_ZEROS, End, Fault, FaultKind, Sink, Zeros, end_of_line_in_32, zeros,
};

/// How many end-of-line codes one after another are Group 3's end-of-block
/// pattern, T.4's return to control (4.1.4), each followed in the mixed
/// coding by a tag bit of 1 (4.2.4).
const RETURN_TO_CONTROL: u32 = 6;

/// What a row's start read before the row: how many end-of-line codes one
/// after another, and in the mixed coding the tag bit of the last of them,
/// `true` for a row coded alone, where they were any.
struct Codes {
    count: u32,
    tag: Option<bool>,
}

impl<S: Sink> Decoder<'_, S> {
    /// The next Group 3 row decoded into `reference`, or why there's none.
    /// At its start: [`start`](Decoder::start), the pad and the codes;
    /// then, where neither the pattern nor the data's end has been met, the
    /// caps tested; then, in the mixed coding where no code was read, the
    /// row's tag bit; then the row, coded alone or against the row above as
    /// the tag says. After the last row stated, none of that:
    /// [`after_rows_of_group_3`](Decoder::after_rows_of_group_3).
    pub(super) fn next_or_end_of_group_3(&mut self) -> Result<(), End> {
        if self.params.rows == Some(self.rows) {
            return Err(self.after_rows_of_group_3());
        }
        let codes = self.start()?;
        let stride = self.params.stride();
        if self.left < stride {
            return Err(End::Cap(Cap::Output));
        }
        if self.rows == u32::MAX {
            return Err(End::Cap(Cap::Rows));
        }
        if self.params.end_of_line && codes.count == 0 && self.rows > 0 && self.sink.wants() {
            let bit = self.reader.bits_read();
            self.give(FaultKind::NoEndOfLine, bit);
        }
        let alone = match (self.params.coding, codes.tag) {
            (Coding::Group3Mixed { .. }, tag) => {
                let alone = match tag {
                    Some(alone) => alone,
                    // Where no code was read, a one is within the next
                    // eleven bits, so the tag is a bit of the data.
                    None => {
                        let alone = self.reader.peek(1) == 1;
                        self.reader.consume(1);
                        alone
                    }
                };
                if !alone && self.rows == 0 && self.sink.wants() {
                    // The tag is the bit just taken.
                    let bit = self.reader.bits_read() - 1;
                    self.give(FaultKind::FirstRow, bit);
                }
                alone
            }
            _ => true,
        };
        let got = if alone {
            runs::one_dimensional(
                &mut self.reader,
                &mut self.coding,
                self.params.columns,
                self.most,
                self.rows,
                &mut self.sink,
            )
        } else {
            row::two_dimensional(
                &mut self.reader,
                &self.reference,
                &mut self.coding,
                self.params.columns,
                self.most,
                self.rows,
                &mut self.sink,
            )
        };
        match got {
            Ok(()) => {
                core::mem::swap(&mut self.reference, &mut self.coding);
                self.rows += 1;
                self.left -= stride;
                self.read = self.reader.bits_read();
                Ok(())
            }
            Err(Stop::Fault(fault)) => {
                if self.sink.wants() {
                    self.sink.fault(fault);
                }
                self.read = fault.bit;
                Err(End::Fault(fault))
            }
            Err(Stop::Working) => Err(End::Cap(Cap::Working)),
        }
    }

    /// A Group 3 row's start, in this order: where rows start on a byte and
    /// the data has no end-of-line codes, the bits to the byte skipped;
    /// then the codes that are next read ([`codes`](Decoder::codes)); then,
    /// where rows start on a byte, the data has codes and none was read,
    /// the bits to the byte skipped, and the codes that are next from there
    /// read.
    ///
    /// Where the data has codes, the zeros before one are its fill, and
    /// nothing is skipped before it: T.4 puts fill between a row's data and
    /// the code after it, and never between a code and its row (4.1.3,
    /// 4.2.3), so a code read is what the row follows, whether the zeros
    /// that put rows on a byte came before it or ended it on the byte. With
    /// no code there, the pad is skipped, and a code on the byte is read
    /// before the row, as in Group 4. So where a row's own code is missing,
    /// its pad and the zeros its first code opens with are read as a code
    /// where they come to eleven or more
    /// ([`Params::align`](crate::Params::align) says which rows). Where the
    /// data has none, the pad is skipped first, as in Group 4: up to 7 pad
    /// bits and the leading zeros of the row's first code can be eleven
    /// zeros or more then a one, and are no code.
    fn start(&mut self) -> Result<Codes, End> {
        let aligned = matches!(self.params.align, Align::RowStart);
        if aligned && !self.has_codes {
            self.pad();
        }
        let mut codes = self.codes()?;
        if self.rows == 0 && codes.count > 0 {
            // The data opens with a code.
            self.has_codes = true;
        }
        if aligned && self.has_codes && codes.count == 0 {
            self.pad();
            codes = self.codes()?;
        }
        Ok(codes)
    }

    /// The bits to the byte skipped, whatever they are (ISO 32000-2, 7.4.6,
    /// Table 11), and [`FaultKind::Fill`] where they aren't zeros.
    fn pad(&mut self) {
        let at = self.reader.bits_read();
        if !self.reader.skip_to_byte() && self.sink.wants() {
            self.give(FaultKind::Fill, at);
        }
    }

    /// The end-of-line codes that are next, each eleven zeros or more then
    /// a one, the zeros counted inside the data, read one after another,
    /// and in the mixed coding the tag bit after each, the code's own (T.4,
    /// 4.2.2), taken where a bit of the data is there. A tag of 0 ends them:
    /// a row coded against the row above follows. Six are the end-of-block
    /// pattern, which ends the data, and in the mixed coding the sixth's tag
    /// is taken where it's a 1; two to five are no pattern, and are said
    /// ([`FaultKind::RepeatedEndOfLine`]) and end nothing. The data's end
    /// among them ends the data, or the decode where 8 or more zeros run to
    /// it, as at a Group 4 row's start.
    fn codes(&mut self) -> Result<Codes, End> {
        let mixed = matches!(self.params.coding, Coding::Group3Mixed { .. });
        let start = self.reader.bits_read();
        let mut count = 0;
        let mut tag = None;
        while self.reader.peek(END_OF_LINE_ZEROS) == 0 {
            self.reader.step();
            match zeros(&mut self.reader) {
                Zeros::EndOfLine => {
                    count += 1;
                    if mixed {
                        tag = if count == RETURN_TO_CONTROL {
                            one(&mut self.reader)
                        } else {
                            tag_bit(&mut self.reader)
                        };
                    }
                    self.read = self.reader.bits_read();
                    if count == RETURN_TO_CONTROL {
                        return Err(self.at_pattern(start));
                    }
                    if tag == Some(false) {
                        break;
                    }
                }
                Zeros::End => {
                    self.repeated(count, start);
                    return Err(self.at_data_end());
                }
                Zeros::Truncated => {
                    self.repeated(count, start);
                    let fault = Fault {
                        kind: FaultKind::Truncated,
                        row: self.rows,
                        bit: self.reader.data_bits(),
                    };
                    if self.sink.wants() {
                        self.sink.fault(fault);
                    }
                    self.read = fault.bit;
                    return Err(End::Fault(fault));
                }
            }
        }
        self.repeated(count, start);
        Ok(Codes { count, tag })
    }

    /// [`FaultKind::RepeatedEndOfLine`] for `count` codes one after another
    /// from bit `start`, where they're two or more: fewer than the pattern's
    /// six, which they never are here.
    fn repeated(&mut self, count: u32, start: u64) {
        if count >= 2 && self.sink.wants() {
            debug_assert!(count < RETURN_TO_CONTROL, "{count} codes, no pattern");
            let codes = count as u8;
            self.give(FaultKind::RepeatedEndOfLine { codes }, start);
        }
    }

    /// After the last Group 3 row stated, the codes that are the block's
    /// own, where they're next: the end-of-block pattern, six end-of-line
    /// codes, where it's promised (after the pad, where rows start on a
    /// byte and the data has no codes); and where it isn't, the last row's
    /// own code, which T.4 has follow every row (4.1.2 and Figure 2, 4.2.2
    /// and Figure 9), where the data has codes and a row was stated. In the
    /// mixed coding each code's tag is taken with it, as at a row's start.
    /// Each code is looked for in 32 bits and no further
    /// ([`end_of_line_in_32`]), so the look costs the same whatever follows
    /// the rows. The last row's own code not there is no fault, as
    /// `/EndOfLine` doesn't promise it
    /// ([`Params::end_of_line`](crate::Params::end_of_line)).
    ///
    /// A promised pattern not there is said as in Group 4, after what was
    /// read: [`FaultKind::NoEndOfBlock`] where the data ends there, fewer
    /// than 8 bits left and all of them zeros, and
    /// [`FaultKind::DataAfterRows`] where anything else is left; one to
    /// five codes are read, and two or more said
    /// ([`FaultKind::RepeatedEndOfLine`]). A pad after the last row that
    /// isn't zeros, where it's skipped, is [`FaultKind::Fill`]. Finding
    /// those faults reads nothing, and is done only for a sink that wants
    /// them.
    fn after_rows_of_group_3(&mut self) -> End {
        let mixed = matches!(self.params.coding, Coding::Group3Mixed { .. });
        let mut look = self.reader.clone();
        if !self.params.end_of_block {
            // With no row stated there's no last row, and no code of its.
            if self.has_codes && self.rows > 0 && end_of_line_in_32(&mut look) {
                if mixed {
                    tag_bit(&mut look);
                }
                self.reader = look;
                self.read = self.reader.bits_read();
            }
            return End::Rows;
        }
        if matches!(self.params.align, Align::RowStart) && !self.has_codes {
            let pad = look.bits_read();
            if !look.skip_to_byte() && self.sink.wants() {
                self.give(FaultKind::Fill, pad);
            }
        }
        let start = look.bits_read();
        let mut count = 0;
        while count < RETURN_TO_CONTROL {
            let mut next = look.clone();
            if !end_of_line_in_32(&mut next) {
                break;
            }
            count += 1;
            let tag = match (mixed, count) {
                (false, _) => None,
                (true, RETURN_TO_CONTROL) => one(&mut next),
                (true, _) => tag_bit(&mut next),
            };
            look = next;
            if tag == Some(false) {
                break;
            }
        }
        if count > 0 {
            self.reader = look.clone();
            self.read = self.reader.bits_read();
        }
        if count == RETURN_TO_CONTROL {
            return End::EndOfBlock;
        }
        if self.sink.wants() {
            self.repeated(count, start);
            let left = look.bits_left();
            // Fewer than 8, so a peek's width.
            let kind = if left < 8 && look.peek(left as u32) == 0 {
                FaultKind::NoEndOfBlock
            } else {
                FaultKind::DataAfterRows
            };
            self.give(kind, look.bits_read());
        }
        End::Rows
    }
}

/// The bit next in `reader`, taken, where a bit of the data is left: an
/// end-of-line code's tag bit (T.4, 4.2.2), `true` for a 1.
fn tag_bit(reader: &mut Reader<'_>) -> Option<bool> {
    if reader.bits_left() == 0 {
        return None;
    }
    let one = reader.peek(1) == 1;
    reader.consume(1);
    Some(one)
}

/// The bit next in `reader`, taken where it's a 1: the return to control's
/// sixth tag bit (T.4, 4.2.4), which is the block's where it's what the
/// pattern has and isn't where it's anything else.
fn one(reader: &mut Reader<'_>) -> Option<bool> {
    // Bits past the data's end are zeros, so a one is a bit of the data.
    if reader.peek(1) == 1 {
        reader.consume(1);
        Some(true)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::decoder::row::tests::Stream;
    use crate::decoder::{Decoded, Limits, Options, decode_into, scan};
    use crate::fuzz::{Read, cut_at, every_call, holds_a_row};
    use crate::params::{Params, Polarity};
    use crate::reference::{self, Framing, Layout, Tags};
    use crate::witnesses;

    use FaultKind::{
        DataAfterRows, Fill, FirstRow, MissingRows, NoEndOfBlock, NoEndOfLine, RepeatedEndOfLine,
        ShortRow, StrayEndOfBlock, Truncated,
    };

    /// The end-of-line code's digits (T.4, 4.1.2).
    const EOL: &str = "000000000001";

    /// A row of `pattern`, `#` black and `.` white.
    fn pixels(pattern: &str) -> Vec<bool> {
        pattern.bytes().map(|pixel| pixel == b'#').collect()
    }

    /// A row's changes from its pixels, black `true`, a pixel at a time.
    fn changes_of(row: &[bool]) -> Vec<u32> {
        (0..row.len())
            .filter(|&x| row[x] != (x > 0 && row[x - 1]))
            .map(|x| x as u32)
            .collect()
    }

    /// Rows of pixels packed, a 1 bit black, the bits past the width 0.
    fn packed(rows: &[Vec<bool>]) -> Vec<u8> {
        let mut out = Vec::new();
        for row in rows {
            for byte in row.chunks(8) {
                let bits = (byte.iter().enumerate())
                    .fold(0u8, |b, (i, &black)| b | u8::from(black) << (7 - i));
                out.push(bits);
            }
        }
        out
    }

    /// Bits put one after another, as a test sets out a stream: rows coded
    /// by the reference coder from their pixels, and code words by their
    /// digits.
    #[derive(Clone, Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn new() -> Bits {
            Bits::default()
        }

        /// `digits`, each a `0` or a `1`.
        fn digits(&mut self, digits: &str) -> &mut Bits {
            self.0.extend(digits.bytes().map(|digit| digit == b'1'));
            self
        }

        fn zeros(&mut self, count: usize) -> &mut Bits {
            self.0.resize(self.0.len() + count, false);
            self
        }

        /// An end-of-line code.
        fn code(&mut self) -> &mut Bits {
            self.digits(EOL)
        }

        /// A tag bit: 1 for a row coded alone.
        fn tag(&mut self, alone: bool) -> &mut Bits {
            self.0.push(alone);
            self
        }

        /// A row coded alone, its runs.
        fn alone(&mut self, row: &str) -> &mut Bits {
            reference::one_dimensional(&pixels(row), &mut self.0);
            self
        }

        /// A row coded against `above`.
        fn against(&mut self, above: &str, row: &str) -> &mut Bits {
            reference::row(&pixels(above), &pixels(row), &mut self.0);
            self
        }

        /// Zeros to the end of the byte begun, if one is.
        fn pad(&mut self) -> &mut Bits {
            self.0.resize(self.0.len().next_multiple_of(8), false);
            self
        }

        /// The bits put so far.
        fn at(&self) -> u64 {
            self.0.len() as u64
        }

        /// The bytes, the last filled with zeros.
        fn bytes(&self) -> Vec<u8> {
            reference::bytes(&self.0)
        }
    }

    /// Three rows of 16 pixels: a white row, then two of black runs at 2 to
    /// 6 and 12 to 16.
    const ROWS: [&str; 3] = ["................", "..####......####", "..####......####"];

    /// `ROWS` packed, a 1 bit black.
    const PAGE: [u8; 6] = [0x00, 0x00, 0x3c, 0x0f, 0x3c, 0x0f];

    /// `rows`, patterns as wide as each other, framed by the reference
    /// writer as `framing` says: its bits.
    fn bits(rows: &[&str], framing: &Framing) -> Vec<bool> {
        let rows: Vec<Vec<bool>> = rows.iter().map(|row| pixels(row)).collect();
        let refs: Vec<&[bool]> = rows.iter().map(Vec::as_slice).collect();
        reference::group3(rows[0].len(), &refs, framing)
    }

    /// The same, as bytes.
    fn framed(rows: &[&str], framing: &Framing) -> Vec<u8> {
        reference::bytes(&bits(rows, framing))
    }

    /// T.4's framing: a code before each row, the first among them, and
    /// `after` codes after the last row, the first the last row's own; in
    /// the mixed coding each with its tag.
    fn t4(tags: &Tags, after: usize) -> Framing {
        Framing {
            before: true,
            tags: tags.clone(),
            pattern: vec![true; after],
            ..Framing::bare()
        }
    }

    /// Each Group 3 coding, and the tags `ROWS` are written with in it:
    /// each row coded alone; and in the mixed coding the first row alone,
    /// the second against it, the third alone.
    fn codings() -> [(Coding, Tags); 2] {
        [
            (Coding::Group3, Tags::None),
            (Coding::Group3Mixed { k: 2 }, Tags::Cadence(2)),
        ]
    }

    /// 16 wide in `coding`, a 1 bit black, end-of-line codes promised, the
    /// rest as `Params::new` has it: rows not stated, the pattern promised.
    fn with_codes(coding: Coding) -> Params {
        Params::new(coding, 16, Polarity::BlackIs1).with_end_of_line(true)
    }

    fn fault(kind: FaultKind, row: u32, bit: u64) -> Fault {
        Fault { kind, row, bit }
    }

    /// The `Decoded` a decode is to come to.
    fn came_to(rows: u32, read: usize, end: End, complete: bool) -> Decoded {
        Decoded {
            rows,
            read,
            end,
            complete,
        }
    }

    /// What `data` decodes to under `params`, by every call, held to one
    /// answer and to what any decode promises ([`every_call`]).
    fn read_as(data: &[u8], params: &Params) -> Read {
        every_call(data, params, &Options::DEFAULT)
    }

    /// Bytes to hold `bits` bits.
    fn bytes_of(bits: u64) -> usize {
        bits.div_ceil(8) as usize
    }

    /// Every row of 1 to 16 pixels, 131,070 of them, each width's rows one
    /// block, under five framings: bare; a code before each row; a code
    /// before each row and the return to control after the last; rows on a
    /// byte with no codes; and a code before each row ending on a byte.
    /// Each reads back by every call, its rows, the decode clean, every
    /// byte read; and hayro-ccitt, strict, reads each block to the same
    /// rows.
    #[test]
    fn every_row_to_16_wide_reads_back_under_each_framing_by_every_call() {
        let plain = |rows| {
            Params::new(Coding::Group3, 1, Polarity::BlackIs1)
                .with_rows(rows)
                .with_end_of_block(false)
        };
        for columns in 1..=16u32 {
            let count = 1u32 << columns;
            let rows: Vec<Vec<bool>> = (0..count)
                .map(|value| {
                    (0..columns)
                        .map(|x| value >> (columns - 1 - x) & 1 == 1)
                        .collect()
                })
                .collect();
            let refs: Vec<&[bool]> = rows.iter().map(Vec::as_slice).collect();
            let want = packed(&rows);
            let changes: Vec<Vec<u32>> = rows.iter().map(|row| changes_of(row)).collect();
            let before = Framing {
                before: true,
                ..Framing::bare()
            };
            let framings = [
                (Framing::bare(), plain(count), End::Rows),
                (
                    before.clone(),
                    plain(count).with_end_of_line(true),
                    End::Rows,
                ),
                (
                    Framing {
                        pattern: vec![true; 6],
                        ..before.clone()
                    },
                    Params::new(Coding::Group3, 1, Polarity::BlackIs1).with_end_of_line(true),
                    End::EndOfBlock,
                ),
                (
                    Framing {
                        layout: Layout::PadFirst,
                        ..Framing::bare()
                    },
                    plain(count).with_align(Align::RowStart),
                    End::Rows,
                ),
                (
                    Framing {
                        layout: Layout::CodeToByte,
                        ..before.clone()
                    },
                    plain(count)
                        .with_end_of_line(true)
                        .with_align(Align::RowStart),
                    End::Rows,
                ),
            ];
            for (framing, params, end) in framings {
                let params = Params { columns, ..params };
                let data = reference::bytes(&reference::group3(columns as usize, &refs, &framing));
                let what = format!("{columns} {framing:?}");
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, want, "{what}");
                assert_eq!(got.faults, [], "{what}");
                assert_eq!(got.decoded, came_to(count, data.len(), end, true), "{what}");
                let (outside, used) =
                    witnesses::decoded(&data, &params).unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(outside, changes, "{what}: hayro-ccitt");
                assert_eq!(used, data.len(), "{what}: hayro-ccitt's bytes read");
            }
        }
    }

    /// `data` read by three calls, each held to the others: the rows
    /// `decode_into` appends, `scan`'s `Decoded` the same, and a `Decoder`
    /// by hand appending the same rows, each line a row.
    fn by_three_calls(data: &[u8], params: &Params) -> (Vec<u8>, Decoded) {
        let options = Options::DEFAULT;
        let mut pixels = Vec::new();
        let decoded = decode_into(data, params, &options, &mut pixels).unwrap();
        assert_eq!(scan(data, params, &options), Ok(decoded));
        let mut decoder = Decoder::new(data, params, &options).unwrap();
        let mut appended = Vec::new();
        while let Some(row) = decoder.next_row() {
            holds_a_row(row.line(), params.columns);
            row.append_to(&mut appended);
        }
        assert_eq!(decoder.finish(), decoded);
        assert_eq!(appended, pixels);
        (pixels, decoded)
    }

    /// Every pair of rows to 8 pixels wide, 87,380 pairs, in the mixed
    /// coding: the first row coded alone and the second alone or against
    /// it, 174,760 blocks, each with T.4's code and tag before each row and
    /// with the tags alone. Each reads back by three calls to its rows,
    /// clean, every byte read; and hayro-ccitt, strict, reads each to the
    /// same rows.
    #[test]
    fn every_tagged_pair_of_rows_to_8_wide_reads_back_with_codes_and_without() {
        let mut blocks = 0;
        for columns in 1..=8u32 {
            let rows: Vec<Vec<bool>> = (0..1u32 << columns)
                .map(|value| {
                    (0..columns)
                        .map(|x| value >> (columns - 1 - x) & 1 == 1)
                        .collect()
                })
                .collect();
            for first in &rows {
                for second in &rows {
                    let pair = [first.clone(), second.clone()];
                    let want = packed(&pair);
                    let changes = [changes_of(first), changes_of(second)];
                    for alone in [true, false] {
                        for codes in [true, false] {
                            let framing = Framing {
                                before: codes,
                                tags: Tags::Rows(vec![true, alone]),
                                ..Framing::bare()
                            };
                            let refs = [first.as_slice(), second.as_slice()];
                            let data = reference::bytes(&reference::group3(
                                columns as usize,
                                &refs,
                                &framing,
                            ));
                            let params = Params::new(
                                Coding::Group3Mixed { k: 2 },
                                columns,
                                Polarity::BlackIs1,
                            )
                            .with_rows(2)
                            .with_end_of_line(codes)
                            .with_end_of_block(false);
                            let (got, decoded) = by_three_calls(&data, &params);
                            let what = format!("{first:?} {second:?} {alone} {codes}");
                            assert_eq!(got, want, "{what}");
                            assert_eq!(decoded, came_to(2, data.len(), End::Rows, true), "{what}");
                            let (outside, used) = witnesses::decoded(&data, &params)
                                .unwrap_or_else(|e| panic!("{what}: {e}"));
                            assert_eq!(outside, changes, "{what}: hayro-ccitt");
                            assert_eq!(used, data.len(), "{what}: hayro-ccitt's bytes read");
                            blocks += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(blocks, 87_380 * 4);
    }

    /// After the last row stated, six codes are the end-of-block pattern,
    /// each within 32 bits, so with up to 20 fill zeros before each, and
    /// read, in the mixed coding each with its tag: the decode is complete
    /// at the pattern, whether or not the rows are stated.
    #[test]
    fn the_rows_stated_then_six_codes_end_at_the_pattern() {
        for (coding, tags) in codings() {
            for fill in [0, 9, 20] {
                let data = framed(
                    &ROWS,
                    &Framing {
                        fill,
                        ..t4(&tags, 6)
                    },
                );
                for rows in [Some(3), None] {
                    let params = Params {
                        rows,
                        ..with_codes(coding)
                    };
                    let got = read_as(&data, &params);
                    let what = format!("{coding:?} {fill} {rows:?}");
                    assert_eq!(got.pixels, PAGE, "{what}");
                    assert_eq!(
                        got.decoded,
                        came_to(3, data.len(), End::EndOfBlock, true),
                        "{what}"
                    );
                    assert!(got.decoded.ended(), "{what}");
                    assert_eq!(got.faults, [], "{what}");
                }
            }
            // In the mixed coding the sixth code's tag is taken where it's a
            // 1, and not where what follows the code opens with a 0.
            if tags != Tags::None {
                let untagged = bits(
                    &ROWS,
                    &Framing {
                        last_tag: false,
                        ..t4(&tags, 6)
                    },
                );
                let end = untagged.len() as u64;
                for (after, taken) in [("00000000", 0), ("11111111", 1)] {
                    let mut data = Bits(untagged.clone());
                    let data = data.digits(after).bytes();
                    for rows in [Some(3), None] {
                        let params = Params {
                            rows,
                            ..with_codes(coding)
                        };
                        let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
                        while decoder.next_row().is_some() {}
                        assert_eq!(decoder.bits_read(), end + taken, "{after} {rows:?}");
                        assert_eq!(decoder.finish().end, End::EndOfBlock, "{after} {rows:?}");
                    }
                }
            }
        }
    }

    /// After the last row stated, with the pattern promised, one to five
    /// codes are read, the first the last row's own, and are no pattern:
    /// two or more said as codes that repeat, then the pattern said to be
    /// missing where the data ends after them, or data after the rows
    /// where anything else follows, none of it read.
    #[test]
    fn one_to_five_codes_after_the_rows_stated_are_read_and_are_no_pattern() {
        for (coding, tags) in codings() {
            let rows_end = bits(&ROWS, &t4(&tags, 0)).len() as u64;
            let params = with_codes(coding).with_rows(3);
            for count in 1..=5 {
                let all = bits(&ROWS, &t4(&tags, count));
                let end = all.len() as u64;
                let data = reference::bytes(&all);
                let repeated: Vec<Fault> = (count >= 2)
                    .then(|| fault(RepeatedEndOfLine { codes: count as u8 }, 3, rows_end))
                    .into_iter()
                    .collect();
                let what = format!("{coding:?} {count}");
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, PAGE, "{what}");
                assert_eq!(
                    got.decoded,
                    came_to(3, data.len(), End::Rows, true),
                    "{what}"
                );
                let missing = [&repeated[..], &[fault(NoEndOfBlock, 3, end)]].concat();
                assert_eq!(got.faults, missing, "{what}");
                let other = [&data[..], &[0xff, 0x12]].concat();
                let got = read_as(&other, &params);
                assert_eq!(
                    got.decoded,
                    came_to(3, data.len(), End::Rows, true),
                    "{what}"
                );
                let after = [&repeated[..], &[fault(DataAfterRows, 3, end)]].concat();
                assert_eq!(got.faults, after, "{what}");
            }
        }
        // In the mixed coding a tag of 0 ends them, taken with its code:
        // six codes, the second's tag 0, are two.
        let tags = Tags::Cadence(2);
        let rows_end = bits(&ROWS, &t4(&tags, 0)).len() as u64;
        let framing = Framing {
            pattern: vec![true, false, true, true, true, true],
            ..t4(&tags, 0)
        };
        let data = framed(&ROWS, &framing);
        let params = with_codes(Coding::Group3Mixed { k: 2 }).with_rows(3);
        let got = read_as(&data, &params);
        let two = rows_end + 2 * 13;
        assert_eq!(got.decoded, came_to(3, bytes_of(two), End::Rows, true));
        assert_eq!(
            got.faults,
            [
                fault(RepeatedEndOfLine { codes: 2 }, 3, rows_end),
                fault(DataAfterRows, 3, two)
            ]
        );
    }

    /// After the last row stated, with the pattern promised and no code
    /// next, nothing is read: the data's end there, fewer than 8 bits all
    /// zeros, is said as the pattern missing; spare bits that aren't zeros,
    /// a byte more of zeros, other bytes, a code with more than 20 fill
    /// zeros before it, and ten zeros then a one are data after the rows.
    /// With no count stated, the fill is read, and the pattern after it.
    #[test]
    fn with_the_pattern_promised_and_no_code_next_nothing_after_the_rows_stated_is_read() {
        for (coding, tags) in codings() {
            let rows = bits(&ROWS, &t4(&tags, 0));
            let rows_end = rows.len() as u64;
            assert!(!rows_end.is_multiple_of(8), "the last byte has spare bits");
            let data = reference::bytes(&rows);
            let mut spare_bit_set = data.clone();
            *spare_bit_set.last_mut().unwrap() |= 1;
            let zero_byte_after = [&data[..], &[0]].concat();
            let other_bytes = [&data[..], &[0xff, 0x12]].concat();
            let mut far = Bits(rows.clone());
            far.zeros(21);
            for _ in 0..6 {
                far.code();
                if tags != Tags::None {
                    far.tag(true);
                }
            }
            let far = far.bytes();
            let mut ten = Bits(rows.clone());
            let ten = ten.zeros(10).digits("1").bytes();
            let params = with_codes(coding).with_rows(3);
            for (data, kind) in [
                (&data, NoEndOfBlock),
                (&spare_bit_set, DataAfterRows),
                (&zero_byte_after, DataAfterRows),
                (&other_bytes, DataAfterRows),
                (&far, DataAfterRows),
                (&ten, DataAfterRows),
            ] {
                let what = format!("{coding:?} {data:02x?}");
                let got = read_as(data, &params);
                assert_eq!(got.pixels, PAGE, "{what}");
                let read = bytes_of(rows_end);
                assert_eq!(got.decoded, came_to(3, read, End::Rows, true), "{what}");
                assert_eq!(got.faults, [fault(kind, 3, rows_end)], "{what}");
            }
            let unstated = read_as(&far, &with_codes(coding));
            assert_eq!(
                unstated.decoded,
                came_to(3, far.len(), End::EndOfBlock, true)
            );
            assert_eq!(unstated.faults, []);
        }
    }

    /// After the last row stated, where rows start on a byte and the data
    /// has codes, the pattern is looked for where the row ends, nothing
    /// skipped first: a row that ends a bit or two into a byte, then six
    /// codes each ending on a byte, the first's fill running past the next
    /// byte's start, is read to the pattern, the codes promised or opening
    /// the data.
    #[test]
    fn after_the_rows_the_pattern_is_looked_for_with_no_skip_where_the_data_has_codes() {
        // White 11 and black 5: nine bits.
        let row = "...........#####";
        for (coding, tags) in codings() {
            let framing = |after| Framing {
                layout: Layout::CodeToByte,
                ..t4(&tags, after)
            };
            let rows_end = bits(&[row], &framing(0)).len() as u64;
            assert!(
                (1..=4).contains(&(rows_end % 8)),
                "a skip cuts the first code"
            );
            let data = framed(&[row], &framing(6));
            for end_of_line in [true, false] {
                let params = with_codes(coding)
                    .with_rows(1)
                    .with_align(Align::RowStart)
                    .with_end_of_line(end_of_line);
                let what = format!("{coding:?} {end_of_line}");
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, [0x00, 0x1f], "{what}");
                assert_eq!(
                    got.decoded,
                    came_to(1, data.len(), End::EndOfBlock, true),
                    "{what}"
                );
                assert_eq!(got.faults, [], "{what}");
            }
        }
    }

    /// After the last row stated, where rows start on a byte and the data
    /// has no codes, the pad is skipped before the pattern is looked for,
    /// whatever it holds, and a pad that isn't zeros is said as fill; where
    /// the data has codes, nothing is skipped, and the same pad is data
    /// after the rows.
    #[test]
    fn after_the_rows_a_pad_that_isnt_zeros_is_said_where_its_skipped() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let mut stream = Bits::new();
            if mixed {
                stream.tag(true);
            }
            stream.alone(ROWS[0]);
            let rows_end = stream.at();
            let ones = rows_end.next_multiple_of(8) - rows_end;
            assert!(ones > 0, "a pad to set");
            stream.digits(&"1".repeat(ones as usize));
            for _ in 0..6 {
                stream.code();
                if mixed {
                    stream.tag(true);
                }
            }
            let data = stream.bytes();
            let params = Params::new(coding, 16, Polarity::BlackIs1)
                .with_rows(1)
                .with_align(Align::RowStart);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE[..2], "{coding:?}");
            assert_eq!(
                got.decoded,
                came_to(1, data.len(), End::EndOfBlock, true),
                "{coding:?}"
            );
            assert_eq!(got.faults, [fault(Fill, 1, rows_end)], "{coding:?}");
            let got = read_as(&data, &params.with_end_of_line(true));
            assert_eq!(got.pixels, PAGE[..2], "{coding:?}");
            assert_eq!(
                got.decoded,
                came_to(1, bytes_of(rows_end), End::Rows, true),
                "{coding:?}"
            );
            assert_eq!(
                got.faults,
                [fault(DataAfterRows, 1, rows_end)],
                "{coding:?}"
            );
        }
    }

    /// With no pattern promised, the last row's own code is read after the
    /// last row stated where the data has end-of-line codes, promised or
    /// opening it, with up to 20 fill zeros before it, in the mixed coding
    /// its tag with it; with more fill it isn't looked for further, and is
    /// no fault.
    #[test]
    fn with_no_pattern_the_last_rows_own_code_is_read_where_the_data_has_codes() {
        for (coding, tags) in codings() {
            for end_of_line in [true, false] {
                let params = with_codes(coding)
                    .with_rows(3)
                    .with_end_of_line(end_of_line)
                    .with_end_of_block(false);
                for fill in [0, 20] {
                    let all = bits(
                        &ROWS,
                        &Framing {
                            fill,
                            ..t4(&tags, 1)
                        },
                    );
                    let rows_end = bits(
                        &ROWS,
                        &Framing {
                            fill,
                            ..t4(&tags, 0)
                        },
                    )
                    .len();
                    assert!(bytes_of(rows_end as u64) < bytes_of(all.len() as u64));
                    let data = reference::bytes(&all);
                    let what = format!("{coding:?} {end_of_line} {fill}");
                    let got = read_as(&data, &params);
                    assert_eq!(got.pixels, PAGE, "{what}");
                    assert_eq!(
                        got.decoded,
                        came_to(3, data.len(), End::Rows, true),
                        "{what}"
                    );
                    assert_eq!(got.faults, [], "{what}");
                    let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
                    while decoder.next_row().is_some() {}
                    assert_eq!(decoder.bits_read(), all.len() as u64, "{what}");
                }
                let mut far = Bits(bits(&ROWS, &t4(&tags, 0)));
                let rows_end = far.at();
                far.zeros(21).code().tag(true);
                let got = read_as(&far.bytes(), &params);
                assert_eq!(got.decoded, came_to(3, bytes_of(rows_end), End::Rows, true));
                assert_eq!(got.faults, []);
            }
        }
    }

    /// In the mixed coding the last row's own code takes its tag with it,
    /// whatever the tag is, where a bit of the data is there: a code that
    /// ends on a byte, then a tag of 0 or of 1, is read to the tag's byte.
    #[test]
    fn the_last_rows_own_code_takes_its_tag_whatever_it_is() {
        let params = with_codes(Coding::Group3Mixed { k: 2 })
            .with_rows(1)
            .with_end_of_block(false);
        for tag in [false, true] {
            let mut stream = Bits::new();
            stream.code().tag(true).alone(ROWS[0]);
            // Fill that ends the code on a byte.
            let code_end = stream.at() + 12;
            stream.zeros((code_end.next_multiple_of(8) - code_end) as usize);
            stream.code();
            assert!(stream.at().is_multiple_of(8), "the tag begins a byte");
            let end = stream.tag(tag).at();
            let data = stream.bytes();
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE[..2], "{tag}");
            assert_eq!(
                got.decoded,
                came_to(1, data.len(), End::Rows, true),
                "{tag}"
            );
            assert_eq!(got.faults, [], "{tag}");
            let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
            while decoder.next_row().is_some() {}
            assert_eq!(decoder.bits_read(), end, "{tag}");
        }
    }

    /// With no pattern promised, where the data has codes and none is next
    /// after the last row stated, nothing is read, whatever follows: the
    /// data's end, ones, a run's code.
    #[test]
    fn with_no_pattern_and_no_code_next_nothing_after_the_rows_stated_is_read() {
        for (coding, tags) in codings() {
            let rows = bits(&ROWS, &t4(&tags, 0));
            let read = bytes_of(rows.len() as u64);
            let params = with_codes(coding).with_rows(3).with_end_of_block(false);
            let mut ones = Bits(rows.clone());
            ones.digits("1111111111111111");
            let mut run = Bits(rows.clone());
            run.alone("................");
            for data in [reference::bytes(&rows), ones.bytes(), run.bytes()] {
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, PAGE, "{coding:?} {data:02x?}");
                assert_eq!(got.decoded, came_to(3, read, End::Rows, true), "{coding:?}");
                assert_eq!(got.faults, [], "{coding:?} {data:02x?}");
            }
        }
    }

    /// With no pattern promised, where the data has no end-of-line codes,
    /// promised or opening it, nothing after the last row stated is read:
    /// not a code, nor six.
    #[test]
    fn where_the_data_has_no_codes_nothing_after_the_rows_stated_is_read() {
        for (coding, tags) in codings() {
            let rows = bits(
                &ROWS,
                &Framing {
                    tags: tags.clone(),
                    ..Framing::bare()
                },
            );
            let read = bytes_of(rows.len() as u64);
            let params = Params::new(coding, 16, Polarity::BlackIs1)
                .with_rows(3)
                .with_end_of_block(false);
            for count in [1, 6] {
                let mut after = Bits(rows.clone());
                for _ in 0..count {
                    after.code().tag(true);
                }
                let got = read_as(&after.bytes(), &params);
                assert_eq!(got.pixels, PAGE, "{coding:?} {count}");
                assert_eq!(got.decoded, came_to(3, read, End::Rows, true), "{coding:?}");
                assert_eq!(got.faults, [], "{coding:?} {count}");
            }
        }
    }

    /// The data has codes where they're promised or the data opens with
    /// one, and a code met later doesn't make it have them: rows on a byte,
    /// no code promised, the second row's code after the first row's pad
    /// and one after the second, the last stated, are read as rows on a
    /// byte with no codes, the second row's code read from its byte and the
    /// last row's own not read; the same rows after a code that opens the
    /// data have codes, and the last row's own is read.
    #[test]
    fn a_code_met_after_the_first_row_doesnt_make_the_data_have_codes() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let params = Params::new(coding, 16, Polarity::BlackIs1)
                .with_rows(2)
                .with_align(Align::RowStart)
                .with_end_of_block(false);
            for opening in [false, true] {
                let mut stream = Bits::new();
                if opening {
                    stream.code();
                }
                if mixed {
                    stream.tag(true);
                }
                stream.alone(ROWS[0]).pad().code();
                if mixed {
                    stream.tag(true);
                }
                let rows_end = stream.alone(ROWS[1]).at();
                stream.code();
                if mixed {
                    stream.tag(true);
                }
                let codes_end = stream.at();
                let data = stream.bytes();
                assert!(
                    bytes_of(rows_end) < data.len(),
                    "the last code a byte of its own"
                );
                let read = if opening { codes_end } else { rows_end };
                let what = format!("{coding:?} {opening}");
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, PAGE[..4], "{what}");
                assert_eq!(
                    got.decoded,
                    came_to(2, bytes_of(read), End::Rows, true),
                    "{what}"
                );
                assert_eq!(got.faults, [], "{what}");
                let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
                while decoder.next_row().is_some() {}
                assert_eq!(decoder.bits_read(), read, "{what}");
            }
        }
    }

    /// The pattern before the rows stated ends them short.
    #[test]
    fn the_pattern_before_the_rows_stated_ends_them_short() {
        for (coding, tags) in codings() {
            let rows_end = bits(&ROWS, &t4(&tags, 0)).len() as u64;
            let data = framed(&ROWS, &t4(&tags, 6));
            let got = read_as(&data, &with_codes(coding).with_rows(4));
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(
                got.decoded,
                came_to(3, data.len(), End::EndOfBlock, false),
                "{coding:?}"
            );
            assert!(got.decoded.ended());
            assert_eq!(got.faults, [fault(MissingRows, 3, rows_end)], "{coding:?}");
        }
    }

    /// A pattern that wasn't promised, before the rows stated, ends them.
    #[test]
    fn a_pattern_not_promised_before_the_rows_stated_ends_them() {
        for (coding, tags) in codings() {
            let rows_end = bits(&ROWS, &t4(&tags, 0)).len() as u64;
            let data = framed(&ROWS, &t4(&tags, 6));
            let params = with_codes(coding).with_rows(4).with_end_of_block(false);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(
                got.decoded,
                came_to(3, data.len(), End::EndOfBlock, false),
                "{coding:?}"
            );
            assert_eq!(
                got.faults,
                [
                    fault(StrayEndOfBlock, 3, rows_end),
                    fault(MissingRows, 3, rows_end)
                ],
                "{coding:?}"
            );
        }
    }

    /// The data's end before the rows stated ends them short, the pattern
    /// promised or not, after no code, the last row's own, or codes that
    /// repeat.
    #[test]
    fn the_datas_end_before_the_rows_stated_ends_them_short() {
        for (coding, tags) in codings() {
            let rows_end = bits(&ROWS, &t4(&tags, 0)).len() as u64;
            for end_of_block in [true, false] {
                for count in 0..=5 {
                    let all = bits(&ROWS, &t4(&tags, count));
                    let data = reference::bytes(&all);
                    let params = with_codes(coding)
                        .with_rows(4)
                        .with_end_of_block(end_of_block);
                    let what = format!("{coding:?} {end_of_block} {count}");
                    let got = read_as(&data, &params);
                    assert_eq!(got.pixels, PAGE, "{what}");
                    assert_eq!(
                        got.decoded,
                        came_to(3, data.len(), End::Data, false),
                        "{what}"
                    );
                    assert!(!got.decoded.ended());
                    let mut want = Vec::new();
                    if count >= 2 {
                        want.push(fault(RepeatedEndOfLine { codes: count as u8 }, 3, rows_end));
                    }
                    want.push(fault(MissingRows, 3, all.len() as u64));
                    assert_eq!(got.faults, want, "{what}");
                }
            }
        }
    }

    /// Zeros that run to the data's end after one to five codes at a row's
    /// start, no count stated and the pattern promised: fewer than 8 are
    /// the data's end, the pattern said to be missing; 8 or more are the
    /// data's end inside a code, and end the decode. Two to five codes are
    /// said before either.
    #[test]
    fn zeros_to_the_datas_end_after_codes_at_a_rows_start_end_the_data_or_cut_a_code() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            for count in 1..=5 {
                for zeros in [0, 7, 8, 15] {
                    let mut stream = Bits::new();
                    stream.code();
                    if mixed {
                        stream.tag(true);
                    }
                    let rows_end = stream.alone(ROWS[0]).at();
                    for _ in 0..count {
                        stream.code();
                        if mixed {
                            stream.tag(true);
                        }
                    }
                    let codes_end = stream.at();
                    let data = stream.zeros(zeros).bytes();
                    let left = data.len() as u64 * 8 - codes_end;
                    let what = format!("{coding:?} {count} codes, {left} zeros");
                    let got = read_as(&data, &with_codes(coding));
                    assert_eq!(got.pixels, PAGE[..2], "{what}");
                    let mut want = Vec::new();
                    if count >= 2 {
                        want.push(fault(RepeatedEndOfLine { codes: count as u8 }, 1, rows_end));
                    }
                    if left < 8 {
                        want.push(fault(NoEndOfBlock, 1, codes_end));
                        let read = bytes_of(codes_end);
                        assert_eq!(got.decoded, came_to(1, read, End::Data, true), "{what}");
                    } else {
                        let truncated = fault(Truncated, 1, data.len() as u64 * 8);
                        want.push(truncated);
                        let end = End::Fault(truncated);
                        assert_eq!(got.decoded, came_to(1, data.len(), end, false), "{what}");
                    }
                    assert_eq!(got.faults, want, "{what}");
                }
            }
        }
    }

    /// With no count stated, the pattern ends the rows.
    #[test]
    fn with_no_count_the_pattern_ends_the_rows() {
        for (coding, tags) in codings() {
            let data = framed(&ROWS, &t4(&tags, 6));
            let got = read_as(&data, &with_codes(coding));
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(
                got.decoded,
                came_to(3, data.len(), End::EndOfBlock, true),
                "{coding:?}"
            );
            assert_eq!(got.faults, [], "{coding:?}");
        }
    }

    /// With no count stated and the pattern promised, the data's end is
    /// complete, and the pattern is said to be missing: after the rows, or
    /// after the last row's own code.
    #[test]
    fn with_no_count_the_datas_end_where_the_pattern_was_promised_says_so() {
        for (coding, tags) in codings() {
            for count in [0, 1] {
                let all = bits(&ROWS, &t4(&tags, count));
                let data = reference::bytes(&all);
                let got = read_as(&data, &with_codes(coding));
                assert_eq!(got.pixels, PAGE, "{coding:?}");
                assert_eq!(
                    got.decoded,
                    came_to(3, data.len(), End::Data, true),
                    "{coding:?}"
                );
                assert!(!got.decoded.ended());
                assert_eq!(
                    got.faults,
                    [fault(NoEndOfBlock, 3, all.len() as u64)],
                    "{coding:?} {count}"
                );
            }
        }
    }

    /// With no count stated and no pattern promised, the data's end ends
    /// the rows, and is clean.
    #[test]
    fn with_no_count_and_no_pattern_the_datas_end_ends_the_rows() {
        for (coding, tags) in codings() {
            for count in [0, 1] {
                let data = framed(&ROWS, &t4(&tags, count));
                let params = with_codes(coding).with_end_of_block(false);
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, PAGE, "{coding:?}");
                assert_eq!(
                    got.decoded,
                    came_to(3, data.len(), End::Data, true),
                    "{coding:?}"
                );
                assert_eq!(got.faults, [], "{coding:?} {count}");
            }
        }
    }

    /// A pattern that wasn't promised ends the data all the same, rows
    /// after it among the bytes that follow, unread: and with seven codes,
    /// the seventh isn't read.
    #[test]
    fn a_pattern_not_promised_ends_the_data_all_the_same() {
        for (coding, tags) in codings() {
            let rows_end = bits(&ROWS, &t4(&tags, 0)).len() as u64;
            let block = bits(&ROWS, &t4(&tags, 6));
            let end = block.len();
            let mut rows_after = Bits(block.clone());
            rows_after.code().tag(true).alone("................");
            let mut seventh = Bits(block.clone());
            seventh.code().tag(true);
            let params = with_codes(coding).with_end_of_block(false);
            for data in [
                reference::bytes(&block),
                rows_after.bytes(),
                seventh.bytes(),
            ] {
                let got = read_as(&data, &params);
                let what = format!("{coding:?} {data:02x?}");
                assert_eq!(got.pixels, PAGE, "{what}");
                assert_eq!(
                    got.decoded,
                    came_to(3, bytes_of(end as u64), End::EndOfBlock, true),
                    "{what}"
                );
                assert_eq!(got.faults, [fault(StrayEndOfBlock, 3, rows_end)], "{what}");
                let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
                while decoder.next_row().is_some() {}
                assert_eq!(decoder.bits_read(), end as u64, "{what}");
            }
        }
    }

    /// No rows stated reads as any count, no row being there to have its
    /// own code: six codes, with the pattern promised, are read, and one
    /// is, said as no pattern; nothing, or other bytes, are said where the
    /// pattern is promised; and with none promised nothing is read.
    #[test]
    fn no_rows_stated_is_read_as_any_count() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let codes = |count| {
                let mut codes = Bits::new();
                for _ in 0..count {
                    codes.code();
                    if mixed {
                        codes.tag(true);
                    }
                }
                codes
            };
            let six = codes(6);
            let one = codes(1);
            let params = with_codes(coding).with_rows(0);
            // The data, whether the pattern is promised, and what it comes to.
            type Case = (Vec<u8>, bool, usize, End, Vec<Fault>);
            let cases: [Case; 7] = [
                (
                    six.bytes(),
                    true,
                    six.bytes().len(),
                    End::EndOfBlock,
                    vec![],
                ),
                (
                    one.bytes(),
                    true,
                    one.bytes().len(),
                    End::Rows,
                    vec![fault(NoEndOfBlock, 0, one.at())],
                ),
                (vec![], true, 0, End::Rows, vec![fault(NoEndOfBlock, 0, 0)]),
                (
                    vec![0xff],
                    true,
                    0,
                    End::Rows,
                    vec![fault(DataAfterRows, 0, 0)],
                ),
                (six.bytes(), false, 0, End::Rows, vec![]),
                (one.bytes(), false, 0, End::Rows, vec![]),
                (vec![0xff], false, 0, End::Rows, vec![]),
            ];
            for (data, end_of_block, read, end, faults) in cases {
                let got = read_as(&data, &params.with_end_of_block(end_of_block));
                let what = format!("{coding:?} {data:02x?} {end_of_block}");
                assert_eq!(got.pixels, [], "{what}");
                assert_eq!(got.decoded, came_to(0, read, end, true), "{what}");
                assert_eq!(got.faults, faults, "{what}");
            }
        }
    }

    /// A row that would pass the output cap isn't begun, no code of it
    /// read: the codes before it are read, each with its tag in the mixed
    /// coding, the first row's too, and nothing in it is met, a fault that
    /// would end the decode or one that wouldn't.
    #[test]
    fn a_row_past_the_output_cap_isnt_begun() {
        let capped = |bytes| Options::new(Limits::DEFAULT.with_output(bytes));
        for (coding, tags) in codings() {
            let tag = u64::from(tags != Tags::None);
            let data = framed(&ROWS, &t4(&tags, 6));
            // Where the third row's code, and its tag, end.
            let third = bits(&ROWS[..2], &t4(&tags, 0)).len() as u64 + 12 + tag;
            for rows in [None, Some(3)] {
                let params = Params {
                    rows,
                    ..with_codes(coding)
                };
                let what = format!("{coding:?} {rows:?}");
                let got = every_call(&data, &params, &capped(5));
                assert_eq!(got.pixels, PAGE[..4], "{what}");
                let read = bytes_of(third);
                assert_eq!(
                    got.decoded,
                    came_to(2, read, End::Cap(Cap::Output), false),
                    "{what}"
                );
                assert_eq!(got.faults, [], "{what}");
                let mut decoder = Decoder::new(&data, &params, &capped(5)).unwrap();
                while decoder.next_row().is_some() {}
                assert_eq!(decoder.bits_read(), third, "{what}: the code read");
                for cap in [0, 1] {
                    let got = every_call(&data, &params, &capped(cap));
                    let read = bytes_of(12 + tag);
                    assert_eq!(
                        got.decoded,
                        came_to(0, read, End::Cap(Cap::Output), false),
                        "{what} {cap}"
                    );
                }
                // The third row cut short, the data's end inside it when
                // read: the cap comes first.
                let cut = cut_at(&data, third + 8);
                let got = every_call(&cut, &params, &capped(4));
                assert_eq!(
                    got.decoded,
                    came_to(2, read, End::Cap(Cap::Output), false),
                    "{what}"
                );
                assert_eq!(got.faults, [], "{what}");
            }
        }
    }

    /// Rows that come to the output cap exactly, then the pattern or the
    /// data's end, end as they would under any cap: never at the cap.
    #[test]
    fn rows_that_come_to_the_output_cap_exactly_end_as_under_any() {
        let capped = Options::new(Limits::DEFAULT.with_output(PAGE.len()));
        for (coding, tags) in codings() {
            for count in [0, 1, 6] {
                let data = framed(&ROWS, &t4(&tags, count));
                for end_of_block in [true, false] {
                    let params = with_codes(coding).with_end_of_block(end_of_block);
                    let at_the_cap = every_call(&data, &params, &capped);
                    let under_any = read_as(&data, &params);
                    let what = format!("{coding:?} {count} {end_of_block}");
                    assert_eq!(at_the_cap.decoded, under_any.decoded, "{what}");
                    assert_eq!(at_the_cap.faults, under_any.faults, "{what}");
                    assert_eq!(at_the_cap.pixels, PAGE, "{what}");
                    assert!(at_the_cap.decoded.is_complete(), "{what}");
                }
            }
        }
    }

    /// A row with more changes than the working cap holds isn't given,
    /// `read` to the code before it; the lines' room is no more than the
    /// cap from the start.
    #[test]
    fn a_row_with_more_changes_than_the_working_cap_isnt_given() {
        for (coding, tags) in codings() {
            let tag = u64::from(tags != Tags::None);
            let data = framed(&ROWS, &t4(&tags, 6));
            // The second row has three changes.
            let second = bits(&ROWS[..1], &t4(&tags, 0)).len() as u64 + 12 + tag;
            for (working, rows, end) in [
                // The first row, white, has none.
                (0, 1, End::Cap(Cap::Working)),
                (8 * 2, 1, End::Cap(Cap::Working)),
                (8 * 3, 3, End::EndOfBlock),
            ] {
                let options = Options::new(Limits::DEFAULT.with_working(working));
                let got = every_call(&data, &with_codes(coding), &options);
                let what = format!("{coding:?} {working}");
                assert_eq!(got.decoded.rows, rows, "{what}");
                assert_eq!(got.decoded.end, end, "{what}");
                assert_eq!(got.pixels, PAGE[..2 * rows as usize], "{what}");
                if rows == 1 {
                    assert_eq!(got.decoded.read, bytes_of(second), "{what}");
                }
                let decoder = Decoder::new(&data, &with_codes(coding), &options).unwrap();
                assert_eq!(decoder.reference.room(), working / 8, "{what}");
                assert_eq!(decoder.coding.room(), working / 8, "{what}");
            }
        }
    }

    /// With no count stated, a decode that has given `u32::MAX` rows ends
    /// there if the data goes on; with that count stated, it's the count.
    /// Where the data ends after that row, or its pattern follows, that's
    /// the end, complete.
    #[test]
    fn past_u32_max_rows_with_no_count_the_rows_cap_ends_it() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            // White rows of 8, each a white run of 8 (and its tag).
            let mut white = Bits::new();
            for _ in 0..3 {
                if mixed {
                    white.tag(true);
                }
                white.alone("........");
            }
            let row = 5 + u64::from(mixed);
            let params = Params::new(coding, 8, Polarity::BlackIs1);
            for (stated, end) in [(None, End::Cap(Cap::Rows)), (Some(u32::MAX), End::Rows)] {
                let with = Params {
                    rows: stated,
                    ..params
                };
                let data = white.bytes();
                let mut decoder = Decoder::new(&data, &with, &Options::DEFAULT).unwrap();
                decoder.rows = u32::MAX - 1;
                let given = decoder.next_row().expect("a row more");
                assert_eq!(given.index(), u32::MAX - 1);
                assert!(decoder.next_row().is_none());
                let decoded = decoder.finish();
                assert_eq!(decoded.rows, u32::MAX);
                assert_eq!(decoded.read, bytes_of(row));
                assert_eq!(decoded.end, end);
                assert_eq!(decoded.is_complete(), stated.is_some());
            }
            // A white row, then the data's end, or then the pattern.
            let mut one = Bits::new();
            if mixed {
                one.tag(true);
            }
            one.alone("........");
            let mut pattern_after = one.clone();
            for _ in 0..6 {
                pattern_after.code();
                if mixed {
                    pattern_after.tag(true);
                }
            }
            for (data, end) in [
                (one.bytes(), End::Data),
                (pattern_after.bytes(), End::EndOfBlock),
            ] {
                let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
                decoder.rows = u32::MAX - 1;
                assert!(decoder.next_row().is_some());
                assert!(decoder.next_row().is_none());
                let decoded = decoder.finish();
                assert_eq!(
                    decoded,
                    came_to(u32::MAX, data.len(), end, true),
                    "{coding:?}"
                );
            }
        }
    }

    /// A row that can't be read ends decoding, the rows before it standing
    /// and its own not given.
    #[test]
    fn a_row_that_cant_be_read_ends_decoding_with_the_rows_before_it() {
        for (coding, tags) in codings() {
            let tag = u64::from(tags != Tags::None);
            let data = framed(&ROWS, &t4(&tags, 6));
            let third = bits(&ROWS[..2], &t4(&tags, 0)).len() as u64 + 12 + tag;
            let cut = &data[..bytes_of(third + 4)];
            let got = read_as(cut, &with_codes(coding).with_rows(3));
            let truncated = fault(Truncated, 2, cut.len() as u64 * 8);
            assert_eq!(got.pixels, PAGE[..4], "{coding:?}");
            assert_eq!(
                got.decoded,
                came_to(2, cut.len(), End::Fault(truncated), false),
                "{coding:?}"
            );
            assert_eq!(got.faults, [truncated], "{coding:?}");
        }
    }

    /// A `Decoder` gives a row at a time, its bits read to the last bit of
    /// the row's last code; finished before the call that gives no row, it's
    /// unfinished. That call reads the codes after the last row, the
    /// pattern here, and every call after it gives no row.
    #[test]
    fn a_decoder_finished_early_is_unfinished_and_late_is_the_end() {
        for (coding, tags) in codings() {
            let all = bits(&ROWS, &t4(&tags, 6));
            let data = reference::bytes(&all);
            let params = with_codes(coding).with_rows(3);
            for rows in 0..=3 {
                let ends = match rows {
                    0 => 0,
                    rows => bits(&ROWS[..rows], &t4(&tags, 0)).len() as u64,
                };
                let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
                for index in 0..rows {
                    let row = decoder.next_row().expect("a row");
                    assert_eq!(row.index(), index as u32);
                    let mut pixels = [0x5a; 2];
                    row.paint(&mut pixels).unwrap();
                    assert_eq!(pixels, PAGE[2 * index..2 * index + 2], "{coding:?}");
                }
                assert_eq!(decoder.bits_read(), ends, "{coding:?} {rows}");
                assert_eq!(decoder.rows(), rows as u32);
                let decoded = decoder.finish();
                let read = bytes_of(ends);
                assert_eq!(decoded, came_to(rows as u32, read, End::Unfinished, false));
            }
            let mut decoder = Decoder::new(&data, &params, &Options::DEFAULT).unwrap();
            while decoder.next_row().is_some() {}
            for _ in 0..3 {
                assert!(decoder.next_row().is_none());
            }
            assert_eq!(decoder.bits_read(), all.len() as u64, "{coding:?}");
            let decoded = decoder.finish();
            assert_eq!(decoded, came_to(3, data.len(), End::EndOfBlock, true));
        }
    }

    /// Two to five end-of-line codes one after another between rows are no
    /// pattern: said once with their count, at the first code's bit, and
    /// the rows after them decode, whether the pattern is promised or not.
    /// Six are the pattern, and end the data there.
    #[test]
    fn two_to_five_codes_between_rows_are_said_and_the_rows_after_them_decode() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            for count in 2..=6u8 {
                let mut stream = Bits::new();
                stream.code();
                if mixed {
                    stream.tag(true);
                }
                stream.alone(ROWS[0]);
                let at = stream.at();
                for _ in 0..count {
                    stream.code();
                    if mixed {
                        stream.tag(true);
                    }
                }
                stream.alone(ROWS[1]).code();
                if mixed {
                    stream.tag(true);
                }
                let data = stream.alone(ROWS[2]).bytes();
                for end_of_block in [true, false] {
                    let params = with_codes(coding).with_end_of_block(end_of_block);
                    let got = read_as(&data, &params);
                    let what = format!("{coding:?} {count} {end_of_block}");
                    if count < 6 {
                        assert_eq!(got.pixels, PAGE, "{what}");
                        assert_eq!(got.decoded.end, End::Data, "{what}");
                        let repeated = fault(RepeatedEndOfLine { codes: count }, 1, at);
                        let mut want = vec![repeated];
                        if end_of_block {
                            want.push(fault(NoEndOfBlock, 3, stream.at()));
                        }
                        assert_eq!(got.faults, want, "{what}");
                    } else {
                        assert_eq!(got.pixels, PAGE[..2], "{what}");
                        assert_eq!(got.decoded.end, End::EndOfBlock, "{what}");
                        let stray: Vec<Fault> = (!end_of_block)
                            .then(|| fault(StrayEndOfBlock, 1, at))
                            .into_iter()
                            .collect();
                        assert_eq!(got.faults, stray, "{what}");
                    }
                }
            }
        }
    }

    /// In the mixed coding a tag of 0 ends a run of codes, a row coded
    /// against the row above following it: so codes, then a 0, then a row
    /// coded so, is that row, the codes said where they're two or more; and
    /// a code where that row is to begin is no further code but an empty
    /// row, which ends the decode. Six codes with a tag of 0 among them are
    /// no pattern.
    #[test]
    fn in_the_mixed_coding_a_tag_of_0_ends_a_run_of_codes() {
        let params = with_codes(Coding::Group3Mixed { k: 2 }).with_end_of_block(false);
        for count in 1..=5u8 {
            let mut stream = Bits::new();
            stream.code().tag(true).alone(ROWS[0]);
            let at = stream.at();
            for i in 0..count {
                stream.code().tag(i + 1 < count);
            }
            let data = stream.against(ROWS[0], ROWS[1]).bytes();
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE[..4], "{count}");
            assert_eq!(got.decoded.end, End::Data, "{count}");
            let repeated: Vec<Fault> = (count >= 2)
                .then(|| fault(RepeatedEndOfLine { codes: count }, 1, at))
                .into_iter()
                .collect();
            assert_eq!(got.faults, repeated, "{count}");
        }
        // A code, a 0, then a code: an empty row coded against the row
        // above, and so a code inside it.
        let mut stream = Bits::new();
        stream.code().tag(true).alone(ROWS[0]).code().tag(false);
        let at = stream.at();
        let data = stream.code().tag(true).alone(ROWS[1]).bytes();
        let got = read_as(&data, &params);
        let short = fault(ShortRow, 1, at);
        assert_eq!(
            got.decoded,
            came_to(1, bytes_of(at), End::Fault(short), false)
        );
        assert_eq!(got.faults, [short]);
        // Six codes, the third's tag 0: three codes, then a code where the
        // row is to begin.
        let mut stream = Bits::new();
        stream.code().tag(true).alone(ROWS[0]);
        let at = stream.at();
        for tag in [true, true, false] {
            stream.code().tag(tag);
        }
        let row = stream.at();
        for _ in 0..3 {
            stream.code().tag(true);
        }
        let got = read_as(&stream.bytes(), &params);
        let short = fault(ShortRow, 1, row);
        assert_eq!(got.decoded.end, End::Fault(short));
        assert_eq!(
            got.faults,
            [fault(RepeatedEndOfLine { codes: 3 }, 1, at), short]
        );
    }

    /// In the mixed coding, the first row tagged as coded against a row
    /// above, after a code or with no code, is read against a white row and
    /// said at its tag, and the decode goes on; no other row tagged so is
    /// said.
    #[test]
    fn the_first_row_tagged_against_a_row_above_is_read_against_white_and_said() {
        for codes in [true, false] {
            let mut stream = Bits::new();
            if codes {
                stream.code();
            }
            let at = stream.at();
            stream.tag(false).against(ROWS[0], ROWS[1]);
            if codes {
                stream.code();
            }
            stream.tag(false).against(ROWS[1], ROWS[2]);
            let params = Params::new(Coding::Group3Mixed { k: 2 }, 16, Polarity::BlackIs1)
                .with_end_of_line(codes)
                .with_end_of_block(false);
            let got = read_as(&stream.bytes(), &params);
            assert_eq!(got.pixels, PAGE[2..], "{codes}");
            assert_eq!(got.decoded.end, End::Data, "{codes}");
            assert_eq!(got.faults, [fault(FirstRow, 0, at)], "{codes}");
        }
    }

    /// Where codes are promised, a row with none before it is said, but the
    /// first; each row is read. Where they aren't, a block that opens with
    /// one and has a row with none is clean.
    #[test]
    fn a_missing_code_between_rows_is_said_where_codes_are_promised() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            // No code before the first row, nor between the second and
            // third.
            let mut some = Bits::new();
            if mixed {
                some.tag(true);
            }
            some.alone(ROWS[0]).code();
            if mixed {
                some.tag(true);
            }
            some.alone(ROWS[1]);
            let at = some.at();
            if mixed {
                some.tag(true);
            }
            let data = some.alone(ROWS[2]).bytes();
            let params = with_codes(coding).with_end_of_block(false);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(got.faults, [fault(NoEndOfLine, 2, at)], "{coding:?}");
            let mut opening = Bits::new();
            opening.code().0.extend_from_slice(&some.0);
            let got = read_as(&opening.bytes(), &params.with_end_of_line(false));
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(got.faults, [], "{coding:?}");
        }
    }

    /// Rows on a byte, in the two layouts T.4's fill allows and with no
    /// codes, each read in both codings under the parameters that say so,
    /// and where it can be, under others: zeros before a code to the byte,
    /// or ending it on the byte, are its fill, read with no skip whether or
    /// not rows are said to start on a byte, and the data opening with a
    /// code has codes whether or not they're promised; rows on a byte with
    /// no codes are read from the byte, and where codes are promised over
    /// them each row but the first is said to lack one, and read.
    #[test]
    fn rows_on_a_byte_are_read_in_each_layout_t4s_fill_allows() {
        for (coding, tags) in codings() {
            let what = |layout, align, end_of_line| {
                format!("{coding:?} {layout:?} {align:?} {end_of_line}")
            };
            for layout in [Layout::PadFirst, Layout::CodeToByte] {
                let all = bits(
                    &ROWS,
                    &Framing {
                        layout,
                        ..t4(&tags, 0)
                    },
                );
                let data = reference::bytes(&all);
                for (align, end_of_line) in [
                    (Align::RowStart, true),
                    (Align::RowStart, false),
                    (Align::Unaligned, true),
                    (Align::Unaligned, false),
                ] {
                    let params = with_codes(coding)
                        .with_align(align)
                        .with_end_of_line(end_of_line)
                        .with_end_of_block(false);
                    let what = what(layout, align, end_of_line);
                    let got = read_as(&data, &params);
                    assert_eq!(got.pixels, PAGE, "{what}");
                    assert_eq!(
                        got.decoded,
                        came_to(3, data.len(), End::Data, true),
                        "{what}"
                    );
                    assert_eq!(got.faults, [], "{what}");
                }
            }
            // No codes: each row from a byte.
            let framing = Framing {
                tags: tags.clone(),
                layout: Layout::PadFirst,
                ..Framing::bare()
            };
            let all = bits(&ROWS, &framing);
            let data = reference::bytes(&all);
            let aligned = with_codes(coding)
                .with_align(Align::RowStart)
                .with_end_of_block(false);
            let got = read_as(&data, &aligned.with_end_of_line(false));
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(got.decoded, came_to(3, data.len(), End::Data, true));
            assert_eq!(got.faults, [], "{coding:?}");
            // Promised over them: said, each row read from its byte.
            let starts = [1, 2].map(|rows| bits(&ROWS[..rows], &framing).len().next_multiple_of(8));
            let got = read_as(&data, &aligned);
            assert_eq!(got.pixels, PAGE, "{coding:?}");
            assert_eq!(
                got.faults,
                [
                    fault(NoEndOfLine, 1, starts[0] as u64),
                    fault(NoEndOfLine, 2, starts[1] as u64)
                ],
                "{coding:?}"
            );
        }
    }

    /// Where rows start on a byte and the data has codes, a pad that isn't
    /// zeros before a code on the byte is skipped, said as fill, and the
    /// code read, as in Group 4; and with no code on the byte either, the
    /// row is read from the byte.
    #[test]
    fn a_code_on_a_byte_after_a_pad_that_isnt_zeros_is_read() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            for code in [true, false] {
                let mut stream = Bits::new();
                stream.code();
                if mixed {
                    stream.tag(true);
                }
                stream.alone(ROWS[0]);
                let pad = stream.at();
                assert!(!pad.is_multiple_of(8), "a pad to set");
                let ones = pad.next_multiple_of(8) - pad;
                stream.digits(&"1".repeat(ones as usize));
                if code {
                    stream.code();
                }
                if mixed {
                    stream.tag(true);
                }
                stream.alone(ROWS[1]).pad();
                let data = stream.bytes();
                let params = with_codes(coding)
                    .with_align(Align::RowStart)
                    .with_end_of_block(false);
                let got = read_as(&data, &params);
                let what = format!("{coding:?} {code}");
                assert_eq!(got.pixels, PAGE[..4], "{what}");
                assert_eq!(
                    got.decoded,
                    came_to(2, data.len(), End::Data, true),
                    "{what}"
                );
                let mut want = vec![fault(Fill, 1, pad)];
                if !code {
                    want.push(fault(NoEndOfLine, 1, pad.next_multiple_of(8)));
                }
                assert_eq!(got.faults, want, "{what}");
            }
        }
    }

    /// Rows on a byte with no codes, where the parameters say the data has
    /// codes: a row that ends 7 bits before a byte's end, then the pad, then
    /// a row that opens with white's make-up code of 1792, seven zeros
    /// before its one, are fourteen zeros then a one, read as a code, as
    /// fill before a code is read where the data has codes; and what
    /// follows is read as the row. Where the data has no codes, the pad is
    /// skipped first, and the rows read.
    #[test]
    fn a_pad_and_a_rows_leading_zeros_are_read_as_a_code_where_the_data_has_codes() {
        let black = "#".repeat(1800);
        let white = ".".repeat(1800);
        let mut stream = Bits::new();
        stream.alone(&black);
        let pad = stream.at();
        assert_eq!(pad % 8, 1, "seven bits of pad");
        let data = stream.pad().alone(&white).bytes();
        let want = packed(&[pixels(&black), pixels(&white)]);
        let params = Params::new(Coding::Group3, 1800, Polarity::BlackIs1)
            .with_align(Align::RowStart)
            .with_end_of_block(false);
        let got = read_as(&data, &params);
        assert_eq!(got.pixels, want);
        assert_eq!(got.faults, []);
        // The fourteen zeros and their one, bits 25 to 39, a code; then
        // white's code of 8 and the pad, which begin no row's runs.
        let got = read_as(&data, &params.with_end_of_line(true));
        let truncated = fault(Truncated, 1, data.len() as u64 * 8);
        assert_eq!(got.pixels, want[..225]);
        assert_eq!(
            got.decoded,
            came_to(1, data.len(), End::Fault(truncated), false)
        );
        assert_eq!(got.faults, [truncated]);
    }

    /// Which rows the price of reading fill before a code falls on, every
    /// one: where rows start on a byte, the data has codes and a row's own
    /// is missing, its pad and the zeros its first code opens with, in the
    /// mixed coding its tag's 0 among them, are read as a code where they
    /// come to eleven or more, and the row from after them, so it isn't the
    /// row coded; where they're fewer, the pad is skipped and the row read
    /// from the byte, said to have no code. In the one-dimensional coding,
    /// every white run's first code (T.4, Tables 2 and 3) after every pad,
    /// of which those opening with four zeros or more are 13, 23, 47 and 48
    /// (four), 22, 45 and 46 (five), 29 and 30 (six), and 1792 and more
    /// (seven); in the mixed coding, every mode code (Table 4) after a tag
    /// of 0 and every pad, of which the pass code opens with three zeros
    /// and the vertical codes of two and three with four and five. Where
    /// the data has no codes, every one reads.
    #[test]
    fn a_pad_and_a_rows_leading_zeros_are_a_code_where_they_come_to_eleven_or_more() {
        // Each pad's row before it, the first of `candidates` whose bits,
        // `extra` of them before it, end that many bits before a byte's end.
        fn before_each_pad(candidates: impl Iterator<Item = String>, extra: u64) -> [String; 8] {
            let mut found: [Option<String>; 8] = Default::default();
            for row in candidates {
                let len = extra + Bits::new().alone(&row).at();
                let pad = (len.next_multiple_of(8) - len) as usize;
                found[pad].get_or_insert(row);
            }
            found.map(|row| row.expect("a row before each pad"))
        }
        let read_as_a_code = |got: &Read, want: &[u8], start: u64, what: &str| {
            assert!(
                !got.faults.contains(&fault(NoEndOfLine, 1, start)),
                "{what}"
            );
            assert_ne!(got.pixels, want, "{what}: the row read");
        };
        let read_from_the_byte = |got: &Read, want: &[u8], start: u64, what: &str| {
            assert_eq!(got.pixels, want, "{what}");
            assert_eq!(got.faults, [fault(NoEndOfLine, 1, start)], "{what}");
        };

        let width = 2600;
        let row_of = |white: usize| format!("{}{}", ".".repeat(white), "#".repeat(width - white));
        let befores = before_each_pad((1..64).map(row_of), 0);
        let params = Params::new(Coding::Group3, width as u32, Polarity::BlackIs1)
            .with_rows(2)
            .with_align(Align::RowStart)
            .with_end_of_block(false);
        let mut met = 0;
        for run in (0..64).chain((64..=2560).step_by(64)) {
            let row = row_of(run);
            let mut runs = Vec::new();
            reference::one_dimensional(&pixels(&row), &mut runs);
            let zeros = runs.iter().take_while(|&&bit| !bit).count() as u64;
            let opening = match run {
                13 | 23 | 47 | 48 => 4,
                22 | 45 | 46 => 5,
                29 | 30 => 6,
                1792.. => 7,
                _ => 0,
            };
            assert_eq!(zeros.max(3), opening.max(3), "white {run}'s code");
            for (pad, before) in befores.iter().enumerate() {
                let mut stream = Bits::new();
                stream.alone(before).pad();
                let start = stream.at();
                let data = stream.alone(&row).bytes();
                let want = packed(&[pixels(before), pixels(&row)]);
                let what = format!("white {run} after a pad of {pad}");
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, want, "{what}");
                assert_eq!(got.faults, [], "{what}");
                let got = read_as(&data, &params.with_end_of_line(true));
                if pad as u64 + zeros >= 11 {
                    read_as_a_code(&got, &want, start, &what);
                    met += 1;
                } else {
                    read_from_the_byte(&got, &want, start, &what);
                }
            }
        }
        // 13, 23, 47, 48 after 7; 22, 45, 46 after 6 or 7; 29, 30 after 5
        // to 7; 1792 to 2560 by 64, thirteen codes, after 4 to 7.
        assert_eq!(met, 4 + 3 * 2 + 2 * 3 + 13 * 4);

        // The mixed coding: the first row coded alone, black at 20 to 40 and
        // from 48 for as long as puts its end where each pad wants it; the
        // second tagged 0 and coded against it, its first change where each
        // mode code is the first of its row.
        let width = 128;
        let span = |from: usize, to: usize| {
            let mut row = ".".repeat(width);
            row.replace_range(from..to, &"#".repeat(to - from));
            row
        };
        let befores = before_each_pad(
            (49..100).map(|end| {
                let mut row = span(20, 40);
                row.replace_range(48..end, &"#".repeat(end - 48));
                row
            }),
            1,
        );
        let modes = [
            ("pass", span(44, 46), "0001"),
            ("horizontal", span(10, 40), "001"),
            ("V(0)", span(20, 40), "1"),
            ("VR(1)", span(21, 40), "011"),
            ("VR(2)", span(22, 40), "000011"),
            ("VR(3)", span(23, 40), "0000011"),
            ("VL(1)", span(19, 40), "010"),
            ("VL(2)", span(18, 40), "000010"),
            ("VL(3)", span(17, 40), "0000010"),
        ];
        let params = Params::new(
            Coding::Group3Mixed { k: 2 },
            width as u32,
            Polarity::BlackIs1,
        )
        .with_rows(2)
        .with_align(Align::RowStart)
        .with_end_of_block(false);
        let mut met = 0;
        for (mode, row, digits) in &modes {
            let zeros = digits.bytes().take_while(|&digit| digit == b'0').count() as u64;
            for (pad, before) in befores.iter().enumerate() {
                let mut stream = Bits::new();
                stream.tag(true).alone(before).pad();
                let start = stream.at();
                let mut coded = Bits::new();
                coded.against(before, row);
                assert!(coded.0.starts_with(&Bits::new().digits(digits).0), "{mode}");
                stream.tag(false).0.extend_from_slice(&coded.0);
                let data = stream.bytes();
                let want = packed(&[pixels(before), pixels(row)]);
                let what = format!("{mode} tagged 0 after a pad of {pad}");
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, want, "{what}");
                assert_eq!(got.faults, [], "{what}");
                let got = read_as(&data, &params.with_end_of_line(true));
                if pad as u64 + 1 + zeros >= 11 {
                    read_as_a_code(&got, &want, start, &what);
                    met += 1;
                } else {
                    read_from_the_byte(&got, &want, start, &what);
                }
            }
        }
        // The pass code after 7; VR(2) and VL(2) after 6 or 7; VR(3) and
        // VL(3) after 5 to 7.
        assert_eq!(met, 1 + 2 * 2 + 2 * 3);
    }

    /// Zeros between a code and its row, the pad put after the code so
    /// that the row's data starts on a byte, are no fill T.4 has, and
    /// aren't read: they're the start of the row's first run, which passes
    /// the width, under every flag.
    #[test]
    fn a_pad_between_a_code_and_its_row_isnt_read() {
        for (coding, tags) in codings() {
            let data = framed(
                &ROWS,
                &Framing {
                    layout: Layout::PadAfter,
                    ..t4(&tags, 0)
                },
            );
            // After the first code and its tag.
            let row = 12 + u64::from(tags != Tags::None);
            for (align, end_of_line) in [
                (Align::RowStart, true),
                (Align::RowStart, false),
                (Align::Unaligned, true),
            ] {
                let params = with_codes(coding)
                    .with_align(align)
                    .with_end_of_line(end_of_line);
                let got = read_as(&data, &params);
                let overrun = fault(FaultKind::Overrun, 0, row);
                let what = format!("{coding:?} {align:?} {end_of_line}");
                assert_eq!(
                    got.decoded,
                    came_to(0, bytes_of(row), End::Fault(overrun), false),
                    "{what}"
                );
                assert_eq!(got.faults, [overrun], "{what}");
            }
        }
    }

    /// Four rows of 16 pixels, packed, a 1 bit black: black 4 to 8; black
    /// 4 to 8 and 11 to 13; white; black to 7 and at 15.
    const FOUR: [u8; 8] = [0x0f, 0x00, 0x0f, 0x18, 0x00, 0x00, 0xfe, 0x01];

    /// What a stream of `FOUR`'s rows is, the parameters it's read under,
    /// and what it comes to: its name, `/K`, whether codes are promised,
    /// rows start on a byte and the pattern is promised, the rows stated,
    /// the bytes, the rows given, the bytes read, the end and the faults.
    type Written<'c> = (
        &'c str,
        i64,
        bool,
        bool,
        bool,
        u32,
        &'c [u8],
        usize,
        usize,
        End,
        &'c [Fault],
    );

    /// Streams of each kind, written out as bytes, `FOUR`'s rows coded in
    /// them, read under the parameters each is written for, four rows
    /// stated (two where said): each to its rows, how far it read, and its
    /// faults.
    #[test]
    fn streams_of_each_kind_read_to_their_rows_and_faults() {
        use FaultKind::{Overrun, Uncompressed};
        let clean = &[][..];
        let codes = [
            0x00, 0x1b, 0x73, 0x00, 0x1b, 0x71, 0xc0, 0x00, 0xd4, 0x00, 0x26, 0xa3, 0x9a,
        ];
        let bare = [0xb7, 0x3b, 0x71, 0xc5, 0x46, 0xa3, 0x9a];
        let mixed = [
            0x00, 0x1d, 0xb9, 0x80, 0x0b, 0x31, 0xc0, 0x07, 0x50, 0x00, 0x89, 0xa8, 0xd4, 0x00,
            0x60,
        ];
        let three_against = [
            0x00, 0x1d, 0xb9, 0x80, 0x0b, 0x31, 0xc0, 0x04, 0x23, 0x00, 0x11, 0x35, 0x1a, 0x80,
            0x0c,
        ];
        let cases: [Written<'_>; 21] = [
            // The rows coded alone, one after another.
            (
                "bare",
                0,
                false,
                false,
                false,
                4,
                &bare,
                4,
                7,
                End::Rows,
                clean,
            ),
            // A code before each row.
            (
                "codes",
                0,
                true,
                false,
                false,
                4,
                &codes,
                4,
                13,
                End::Rows,
                clean,
            ),
            // The same, codes not promised: the data opens with one.
            (
                "codes unpromised",
                0,
                false,
                false,
                false,
                4,
                &codes,
                4,
                13,
                End::Rows,
                clean,
            ),
            // The bare rows, codes promised: each row but the first lacks
            // one, and is read.
            (
                "codes promised, absent",
                0,
                true,
                false,
                false,
                4,
                &bare,
                4,
                7,
                End::Rows,
                &[
                    fault(NoEndOfLine, 1, 12),
                    fault(NoEndOfLine, 2, 29),
                    fault(NoEndOfLine, 3, 35),
                ],
            ),
            // A code before each row, then the return to control.
            (
                "return to control",
                0,
                true,
                false,
                true,
                4,
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x1b, 0x71, 0xc0, 0x00, 0xd4, 0x00, 0x26, 0xa3, 0x9a,
                    0x00, 0x10, 0x01, 0x00, 0x10, 0x01, 0x00, 0x10, 0x01,
                ],
                4,
                22,
                End::EndOfBlock,
                clean,
            ),
            // The return to control after two rows, then two more rows and
            // their codes: the seventh code isn't read.
            (
                "early return to control",
                0,
                true,
                false,
                true,
                4,
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x1b, 0x71, 0xc0, 0x00, 0x80, 0x08, 0x00, 0x80, 0x08,
                    0x00, 0x80, 0x08, 0x00, 0xd4, 0x00, 0x26, 0xa3, 0x9a,
                ],
                2,
                16,
                End::EndOfBlock,
                &[fault(MissingRows, 2, 53)],
            ),
            // Each row from a byte, no codes.
            (
                "on a byte",
                0,
                false,
                true,
                false,
                4,
                &[0xb7, 0x30, 0xb7, 0x1c, 0x00, 0xa8, 0x35, 0x1c, 0xd0],
                4,
                9,
                End::Rows,
                clean,
            ),
            // Each code ending on a byte, the row after it from the byte.
            (
                "codes to the byte",
                0,
                true,
                true,
                false,
                4,
                &[
                    0x00, 0x01, 0xb7, 0x30, 0x01, 0xb7, 0x1c, 0x00, 0x01, 0xa8, 0x00, 0x01, 0x35,
                    0x1c, 0xd0,
                ],
                4,
                15,
                End::Rows,
                clean,
            ),
            // The bare rows, said to start on a byte: the second is read
            // from the byte after its start, and passes the width.
            (
                "said on a byte, not",
                0,
                false,
                true,
                false,
                4,
                &bare,
                1,
                4,
                End::Fault(fault(Overrun, 1, 31)),
                &[fault(Fill, 1, 12), fault(Overrun, 1, 31)],
            ),
            // Cut inside the second row.
            (
                "cut",
                0,
                false,
                false,
                false,
                4,
                &bare[..3],
                1,
                3,
                End::Fault(fault(Truncated, 1, 24)),
                &[fault(Truncated, 1, 24)],
            ),
            // The second line codes 24 pixels: the row ends at 16, and what
            // follows is read as the next row, with no code before it, and
            // passes the width.
            (
                "a long line",
                0,
                true,
                false,
                false,
                4,
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x1b, 0x71, 0xc0, 0xa0, 0x03, 0x50, 0x00, 0x9a, 0x8e,
                    0x68,
                ],
                2,
                7,
                End::Fault(fault(Overrun, 2, 53)),
                &[fault(NoEndOfLine, 2, 53), fault(Overrun, 2, 53)],
            ),
            // The second line codes 8 pixels, then a code.
            (
                "a short line",
                0,
                true,
                false,
                false,
                4,
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x1b, 0x60, 0x03, 0x50, 0x00, 0x9a, 0x8e, 0x68,
                ],
                1,
                6,
                End::Fault(fault(ShortRow, 1, 43)),
                &[fault(ShortRow, 1, 43)],
            ),
            // The second line opens with the one-dimensional prefix and
            // 111, the entrance to uncompressed mode, codes about it.
            (
                "uncompressed",
                0,
                true,
                false,
                false,
                4,
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x10, 0x0f, 0xe0, 0x03, 0x50, 0x00, 0x9a, 0x8e, 0x68,
                ],
                1,
                5,
                End::Fault(fault(Uncompressed, 1, 36)),
                &[fault(Uncompressed, 1, 36)],
            ),
            // The same with no codes.
            (
                "uncompressed, bare",
                0,
                false,
                false,
                false,
                4,
                &[0xb7, 0x30, 0x0f, 0xf5, 0x1a, 0x8e, 0x68],
                1,
                2,
                End::Fault(fault(Uncompressed, 1, 12)),
                &[fault(Uncompressed, 1, 12)],
            ),
            // 37 zeros of fill before the second code, 3 before the third.
            (
                "fill",
                0,
                true,
                false,
                false,
                4,
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xdb, 0x8e, 0x00, 0x00,
                    0xd4, 0x00, 0x26, 0xa3, 0x9a,
                ],
                4,
                18,
                End::Rows,
                clean,
            ),
            // The mixed coding by a cadence of 2, a code and tag before each
            // row, the last row's own after it.
            (
                "mixed",
                2,
                true,
                false,
                false,
                4,
                &mixed,
                4,
                15,
                End::Rows,
                clean,
            ),
            // A row coded alone, then three against the row above.
            (
                "mixed, three against",
                4,
                true,
                false,
                false,
                4,
                &three_against,
                4,
                15,
                End::Rows,
                clean,
            ),
            // The same read with a `/K` of 1, which allows none against
            // the row above: the tags say how each row is coded.
            (
                "mixed, against past k",
                1,
                true,
                false,
                false,
                4,
                &three_against,
                4,
                15,
                End::Rows,
                clean,
            ),
            // The mixed coding by a cadence of 2, then the return to control.
            (
                "mixed, return to control",
                2,
                true,
                false,
                true,
                4,
                &[
                    0x00, 0x1d, 0xb9, 0x80, 0x0b, 0x31, 0xc0, 0x07, 0x50, 0x00, 0x89, 0xa8, 0xd4,
                    0x00, 0x60, 0x03, 0x00, 0x18, 0x00, 0xc0, 0x06, 0x00, 0x30,
                ],
                4,
                23,
                End::EndOfBlock,
                clean,
            ),
            // Two rows, the first tagged as coded against a row above.
            (
                "mixed, the first row against",
                2,
                true,
                false,
                false,
                2,
                &[0x00, 0x11, 0xb7, 0x00, 0x16, 0x63, 0x80, 0x0c],
                2,
                8,
                End::Rows,
                &[fault(FirstRow, 0, 12)],
            ),
            // Group 4 data read as rows coded alone.
            (
                "Group 4",
                0,
                false,
                false,
                true,
                4,
                &[0x36, 0xf9, 0x8e, 0x23, 0x26, 0xa3, 0x50, 0x01, 0x00, 0x10],
                0,
                0,
                End::Fault(fault(Overrun, 0, 0)),
                &[fault(Overrun, 0, 0)],
            ),
        ];
        for (what, k, end_of_line, align, end_of_block, rows, data, given, read, end, faults) in
            cases
        {
            let align = if align {
                Align::RowStart
            } else {
                Align::Unaligned
            };
            let params = Params::new(Coding::from_k(k), 16, Polarity::BlackIs1)
                .with_rows(rows)
                .with_end_of_line(end_of_line)
                .with_align(align)
                .with_end_of_block(end_of_block);
            let got = read_as(data, &params);
            assert_eq!(got.pixels, FOUR[..2 * given], "{what}");
            let complete = given == rows as usize;
            assert_eq!(
                got.decoded,
                came_to(given as u32, read, end, complete),
                "{what}"
            );
            assert_eq!(got.faults, faults, "{what}");
        }
        // The mixed stream read as rows coded alone: its first tag and row
        // are a white run past the width.
        let params = Params::new(Coding::Group3, 16, Polarity::BlackIs1)
            .with_rows(4)
            .with_end_of_line(true)
            .with_end_of_block(false);
        let overrun = fault(Overrun, 0, 12);
        let got = read_as(&mixed, &params);
        assert_eq!(got.decoded, came_to(0, 2, End::Fault(overrun), false));
        assert_eq!(got.faults, [overrun]);
        // And read as Group 4: its first code taken, then mode codes, two
        // white rows of V(0), and the third passes the width.
        let params = Params::group4(16, Polarity::BlackIs1).with_rows(4);
        let overrun = fault(Overrun, 2, 14);
        let got = read_as(&mixed, &params);
        assert_eq!(got.pixels, [0; 4]);
        assert_eq!(got.decoded, came_to(2, 2, End::Fault(overrun), false));
        assert_eq!(got.faults, [overrun]);
    }

    /// 500 pairs of runs of no pixels, white then black, open the first
    /// row: each pair's white run of none is the row starting black, and
    /// its black one cancels that, said; then the row's runs, and a second
    /// row, each read.
    #[test]
    fn pairs_of_runs_of_no_pixels_before_a_rows_runs_are_said_and_change_nothing() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let mut stream = Bits::new();
            stream.code();
            if mixed {
                stream.tag(true);
            }
            let mut want = Vec::new();
            for _ in 0..500 {
                stream.digits("00110101");
                want.push(fault(FaultKind::ZeroRun, 0, stream.at()));
                stream.digits("0000110111");
            }
            stream.alone(ROWS[0]).code();
            if mixed {
                stream.tag(true);
            }
            let data = stream.alone(ROWS[1]).bytes();
            let params = with_codes(coding).with_rows(2).with_end_of_block(false);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE[..4], "{coding:?}");
            assert_eq!(got.decoded, came_to(2, data.len(), End::Rows, true));
            assert_eq!(got.faults, want, "{coding:?}");
        }
    }

    /// An end-of-line code is eleven zeros or more then a one: so many are
    /// a code between rows, the zeros before the eleventh its fill, forty
    /// of them too; ten and a one are no code but the next row's first
    /// bits, which are no code word, where a run's code is to begin in a
    /// row coded alone and, after a tag of 0, where a mode code is.
    #[test]
    fn an_end_of_line_code_is_eleven_zeros_or_more_then_a_one() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let mut first = Bits::new();
            if mixed {
                first.tag(true);
            }
            first.alone(ROWS[0]);
            for zeros in [11, 12, 40] {
                let mut stream = first.clone();
                stream.zeros(zeros).digits("1");
                if mixed {
                    stream.tag(true);
                }
                let data = stream.alone(ROWS[1]).bytes();
                let params = with_codes(coding).with_rows(2).with_end_of_block(false);
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, PAGE[..4], "{coding:?} {zeros}");
                assert_eq!(got.faults, [], "{coding:?} {zeros}");
            }
            let mut stream = first.clone();
            let at = stream.at() + u64::from(mixed);
            let data = stream.zeros(10).digits("1").alone(ROWS[1]).bytes();
            let params = with_codes(coding).with_rows(2).with_end_of_block(false);
            let got = read_as(&data, &params);
            let no_code = fault(FaultKind::Code, 1, at);
            assert_eq!(got.pixels, PAGE[..2], "{coding:?}");
            assert_eq!(got.decoded.end, End::Fault(no_code), "{coding:?}");
            assert_eq!(
                got.faults,
                [fault(NoEndOfLine, 1, at - u64::from(mixed)), no_code],
                "{coding:?}"
            );
        }
    }

    /// A megabyte of fill before a code is read, once, with a few turns
    /// of the loops for each bit ([`every_call`] holds them so), and the
    /// rows after it decode.
    #[test]
    fn a_megabyte_of_fill_is_read_and_the_rows_after_it_decode() {
        for (coding, tags) in codings() {
            let mut stream = Bits::new();
            stream.code();
            if tags != Tags::None {
                stream.tag(true);
            }
            stream.alone(ROWS[0]).zeros(8 << 20).code();
            if tags != Tags::None {
                stream.tag(true);
            }
            let data = stream.alone(ROWS[1]).bytes();
            let params = with_codes(coding).with_rows(2).with_end_of_block(false);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, PAGE[..4], "{coding:?}");
            assert_eq!(got.decoded, came_to(2, data.len(), End::Rows, true));
            assert_eq!(got.faults, [], "{coding:?}");
        }
    }

    /// The extension codes end the decode at their prefix: the
    /// one-dimensional prefix, with 111 the entrance to uncompressed mode
    /// and any other three bits an extension, where a row coded alone
    /// begins; and in the mixed coding, after a tag of 0, the
    /// two-dimensional one where a mode code begins.
    #[test]
    fn extension_codes_end_the_decode_at_their_prefix() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            for against in [false, true] {
                if against && !mixed {
                    continue;
                }
                for bits in 0..8u32 {
                    let kind = if bits == 0b111 {
                        FaultKind::Uncompressed
                    } else {
                        FaultKind::Extension
                    };
                    let mut stream = Bits::new();
                    stream.code();
                    if mixed {
                        stream.tag(true);
                    }
                    stream.alone(ROWS[0]).code();
                    if mixed {
                        stream.tag(!against);
                    }
                    let at = stream.at();
                    stream.digits(if against { "0000001" } else { "000000001" });
                    let data = stream.digits(&format!("{bits:03b}")).digits("1111").bytes();
                    let got = read_as(&data, &with_codes(coding));
                    let what = format!("{coding:?} {against} {bits:03b}");
                    assert_eq!(got.pixels, PAGE[..2], "{what}");
                    assert_eq!(got.decoded.end, End::Fault(fault(kind, 1, at)), "{what}");
                }
            }
        }
    }

    /// The narrowest widths and the widest: 1 column; none, refused; no
    /// data; 70,000 columns; and `u32::MAX` columns, whose rows `scan`
    /// reads past any cap, each line a row.
    #[test]
    fn the_narrowest_and_widest_widths() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let one = [".", "#", "#", "."];
            let data = framed(&one, &t4(&tags, 6));
            let params = Params::new(coding, 1, Polarity::BlackIs1).with_end_of_line(true);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, [0x00, 0x80, 0x80, 0x00], "{coding:?}");
            assert_eq!(got.decoded, came_to(4, data.len(), End::EndOfBlock, true));

            let none = Params::new(coding, 0, Polarity::BlackIs1);
            assert_eq!(
                scan(&data, &none, &Options::DEFAULT),
                Err(crate::Refused::Columns)
            );

            let params = with_codes(coding);
            let got = read_as(&[], &params);
            assert_eq!(got.decoded, came_to(0, 0, End::Data, true), "{coding:?}");
            assert_eq!(got.faults, [fault(NoEndOfBlock, 0, 0)], "{coding:?}");
            let got = read_as(&[], &params.with_rows(2));
            assert_eq!(got.decoded, came_to(0, 0, End::Data, false), "{coding:?}");
            assert_eq!(got.faults, [fault(MissingRows, 0, 0)], "{coding:?}");

            let mut wide = vec![vec![false; 70_000]; 3];
            wide[1][32_766..32_769].fill(true);
            wide[1][65_534..65_537].fill(true);
            wide[2][1..69_999].fill(true);
            let refs: Vec<&[bool]> = wide.iter().map(Vec::as_slice).collect();
            let data = reference::bytes(&reference::group3(70_000, &refs, &t4(&tags, 6)));
            let params = Params::new(coding, 70_000, Polarity::BlackIs1).with_end_of_line(true);
            let got = read_as(&data, &params);
            assert_eq!(got.pixels, packed(&wide), "{coding:?}");
            assert_eq!(got.decoded, came_to(3, data.len(), End::EndOfBlock, true));
            assert_eq!(got.faults, []);

            // A white row of 2³² − 1; a row black to the end from 2³² − 4;
            // in the mixed coding, a row like it, against it; then the
            // pattern.
            let top = u32::MAX;
            let mut widest = Stream::new();
            let code = |s: &mut Stream, alone: bool| {
                s.code(crate::tables::END_OF_LINE);
                if mixed {
                    s.bits(alone.into(), 1);
                }
            };
            code(&mut widest, true);
            widest.run(true, top);
            code(&mut widest, true);
            widest.run(true, top - 3).run(false, 3);
            if mixed {
                code(&mut widest, false);
                widest.v(0).v(0);
            }
            for _ in 0..6 {
                code(&mut widest, true);
            }
            let data = widest.bytes();
            let params = Params::new(coding, top, Polarity::BlackIs1).with_end_of_line(true);
            let any = Options::new(Limits::DEFAULT.with_output(usize::MAX));
            let rows = 2 + u32::from(mixed);
            let mut faults = Vec::new();
            let decoded = crate::scan_with(&data, &params, &any, &mut faults).unwrap();
            assert_eq!(decoded, came_to(rows, data.len(), End::EndOfBlock, true));
            assert_eq!(faults, []);
            let mut decoder = Decoder::new(&data, &params, &any).unwrap();
            let mut lines = Vec::new();
            while let Some(row) = decoder.next_row() {
                holds_a_row(row.line(), top);
                lines.push(row.line().with_sentinels()[..row.line().len()].to_vec());
            }
            let mut want = vec![vec![], vec![top - 3]];
            if mixed {
                want.push(vec![top - 3]);
            }
            assert_eq!(lines, want, "{coding:?}");
        }
    }

    /// A clean block cut at every byte gives its rows up to the cut, whole
    /// rows only, and a fault unless the cut is the whole block or leaves
    /// every row and the block's end as they were; on blocks of
    /// each coding with the rows stated, the pattern promised, or both,
    /// and with codes ending on a byte. Cut at a bit, the rest of its byte
    /// zeros, the rows whose codes end at or before the cut are the
    /// block's, and one more at most, which the zeros may complete
    /// otherwise.
    #[test]
    fn a_block_cut_at_any_byte_or_bit_gives_whole_rows_and_a_fault() {
        let mut seed = 0x0bad_5eed_0bad_5eed;
        let columns = 21;
        let page: Vec<Vec<bool>> = (0..12)
            .map(|_| {
                let mut row = Vec::new();
                while row.len() < columns {
                    let run = (crate::fuzz::noise(&mut seed, 1)[0] % 7) as usize;
                    let black = row.len() % 2 == 1;
                    row.extend(core::iter::repeat_n(black, run + 1));
                }
                row.truncate(columns);
                row
            })
            .collect();
        let refs: Vec<&[bool]> = page.iter().map(Vec::as_slice).collect();
        let stride = 3;
        for (coding, tags) in codings() {
            for (stated, end_of_block, layout) in [
                (true, true, Layout::Unaligned),
                (true, false, Layout::Unaligned),
                (false, true, Layout::Unaligned),
                (true, false, Layout::CodeToByte),
            ] {
                let framing = Framing {
                    layout,
                    ..t4(&tags, if end_of_block { 6 } else { 1 })
                };
                let block = reference::bytes(&reference::group3(columns, &refs, &framing));
                let mut params = Params::new(coding, columns as u32, Polarity::WhiteIs1)
                    .with_end_of_line(true)
                    .with_end_of_block(end_of_block);
                if layout != Layout::Unaligned {
                    params.align = Align::RowStart;
                }
                if stated {
                    params.rows = Some(12);
                }
                let whole = read_as(&block, &params);
                assert_eq!(whole.decoded.rows, 12);
                assert_eq!(whole.faults, []);
                let mut ends = Vec::new();
                let mut decoder = Decoder::new(&block, &params, &Options::DEFAULT).unwrap();
                while decoder.next_row().is_some() {
                    ends.push(decoder.bits_read());
                }
                for bit in 0..=block.len() as u64 * 8 {
                    let cut = cut_at(&block, bit);
                    let got = read_as(&cut, &params);
                    let what = format!("{coding:?} {stated} {end_of_block} {layout:?} at {bit}");
                    let rows = got.decoded.rows as usize;
                    let before = ends.iter().filter(|&&end| end <= bit).count();
                    assert_eq!(
                        got.pixels[..before * stride],
                        whole.pixels[..before * stride],
                        "{what}"
                    );
                    if bit.is_multiple_of(8) || rows == before {
                        assert_eq!(rows, before, "{what}");
                        // Every row, and the block's end: the cut takes
                        // no more than the last code's tag, or, with no
                        // pattern, the last row's own code.
                        let ends_whole = rows == 12 && got.decoded.end == whole.decoded.end;
                        if cut == block {
                            assert_eq!(got.decoded, whole.decoded, "{what}");
                            assert_eq!(got.faults, [], "{what}");
                        } else if ends_whole {
                            assert_eq!(got.faults, [], "{what}");
                        } else {
                            assert_ne!(got.faults, [], "{what}: no fault");
                        }
                    } else {
                        assert_eq!(rows, before + 1, "{what}");
                    }
                }
            }
        }
    }

    /// A cut inside a code, inside its fill, or between a code and its tag
    /// leaves zeros to the data's end where a row is to start: fewer than
    /// 8 are the data's end, before the rows stated; 8 or more, the data's
    /// end inside a code.
    #[test]
    fn a_cut_inside_a_code_its_fill_or_before_its_tag_is_the_datas_end() {
        for (coding, tags) in codings() {
            let mixed = tags != Tags::None;
            let mut stream = Bits::new();
            stream.code();
            if mixed {
                stream.tag(true);
            }
            stream.alone(ROWS[0]);
            let start = stream.at();
            // Fill that ends the code on a byte.
            stream.zeros(30 + (8 - (start + 42) % 8) as usize % 8);
            let code = stream.at();
            stream.code();
            let tag = stream.at();
            let params = with_codes(coding).with_rows(2);
            for cut in [start + 3, code - 2, code + 5, tag - 1, tag] {
                if !mixed && cut == tag {
                    continue;
                }
                // The data cut at the byte the cut is in, and zeros to it.
                let data = cut_at(&stream.bytes(), cut);
                let got = read_as(&data, &params);
                let zeros = data.len() as u64 * 8 - start;
                let what = format!("{coding:?} {cut}");
                assert_eq!(got.pixels, PAGE[..2], "{what}");
                if cut == tag {
                    // The code whole, and no bit for its tag.
                    assert_eq!(got.decoded, came_to(1, data.len(), End::Data, false));
                    assert_eq!(got.faults, [fault(MissingRows, 1, tag)], "{what}");
                } else if zeros < 8 {
                    assert_eq!(got.decoded.end, End::Data, "{what}");
                    assert_eq!(got.faults, [fault(MissingRows, 1, start)], "{what}");
                } else {
                    let truncated = fault(Truncated, 1, data.len() as u64 * 8);
                    assert_eq!(got.decoded.end, End::Fault(truncated), "{what}");
                    assert_eq!(got.faults, [truncated], "{what}");
                }
            }
        }
    }
}
