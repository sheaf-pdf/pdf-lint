//! The Group 3 framing: what comes between and around the rows of T.4's two
//! codings, the one-dimensional (4.1) and the mixed (4.2). End-of-line
//! codes, their fill and, in the mixed coding, the tag bit after each; the
//! return to control; rows that start on a byte; and what's read after the
//! last row stated. The rows are the row decoders': a row coded alone the
//! one-dimensional decoder's, one coded against the row above the
//! two-dimensional decoder's, as Group 4's are.

use crate::bits::Reader;
use crate::line::Line;
use crate::params::{Align, Coding};

use super::row::{self, Stop};
use super::runs;
use super::{
    Cap, DamagedRowScope, Decoder, END_OF_LINE_ZEROS, End, Fault, FaultKind, Reading, Replacement,
    Sink, Zeros, end_of_line_in_32, zeros,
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

/// An end-of-line code a look ahead found: the bit its zeros begin at, fill
/// among them, and the bit after its one.
#[derive(Clone, Copy)]
struct Found {
    start: u64,
    end: u64,
}

/// What rows read ahead after a row whole at the width came to
/// ([`Decoder::rows_ahead`]).
struct Ahead {
    /// How many whole rows were read.
    rows: u32,
    /// The bit the rows found sound run to: the end of the last whole row
    /// read, or, where what follows it is no row, of the one before it,
    /// the row read ahead from where there's none.
    to: u64,
    /// The first bit of the last whole row read; of no use where none was.
    last: u64,
    /// Whether the reading ended at what is no row.
    no_row: bool,
    /// The end-of-line code the reading ended at, after a whole row, where
    /// it did.
    code: Option<Found>,
}

/// State of `Decoder::coding` when a damaged row is handed to
/// [`Decoder::replace_or_end`], used only under [`Replacement::KeepPartial`].
enum Partial {
    /// `self.coding` is already a closed complete row (from `line_past_the_row`).
    Closed,
    /// `self.coding` is unclosed from a mid-row fault; `Some(at)` if a black
    /// run is open at `at`.
    Unclosed(Option<u32>),
}

impl<S: Sink> Decoder<'_, S> {
    /// Whether this decode is TIFF 6.0 section 10 Modified Huffman (Compression
    /// 2): [`Reading::Tiff`], [`Coding::Group3`], no end-of-line codes, and
    /// [`Align::RowStart`]. Under that framing EOL/RTC codes are forbidden and
    /// row-end pad bits are ignored ("don't care").
    #[inline]
    fn tiff_modified_huffman(&self) -> bool {
        matches!(self.reading, Reading::Tiff)
            && matches!(self.params.coding, Coding::Group3)
            && !self.params.end_of_line
            && matches!(self.params.align, Align::RowStart)
    }

    /// Whether another damaged row may still be replaced under the configured
    /// [`super::Options::damaged_rows`] and [`DamagedRowScope`].
    #[inline]
    fn can_replace(&self) -> bool {
        let count = match self.damaged_row_policy.scope {
            DamagedRowScope::Total => self.replaced,
            DamagedRowScope::Consecutive => self.consecutive_replaced,
        };
        count < self.damaged_rows
    }
    /// The next Group 3 row decoded into `reference`, or why there's none.
    /// At its start: [`start`](Decoder::start), the pad and the codes;
    /// then, where neither the pattern nor the data's end has been met, the
    /// caps tested; then, in the mixed coding where no code was read, the
    /// row's tag bit; then the row, coded alone or against the row above as
    /// the tag says. After the last row stated, none of that:
    /// [`after_rows_of_group_3`](Decoder::after_rows_of_group_3).
    ///
    /// Where damaged rows are tolerated
    /// ([`Options::damaged_rows`](crate::Options::damaged_rows)), a row
    /// whose decode meets damage, or whose codes come to the width with
    /// more before the next end-of-line code that makes its line longer
    /// than a row
    /// ([`line_past_the_row`](Decoder::line_past_the_row)), has its end
    /// looked for ([`code_from`](Decoder::code_from)) and is replaced, or
    /// ends the decode ([`replace_or_end`](Decoder::replace_or_end)); a
    /// replaced row's fault is named by its own bits, to that end
    /// ([`by_its_own_bits`]), and said after the look.
    pub(super) fn next_or_end_of_group_3(&mut self) -> Result<(), End> {
        if self.params.rows == Some(self.rows) {
            return Err(self.after_rows_of_group_3());
        }
        let codes = self.start()?;
        if codes.count > 0 && self.rows > 0 {
            // The row before this one ended at a code.
            self.lines = true;
        }
        let stride = self.params.stride() as u64;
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
        let first = self.reader.bits_read();
        let keep_partial = self.can_replace()
            && matches!(
                self.damaged_row_policy.replacement,
                Replacement::KeepPartial
            );
        let mut open_black = None;
        let ws = self.scratch.get_mut();
        let got = match (alone, keep_partial) {
            (true, false) => runs::one_dimensional(
                &mut self.reader,
                &mut ws.coding,
                self.params.columns,
                self.most,
                self.rows,
                &mut self.sink,
            ),
            (false, false) => row::two_dimensional(
                &mut self.reader,
                &ws.reference,
                &mut ws.coding,
                self.params.columns,
                self.most,
                self.rows,
                &mut self.sink,
            ),
            (true, true) => runs::one_dimensional_partial(
                &mut self.reader,
                &mut ws.coding,
                self.params.columns,
                self.most,
                self.rows,
                &mut self.sink,
                &mut open_black,
            ),
            (false, true) => row::two_dimensional_partial(
                &mut self.reader,
                &ws.reference,
                &mut ws.coding,
                self.params.columns,
                self.most,
                self.rows,
                &mut self.sink,
                &mut open_black,
            ),
        };
        match got {
            Ok(()) => {
                if self.damaged_rows > 0 {
                    let past = self.reader.bits_read();
                    if let Some(code) = self.line_past_the_row(first, alone) {
                        let fault = Fault {
                            kind: FaultKind::Overrun,
                            row: self.rows,
                            bit: past,
                        };
                        if self.sink.wants() {
                            self.sink.fault(fault);
                        }
                        return self.replace_or_end(fault, Some(code), Partial::Closed);
                    }
                }
                let ws = self.scratch.get_mut();
                core::mem::swap(&mut ws.reference, &mut ws.coding);
                self.rows += 1;
                self.left -= stride;
                self.read = self.reader.bits_read();
                self.replacement = false;
                self.consecutive_replaced = 0;
                Ok(())
            }
            Err(Stop::Fault(fault)) => {
                if self.can_replace() && !self.no_code_ahead {
                    let code = self.code_from(first);
                    let fault = code.map_or(fault, |code| by_its_own_bits(fault, code));
                    if self.sink.wants() {
                        self.sink.fault(fault);
                    }
                    return self.replace_or_end(fault, code, Partial::Unclosed(open_black));
                }
                if self.sink.wants() {
                    self.sink.fault(fault);
                }
                self.read = fault.bit;
                Err(End::Fault(fault))
            }
            Err(Stop::Working) => Err(End::Cap(Cap::Working)),
        }
    }

    /// Under the damaged-row rule, for a row whose codes came to the width
    /// from bit `first`, coded alone or against the row above as `alone`
    /// says: the end-of-line code that ends its line, where the line holds
    /// more than the row and the row is damaged with it. ISO 32000-2's
    /// Table 11 has a damaged row's end found at the next end-of-line code,
    /// so under it a row is what lies between two codes.
    ///
    /// Nothing is looked for where what the next row's start would read
    /// first is a code, the zeros before it its fill (after the pad, where
    /// rows start on a byte), or the data's end; where the row is the last
    /// stated, after which nothing is looked at; nor for a row read ahead
    /// and found sound already. Else the first code from `first` is looked
    /// for, on the bits ([`code_from`]): none before the data's end, the
    /// row stands, and no code is looked for after a row again.
    ///
    /// One found, and the data has shown that its rows are lines, a row
    /// before this one having ended at a code: the code is given, and the
    /// row is damaged, with whatever follows it.
    ///
    /// One found, and no row has ended at a code yet: data flagged as
    /// having codes may have none between its rows, and the code found be
    /// the end-of-block pattern's, which ends no row but the last. So what
    /// follows the row is read ahead as rows ([`rows_ahead`]), to the code
    /// that ends them, or to what is no row, whose end is the first code
    /// from the first bit of the last whole row before it (the code found,
    /// where there's none); and that code says which the data is, by what
    /// follows it ([`ends_a_line`]). Row data after it: it's a line's end
    /// between rows, the data's rows are lines, and this one's holds more
    /// than a row: the code is given. Else, where what follows the row is
    /// no row at once, the row is damaged with it all the same, a line
    /// longer than its row, and the code found is given. Else the row
    /// stands, and so does each row read ahead that a whole row, the
    /// data's last codes, the rows stated or a cap follows; the last of
    /// them, where what follows it is no row, is looked at again when it's
    /// read.
    ///
    /// The code found is found from the row's first bit, as a row can take
    /// the first zeros of its line's code for its last code word's (T.4,
    /// Table 4, note 4). The look takes nothing: where the row stands, the
    /// reader is where it was, [`Decoder::bits_read`] the row's last code's
    /// end, and the row is in the coding line, decoded there again where
    /// the rows read ahead used the line.
    ///
    /// [`code_from`]: Decoder::code_from
    /// [`rows_ahead`]: Decoder::rows_ahead
    /// [`ends_a_line`]: Decoder::ends_a_line
    fn line_past_the_row(&mut self, first: u64, alone: bool) -> Option<Found> {
        let past = self.reader.bits_read();
        let last = self.params.rows == Some(self.rows + 1);
        if last || self.no_code_ahead || past <= self.whole_to || self.code_is_next() {
            return None;
        }
        let Some(code) = self.code_from(first) else {
            self.no_code_ahead = true;
            return None;
        };
        if self.lines {
            return Some(code);
        }
        let ahead = self.rows_ahead(past);
        let long = ahead.no_row && ahead.rows == 0;
        // The code that ends what was read ahead.
        let end = match ahead.code {
            Some(next) => Some(next),
            None if long => Some(code),
            None if ahead.no_row => {
                let found = self.code_from(ahead.last);
                self.no_code_ahead = found.is_none();
                found
            }
            // The rows stated or a cap ended it.
            None => None,
        };
        if let Some(end) = end
            && (long || self.ends_a_line(end))
        {
            if ahead.rows > 0
                && matches!(
                    self.damaged_row_policy.replacement,
                    Replacement::KeepPartial
                )
            {
                self.redecode_current(first, alone);
            }
            self.reader.seek(end.start);
            return Some(end);
        }
        if ahead.rows > 0 {
            self.redecode_current(first, alone);
            self.whole_to = ahead.to;
        }
        self.reader.seek(past);
        None
    }

    /// Re-decodes the current row from `first` into `self.coding` after
    /// [`rows_ahead`](Decoder::rows_ahead) reused `self.coding`.
    fn redecode_current(&mut self, first: u64, alone: bool) {
        self.reader.seek(first);
        let (columns, most) = (self.params.columns, self.most);
        let ws = self.scratch.get_mut();
        let again = if alone {
            runs::one_dimensional(
                &mut self.reader,
                &mut ws.coding,
                columns,
                most,
                self.rows,
                &mut (),
            )
        } else {
            row::two_dimensional(
                &mut self.reader,
                &ws.reference,
                &mut ws.coding,
                columns,
                most,
                self.rows,
                &mut (),
            )
        };
        debug_assert!(again.is_ok(), "a row read twice, whole once");
    }

    /// Whether what the next row's start would read first is an end-of-line
    /// code, the zeros before it its fill, after the pad where rows start
    /// on a byte; or the data's end. Bits past the data's end are zeros, so
    /// eleven zeros are one or the other.
    fn code_is_next(&self) -> bool {
        let mut next = self.reader.clone();
        if next.peek(END_OF_LINE_ZEROS) == 0 {
            return true;
        }
        matches!(self.params.align, Align::RowStart) && {
            next.skip_to_byte();
            next.peek(END_OF_LINE_ZEROS) == 0
        }
    }

    /// Under the damaged-row rule, before any row has ended at a code, what
    /// follows bit `past`, the end of a row whole at the width, read ahead
    /// as rows while they're whole ([`Ahead`]): how many, how far they're
    /// sound, and whether what follows them is no row. The last whole row
    /// before what is no row isn't counted sound: it may be a row with
    /// damage after it, or one that took the first zeros of its line's
    /// code, and is looked at when it's read. The rows are read as the
    /// decoder would read them with no code before them, each from the
    /// byte where rows start on one, in the mixed coding each by its tag
    /// bit, against the row before it; no fault of theirs is said, as each
    /// is read again where they stand. The reading ends at what is no row,
    /// one whose decode meets damage; or where a code is next after a row,
    /// or the data's end; where the rows stated end, the last never looked
    /// past; and where a cap would end the decode, which it then does: no
    /// row is read ahead that the output cap, the working cap or the row
    /// count's leaves no room for.
    ///
    /// The rows are read into the coding line and a third, made here at the
    /// first use, each in turn the row above the next: the row above the
    /// first, a replacement's source, is kept. The reader is left wherever
    /// the reading ended.
    ///
    /// Where the reading ends at a code after a whole row, the code is
    /// given too ([`code_next`](Decoder::code_next)).
    fn rows_ahead(&mut self, past: u64) -> Ahead {
        let mixed = matches!(self.params.coding, Coding::Group3Mixed { .. });
        let aligned = matches!(self.params.align, Align::RowStart);
        let (columns, most) = (self.params.columns, self.most);
        let mut spare = match self.scratch.get_mut().spare.take() {
            Some(spare) => spare,
            None => Line::white_within(columns, most),
        };
        self.reader.seek(past);
        // The rows given, were those read so far to stand, and the bytes
        // of rows the output cap leaves after them: the row at `past` had
        // room.
        let mut rows = self.rows + 1;
        let stride = self.params.stride() as u64;
        let mut left = self.left - stride;
        let mut ahead = Ahead {
            rows: 0,
            to: past,
            last: past,
            no_row: false,
            code: None,
        };
        // The end of the last whole row read.
        let mut end = past;
        loop {
            if self.params.rows == Some(rows) || rows == u32::MAX || left < stride {
                break;
            }
            if self.code_is_next() {
                ahead.code = self.code_next();
                break;
            }
            if aligned {
                self.reader.skip_to_byte();
            }
            let alone = !mixed || {
                let alone = self.reader.peek(1) == 1;
                self.reader.consume(1);
                alone
            };
            let first = self.reader.bits_read();
            let got = if alone {
                runs::one_dimensional(&mut self.reader, &mut spare, columns, most, rows, &mut ())
            } else {
                row::two_dimensional(
                    &mut self.reader,
                    &self.scratch.get().coding,
                    &mut spare,
                    columns,
                    most,
                    rows,
                    &mut (),
                )
            };
            match got {
                Ok(()) => {
                    core::mem::swap(&mut self.scratch.get_mut().coding, &mut spare);
                    rows += 1;
                    left -= stride;
                    ahead.rows += 1;
                    ahead.to = end;
                    ahead.last = first;
                    end = self.reader.bits_read();
                }
                Err(Stop::Fault(_)) => {
                    ahead.no_row = true;
                    break;
                }
                // The cap ends the decode at this row.
                Err(Stop::Working) => break,
            }
        }
        if !ahead.no_row {
            ahead.to = end;
        }
        #[cfg(any(test, fuzzing))]
        {
            self.looked = self.looked.max(self.reader.bits_read());
        }
        self.scratch.get_mut().spare = Some(spare);
        ahead
    }

    /// The end-of-line code that is next after a row, the zeros before it
    /// its fill, after the pad where rows start on a byte; or none where
    /// they're zeros to the data's end. Nothing is taken.
    fn code_next(&mut self) -> Option<Found> {
        let here = self.reader.bits_read();
        let mut look = self.reader.clone();
        if look.peek(END_OF_LINE_ZEROS) != 0 {
            look.skip_to_byte();
        }
        let start = look.bits_read();
        look.step();
        let code = match zeros(&mut look) {
            Zeros::EndOfLine => Some(Found {
                start,
                end: look.bits_read(),
            }),
            Zeros::End | Zeros::Truncated => None,
        };
        #[cfg(any(test, fuzzing))]
        {
            self.looked = self.looked.max(look.bits_read());
        }
        // The copy carries the turns the look took.
        self.reader = look;
        self.reader.seek(here);
        code
    }

    /// Whether `code`, an end-of-line code, is a line's end between rows:
    /// row data follows it, or follows the codes one after another that it
    /// begins, fewer than six. That shows that the data's rows are lines.
    /// It isn't where it ends the data: where it begins six codes one
    /// after another, the end-of-block pattern, or where codes and zeros
    /// alone follow it to the data's end, as after the last row's own
    /// code. Data flagged as having codes that has none between its rows
    /// ends so, and such a code ends no row but the last. In the mixed
    /// coding a code tagged 0 has a row coded against the row above after
    /// it. Nothing is taken.
    fn ends_a_line(&mut self, code: Found) -> bool {
        let mixed = matches!(self.params.coding, Coding::Group3Mixed { .. });
        let here = self.reader.bits_read();
        let mut look = self.reader.clone();
        look.seek(code.end);
        let mut count = 1;
        let line = loop {
            if mixed && tag_bit(&mut look) == Some(false) {
                break true;
            }
            if look.peek(END_OF_LINE_ZEROS) != 0 {
                break true;
            }
            look.step();
            match zeros(&mut look) {
                Zeros::EndOfLine => {
                    count += 1;
                    if count == RETURN_TO_CONTROL {
                        break false;
                    }
                }
                Zeros::End | Zeros::Truncated => break false,
            }
        };
        #[cfg(any(test, fuzzing))]
        {
            self.looked = self.looked.max(look.bits_read());
        }
        // The copy carries the turns the look took.
        self.reader = look;
        self.reader.seek(here);
        line
    }

    /// The first end-of-line code from bit `first`, a row's first, found on
    /// the bits and not on the code words, as a code that ends in zeros can
    /// begin one (T.4, Table 4, note 4): eleven zeros or more, then a one,
    /// the zeros counted inside the data. The look reads on to the code, or
    /// to the data's end where none comes, and the decoder's reader is put
    /// at the code's first zero where one does; else it stays where it was.
    fn code_from(&mut self, first: u64) -> Option<Found> {
        let here = self.reader.bits_read();
        let mut look = self.reader.clone();
        look.seek(first);
        let found = code_ahead(&mut look);
        #[cfg(any(test, fuzzing))]
        {
            self.looked = self.looked.max(look.bits_read());
        }
        // The one after the zeros is next.
        let code = found.map(|start| Found {
            start,
            end: look.bits_read() + 1,
        });
        // The copy carries the turns the look took.
        self.reader = look;
        self.reader.seek(code.map_or(here, |code| code.start));
        code
    }

    /// A damaged row, `fault` said already, under the damaged-row rule:
    /// where `code`, its end, was found and [`can_replace`](Decoder::can_replace)
    /// holds, replaces the row according to
    /// [`super::DamagedRowPolicy::replacement`];
    /// says [`FaultKind::Replaced`] at the code; and reading goes on at the
    /// code, the next row's start, so that six from it are the end-of-block
    /// pattern. Else the decode ends at `fault`.
    fn replace_or_end(
        &mut self,
        fault: Fault,
        code: Option<Found>,
        partial: Partial,
    ) -> Result<(), End> {
        let Some(code) = code.filter(|_| self.can_replace()) else {
            self.read = fault.bit;
            return Err(End::Fault(fault));
        };
        let ws = self.scratch.get_mut();
        match self.damaged_row_policy.replacement {
            Replacement::PreviousIfSoundElseWhite => {
                if self.rows == 0 || self.replacement {
                    // A white row, its line cleared and closed: no copy and no room.
                    ws.coding.clear();
                    ws.coding.close(self.params.columns);
                    core::mem::swap(&mut ws.reference, &mut ws.coding);
                }
            }
            Replacement::RepeatPrevious => {
                // `ws.reference` already holds the last sound row (or the
                // initial imaginary white row before row 0).
            }
            Replacement::White => {
                ws.coding.clear();
                ws.coding.close(self.params.columns);
                core::mem::swap(&mut ws.reference, &mut ws.coding);
            }
            Replacement::KeepPartial => {
                if let Partial::Unclosed(open_black) = partial {
                    row::close_partial(&mut ws.coding, open_black, self.params.columns, self.most);
                }
                core::mem::swap(&mut ws.reference, &mut ws.coding);
            }
        }
        if self.sink.wants() {
            self.give(FaultKind::Replaced, code.start);
        }
        self.replacement = true;
        self.replaced += 1;
        self.consecutive_replaced += 1;
        self.max_consecutive_replaced =
            self.max_consecutive_replaced.max(self.consecutive_replaced);
        self.rows += 1;
        self.left -= self.params.stride() as u64;
        self.read = code.end;
        Ok(())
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
        if self.tiff_modified_huffman() {
            // TIFF 6.0 section 10 (Compression 2): each row starts on a byte
            // boundary, unused row-end pad bits are ignored ("don't care"),
            // and no EOL codes or RTC exist.
            self.reader.skip_to_byte();
            if self.reader.bits_left() == 0 {
                return Err(self.at_data_end());
            }
            return Ok(Codes {
                count: 0,
                tag: None,
            });
        }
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
    /// ([`Params::end_of_line`](crate::Params::end_of_line)). Where the
    /// last row was a replacement for a damaged row, the code its end was
    /// found at is that code, read already, whatever fill it has: its tag
    /// is taken, and what follows it is looked at from its end.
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
        // After a replacement the reader is at the first zero of the code
        // the row's end was found at, and the bits read are to its end.
        let found = self.read > look.bits_read();
        if !self.params.end_of_block {
            // With no row stated there's no last row, and no code of its.
            if self.has_codes && self.rows > 0 {
                if found {
                    look.seek(self.read);
                } else if !end_of_line_in_32(&mut look) {
                    return End::Rows;
                }
                if mixed {
                    tag_bit(&mut look);
                }
                self.reader = look;
                self.read = self.reader.bits_read();
            }
            return End::Rows;
        }
        if self.tiff_modified_huffman() {
            // TIFF 6.0 section 10 forbids RTC and ignores row-end pad bits.
            look.skip_to_byte();
            if self.sink.wants() {
                let kind = if look.bits_left() == 0 {
                    FaultKind::NoEndOfBlock
                } else {
                    FaultKind::DataAfterRows
                };
                self.give(kind, look.bits_read());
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
            if found && count == 0 {
                next.seek(self.read);
            } else if !end_of_line_in_32(&mut next) {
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

/// Takes the bits of `look` before the first end-of-line code from where
/// it is, eleven zeros or more then a one, and the code's zeros, so that
/// its one is next, and gives the bit its zeros begin at; or, where none
/// comes before the data's end, gives none, `look` at the data's end. The
/// zeros are counted inside the data. A turn for each run of ones, 32 of
/// them at a time, and for each of zeros, 32 at a time, so the work
/// follows the bits looked at.
fn code_ahead(look: &mut Reader<'_>) -> Option<u64> {
    loop {
        // Fewer than 32 ones mean a zero is next, or the data's end, the
        // bits past it being zeros.
        loop {
            look.step();
            let ones = look.ones();
            look.consume(ones);
            if ones < 32 {
                break;
            }
        }
        if look.bits_left() == 0 {
            return None;
        }
        let start = look.bits_read();
        let zeros = look.skip_zeros();
        if look.bits_left() == 0 {
            return None;
        }
        if zeros >= u64::from(END_OF_LINE_ZEROS) {
            return Some(start);
        }
    }
}

/// The bits of the one-dimensional extension's prefix, eight zeros and a
/// one (T.4, Table 4).
const ONE_DIMENSIONAL_PREFIX: u64 = 9;

/// A damaged row's `fault`, under the damaged-row rule, named by the row's
/// own bits, those to the end of `code`, the end-of-line code its end was
/// found at. The row decoder names it by more only where it met the
/// one-dimensional extension's prefix after a code word that ends in three
/// zeros: on the bits the two are an end-of-line code (T.4, Table 4, note
/// 4), the one that ends the row, and the three bits after it that would
/// say which extension the prefix opens are the next row's, or past the
/// block. So it's [`FaultKind::Extension`] at the prefix whatever they
/// are: not [`FaultKind::Uncompressed`] where they're 111, nor
/// [`FaultKind::Truncated`] where the data ends among them. So the bits
/// after the code, a block's last row's being bytes after the block, don't
/// name its fault.
fn by_its_own_bits(fault: Fault, code: Found) -> Fault {
    // Where the prefix begins whose one is the code's.
    let prefix = code.end - ONE_DIMENSIONAL_PREFIX;
    let past = match fault.kind {
        FaultKind::Extension | FaultKind::Uncompressed => fault.bit == prefix,
        // The data ends among the three bits. No other row the data ends
        // inside has an end found: eleven zeros lie inside no code word,
        // nor across two, the first ending in three at the most and the
        // next opening with seven, so the row decoder stops among the
        // code's zeros, and with the code's one in the data, only the
        // prefix's three bits can run past the data's end.
        FaultKind::Truncated => fault.bit < code.end + 3,
        _ => false,
    };
    if past {
        Fault {
            kind: FaultKind::Extension,
            row: fault.row,
            bit: prefix,
        }
    } else {
        fault
    }
}

/// The bit next in `reader`, taken, where a bit of the data is left that
/// isn't the pad to its last byte's end: an end-of-line code's tag bit
/// (T.4, 4.2.2), `true` for a 1. Fewer than 8 bits left, all zeros, are
/// the data's end (ISO 32000-2, 7.4.6), and no tag is among them: a code
/// that ends the data with no tag after it is whole, and no row follows
/// it.
fn tag_bit(reader: &mut Reader<'_>) -> Option<bool> {
    let left = reader.bits_left();
    // Fewer than 8, so a peek's width.
    if left == 0 || left < 8 && reader.peek(left as u32) == 0 {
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
    use crate::fuzz::{Read, cut_at, every_call, holds_a_row, promises};
    use crate::params::{Params, Polarity};
    use crate::reference::{self, Framing, Layout, Tags};
    use crate::witnesses;

    use FaultKind::{
        Code, DataAfterRows, Extension, Fill, FirstRow, MissingRows, NoEndOfBlock, NoEndOfLine,
        Overrun, RepeatedEndOfLine, Replaced, ShortRow, StrayEndOfBlock, Truncated, Uncompressed,
        ZeroRun,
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

    /// The `Decoded` a decode is to come to, no row replaced.
    fn came_to(rows: u32, read: usize, end: End, complete: bool) -> Decoded {
        Decoded {
            rows,
            read,
            end,
            replaced: 0,
            max_consecutive_replaced: 0,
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

    /// What that costs: rows on a byte with a code after each row that
    /// ends on the byte, fill before it, none before the first row and none
    /// promised. The data has no codes by that test, so the pad is skipped
    /// first, which cuts the code's fill, and where fewer than eleven zeros
    /// are left before its one they're met as the next row's first code:
    /// the decode ends in the second row. Where codes are promised, the
    /// same block reads whole.
    #[test]
    fn codes_that_end_on_a_byte_are_read_only_where_the_data_has_codes() {
        // Two rows of 24 pixels, a code after each, its one a byte's last
        // bit: the first row's codes end at bit 26, so its code has seven
        // zeros after the byte.
        let data = [0x1c, 0xf8, 0xdc, 0xc0, 0x01, 0x50, 0x00, 0x01];
        let page = [0x7c, 0x0f, 0x9f, 0x00, 0x00, 0x00];
        let params = Params::new(Coding::Group3, 24, Polarity::BlackIs1)
            .with_rows(2)
            .with_align(Align::RowStart)
            .with_end_of_block(false);
        let got = read_as(&data, &params);
        let stop = fault(Overrun, 1, 32);
        assert_eq!(got.pixels, page[..3]);
        assert_eq!(got.faults, [stop]);
        assert_eq!(got.decoded, came_to(1, 4, End::Fault(stop), false));
        let got = read_as(&data, &params.with_end_of_line(true));
        assert_eq!(got.pixels, page);
        assert_eq!(got.faults, []);
        assert_eq!(got.decoded, came_to(2, data.len(), End::Rows, true));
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
        let capped = Options::new(Limits::DEFAULT.with_output(PAGE.len() as u64));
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
                assert_eq!(
                    decoder.scratch.get().reference.room(),
                    working / 8,
                    "{what}"
                );
                assert_eq!(decoder.scratch.get().coding.room(), working / 8, "{what}");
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
            let params = Params::new(crate::pdf::coding_from_k(k), 16, Polarity::BlackIs1)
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
            let any = Options::new(Limits::DEFAULT.with_output(u64::MAX));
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

    /// In the mixed coding a block's last code with no tag after it, and
    /// zeros to the byte: fewer than 8 bits left, all zeros, are the data's
    /// end, and none of them is the code's tag, so no row coded against the
    /// row above is looked for in them. The decode is clean, every byte
    /// read, with the rows stated or not; and with damaged rows tolerated
    /// too, such a code ends the data, and is no line's end.
    #[test]
    fn the_pad_after_a_blocks_last_code_is_no_tag() {
        let coding = Coding::Group3Mixed { k: 4 };
        for fill in 0..8 {
            let mut stream = Bits::new();
            stream.code().tag(true).alone(ROWS[1]);
            stream.zeros(fill).code();
            let pad = (8 - stream.at() % 8) % 8;
            let data = stream.bytes();
            let what = format!("{fill}, {pad} bits of pad");
            for rows in [None, Some(1)] {
                let mut params = with_codes(coding).with_end_of_block(false);
                params.rows = rows;
                let got = read_as(&data, &params);
                assert_eq!(got.pixels, PAGE[2..4], "{what}");
                assert_eq!(got.faults, [], "{what}");
                let end = if rows.is_some() { End::Rows } else { End::Data };
                assert_eq!(got.decoded, came_to(1, data.len(), end, true), "{what}");
            }
            // Two rows with no code between them, then the code: tolerated,
            // they stand.
            let mut stream = Bits::new();
            stream.tag(true).alone(ROWS[1]);
            let second = stream.at();
            stream.tag(true).alone(ROWS[2]);
            stream.zeros(fill).code();
            let data = stream.bytes();
            let params = with_codes(coding).with_end_of_block(false);
            let got = tolerating(&data, &params, u32::MAX);
            assert_eq!(got.pixels, PAGE[2..], "{what}");
            assert_eq!(got.faults, [fault(NoEndOfLine, 1, second)], "{what}");
            assert_eq!(
                got.decoded,
                came_to(2, data.len(), End::Data, true),
                "{what}"
            );
        }
    }

    // The damaged-row rule: ISO 32000-2's Table 11, `/DamagedRowsBeforeError`.

    /// `FOUR`'s rows as patterns.
    const LINES: [&str; 4] = [
        "....####........",
        "....####...##...",
        "................",
        "#######........#",
    ];

    /// A white row of 16 pixels.
    const WHITE: &str = "................";

    /// Nine zeros and a one where a run's code is to begin, which are no
    /// code (T.4, Tables 2 and 3): a damaged row.
    const NO_CODE: &str = "!0000000001";

    /// A block of `lines`, each a row's pattern coded alone, digits put as
    /// they are after a `!`, or a row's pattern coded alone and then, after
    /// a `+`, digits; an end-of-line code before each, in the mixed coding
    /// with a tag of 1, and one after the last, its own. Its bytes, and for
    /// each line the bit it begins at and the bit the code after it begins
    /// at.
    fn block(mixed: bool, lines: &[&str]) -> (Vec<u8>, Vec<(u64, u64)>) {
        let mut stream = Bits::new();
        let mut at = Vec::new();
        stream.code();
        for line in lines {
            if mixed {
                stream.tag(true);
            }
            let first = stream.at();
            if let Some(digits) = line.strip_prefix('!') {
                stream.digits(digits);
            } else if let Some((row, digits)) = line.split_once('+') {
                stream.alone(row).digits(digits);
            } else {
                stream.alone(line);
            }
            at.push((first, stream.at()));
            stream.code();
        }
        if mixed {
            stream.tag(true);
        }
        (stream.bytes(), at)
    }

    /// `patterns`' rows packed, a 1 bit black.
    fn page_of(patterns: &[&str]) -> Vec<u8> {
        let rows: Vec<Vec<bool>> = patterns.iter().map(|row| pixels(row)).collect();
        packed(&rows)
    }

    /// 16 wide in `coding`, codes promised, `rows` stated, no pattern.
    fn stated(coding: Coding, rows: u32) -> Params {
        with_codes(coding).with_rows(rows).with_end_of_block(false)
    }

    /// What `data` decodes to under `params`, `count` damaged rows
    /// tolerated, by every call held to one answer and to what any decode
    /// promises, bytes after its end among them ([`promises`]).
    fn tolerating(data: &[u8], params: &Params, count: u32) -> Read {
        let options = Options::DEFAULT.with_damaged_rows(count);
        promises(data, params, &options, &[0x00, 0x10, 0x01])
    }

    /// The `Decoded` a decode is to come to, `replaced` rows replaced (with
    /// `max_consecutive_replaced == replaced`, for single runs).
    fn replaced_to(rows: u32, read: usize, end: End, replaced: u32) -> Decoded {
        replaced_run(rows, read, end, replaced, replaced)
    }

    /// The `Decoded` a decode is to come to, `replaced` rows replaced with a
    /// longest consecutive run of `max_consecutive_replaced`.
    fn replaced_run(
        rows: u32,
        read: usize,
        end: End,
        replaced: u32,
        max_consecutive_replaced: u32,
    ) -> Decoded {
        let complete = !matches!(end, End::Fault(_));
        Decoded {
            replaced,
            max_consecutive_replaced,
            ..came_to(rows, read, end, complete)
        }
    }

    /// The previous row: a damaged row, the row before it sound, is given
    /// as that row, its fault said and then `Replaced`, at the end-of-line
    /// code its end was found at; and the rows after it are read from that
    /// code. With none tolerated, the decode ends at its fault.
    #[test]
    fn a_damaged_row_is_given_as_the_row_before_it() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [LINES[0], LINES[1], NO_CODE, LINES[3]];
            let (data, at) = block(mixed, &lines);
            let params = stated(coding, 4);
            let got = tolerating(&data, &params, 1);
            let what = format!("{coding:?}");
            assert_eq!(
                got.pixels,
                page_of(&[LINES[0], LINES[1], LINES[1], LINES[3]]),
                "{what}"
            );
            assert_eq!(
                got.faults,
                [fault(Code, 2, at[2].0), fault(Replaced, 2, at[2].1)],
                "{what}"
            );
            assert_eq!(
                got.decoded,
                replaced_to(4, data.len(), End::Rows, 1),
                "{what}"
            );
            let none = read_as(&data, &params);
            let code = fault(Code, 2, at[2].0);
            assert_eq!(none.pixels, got.pixels[..4], "{what}");
            assert_eq!(none.decoded.end, End::Fault(code), "{what}");
        }
    }

    /// Then white: a damaged row whose row before was itself replaced is
    /// given as a white row, and so is the next such row; a sound row
    /// after them is read, and a damaged row after that is given as it.
    #[test]
    fn a_damaged_row_after_a_replaced_one_is_white() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [LINES[1], NO_CODE, NO_CODE, NO_CODE, LINES[3], NO_CODE];
            let (data, at) = block(mixed, &lines);
            let got = tolerating(&data, &stated(coding, 6), 4);
            let what = format!("{coding:?}");
            assert_eq!(
                got.pixels,
                page_of(&[LINES[1], LINES[1], WHITE, WHITE, LINES[3], LINES[3]]),
                "{what}"
            );
            let mut faults = Vec::new();
            for row in [1, 2, 3, 5] {
                let (first, code) = at[row as usize];
                faults.extend([fault(Code, row, first), fault(Replaced, row, code)]);
            }
            assert_eq!(got.faults, faults, "{what}");
            assert_eq!(got.decoded, replaced_run(6, data.len(), End::Rows, 4, 3));
        }
    }

    /// The count: as many damaged rows as it says are tolerated over the
    /// whole decode, sound rows between them or not, and with no count
    /// stated the rows run to the data's end; `u32::MAX` tolerates all.
    #[test]
    fn as_many_damaged_rows_as_the_count_says_are_tolerated() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [NO_CODE, LINES[1], NO_CODE, NO_CODE, LINES[3], NO_CODE];
            let (data, _) = block(mixed, &lines);
            let page = page_of(&[WHITE, LINES[1], LINES[1], WHITE, LINES[3], LINES[3]]);
            for count in [4, 5, 1000, u32::MAX] {
                let what = format!("{coding:?} {count}");
                let got = tolerating(&data, &stated(coding, 6), count);
                assert_eq!(got.pixels, page, "{what}");
                assert_eq!(got.decoded, replaced_run(6, data.len(), End::Rows, 4, 2));
                // No count stated: the last code, then the data's end.
                let params = with_codes(coding).with_end_of_block(false);
                let got = tolerating(&data, &params, count);
                assert_eq!(got.pixels, page, "{what}");
                assert_eq!(got.decoded, replaced_run(6, data.len(), End::Data, 4, 2));
            }
        }
    }

    /// The stop: past the count, the next damaged row ends the decode at
    /// its fault, the rows before it, replacements among them, standing.
    #[test]
    fn the_damaged_row_past_the_count_ends_the_decode() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [NO_CODE, LINES[1], NO_CODE, NO_CODE, LINES[3], NO_CODE];
            let (data, at) = block(mixed, &lines);
            let page = page_of(&[WHITE, LINES[1], LINES[1], WHITE, LINES[3]]);
            for (count, rows, max_run) in [(1, 2, 1), (2, 3, 1), (3, 5, 2)] {
                let what = format!("{coding:?} {count}");
                let got = tolerating(&data, &stated(coding, 6), count);
                let stop = fault(Code, rows, at[rows as usize].0);
                assert_eq!(got.pixels, page[..2 * rows as usize], "{what}");
                assert_eq!(got.faults.last(), Some(&stop), "{what}");
                let read = bytes_of(stop.bit);
                let want = replaced_run(rows, read, End::Fault(stop), count, max_run);
                assert_eq!(got.decoded, want, "{what}");
            }
        }
    }

    /// The rule applies only where Table 11 has it: in Group 3, codes
    /// promised, a count above 0. Group 4 with codes promised, Group 3 with
    /// codes there but not promised, and a count of 0, each read as with
    /// none tolerated, ending at the first damaged row.
    #[test]
    fn the_rule_applies_only_to_group_3_with_codes_promised_and_a_count() {
        let (data, _) = block(false, &[LINES[0], NO_CODE, LINES[3]]);
        // The Group 4 block of the crate's first example with a bit of its
        // third row cleared, codes promised.
        let group4 = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
        let g4 = Params::group4(16, Polarity::BlackIs1)
            .with_rows(3)
            .with_end_of_line(true);
        let cases = [
            (&group4[..], g4, u32::MAX),
            (&data, stated(Coding::Group3, 3).with_end_of_line(false), 5),
            (&data, stated(Coding::Group3, 3), 0),
        ];
        for (data, params, count) in cases {
            let what = format!("{params:?} {count}");
            let got = tolerating(data, &params, count);
            let none = read_as(data, &params);
            assert!(matches!(got.decoded.end, End::Fault(_)), "{what}");
            assert_eq!(got.decoded, none.decoded, "{what}");
            assert_eq!(got.faults, none.faults, "{what}");
            assert_eq!(got.pixels, none.pixels, "{what}");
        }
    }

    /// A damaged first row has no row before it, and is given as the white
    /// row above a page's first (T.6, 2.2.1).
    #[test]
    fn a_damaged_first_row_is_white() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let (data, at) = block(mixed, &[NO_CODE, LINES[3]]);
            let got = tolerating(&data, &stated(coding, 2), 1);
            assert_eq!(got.pixels, page_of(&[WHITE, LINES[3]]));
            let (first, code) = at[0];
            assert_eq!(
                got.faults,
                [fault(Code, 0, first), fault(Replaced, 0, code)]
            );
        }
    }

    /// A damaged row with no end-of-line code after it before the data's
    /// end ends the decode at its fault, however many are tolerated: its
    /// end isn't found; and so does a cut inside the code after it.
    #[test]
    fn a_damaged_row_with_no_code_after_it_ends_the_decode() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let (data, at) = block(mixed, &[LINES[0], NO_CODE]);
            let (first, code) = at[1];
            for cut in [code, code + 5, code + 11] {
                let data = cut_at(&data, cut);
                let what = format!("{coding:?} {cut}");
                for params in [stated(coding, 2), with_codes(coding)] {
                    let got = tolerating(&data, &params, u32::MAX);
                    let stop = fault(Code, 1, first);
                    assert_eq!(got.pixels, FOUR[..2], "{what}");
                    assert_eq!(got.faults, [stop], "{what}");
                    assert_eq!(got.decoded.end, End::Fault(stop), "{what}");
                }
            }
        }
    }

    /// A code that ends in zeros, then the one-dimensional extension's
    /// prefix, are eleven zeros and a one: an end-of-line code on the bits
    /// (T.4, Table 4, note 4). A damaged row's end is looked for from its
    /// first bit, on the bits, so that code is its end, three bits before
    /// the extension its fault names; `Replaced` is said there, and the row
    /// after it is read from there.
    #[test]
    fn a_damaged_rows_end_is_found_on_the_bits_from_its_first() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            let mut stream = Bits::new();
            stream.code();
            tag(&mut stream);
            stream.alone(LINES[0]).code();
            tag(&mut stream);
            // White 12, 001000; then the prefix, eight zeros and a one, its
            // three bits the next row's tag and first two.
            stream.digits("001000");
            let prefix = stream.at();
            stream.digits("000000001");
            tag(&mut stream);
            stream.alone("...........#####").code();
            tag(&mut stream);
            stream.alone(LINES[3]).code();
            tag(&mut stream);
            let data = stream.bytes();
            let params = stated(coding, 4);
            let got = tolerating(&data, &params, 1);
            let what = format!("{coding:?}");
            let page = page_of(&[LINES[0], LINES[0], "...........#####", LINES[3]]);
            assert_eq!(got.pixels, page, "{what}");
            let extension = fault(Extension, 1, prefix);
            assert_eq!(
                got.faults,
                [extension, fault(Replaced, 1, prefix - 3)],
                "{what}"
            );
            assert_eq!(got.decoded, replaced_to(4, data.len(), End::Rows, 1));
            let none = read_as(&data, &params);
            assert_eq!(none.decoded.end, End::Fault(extension), "{what}");
        }
    }

    /// A replaced row's fault is named by its own bits, to the end of the
    /// end-of-line code its end was found at. Where that code is a code
    /// word's three zeros and the one-dimensional extension's prefix, and
    /// the row is the last stated, the three bits that would say which
    /// extension it is are past the block: whatever byte follows, the
    /// fault is the prefix's `Extension`, and nothing of the decode moves.
    /// With none tolerated the decode ends at the prefix, named by those
    /// bits, `Uncompressed` where they're 111, as a decode that ends at a
    /// fault promises nothing of the bytes after it. And two such blocks
    /// fuzzing found, one in each coding, each cut where its read ends.
    #[test]
    fn a_replaced_rows_fault_is_named_by_its_own_bits() {
        let mut cases = 0;
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            for fill in 0..8 {
                let mut stream = Bits::new();
                stream.zeros(fill).code();
                tag(&mut stream);
                stream.alone(LINES[0]).code();
                tag(&mut stream);
                // White 12, 001000; then the prefix, its one the code's.
                stream.digits("001000");
                let prefix = stream.at();
                stream.digits("000000001");
                tag(&mut stream);
                // The block ending on a byte, so that it's all read.
                if !stream.at().is_multiple_of(8) {
                    continue;
                }
                let block = stream.bytes();
                let params = stated(coding, 2);
                let named = [fault(Extension, 1, prefix), fault(Replaced, 1, prefix - 3)];
                for after in 0..=u8::MAX {
                    let data = [&block[..], &[after]].concat();
                    let what = format!("{coding:?} {fill} {after:02x}");
                    let got = tolerating(&data, &params, 1);
                    assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0]]), "{what}");
                    let decoded = replaced_to(2, block.len(), End::Rows, 1);
                    assert_eq!(got.decoded, decoded, "{what}");
                    assert_eq!(got.faults, named, "{what}");
                    // The bits after the prefix's one: in the mixed coding
                    // the code's tag, then the byte's.
                    let three = if mixed {
                        0b100 | after >> 6
                    } else {
                        after >> 5
                    };
                    let kind = if three == 0b111 {
                        Uncompressed
                    } else {
                        Extension
                    };
                    let none = read_as(&data, &params);
                    let end = End::Fault(fault(kind, 1, prefix));
                    assert_eq!(none.decoded.end, end, "{what}");
                }
                cases += 1;
            }
        }
        assert_eq!(cases, 2);

        let mixed = Params::new(Coding::Group3Mixed { k: 4 }, 100, Polarity::BlackIs1)
            .with_rows(1)
            .with_end_of_line(true)
            .with_end_of_block(false);
        let alone = Params::new(Coding::Group3, 94, Polarity::BlackIs1)
            .with_rows(1)
            .with_end_of_line(true)
            .with_align(Align::RowStart)
            .with_end_of_block(false);
        let found: [(Params, &[u8], &[Fault]); 2] = [
            (
                mixed,
                &[0x81, 0xe6, 0xa6, 0xa0, 0x03],
                &[
                    fault(ZeroRun, 0, 11),
                    fault(Extension, 0, 30),
                    fault(Replaced, 0, 27),
                ],
            ),
            (
                alone,
                &[0x16, 0xa0, 0x03],
                &[fault(Extension, 0, 14), fault(Replaced, 0, 11)],
            ),
        ];
        for (params, block, named) in found {
            for after in 0..=u8::MAX {
                let data = [block, &[after]].concat();
                let what = format!("{params:?} {data:02x?}");
                let got = tolerating(&data, &params, 1);
                let decoded = replaced_to(1, block.len(), End::Rows, 1);
                assert_eq!(got.decoded, decoded, "{what}");
                assert_eq!(got.faults, named, "{what}");
            }
        }
    }

    /// Where the data ends inside a row the decode ends at `Truncated`,
    /// however many damaged rows are tolerated: no end-of-line code comes
    /// before the data's end. But where it ends among the three bits after
    /// the one-dimensional extension's prefix that follows a code that ends
    /// in zeros, the prefix's one is in the data, and with the code's zeros
    /// it's an end-of-line code on the bits (T.4, Table 4, note 4): the
    /// row's end is found there, and it's replaced, the code its end, its
    /// fault the prefix's `Extension`, named by the row's own bits, as with
    /// bytes after them. In the one-dimensional coding, with the rows
    /// stated: then the data's end, a row short.
    #[test]
    fn a_row_the_data_ends_inside_is_replaced_only_where_its_bits_end_in_a_code() {
        let mut cases = 0;
        for fill in 0..8 {
            let mut stream = Bits::new();
            stream.zeros(fill).code().alone(LINES[0]).code();
            stream.digits("001000");
            let prefix = stream.at();
            stream.digits("000000001");
            // The one within the last three bits of the data, so that the
            // prefix's three bits run past its end.
            if stream.at() % 8 < 6 {
                continue;
            }
            let data = stream.bytes();
            let end = data.len() as u64 * 8;
            let got = tolerating(&data, &stated(Coding::Group3, 3), 1);
            assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0]]), "{fill}");
            assert_eq!(
                got.faults,
                [
                    fault(Extension, 1, prefix),
                    fault(Replaced, 1, prefix - 3),
                    fault(MissingRows, 2, stream.at()),
                ],
                "{fill}"
            );
            let decoded = replaced_to(2, data.len(), End::Data, 1);
            assert_eq!(
                got.decoded,
                Decoded {
                    complete: false,
                    ..decoded
                }
            );
            let none = read_as(&data, &stated(Coding::Group3, 3));
            let truncated = fault(Truncated, 1, end);
            assert_eq!(none.decoded.end, End::Fault(truncated), "{fill}");
            cases += 1;
        }
        assert_eq!(cases, 2);
        // A block of three rows cut at every bit inside its second, the
        // rest of the byte zeros, which may complete the row: read as with
        // none tolerated, no code coming after the cut.
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let (data, at) = block(mixed, &[LINES[0], LINES[1], LINES[3]]);
            let mut truncated = 0;
            for cut in at[1].0 + 1..at[1].1 {
                let data = cut_at(&data, cut);
                let params = stated(coding, 3);
                let got = tolerating(&data, &params, u32::MAX);
                let none = read_as(&data, &params);
                let what = format!("{coding:?} {cut}");
                assert_eq!(got.decoded, none.decoded, "{what}");
                assert_eq!(got.faults, none.faults, "{what}");
                assert_eq!(got.pixels, none.pixels, "{what}");
                let end = fault(Truncated, 1, data.len() as u64 * 8);
                truncated += usize::from(got.decoded.end == End::Fault(end));
            }
            assert!(truncated > 5, "{coding:?}: {truncated}");
        }
    }

    /// Three damaged streams of `FOUR`'s rows, written out as bytes, a code
    /// before each row, four rows stated: the second line codes 24 pixels,
    /// 8, or opens with the one-dimensional extension's prefix and 111, the
    /// entrance to uncompressed mode. Tolerated, each gives four rows, the
    /// second the first's, the third and fourth read from the code after
    /// the second line; the long line's fault is at the bit after its
    /// sixteenth pixel's code, which the next code isn't.
    #[test]
    fn three_damaged_streams_each_give_four_rows_the_second_the_firsts() {
        let cases: [(&str, &[u8], Fault, u64); 3] = [
            (
                "a long line",
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x1b, 0x71, 0xc0, 0xa0, 0x03, 0x50, 0x00, 0x9a, 0x8e,
                    0x68,
                ],
                fault(Overrun, 1, 53),
                59,
            ),
            (
                "a short line",
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x1b, 0x60, 0x03, 0x50, 0x00, 0x9a, 0x8e, 0x68,
                ],
                fault(ShortRow, 1, 43),
                43,
            ),
            (
                "uncompressed",
                &[
                    0x00, 0x1b, 0x73, 0x00, 0x10, 0x0f, 0xe0, 0x03, 0x50, 0x00, 0x9a, 0x8e, 0x68,
                ],
                fault(Uncompressed, 1, 36),
                51,
            ),
        ];
        let params = stated(Coding::Group3, 4);
        let page = [
            FOUR[0], FOUR[1], FOUR[0], FOUR[1], FOUR[4], FOUR[5], FOUR[6], FOUR[7],
        ];
        for (what, data, damage, code) in cases {
            let got = tolerating(data, &params, 1);
            assert_eq!(got.pixels, page, "{what}");
            assert_eq!(got.faults, [damage, fault(Replaced, 1, code)], "{what}");
            let decoded = replaced_to(4, data.len(), End::Rows, 1);
            assert_eq!(got.decoded, decoded, "{what}");
        }
    }

    /// One row a line: under the rule a row is what lies between two codes,
    /// so two rows' codes with no code between them are one line, damaged:
    /// the first row whole at the width, with more before the next code, is
    /// `Overrun` at the bit after its last code and replaced, the second
    /// row with it, and the decode is a row short. With none tolerated both
    /// rows are read, the second said to have no code before it.
    #[test]
    fn two_rows_with_no_code_between_them_are_one_line_replaced() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            let mut stream = Bits::new();
            stream.code();
            tag(&mut stream);
            stream.alone(LINES[0]).code();
            tag(&mut stream);
            stream.alone(LINES[1]);
            let past = stream.at();
            // The next row's tag alone, with no code before it.
            tag(&mut stream);
            stream.alone(LINES[2]);
            let code = stream.at();
            stream.code();
            tag(&mut stream);
            stream.alone(LINES[3]).code();
            tag(&mut stream);
            let last = stream.at();
            let data = stream.bytes();
            let params = stated(coding, 4);
            let what = format!("{coding:?}");
            let got = tolerating(&data, &params, 1);
            assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0], LINES[3]]));
            // White 16, 101010, ends in a zero: the code's zeros begin there.
            assert_eq!(
                got.faults,
                [
                    fault(Overrun, 1, past),
                    fault(Replaced, 1, code - 1),
                    fault(MissingRows, 3, last),
                ],
                "{what}"
            );
            let decoded = replaced_to(3, data.len(), End::Data, 1);
            assert_eq!(
                got.decoded,
                Decoded {
                    complete: false,
                    ..decoded
                },
                "{what}"
            );
            let none = read_as(&data, &params);
            assert_eq!(none.pixels, page_of(&LINES), "{what}");
            assert_eq!(none.faults, [fault(NoEndOfLine, 2, past)], "{what}");
        }
    }

    /// Rows flagged as having end-of-line codes that have none between
    /// them, then the end-of-block pattern, read tolerated as with none:
    /// every row, each but the first said to have no code before it, then
    /// the pattern: no row before the last ends at a code, so what follows
    /// the first is read ahead, is whole rows as far as the pattern's first
    /// code, and they stand. In the mixed coding with rows coded against
    /// the row above among them too, and with the rows stated or not.
    #[test]
    fn rows_flagged_with_codes_that_have_none_before_the_pattern_read_as_with_none() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            for against in [false, true] {
                if against && !mixed {
                    continue;
                }
                let mut stream = Bits::new();
                let mut starts = Vec::new();
                for (i, row) in LINES.iter().enumerate() {
                    starts.push(stream.at());
                    if against && i % 2 == 1 {
                        stream.tag(false).against(LINES[i - 1], row);
                    } else {
                        if mixed {
                            stream.tag(true);
                        }
                        stream.alone(row);
                    }
                }
                for _ in 0..6 {
                    stream.code();
                    if mixed {
                        stream.tag(true);
                    }
                }
                let data = stream.bytes();
                let faults: Vec<Fault> = (1..4)
                    .map(|row| fault(NoEndOfLine, row, starts[row as usize]))
                    .collect();
                for params in [with_codes(coding), with_codes(coding).with_rows(4)] {
                    let what = format!("{params:?} {against}");
                    let none = read_as(&data, &params);
                    assert_eq!(none.pixels, page_of(&LINES), "{what}");
                    assert_eq!(none.faults, faults, "{what}");
                    let end = came_to(4, data.len(), End::EndOfBlock, true);
                    assert_eq!(none.decoded, end, "{what}");
                    for count in [1, 2, u32::MAX] {
                        let got = tolerating(&data, &params, count);
                        assert_eq!(got.pixels, none.pixels, "{what} {count}");
                        assert_eq!(got.faults, none.faults, "{what} {count}");
                        assert_eq!(got.decoded, none.decoded, "{what} {count}");
                    }
                }
            }
        }
        // Four rows of 8 pixels with no code between them, then six codes;
        // and the same rows, four stated and no pattern, then bytes that
        // aren't the block's and hold a code.
        let eight = Params::new(Coding::Group3, 8, Polarity::BlackIs1).with_end_of_line(true);
        let blocks: [(&[u8], Params, usize, End); 2] = [
            (
                &[
                    0x76, 0xe6, 0xa2, 0xbb, 0x79, 0x80, 0x08, 0x00, 0x80, 0x08, 0x00, 0x80, 0x08,
                    0x00, 0x80,
                ],
                eight,
                15,
                End::EndOfBlock,
            ),
            (
                &[0x76, 0xe6, 0xa2, 0xbb, 0x79, 0x87, 0xf8, 0x00, 0x0f, 0xf8],
                eight.with_rows(4).with_end_of_block(false),
                6,
                End::Rows,
            ),
        ];
        for (data, params, read, end) in blocks {
            for count in [0, 1, u32::MAX] {
                let got = tolerating(data, &params, count);
                let what = format!("{end:?} {count}");
                assert_eq!(got.pixels, [0x3c, 0xff, 0x3c, 0x00], "{what}");
                assert_eq!(got.decoded, came_to(4, read, end, true), "{what}");
                let kinds: Vec<FaultKind> = got.faults.iter().map(|f| f.kind).collect();
                assert_eq!(kinds, [NoEndOfLine; 3], "{what}");
            }
        }
    }

    /// A code between rows shows that the data's rows are lines, for the
    /// rows before it too: rows whole at the width with no code between
    /// them, then a code that row data follows, are one line longer than a
    /// row, damaged, `Overrun` after the first's last code, one
    /// replacement; and so are the rows after that code, a row having
    /// ended at one. With none tolerated each row is read.
    #[test]
    fn a_code_between_rows_makes_the_datas_rows_lines() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let mut stream = Bits::new();
            let mut starts = Vec::new();
            let mut codes = Vec::new();
            // A code before every third row alone, and one after the last.
            for i in 0..6 {
                if i % 3 == 0 {
                    codes.push(stream.at());
                    stream.code();
                }
                starts.push(stream.at());
                if mixed {
                    stream.tag(true);
                }
                stream.alone(LINES[i % 4]);
            }
            let code = stream.at();
            stream.code();
            if mixed {
                stream.tag(true);
            }
            let data = stream.bytes();
            let params = with_codes(coding).with_end_of_block(false);
            let what = format!("{coding:?}");
            let missing = |row: usize| fault(NoEndOfLine, row as u32, starts[row]);
            let none = read_as(&data, &params);
            let page: Vec<&str> = (0..6).map(|i| LINES[i % 4]).collect();
            assert_eq!(none.pixels, page_of(&page), "{what}");
            assert_eq!(
                none.faults,
                [missing(1), missing(2), missing(4), missing(5)],
                "{what}"
            );
            for count in [2, u32::MAX] {
                let got = tolerating(&data, &params, count);
                assert_eq!(got.pixels, page_of(&[WHITE, WHITE]), "{what}");
                // A row's codes end where the next row's tag or codes
                // begin; the code after the third row is found after the
                // rows read ahead, at their end, and the last on the bits,
                // the sixth row ending in white 3, 1000, whose three zeros
                // are its first.
                assert_eq!(
                    got.faults,
                    [
                        fault(Overrun, 0, starts[1]),
                        fault(Replaced, 0, codes[1]),
                        fault(Overrun, 1, starts[4]),
                        fault(Replaced, 1, code - 3)
                    ],
                    "{what}"
                );
                assert_eq!(got.decoded, replaced_to(2, data.len(), End::Data, 2));
            }
        }
    }

    /// What follows the code after rows with no code between them says
    /// whether they're lines. Five codes one after another and then a row:
    /// no pattern, and row data after them, so the first is a line's end
    /// and the rows before it one line, replaced. Six: the end-of-block
    /// pattern, which ends the data, and the rows stand. And in the mixed
    /// coding a code tagged 0 has a row coded against the row above after
    /// it, so it's a line's end.
    #[test]
    fn the_code_after_rows_is_a_lines_end_where_row_data_follows_it() {
        let params = with_codes(Coding::Group3);
        for codes in [5, 6] {
            let mut stream = Bits::new();
            stream.alone(LINES[0]);
            let first = stream.at();
            stream.alone(LINES[1]);
            let code = stream.at();
            for _ in 0..codes {
                stream.code();
            }
            stream.alone(LINES[3]).code();
            let data = stream.bytes();
            let got = tolerating(&data, &params, 1);
            if codes == 5 {
                assert_eq!(got.pixels, page_of(&[WHITE, LINES[3]]));
                // White 3 ends the second row, 1000: the code's first zeros.
                assert_eq!(
                    got.faults[..3],
                    [
                        fault(Overrun, 0, first),
                        fault(Replaced, 0, code),
                        fault(RepeatedEndOfLine { codes: 5 }, 1, code)
                    ]
                );
                assert_eq!(got.decoded.replaced, 1);
            } else {
                assert_eq!(got.pixels, page_of(&LINES[..2]));
                assert_eq!(got.faults, [fault(NoEndOfLine, 1, first)]);
                let read = bytes_of(code + 6 * 12);
                assert_eq!(got.decoded, came_to(2, read, End::EndOfBlock, true));
            }
        }

        let mut stream = Bits::new();
        stream.tag(true).alone(LINES[0]);
        let first = stream.at();
        stream.tag(true).alone(LINES[2]);
        let code = stream.at();
        stream.code().tag(false).against(WHITE, LINES[1]);
        stream.code().tag(true);
        let data = stream.bytes();
        let params = with_codes(Coding::Group3Mixed { k: 4 }).with_end_of_block(false);
        let got = tolerating(&data, &params, 1);
        assert_eq!(got.pixels, page_of(&[WHITE, LINES[1]]));
        // White 16 ends the second row, 101010: its zero the code's first.
        assert_eq!(
            got.faults,
            [fault(Overrun, 0, first), fault(Replaced, 0, code)]
        );
        assert_eq!(got.decoded, replaced_to(2, data.len(), End::Data, 1));
    }

    /// Rows with no code between them and then bits that are no row,
    /// before any row has ended at a code. Where the code after those bits
    /// ends the data, nothing shows the rows to be lines: a row that a
    /// whole row follows stands, as with none tolerated, and the last of
    /// them is damaged with the bits, `Overrun` after its last code, one
    /// replacement. Where row data follows that code, it's a line's end
    /// between rows, and the rows and the bits before it are one line, one
    /// replacement. And a line longer than its row that is the data's
    /// first is one replacement, as a later one is.
    #[test]
    fn rows_and_then_damage_stand_or_are_one_line_by_what_follows_the_code_after_them() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            // A code, three rows, bits that are no row, a code; then
            // nothing, or a row and its code.
            let mut stream = Bits::new();
            stream.code();
            tag(&mut stream);
            stream.alone(LINES[0]);
            let first = stream.at();
            tag(&mut stream);
            stream.alone(LINES[1]);
            let past = stream.at();
            tag(&mut stream);
            stream.alone(LINES[2]);
            let second = stream.at();
            tag(&mut stream);
            let junk = stream.at();
            stream.digits("0000000001");
            let code = stream.at();
            stream.code();
            tag(&mut stream);
            let ended = stream.clone();
            stream.alone(LINES[3]).code();
            tag(&mut stream);
            let what = format!("{coding:?}");
            let params = with_codes(coding).with_end_of_block(false);
            let stop = fault(Code, 3, junk);
            let before = [
                fault(NoEndOfLine, 1, first),
                fault(NoEndOfLine, 2, past),
                fault(NoEndOfLine, 3, second),
            ];

            // The code after the bits ends the data.
            let data = ended.bytes();
            let none = read_as(&data, &params);
            assert_eq!(none.pixels, page_of(&LINES[..3]), "{what}");
            assert_eq!(none.faults, [before[0], before[1], before[2], stop]);
            assert_eq!(none.decoded.end, End::Fault(stop), "{what}");
            for count in [1, u32::MAX] {
                let got = tolerating(&data, &params, count);
                assert_eq!(
                    got.pixels,
                    page_of(&[LINES[0], LINES[1], LINES[1]]),
                    "{what}"
                );
                assert_eq!(
                    got.faults,
                    [
                        before[0],
                        before[1],
                        fault(Overrun, 2, second),
                        fault(Replaced, 2, code)
                    ],
                    "{what}"
                );
                assert_eq!(got.decoded, replaced_to(3, data.len(), End::Data, 1));
            }
            // Three rows stated: the last is never looked past.
            let got = tolerating(&data, &stated(coding, 3), 1);
            assert_eq!(got.pixels, page_of(&LINES[..3]), "{what}");
            assert_eq!(got.faults, [before[0], before[1]], "{what}");
            assert_eq!(got.decoded, came_to(3, bytes_of(second), End::Rows, true));

            // A row follows the code after the bits: the rows are lines.
            let data = stream.bytes();
            let got = tolerating(&data, &params, 1);
            assert_eq!(got.pixels, page_of(&[WHITE, LINES[3]]), "{what}");
            assert_eq!(
                got.faults,
                [fault(Overrun, 0, first), fault(Replaced, 0, code)],
                "{what}"
            );
            assert_eq!(got.decoded, replaced_to(2, data.len(), End::Data, 1));

            // The first line longer than its row, by black 8; then a line
            // the same.
            let long = "....####...##...+000101";
            let (data, at) = block(mixed, &[long, long, LINES[3]]);
            let got = tolerating(&data, &params, u32::MAX);
            assert_eq!(got.pixels, page_of(&[WHITE, WHITE, LINES[3]]), "{what}");
            assert_eq!(
                got.faults,
                [
                    fault(Overrun, 0, at[0].1 - 6),
                    fault(Replaced, 0, at[0].1),
                    fault(Overrun, 1, at[1].1 - 6),
                    fault(Replaced, 1, at[1].1)
                ],
                "{what}"
            );
            assert_eq!(got.decoded, replaced_to(3, data.len(), End::Data, 2));
        }
    }

    /// A line's bits can read as a row whole at the width that takes the
    /// first zero of the code after it for its last code word's (T.4, Table
    /// 4, note 4): ten zeros and a one are next, which begin no row. The
    /// line is damaged, and its end is found on the bits from the row's
    /// first, at that code: `Replaced` a bit before the `Overrun`, and the
    /// rows after it read from there. With none tolerated the row stands
    /// and the ten zeros end the decode.
    #[test]
    fn a_row_that_takes_a_zero_of_its_lines_code_is_damaged_and_ends_at_that_code() {
        let mut stream = Bits::new();
        stream.code().alone(LINES[0]).code();
        // White 16 is 101010: its last zero is the code's first.
        let first = stream.at();
        stream.digits("10101").code().alone(LINES[3]).code();
        let data = stream.bytes();
        let params = stated(Coding::Group3, 3);
        let got = tolerating(&data, &params, 1);
        assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0], LINES[3]]));
        assert_eq!(
            got.faults,
            [fault(Overrun, 1, first + 6), fault(Replaced, 1, first + 5)]
        );
        assert_eq!(got.decoded, replaced_to(3, data.len(), End::Rows, 1));
        let none = read_as(&data, &params);
        assert_eq!(none.pixels, page_of(&[LINES[0], WHITE]));
        assert_eq!(none.decoded.end, End::Fault(fault(Code, 2, first + 6)));

        // The same where it's the data's first line, no row having ended at
        // a code: what follows the row is no row.
        let mut stream = Bits::new();
        stream.code();
        let first = stream.at();
        stream.digits("10101").code().alone(LINES[3]).code();
        let data = stream.bytes();
        let got = tolerating(&data, &stated(Coding::Group3, 2), 1);
        assert_eq!(got.pixels, page_of(&[WHITE, LINES[3]]));
        assert_eq!(
            got.faults,
            [fault(Overrun, 0, first + 6), fault(Replaced, 0, first + 5)]
        );
        assert_eq!(got.decoded, replaced_to(2, data.len(), End::Rows, 1));
    }

    /// Rows on a byte with no code between them, codes promised: a row's
    /// last zeros, the pad and the next row's first zeros can be eleven or
    /// more and then a one, a code on the bits from the row's first, though
    /// fewer than eleven follow the row's end. The rows after it read ahead
    /// run through that code, whole, so it ends no line: every row stands,
    /// as with none tolerated. And where bits that are no row follow them,
    /// then a code that ends the data, the rows before the last stand, and
    /// the last is damaged with those bits, its end that code.
    #[test]
    fn zeros_across_two_whole_rows_on_a_byte_end_no_line() {
        // White 0, black 4, white 12 (001000): 17 bits, so a pad of 7.
        // White 12, black 4: two zeros open it. Three, seven and two.
        let rows = ["####............", "............####"];
        let params = stated(Coding::Group3, 6).with_align(Align::RowStart);
        let mut stream = Bits::new();
        let mut starts = Vec::new();
        for i in 0..6 {
            starts.push(stream.at());
            stream.alone(rows[i % 2]).pad();
        }
        let data = stream.bytes();
        // The first code on the bits from the first row's first: twelve
        // zeros from bit 14, the last eleven of them and the one found.
        let bits: String = (data.iter().map(|byte| format!("{byte:08b}"))).collect();
        assert_eq!(bits.find(&format!("{}1", "0".repeat(11))), Some(15));
        let page: Vec<&str> = (0..6).map(|i| rows[i % 2]).collect();
        let faults: Vec<Fault> = (1..6)
            .map(|row| fault(NoEndOfLine, row, starts[row as usize]))
            .collect();
        let none = read_as(&data, &params);
        assert_eq!(none.pixels, page_of(&page));
        assert_eq!(none.faults, faults);
        for count in [1, u32::MAX] {
            let got = tolerating(&data, &params, count);
            assert_eq!(got.pixels, none.pixels, "{count}");
            assert_eq!(got.faults, none.faults, "{count}");
            assert_eq!(got.decoded, none.decoded, "{count}");
        }

        // A code that ends on a byte, three rows, bits that are no row
        // (white 7, black 2, and white 8, past the width), a code.
        let mut stream = Bits::new();
        stream.zeros(4).code();
        let first = stream.at();
        stream.alone(rows[0]);
        let past = stream.at();
        stream.pad().alone(rows[1]).pad().alone(rows[0]).pad();
        stream.digits("11111110011");
        let code = stream.at();
        stream.code();
        let data = stream.bytes();
        let bits: String = (data.iter().map(|byte| format!("{byte:08b}"))).collect();
        let on_the_bits = bits[first as usize..].find(&format!("{}1", "0".repeat(11)));
        assert_eq!(on_the_bits, Some(15), "a code across the first two rows");
        let params = with_codes(Coding::Group3)
            .with_end_of_block(false)
            .with_align(Align::RowStart);
        let got = tolerating(&data, &params, 1);
        assert_eq!(got.pixels, page_of(&[rows[0], rows[1], rows[1]]));
        let kinds: Vec<(FaultKind, u32)> = got.faults.iter().map(|f| (f.kind, f.row)).collect();
        assert_eq!(
            kinds,
            [
                (NoEndOfLine, 1),
                (NoEndOfLine, 2),
                (Overrun, 2),
                (Replaced, 2)
            ]
        );
        // After the row above's pad.
        assert_eq!(got.faults[0].bit, past.next_multiple_of(8));
        assert_eq!(got.faults[3], fault(Replaced, 2, code));
        assert_eq!(got.decoded, replaced_to(3, data.len(), End::Data, 1));
    }

    /// The output cap and rows read ahead: no row is read ahead that the
    /// cap leaves no room for. So a row whole at the width that is the last
    /// the cap has room for stands, what follows it unread, and the cap
    /// ends the decode, as with none tolerated; with room for more, what
    /// follows it is read, is no row, and the row is damaged with it.
    #[test]
    fn the_output_cap_ends_rows_read_ahead_where_it_would_with_none() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            // White 7 and black 2, then white 8 or more, past the width.
            let lines = ["....####...##...+11111110011", LINES[3]];
            let (data, at) = block(mixed, &lines);
            let params = with_codes(coding).with_end_of_block(false);
            // Room for one row.
            let limits = Limits::DEFAULT.with_output(2);
            let options = Options::new(limits).with_damaged_rows(u32::MAX);
            let got = promises(&data, &params, &options, &[0x00, 0x10]);
            let none = promises(&data, &params, &Options::new(limits), &[0x00, 0x10]);
            assert_eq!(got.pixels, page_of(&LINES[1..2]), "{coding:?}");
            // The row's codes' end, eleven bits before its line's.
            let end = came_to(1, bytes_of(at[0].1 - 11), End::Cap(Cap::Output), false);
            assert_eq!(got.decoded, end, "{coding:?}");
            assert_eq!(got.decoded, none.decoded, "{coding:?}");
            assert_eq!(got.faults, none.faults, "{coding:?}");
            // With room for all, the line is damaged whole.
            let got = tolerating(&data, &params, u32::MAX);
            assert_eq!(got.pixels, page_of(&[WHITE, LINES[3]]), "{coding:?}");
            assert_eq!(got.decoded.replaced, 1, "{coding:?}");
        }
    }

    /// A row with more changes than the working cap allows, among rows read
    /// ahead: the rows before it stand, and the cap ends the decode at it,
    /// as with none tolerated.
    #[test]
    fn the_working_cap_ends_a_line_of_rows_where_it_would_with_none() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            let mut stream = Bits::new();
            stream.code();
            tag(&mut stream);
            stream.alone(LINES[0]);
            tag(&mut stream);
            stream.alone(LINES[1]);
            tag(&mut stream);
            // Seven changes.
            stream.alone("#.#.#.#.........").code();
            tag(&mut stream);
            let data = stream.bytes();
            let params = stated(coding, 3);
            // Four changes a line.
            let limits = Limits::DEFAULT.with_working(32);
            let options = Options::new(limits).with_damaged_rows(u32::MAX);
            let got = promises(&data, &params, &options, &[0x00, 0x10]);
            let none = promises(&data, &params, &Options::new(limits), &[0x00, 0x10]);
            assert_eq!(got.pixels, page_of(&LINES[..2]), "{coding:?}");
            assert_eq!(got.decoded.end, End::Cap(Cap::Working), "{coding:?}");
            assert_eq!(got.decoded, none.decoded, "{coding:?}");
            assert_eq!(got.faults, none.faults, "{coding:?}");
        }
    }

    /// Bytes after a block, under the rule. A look for a row's end doesn't
    /// know where the block ends: where the block's own bytes hold no
    /// end-of-line code after a row whose end is looked for, a code in the
    /// bytes that follow is taken for it. So a damaged row with no code
    /// after it in the block, which ends the decode of the block alone, is
    /// replaced, and the decode goes on into those bytes; and so is a row
    /// whole at the width with no code after it, in data that has shown a
    /// code between rows, with the rows after it in the block. Where the
    /// data has shown none and its rows are whole as far as the last
    /// stated, bytes after change nothing, as with none tolerated.
    #[test]
    fn bytes_after_a_block_are_read_where_a_rows_end_is_looked_for() {
        let eight = Params::new(Coding::Group3, 8, Polarity::BlackIs1)
            .with_end_of_line(true)
            .with_end_of_block(false);
        let options = Options::DEFAULT.with_damaged_rows(1);
        let read = |data: &[u8], params: &Params| every_call(data, params, &options);

        // A code, a row, no code, the last row: no code between rows.
        let block = [0x00, 0x17, 0x6f, 0x30];
        let after = [0x00, 0x19, 0xcc];
        let params = eight.with_rows(2);
        let alone = read(&block, &params);
        assert_eq!(alone.pixels, [0x3c, 0x00]);
        assert_eq!(alone.faults, [fault(NoEndOfLine, 1, 23)]);
        assert_eq!(alone.decoded, came_to(2, 4, End::Rows, true));
        let on = read(&[&block[..], &after].concat(), &params);
        assert_eq!(on.pixels, alone.pixels);
        assert_eq!(on.faults, alone.faults);
        // The code in the bytes after, taken for the last row's own.
        assert_eq!(on.decoded, came_to(2, 6, End::Rows, true));

        // A code, a row, a code, ten zeros and a one, and no code after.
        let block = [0x00, 0x17, 0x6e, 0x00, 0x20, 0x04, 0xff];
        let after = [0x00, 0x19, 0x80, 0x01];
        let params = eight.with_rows(3);
        let alone = read(&block, &params);
        let code = fault(Code, 1, 35);
        assert_eq!(alone.pixels, [0x3c]);
        assert_eq!(alone.faults, [code]);
        assert_eq!(alone.decoded.end, End::Fault(code));
        assert!(!alone.decoded.ended());
        let on = read(&[&block[..], &after].concat(), &params);
        assert_eq!(on.pixels, [0x3c, 0x3c, 0x00]);
        assert_eq!(on.faults[..2], [code, fault(Replaced, 1, 56)]);
        assert_eq!(on.decoded, replaced_to(3, 11, End::Rows, 1));

        // A code, a white row, a code, a row, no code, the last row: the
        // second row follows one ended by a code and has none after it.
        let mut stream = Bits::new();
        stream.code().alone("........").code().alone("..####..");
        let past = stream.at();
        stream.alone("..####..");
        let block = stream.bytes();
        let mut stream = Bits::new();
        stream.code().alone("..####..").alone("..####..");
        let after = stream.bytes();
        let alone = read(&block, &params);
        assert_eq!(alone.pixels, [0x00, 0x3c, 0x3c]);
        assert_eq!(alone.faults, [fault(NoEndOfLine, 2, past)]);
        assert_eq!(alone.decoded, came_to(3, block.len(), End::Rows, true));
        let on = read(&[&block[..], &after[..]].concat(), &params);
        assert_eq!(on.pixels, [0x00, 0x00, 0x3c]);
        let kinds: Vec<FaultKind> = on.faults.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [Overrun, Replaced]);
        assert_eq!(on.faults[0], fault(Overrun, 1, past));
        assert_eq!(on.decoded.replaced, 1);
        assert!(on.decoded.ended() && on.decoded.read > block.len());
    }

    /// After a replaced last row stated, the code its end was found at is
    /// read already, whatever fill it has: where the pattern is promised
    /// it's the pattern's first code, and what's said of a pattern not
    /// there is said after it, the data's end where that's next; where no
    /// pattern is promised it's the last row's own code, its tag taken in
    /// the mixed coding.
    #[test]
    fn after_a_replaced_last_row_the_code_that_ended_it_is_read_already() {
        // A run past the width, then 38 zeros and a one, the data's end.
        let data = [0x40, 0x00, 0x00, 0x00, 0x00, 0x40];
        let params = Params::new(Coding::Group3, 8, Polarity::BlackIs1)
            .with_rows(1)
            .with_end_of_line(true)
            .with_align(Align::RowStart);
        let got = tolerating(&data, &params, 1);
        assert_eq!(got.pixels, [0x00]);
        assert_eq!(
            got.faults,
            [
                fault(Overrun, 0, 0),
                fault(Replaced, 0, 2),
                fault(NoEndOfBlock, 1, 42),
            ]
        );
        assert_eq!(got.decoded, replaced_to(1, 6, End::Rows, 1));

        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            // A code, a row, a code, ten zeros and a one, 25 zeros of fill,
            // then codes: six, the pattern; or one, the last row's own.
            for (codes, promised) in [(6, true), (1, false)] {
                let mut stream = Bits::new();
                stream.code();
                tag(&mut stream);
                stream.alone(LINES[0]).code();
                tag(&mut stream);
                let first = stream.at();
                stream.digits("0000000001");
                let code = stream.at();
                stream.zeros(25);
                for _ in 0..codes {
                    stream.code();
                    tag(&mut stream);
                }
                let data = stream.bytes();
                let params = with_codes(coding).with_rows(2).with_end_of_block(promised);
                let what = format!("{coding:?} {promised}");
                let got = tolerating(&data, &params, 1);
                assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0]]), "{what}");
                assert_eq!(
                    got.faults,
                    [fault(Code, 1, first), fault(Replaced, 1, code)],
                    "{what}"
                );
                let end = if promised { End::EndOfBlock } else { End::Rows };
                assert_eq!(got.decoded, replaced_to(2, data.len(), end, 1), "{what}");
            }
        }
    }

    /// A line with no data, two end-of-line codes one after another, is no
    /// row under the rule either: two to five codes are codes that repeat,
    /// said, and end nothing, so the rows after them are a row up on where
    /// a line a row would put them, and the rows stated come short. A line
    /// of bits that are no row in the same place is a row, replaced. In
    /// the mixed coding a tag of 0 ends a run of codes, so there the first
    /// code's tag says which: after a tag of 1 the line is no row, and
    /// after a tag of 0 it's an empty row coded against the row above,
    /// damaged and replaced.
    #[test]
    fn a_line_with_no_data_is_no_row_under_the_rule() {
        // In the one-dimensional coding: a code before each row.
        let line = |second: &str| {
            let mut stream = Bits::new();
            stream.code().alone(LINES[0]).code();
            let at = stream.at();
            stream.digits(second).code().alone(LINES[0]).code();
            stream.alone(WHITE);
            (stream.bytes(), at, stream.at())
        };
        let params = stated(Coding::Group3, 4);
        let (data, at, _) = line("0000000001");
        let got = tolerating(&data, &params, 5);
        let page = page_of(&[LINES[0], LINES[0], LINES[0], WHITE]);
        assert_eq!(got.pixels, page);
        assert_eq!(
            got.faults,
            [fault(Code, 1, at), fault(Replaced, 1, at + 10)]
        );
        assert_eq!(got.decoded, replaced_to(4, data.len(), End::Rows, 1));
        let (data, at, end) = line("");
        let got = tolerating(&data, &params, 5);
        assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0], WHITE]));
        let repeated = RepeatedEndOfLine { codes: 2 };
        assert_eq!(
            got.faults,
            [fault(repeated, 1, at - 12), fault(MissingRows, 3, end)]
        );
        assert_eq!(got.decoded, came_to(3, data.len(), End::Data, false));

        // In the mixed coding, the first code's tag a 1 and a 0.
        let params = stated(Coding::Group3Mixed { k: 4 }, 4);
        for tag in [true, false] {
            let mut stream = Bits::new();
            stream.code().tag(true).alone(LINES[0]);
            let first = stream.at();
            stream.code().tag(tag);
            let empty = stream.at();
            stream.code().tag(true).alone(LINES[0]);
            stream.code().tag(true).alone(WHITE);
            let end = stream.at();
            let data = stream.bytes();
            let got = tolerating(&data, &params, 5);
            if tag {
                assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0], WHITE]));
                assert_eq!(
                    got.faults,
                    [fault(repeated, 1, first), fault(MissingRows, 3, end)]
                );
                assert_eq!(got.decoded, came_to(3, data.len(), End::Data, false));
            } else {
                assert_eq!(got.pixels, page);
                assert_eq!(
                    got.faults,
                    [fault(ShortRow, 1, empty), fault(Replaced, 1, empty)]
                );
                assert_eq!(got.decoded, replaced_to(4, data.len(), End::Rows, 1));
            }
        }
    }

    /// The last row stated is never looked past: whole at the width with
    /// more before the code after it, it stands, as with none tolerated.
    #[test]
    fn a_long_last_row_stated_stands() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let (data, at) = block(mixed, &[LINES[0], "....####...##...+000101"]);
            let params = stated(coding, 2);
            let got = tolerating(&data, &params, u32::MAX);
            let none = read_as(&data, &params);
            assert_eq!(got.pixels, page_of(&LINES[..2]), "{coding:?}");
            assert_eq!(got.faults, [], "{coding:?}");
            // Its codes' end, then black 8: nothing after it read.
            let end = at[1].1 - 6;
            assert_eq!(got.decoded, came_to(2, bytes_of(end), End::Rows, true));
            assert_eq!(none.decoded, got.decoded, "{coding:?}");
        }
    }

    /// A row whole at the width with more after it and no end-of-line code
    /// before the data's end stands, as with none tolerated: the look for
    /// its line's end reads to the data's end, finds none, and the rows
    /// after it read as with none, each said to have no code before it.
    #[test]
    fn a_long_row_with_no_code_after_it_stands() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let mut stream = Bits::new();
            stream.code();
            if mixed {
                stream.tag(true);
            }
            stream.alone(LINES[0]).code();
            if mixed {
                stream.tag(true);
            }
            // The row, then black 8 and white 8, which the next row reads.
            stream.alone(LINES[1]).digits("000101").digits("10011");
            let data = stream.bytes();
            for params in [
                stated(coding, 3),
                with_codes(coding).with_end_of_block(false),
            ] {
                let what = format!("{params:?}");
                let got = tolerating(&data, &params, u32::MAX);
                let none = read_as(&data, &params);
                assert_eq!(got.decoded, none.decoded, "{what}");
                assert_eq!(got.faults, none.faults, "{what}");
                assert_eq!(got.pixels, none.pixels, "{what}");
                assert_eq!(got.pixels[..4], page_of(&LINES[..2]), "{what}");
            }
        }
    }

    /// Rows with no end-of-line code at all, though codes are promised, read
    /// tolerated as with none: every row, each but the first said to have
    /// no code before it. The look for a code after the first, whole at
    /// the width, reads the data to its end once, and no look is made
    /// again: the work tolerated is the work with none and no more than a
    /// turn for each bit beside it.
    #[test]
    fn rows_flagged_with_codes_that_have_none_read_as_with_none_looked_through_once() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let mut stream = Bits::new();
            for i in 0..2000 {
                if mixed {
                    stream.tag(true);
                }
                stream.alone(LINES[i % 4]);
            }
            let data = stream.bytes();
            let params = stated(coding, 2000);
            let got = tolerating(&data, &params, u32::MAX);
            let none = read_as(&data, &params);
            assert_eq!(got.decoded, none.decoded, "{coding:?}");
            assert_eq!(got.faults, none.faults, "{coding:?}");
            assert_eq!(got.pixels, none.pixels, "{coding:?}");
            assert_eq!(got.decoded.rows, 2000);
            assert_eq!(got.faults.len(), 1999);
            let steps = |count| {
                let options = Options::DEFAULT.with_damaged_rows(count);
                let mut decoder = Decoder::new(&data, &params, &options).unwrap();
                while decoder.next_row().is_some() {}
                (decoder.steps(), decoder.found_no_code_ahead())
            };
            let (with, looked) = steps(u32::MAX);
            let (without, _) = steps(0);
            assert!(looked, "{coding:?}");
            assert!(with > without, "{coding:?}: no look made");
            assert!(
                with <= without + data.len() as u64 * 8,
                "{coding:?}: {with} turns tolerated, {without} with none"
            );
        }
    }

    /// A row whole at the width with more before the next code, once the
    /// count is used up, ends the decode at its `Overrun`, the row not
    /// given.
    #[test]
    fn a_long_row_past_the_count_ends_the_decode_at_its_overrun() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [LINES[0], NO_CODE, "....####...##...+000101", LINES[3]];
            let (data, at) = block(mixed, &lines);
            let got = tolerating(&data, &stated(coding, 4), 1);
            let overrun = fault(Overrun, 2, at[2].1 - 6);
            assert_eq!(got.pixels, page_of(&[LINES[0], LINES[0]]));
            assert_eq!(
                got.faults,
                [
                    fault(Code, 1, at[1].0),
                    fault(Replaced, 1, at[1].1),
                    overrun
                ]
            );
            let decoded = replaced_to(2, bytes_of(overrun.bit), End::Fault(overrun), 1);
            assert_eq!(got.decoded, decoded, "{coding:?}");
            // With two, it's replaced too.
            let got = tolerating(&data, &stated(coding, 4), 2);
            let page = page_of(&[LINES[0], LINES[0], WHITE, LINES[3]]);
            assert_eq!(got.pixels, page, "{coding:?}");
        }
    }

    /// Rows on a byte before their codes, the pad first or the code ending
    /// on the byte, are whole under the rule: the pad and the fill are the
    /// zeros before a code, the pad skipped first where its bits aren't
    /// zeros. Each reads tolerated as with none.
    #[test]
    fn rows_on_a_byte_before_their_codes_are_whole_under_the_rule() {
        for (coding, tags) in codings() {
            for layout in [Layout::PadFirst, Layout::CodeToByte] {
                let framing = Framing {
                    before: true,
                    tags: tags.clone(),
                    layout,
                    ..Framing::bare()
                };
                let data = framed(&ROWS, &framing);
                let params = stated(coding, 3).with_align(Align::RowStart);
                let got = tolerating(&data, &params, u32::MAX);
                let what = format!("{coding:?} {layout:?}");
                assert_eq!(got.pixels, PAGE, "{what}");
                assert_eq!(got.faults, [], "{what}");
                assert_eq!(got.decoded, came_to(3, data.len(), End::Rows, true));
            }
            // A pad of ones before a code on the byte.
            let mixed = coding != Coding::Group3;
            let mut stream = Bits::new();
            stream.code();
            if mixed {
                stream.tag(true);
            }
            stream.alone(ROWS[1]);
            let pad = stream.at();
            stream
                .digits(&"1".repeat((8 - pad % 8) as usize % 8))
                .code();
            if mixed {
                stream.tag(true);
            }
            stream.alone(ROWS[2]);
            let data = stream.bytes();
            let params = stated(coding, 2).with_align(Align::RowStart);
            let got = tolerating(&data, &params, u32::MAX);
            assert_eq!(got.pixels, PAGE[2..], "{coding:?}");
            assert_eq!(got.faults, [fault(Fill, 1, pad)], "{coding:?}");
            assert_eq!(got.decoded.replaced, 0, "{coding:?}");
        }
    }

    /// The look after a row whole at the width takes nothing: the bits read
    /// after each row are those read with none tolerated, the row's last
    /// code's end.
    #[test]
    fn the_look_after_a_row_takes_nothing() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [LINES[0], LINES[1], "....####...##...+000101", LINES[3]];
            let (data, _) = block(mixed, &lines);
            let params = stated(coding, 3);
            let read = |count| {
                let options = Options::DEFAULT.with_damaged_rows(count);
                let mut decoder = Decoder::new(&data, &params, &options).unwrap();
                let mut read = Vec::new();
                while decoder.next_row().is_some() {
                    read.push(decoder.bits_read());
                }
                read
            };
            let none = read(0);
            assert_eq!(none.len(), 3, "{coding:?}");
            assert_eq!(read(u32::MAX)[..2], none[..2], "{coding:?}");
        }
    }

    /// In the mixed coding a row coded against the row above, after a
    /// replacement, is read against the replacement, the row above it in
    /// the image.
    #[test]
    fn a_row_coded_against_a_replacement_is_read_against_it() {
        let mut stream = Bits::new();
        stream.code().tag(true).alone(LINES[0]);
        stream.code().tag(true).digits("0000000001");
        let code = stream.at();
        stream.code().tag(false).against(LINES[0], LINES[1]);
        stream.code().tag(false).against(LINES[1], LINES[3]);
        stream.code().tag(true);
        let data = stream.bytes();
        let params = stated(Coding::Group3Mixed { k: 4 }, 4);
        let got = tolerating(&data, &params, 1);
        assert_eq!(
            got.pixels,
            page_of(&[LINES[0], LINES[0], LINES[1], LINES[3]])
        );
        assert_eq!(got.faults[1], fault(Replaced, 1, code));
        assert_eq!(got.decoded, replaced_to(4, data.len(), End::Rows, 1));
    }

    /// A damaged last row before the return to control is replaced, and the
    /// six codes from the one that ends it are the pattern, read: the
    /// decode complete at it, with the rows stated or none.
    #[test]
    fn a_damaged_last_row_is_replaced_before_the_pattern() {
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let tag = |stream: &mut Bits| {
                if mixed {
                    stream.tag(true);
                }
            };
            let mut stream = Bits::new();
            for row in &LINES[..2] {
                stream.code();
                tag(&mut stream);
                stream.alone(row);
            }
            stream.code();
            tag(&mut stream);
            let first = stream.at();
            stream.digits("0000000001");
            let code = stream.at();
            for _ in 0..6 {
                stream.code();
                tag(&mut stream);
            }
            let data = stream.bytes();
            let page = page_of(&[LINES[0], LINES[1], LINES[1]]);
            for params in [with_codes(coding).with_rows(3), with_codes(coding)] {
                let what = format!("{params:?}");
                let got = tolerating(&data, &params, 1);
                assert_eq!(got.pixels, page, "{what}");
                let faults = [fault(Code, 2, first), fault(Replaced, 2, code)];
                assert_eq!(got.faults, faults, "{what}");
                let decoded = replaced_to(3, data.len(), End::EndOfBlock, 1);
                assert_eq!(got.decoded, decoded, "{what}");
            }
        }
    }

    /// The rows are the same whatever the sink, replacements among them:
    /// the rule changes rows, so it's no work for faults alone. A sink of
    /// the first fault, which wants none after it, is given the damaged
    /// row's; `decode` gives the rows, replacements and all, as unclean.
    #[test]
    fn rows_are_replaced_whatever_the_sink() {
        let lines = [LINES[1], NO_CODE, NO_CODE, LINES[3]];
        let (data, at) = block(false, &lines);
        let params = stated(Coding::Group3, 4);
        let options = Options::DEFAULT.with_damaged_rows(2);
        let page = page_of(&[LINES[1], LINES[1], WHITE, LINES[3]]);
        let mut quiet = Vec::new();
        let decoded = decode_into(&data, &params, &options, &mut quiet).unwrap();
        assert_eq!((quiet.as_slice(), decoded.replaced), (&page[..], 2));
        let mut first = None;
        let mut rows = Vec::new();
        let got = crate::decode_into_with(&data, &params, &options, &mut rows, &mut first);
        assert_eq!((got, rows), (Ok(decoded), page.clone()));
        assert_eq!(first, Some(fault(Code, 1, at[1].0)));
        match crate::decode(&data, &params, &options) {
            Err(crate::Error::Unclean {
                pixels,
                decoded: unclean,
                fault,
            }) => {
                assert_eq!((pixels, unclean), (page, decoded));
                assert_eq!(fault, first);
            }
            other => panic!("{other:?}"),
        }
    }

    /// A `Decoder` marks each row it replaces, prints the mark, and counts
    /// them in its `Decoded`; its bits read are, after a row, its last
    /// code's end, and after a replacement, the end of the end-of-line code
    /// that ends it.
    #[test]
    fn a_replaced_row_is_marked_and_counted() {
        let lines = [LINES[1], NO_CODE, NO_CODE, NO_CODE, LINES[3], NO_CODE];
        let (data, at) = block(false, &lines);
        let options = Options::DEFAULT.with_damaged_rows(4);
        let mut decoder = Decoder::new(&data, &stated(Coding::Group3, 6), &options).unwrap();
        let mut marks = Vec::new();
        let mut read = Vec::new();
        while let Some(row) = decoder.next_row() {
            marks.push(row.is_replacement());
            let debug = format!("{row:?}");
            assert!(debug.ends_with(&format!("replacement: {} }}", row.is_replacement())));
            read.push(decoder.bits_read());
        }
        assert_eq!(marks, [false, true, true, true, false, true]);
        let ends: Vec<u64> = (marks.iter().zip(&at))
            .map(|(&replaced, &(_, code))| code + if replaced { 12 } else { 0 })
            .collect();
        assert_eq!(read, ends);
        let decoded = decoder.finish();
        assert_eq!((decoded.replaced, decoded.max_consecutive_replaced), (4, 3));
    }

    /// `Reading::Tiff` on TIFF Compression 2 (`Coding::Group3`,
    /// `!end_of_line`, `Align::RowStart`): ignores non-zero row-end pad bits
    /// (no `FaultKind::Fill`), and never recognizes or consumes EOL or RTC
    /// codes at row boundaries (failing with `FaultKind::ShortRow` instead of
    /// silently skipping an EOL or ending cleanly at an RTC).
    #[test]
    fn tiff_reading_enforces_strict_compression_2_framing() {
        let mh = Params::new(Coding::Group3, 16, Polarity::BlackIs1)
            .with_align(Align::RowStart)
            .with_end_of_block(false);
        let tiff = Options::DEFAULT.with_reading(Reading::Tiff);

        // 1. Non-zero row-end pad bits: Strict reports `Fill`, Tiff ignores them.
        let mut s = Bits::new();
        s.alone(LINES[0]);
        let pad0 = s.at();
        let rem0 = (8 - pad0 % 8) % 8;
        assert!(rem0 > 0);
        for _ in 0..rem0 {
            s.digits("1");
        }
        s.alone(LINES[1]);
        let pad1 = s.at();
        let rem1 = (8 - pad1 % 8) % 8;
        assert!(rem1 > 0);
        for _ in 0..rem1 {
            s.digits("1");
        }
        let data = s.bytes();
        let want_pixels = page_of(&[LINES[0], LINES[1]]);

        // With rows stated and with rows unknown: Tiff decodes clean with 0 faults.
        for params in [mh.with_rows(2), mh] {
            let got = every_call(&data, &params, &tiff);
            assert_eq!(got.pixels, want_pixels, "{params:?}");
            assert_eq!(got.faults, [], "{params:?}");
            assert!(got.decoded.is_complete(), "{params:?}");
            assert_eq!(got.decoded.read, data.len(), "{params:?}");
            assert_eq!(
                crate::decode(&data, &params, &tiff),
                Ok(want_pixels.clone()),
                "{params:?}"
            );
            // Under Strict, the same bytes emit `FaultKind::Fill`.
            let strict = every_call(&data, &params, &Options::DEFAULT);
            assert!(
                strict.faults.iter().any(|f| f.kind == Fill),
                "strict expected Fill: {params:?}"
            );
        }

        // 2. Leading EOL at bit 0: Strict consumes it (and sets `has_codes`),
        //    Tiff rejects it as `ShortRow` at bit 0.
        let mut s = Bits::new();
        s.code().alone(LINES[0]);
        let leading_eol = s.bytes();
        let strict = every_call(&leading_eol, &mh.with_rows(1), &Options::DEFAULT);
        assert_eq!(strict.pixels, page_of(&[LINES[0]]));
        assert_eq!(strict.faults, []);
        let got = every_call(&leading_eol, &mh.with_rows(1), &tiff);
        assert_eq!(got.pixels, []);
        assert_eq!(got.decoded.end, End::Fault(fault(ShortRow, 0, 0)));
        assert_eq!(got.faults, [fault(ShortRow, 0, 0)]);

        // 3. EOL and RTC between rows: Strict consumes them (RTC ends with
        //    `End::EndOfBlock`), Tiff rejects at row 1 with `ShortRow`.
        let mut s = Bits::new();
        s.alone(LINES[0]).pad();
        let row1_bit = s.at();
        for _ in 0..6 {
            s.code();
        }
        let with_rtc = s.bytes();
        let strict = every_call(&with_rtc, &mh, &Options::DEFAULT);
        assert_eq!(strict.decoded.end, End::EndOfBlock);
        assert_eq!(strict.faults, [fault(StrayEndOfBlock, 1, row1_bit)]);
        let got = every_call(&with_rtc, &mh, &tiff);
        assert_eq!(got.pixels, page_of(&[LINES[0]]));
        assert_eq!(got.decoded.end, End::Fault(fault(ShortRow, 1, row1_bit)));
        assert_eq!(got.faults, [fault(ShortRow, 1, row1_bit)]);

        // 4. Short strip ends cleanly at `End::Data` with `MissingRows`.
        let mut s = Bits::new();
        s.alone(LINES[0]).pad();
        let one_row = s.bytes();
        let got = every_call(&one_row, &mh.with_rows(2), &tiff);
        assert_eq!(got.pixels, page_of(&[LINES[0]]));
        assert_eq!(got.decoded.end, End::Data);
        assert!(!got.decoded.is_complete());
        assert_eq!(
            got.faults,
            [fault(MissingRows, 1, one_row.len() as u64 * 8)]
        );

        // 5. Manual `end_of_block: true` under Tiff Compression 2 still ignores
        //    pad bits and never consumes an RTC after the stated rows.
        let got = every_call(&with_rtc, &mh.with_rows(1).with_end_of_block(true), &tiff);
        assert_eq!(got.decoded.end, End::Rows);
        assert_eq!(got.faults, [fault(DataAfterRows, 1, row1_bit)]);
    }

    /// `DamagedRowPolicy`: all four `Replacement` strategies
    /// (`PreviousIfSoundElseWhite`, `RepeatPrevious`, `White`, `KeepPartial`)
    /// and both `DamagedRowScope` modes (`Total`, `Consecutive`), including
    /// `max_consecutive_replaced`, 1D/2D partial-row closures, zero-run
    /// mergers, working-cap `Pass` boundary, and `line_past_the_row` with
    /// lookahead.
    #[test]
    fn damaged_row_policy_replacements_and_consecutive_scope() {
        use crate::{DamagedRowPolicy, DamagedRowScope, Replacement};

        // Sequence: [Damaged, Sound(A), Damaged, Damaged, Sound(B), Damaged].
        // Total damaged = 4, max consecutive = 2.
        for (coding, _) in codings() {
            let mixed = coding != Coding::Group3;
            let lines = [NO_CODE, LINES[1], NO_CODE, NO_CODE, LINES[3], NO_CODE];
            let (data, _) = block(mixed, &lines);
            let params = stated(coding, 6);

            let cases: [(Replacement, &[&str]); 4] = [
                (
                    Replacement::PreviousIfSoundElseWhite,
                    &[WHITE, LINES[1], LINES[1], WHITE, LINES[3], LINES[3]],
                ),
                (
                    Replacement::RepeatPrevious,
                    &[WHITE, LINES[1], LINES[1], LINES[1], LINES[3], LINES[3]],
                ),
                (
                    Replacement::White,
                    &[WHITE, LINES[1], WHITE, WHITE, LINES[3], WHITE],
                ),
                // `NO_CODE` fails at bit 0, so its decoded prefix is all white.
                (
                    Replacement::KeepPartial,
                    &[WHITE, LINES[1], WHITE, WHITE, LINES[3], WHITE],
                ),
            ];
            for (replacement, want_rows) in cases {
                let options = Options::DEFAULT
                    .with_damaged_rows(4)
                    .with_damaged_row_policy(DamagedRowPolicy::new(
                        replacement,
                        DamagedRowScope::Total,
                    ));
                let got = promises(&data, &params, &options, &[0x00, 0x10, 0x01]);
                assert_eq!(got.pixels, page_of(want_rows), "{coding:?} {replacement:?}");
                assert_eq!(
                    got.decoded,
                    replaced_run(6, data.len(), End::Rows, 4, 2),
                    "{coding:?} {replacement:?}"
                );
            }

            // Consecutive scope: cap 2 tolerates all 4 damaged rows (runs of 1, 2, 1),
            // whereas Total scope with cap 2 stops at row 3!
            let consec_ok = Options::DEFAULT
                .with_damaged_rows(2)
                .with_damaged_row_policy(
                    DamagedRowPolicy::DEFAULT.with_scope(DamagedRowScope::Consecutive),
                );
            let got = promises(&data, &params, &consec_ok, &[0x00, 0x10, 0x01]);
            assert_eq!(
                got.decoded,
                replaced_run(6, data.len(), End::Rows, 4, 2),
                "{coding:?} consecutive cap 2"
            );

            // Consecutive scope with cap 1 tolerates row 0, resets on sound row 1,
            // tolerates row 2, and stops at row 3 (2nd consecutive!).
            let consec_stop = Options::DEFAULT
                .with_damaged_rows(1)
                .with_damaged_row_policy(
                    DamagedRowPolicy::DEFAULT.with_scope(DamagedRowScope::Consecutive),
                );
            let got = promises(&data, &params, &consec_stop, &[0x00, 0x10, 0x01]);
            assert_eq!(got.decoded.rows, 3, "{coding:?} consecutive cap 1");
            assert_eq!(got.decoded.replaced, 2, "{coding:?}");
            assert_eq!(got.decoded.max_consecutive_replaced, 1, "{coding:?}");
            assert!(matches!(got.decoded.end, End::Fault(f) if f.row == 3));
        }

        // `KeepPartial` on partial 1D rows:
        // - Row 0: white 2, black 4, then invalid code (white run fails) -> keeps [2..6) black.
        // - Row 1: white 2, black 4, white 2, then invalid code (black run fails) -> keeps [2..6) black, [6..16) white.
        // - Row 2: white 2, black 3, white 0 (ZeroRun merger!), then invalid black code -> keeps [2..5) black, [5..16) white.
        // - Row 3: sound row.
        let mut s = Bits::new();
        // Row 0: white 2 (0111), black 4 (011), NO_CODE (0000000001).
        s.code().digits("0111").digits("011").digits(NO_CODE);
        // Row 1: white 2 (0111), black 4 (011), white 2 (0111), NO_CODE.
        s.code()
            .digits("0111")
            .digits("011")
            .digits("0111")
            .digits(NO_CODE);
        // Row 2: white 2 (0111), black 3 (10), white 0 (00110101), NO_CODE.
        s.code()
            .digits("0111")
            .digits("10")
            .digits("00110101")
            .digits(NO_CODE);
        // Row 3: sound.
        s.code().alone(LINES[3]).code();
        let data = s.bytes();
        let keep_opts = Options::DEFAULT
            .with_reading(Reading::Tiff)
            .with_damaged_rows(u32::MAX)
            .with_damaged_row_policy(
                DamagedRowPolicy::DEFAULT.with_replacement(Replacement::KeepPartial),
            );
        let got = promises(&data, &stated(Coding::Group3, 4), &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&[
                "..####..........",
                "..####..........",
                "..###...........",
                LINES[3],
            ])
        );
        assert_eq!(got.decoded.replaced, 3);
        assert_eq!(got.decoded.max_consecutive_replaced, 3);

        // `KeepPartial` on 2D row with `Pass`:
        // Row 0 = [2, 5, 8] (`..###...########`), so after V(0)@2 (`coding = [2]`,
        // `black = true`), `b1 = 5` and `b2 = 8 < 16`. `Pass` advances `a0 = 8`
        // while keeping the black run open, then `000000001` faults (invalid mode).
        // `close_partial` closes the open black run at `a0 = 8` -> `[2, 8]`.
        let mut s = Bits::new();
        // Row 0 (1D): white 2 (0111), black 3 (10), white 3 (1000), black 8 (000101).
        s.code()
            .tag(true)
            .digits("0111")
            .digits("10")
            .digits("1000")
            .digits("000101");
        // Row 1 (2D): V(0) ("1"), Pass ("0001"), then 8 zeros + 1 (invalid mode).
        s.code()
            .tag(false)
            .digits("1")
            .digits("0001")
            .digits("000000001");
        // Row 2 (1D): white 16 (101010).
        s.code().tag(true).alone(WHITE).code().tag(true);
        let data = s.bytes();
        let params = stated(Coding::Group3Mixed { k: 2 }, 3);
        let got = promises(&data, &params, &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&["..###...########", "..######........", WHITE])
        );
        // Working cap boundary (`most = 3`, working = 24 bytes):
        // Row 0 has 3 changes [8, 10, 12]; Row 1 does H(w1, b1) -> [1, 2],
        // V(0)@8 -> [1, 2, 8] (len 3 == most, black open), Pass -> a0 = 12,
        // then invalid mode code. `close_partial` cannot push 12 past `most`,
        // so it drops 8 cleanly and paints [1..2) black and [2..16) white.
        let mut s3 = Bits::new();
        // Row 0 (1D): white 8 (10011), black 2 (11), white 2 (0111), black 4 (011).
        s3.code()
            .tag(true)
            .digits("10011")
            .digits("11")
            .digits("0111")
            .digits("011");
        // Row 1 (2D): H(w1, b1), V(0)@8, Pass to 12, invalid mode code.
        s3.code()
            .tag(false)
            .digits("001")
            .digits("000111")
            .digits("010")
            .digits("1")
            .digits("0001")
            .digits("000000001");
        s3.code().tag(true).alone(WHITE).code().tag(true);
        let data3 = s3.bytes();
        let tight = Options::new(Limits::DEFAULT.with_working(24))
            .with_reading(Reading::Tiff)
            .with_damaged_rows(u32::MAX)
            .with_damaged_row_policy(
                DamagedRowPolicy::DEFAULT.with_replacement(Replacement::KeepPartial),
            );
        let got = promises(&data3, &params, &tight, &[]);
        assert_eq!(
            got.pixels,
            page_of(&["........##..####", ".#..............", WHITE])
        );
        assert_eq!(got.decoded.replaced, 1);

        // `KeepPartial` with `line_past_the_row` where `rows_ahead` overwrote
        // `self.coding` (`ahead.rows > 0`) before finding the line's EOL!
        let mut s4 = Bits::new();
        // Row 0 (1D), then Row 1 (1D) with NO EOL between them, then EOL, then Row 2 (1D)!
        s4.alone(LINES[1]);
        s4.alone(LINES[2]);
        s4.code();
        s4.alone(LINES[3]);
        s4.code();
        let data4 = s4.bytes();
        let unstated = with_codes(Coding::Group3).with_end_of_block(false);
        let got = promises(&data4, &unstated, &keep_opts, &[]);
        // Row 0 decoded completely as `LINES[1]` before `line_past_the_row`
        // found `LINES[2]` trailing in the same line (with `ahead.rows == 1`);
        // `KeepPartial` re-decodes and preserves `LINES[1]`, then reads `LINES[3]`!
        assert_eq!(got.pixels, page_of(&[LINES[1], LINES[3]]));
        assert_eq!(got.decoded.replaced, 1);

        // `KeepPartial` on a 2D Horizontal row where `black == true && a1 == columns`
        // followed by a fault in `second_run` (black run already closed at `columns`,
        // so `open_black` is `None` and the whole black tail stands cleanly!).
        let mut s5 = Bits::new();
        // Row 0 (1D): white 4 (1011), black 12 (0000111).
        s5.code().tag(true).digits("1011").digits("0000111");
        // Row 1 (2D): V(0)@4 -> black open at 4, then H(b12, invalid second_run):
        // 001 (H), 0000111 (b12 -> a1 == 16 == columns, closes black run cleanly),
        // then 0000000001 (invalid white code in second_run -> FaultKind::Code).
        s5.code()
            .tag(false)
            .digits("1")
            .digits("001")
            .digits("0000111")
            .digits("0000000001");
        s5.code().tag(true).alone(WHITE).code().tag(true);
        let data5 = s5.bytes();
        let got = promises(&data5, &params, &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&["....############", "....############", WHITE])
        );
        assert_eq!(got.decoded.replaced, 1);

        // `KeepPartial` across 2D `Backwards`, `Horizontal` (1st & 2nd run),
        // and `Extension`, each tested while `black == true` and `black == false`.
        // 1. Backwards while `black == true` (row 0 `....##.##.......`: b = [4,6,7,9]):
        //    row 1: V(3) -> a0=7 (black open at 7), then VL(3) -> a1=9-3=6 < 7 (Backwards).
        //    Closing open black at 7 leaves row 1 all white.
        let mut s6 = Bits::new();
        s6.code().tag(true).alone("....##.##.......");
        s6.code().tag(false).digits("0000011").digits("0000010");
        s6.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s6.bytes(), &params, &keep_opts, &[]);
        assert_eq!(got.pixels, page_of(&["....##.##.......", WHITE, WHITE]));
        assert_eq!(got.decoded.replaced, 1);

        // 2. Backwards while `black == false` (row 0 `.##.##.##.......`: b = [1,3,4,6,7,9]):
        //    row 1: V(0)@1 (black=true), V(2)@5 (black=false, b=[7]), VL(3) -> a1=4 < 5.
        //    Black 1..5 is already closed, so 5..16 stays white.
        let mut s7 = Bits::new();
        s7.code().tag(true).alone(".##.##.##.......");
        s7.code()
            .tag(false)
            .digits("1")
            .digits("000011")
            .digits("0000010");
        s7.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s7.bytes(), &params, &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&[".##.##.##.......", ".####...........", WHITE])
        );
        assert_eq!(got.decoded.replaced, 1);

        // 3. Horizontal 1st-run bad code: `black == true` (closes open black at 4)
        //    vs `black == false` (keeps closed black 2..4).
        let mut s8a = Bits::new();
        s8a.code().tag(true).alone("....############");
        s8a.code()
            .tag(false)
            .digits("1")
            .digits("001")
            .digits("0000000001");
        s8a.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s8a.bytes(), &params, &keep_opts, &[]);
        assert_eq!(got.pixels, page_of(&["....############", WHITE, WHITE]));
        assert_eq!(got.decoded.replaced, 1);

        let mut s8b = Bits::new();
        s8b.code().tag(true).alone("..##............");
        s8b.code()
            .tag(false)
            .digits("1")
            .digits("1")
            .digits("001")
            .digits("0000000001");
        s8b.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s8b.bytes(), &params, &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&["..##............", "..##............", WHITE])
        );
        assert_eq!(got.decoded.replaced, 1);

        // 4. Horizontal 2nd-run bad code with `a1 < columns`:
        //    `black == false` (1st run white 4 opens black at 4 -> closed to all white)
        //    vs `black == true` (V(0)@2 then 1st run black 4 closes 2..6 -> stays `..####`).
        let mut s9a = Bits::new();
        s9a.code().tag(true).alone(WHITE);
        s9a.code()
            .tag(false)
            .digits("001")
            .digits("1011")
            .digits("0000000001");
        s9a.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s9a.bytes(), &params, &keep_opts, &[]);
        assert_eq!(got.pixels, page_of(&[WHITE, WHITE, WHITE]));
        assert_eq!(got.decoded.replaced, 1);

        let mut s9b = Bits::new();
        s9b.code().tag(true).alone("..##############");
        s9b.code()
            .tag(false)
            .digits("1")
            .digits("001")
            .digits("011")
            .digits("0000000001");
        s9b.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s9b.bytes(), &params, &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&["..##############", "..####..........", WHITE])
        );
        assert_eq!(got.decoded.replaced, 1);

        // 5. Extension fault: `black == true` (closes open black at 2) vs
        //    `black == false` (preserves closed black 2..4).
        let mut s10a = Bits::new();
        s10a.code().tag(true).alone("..##############");
        s10a.code().tag(false).digits("1").digits("0000001000");
        s10a.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s10a.bytes(), &params, &keep_opts, &[]);
        assert_eq!(got.pixels, page_of(&["..##############", WHITE, WHITE]));
        assert_eq!(got.decoded.replaced, 1);

        let mut s10b = Bits::new();
        s10b.code().tag(true).alone("..##............");
        s10b.code()
            .tag(false)
            .digits("1")
            .digits("1")
            .digits("0000001000");
        s10b.code().tag(true).alone(WHITE).code().tag(true);
        let got = promises(&s10b.bytes(), &params, &keep_opts, &[]);
        assert_eq!(
            got.pixels,
            page_of(&["..##............", "..##............", WHITE])
        );
        assert_eq!(got.decoded.replaced, 1);

        // Early `Decoder::finish()` (`End::Unfinished`) still reports accurate
        // `replaced` and `max_consecutive_replaced`.
        let mut early = Decoder::new(
            &data,
            &stated(Coding::Group3, 4),
            &Options::DEFAULT
                .with_reading(Reading::Tiff)
                .with_damaged_rows(3)
                .with_damaged_row_policy(DamagedRowPolicy::new(
                    Replacement::White,
                    DamagedRowScope::Consecutive,
                )),
        )
        .unwrap();
        // Pull row 0 (bad) and row 1 (bad) -> stop before row 2 and row 3!
        for _ in 0..2 {
            assert!(early.next_row().is_some());
        }
        let unfinished = early.finish();
        assert_eq!(unfinished.end, End::Unfinished);
        assert_eq!(unfinished.rows, 2);
        assert_eq!(unfinished.replaced, 2);
        assert_eq!(unfinished.max_consecutive_replaced, 2);
    }
}
