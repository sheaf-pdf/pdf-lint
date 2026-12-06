//! PDFium's reading, as of chromium/8152
//! ([`Reading::Pdfium`](super::Reading::Pdfium)): the framing around its
//! rows, and its two row decoders, one of a row coded against the row above
//! and one of a row coded alone, apart from the strict reading's and over
//! the same reader, tables and lines.
//!
//! A row is read as far as its codes go and is given as it's painted so
//! far, however it ends, and what follows is read from where it ended:
//!
//! - **Around the rows.** At the rows stated the decode ends, nothing more
//!   read; then the output cap is tested, before anything of the row. Before
//!   each row, eleven zeros or more and the one after them are taken
//!   wherever they are, and nothing where a one comes within eleven bits;
//!   where no one comes before the data's end, all of it is taken. At the
//!   data's end no row comes, now or after. The row; then, where end-of-line
//!   codes are promised, the same look once more; then, where rows start on
//!   a byte, the bits to it, where they're zeros, and where they aren't,
//!   nothing, and no row is put on a byte again. No end-of-block pattern is
//!   looked for. In the mixed coding a tag bit opens each row, 1 for a row
//!   coded alone, and every row given is the row above for the next.
//! - **A row coded against the row above.** a0 starts before the first
//!   pixel, white; b1 is the first change of the row above right of a0 to
//!   the color a0 isn't (at the start, a change at 0 counts), and b2 the
//!   change after it, each the width where there's none. A vertical code
//!   puts a1 at b1 and its offset: a black run open at a0 is painted to it,
//!   to the width at most, and the row ends where a1 is at or past the
//!   width, or on a0 or left of it; else a0 is a1, the color turned. A pass
//!   paints a black run open at a0 to b2, and ends the row where b2 is the
//!   width. A horizontal pair is two runs, each a chain of codes summed; the
//!   second is read even where the first passed the width, and at the
//!   row's start the first counts from the first pixel. The two-dimensional
//!   extension's prefix takes three more bits, whatever they are, and the
//!   row goes on; seven zeros where a mode code is take five more, and end
//!   the row.
//! - **A row coded alone** is runs from white, each a chain summed, and
//!   ends where they come to the width or pass it.
//! - **A run** is a chain of make-up codes and a terminating code, a prefix
//!   matched against T.4's tables; the sum passing the width ends the row
//!   there, nothing more taken. A lookup that finds no code takes as many
//!   bits as the longest code of its color, twelve for white and thirteen
//!   for black, and ends the row; in a row coded alone, it then takes every
//!   bit through the next one.
//! - **The data's end** inside a code ends the row there: zeros past it
//!   complete no code. The prefix's three bits and the seven zeros' five
//!   are taken blind, and may pass the end; the bits read never do.
//!
//! Where a row ends with a black run open, the run is what was painted of
//! it: a run opened and never painted is white. In a line of changes, a
//! change equal to the line's last takes that one off.

use crate::bits::Reader;
use crate::codes::Mode;
use crate::line::Line;
use crate::params::Coding;
use crate::tables::{self, MODE_BITS, ModeCode, RUN_BITS, RunCode};

use super::{Cap, Decoder, END_OF_LINE_ZEROS, End, Fault, FaultKind, Sink};

/// The bits a white run's lookup takes where it finds no code: the
/// longest white code's, a shared make-up code's (T.4, Table 3b).
const WHITE_NO_CODE: u32 = 12;

/// The bits a black run's lookup takes where it finds no code: the longest
/// black code's (T.4, Tables 2 and 3a).
const BLACK_NO_CODE: u32 = 13;

/// The bits the two-dimensional extension's prefix (T.4, Table 4) takes
/// after its seven: which extension, whatever it says.
const EXTENSION_BITS: u32 = 3;

/// The bits seven zeros where a mode code is take after them.
const ZEROS_BITS: u32 = 5;

/// A line had no room under the working cap for a change.
struct Full;

impl<S: Sink> Decoder<'_, S> {
    /// The next row decoded into `reference` under PDFium's reading, or why
    /// there's none. In this order: the rows stated, where they've all been
    /// given ([`End::Rows`]); the output cap ([`Cap::Output`]); the look for
    /// a code; the data's end ([`End::Data`]); the row; after it, the look
    /// for a code where codes are promised, and the bits to a byte where
    /// rows are still put on one. Nothing is read after the last row stated
    /// that wasn't read with it, so a decoder finished there, by a caller
    /// that counts its rows, has ended at [`End::Rows`] as one asked once
    /// more has, which [`Decoder::finish_with_sink`] says: nothing of a
    /// row's reading knows of it.
    pub(super) fn next_or_end_of_pdfium(&mut self) -> Result<(), End> {
        if self.params.rows == Some(self.rows) {
            return Err(End::Rows);
        }
        let stride = self.params.stride() as u64;
        if self.left < stride {
            return Err(End::Cap(Cap::Output));
        }
        let end = self.reader.data_bits();
        end_of_line(&mut self.reader);
        if self.reader.bits_read() >= end {
            self.read = end;
            if self.sink.wants() {
                self.give(FaultKind::MissingRows, end);
            }
            return Err(End::Data);
        }
        self.reader.step();
        let (columns, most, row) = (self.params.columns, self.most, self.rows);
        let alone = match self.params.coding {
            Coding::Group4 => false,
            Coding::Group3 => true,
            Coding::Group3Mixed { .. } => {
                // A bit of the data, its end not met.
                let tag = self.reader.peek(1);
                self.reader.consume(1);
                tag == 1
            }
        };
        let ws = self.scratch.get_mut();
        let got = if alone {
            one_dimensional(
                &mut self.reader,
                &mut ws.coding,
                columns,
                most,
                row,
                &mut self.sink,
            )
        } else {
            two_dimensional(
                &mut self.reader,
                &ws.reference,
                &mut ws.coding,
                columns,
                most,
                row,
                &mut self.sink,
            )
        };
        if got.is_err() {
            return Err(End::Cap(Cap::Working));
        }
        if self.params.end_of_line {
            end_of_line(&mut self.reader);
        }
        if self.aligned {
            self.pad_to_byte(end);
        }
        let ws = self.scratch.get_mut();
        core::mem::swap(&mut ws.reference, &mut ws.coding);
        self.rows += 1;
        self.left -= stride;
        self.read = self.reader.bits_read().min(end);
        Ok(())
    }

    /// After a row, where rows are put on a byte: the bits to it taken
    /// where they're all zeros; where they aren't, none, and no row is put
    /// on a byte again, which is said once ([`FaultKind::Fill`]), in the
    /// row just read. Nothing past the data's end.
    fn pad_to_byte(&mut self, end: u64) {
        let at = self.reader.bits_read();
        if at >= end {
            return;
        }
        // The data is whole bytes, so the byte's end is within it.
        let pad = ((8 - at % 8) % 8) as u32;
        if self.reader.peek(pad) == 0 {
            self.reader.consume(pad);
        } else {
            self.aligned = false;
            if self.sink.wants() {
                self.give(FaultKind::Fill, at);
            }
        }
    }
}

/// The look for an end-of-line code: where a one comes within the next
/// eleven bits, nothing is taken; else the zeros and the one after them,
/// however many the zeros, or every bit to the data's end where no one
/// comes. Nothing past the data's end.
fn end_of_line(reader: &mut Reader<'_>) {
    // Bits past the data's end are zeros, so a one is a bit of the data.
    if reader.bits_left() == 0 || reader.peek(END_OF_LINE_ZEROS) != 0 {
        return;
    }
    reader.skip_zeros();
    if reader.bits_left() > 0 {
        reader.consume(1);
    }
}

/// Puts `change` after the line's last, or takes that one off where it's
/// the same: two black runs that touch are one, and a run of no pixels is
/// none. `change` is below the width, and not left of the line's last.
#[inline]
fn toggle(coding: &mut Line, change: u32, most: usize) -> Result<(), Full> {
    if coding.last() == Some(change) {
        coding.pop();
        Ok(())
    } else if coding.push(change, most) {
        Ok(())
    } else {
        Err(Full)
    }
}

/// Puts `change`, where a run of `pixels` ends, after the line's last: a
/// run of some pixels ends right of it, and one of none is [`toggle`]d.
#[inline]
fn put(coding: &mut Line, change: u32, pixels: u32, most: usize) -> Result<(), Full> {
    if pixels == 0 {
        toggle(coding, change, most)
    } else if coding.push(change, most) {
        Ok(())
    } else {
        Err(Full)
    }
}

/// Gives `sink` a fault of `kind` in row `row` at `bit`, where it wants
/// faults.
#[cold]
#[inline(never)]
fn note<S: Sink + ?Sized>(sink: &mut S, kind: FaultKind, row: u32, bit: u64) {
    if sink.wants() {
        sink.fault(Fault { kind, row, bit });
    }
}

/// The data's end met inside a code, which was taken past it: the reader
/// put back at the end, and said ([`FaultKind::Truncated`]).
#[cold]
#[inline(never)]
fn cut<S: Sink + ?Sized>(reader: &mut Reader<'_>, row: u32, sink: &mut S) {
    let end = reader.data_bits();
    reader.seek(end);
    note(sink, FaultKind::Truncated, row, end);
}

/// How a run's codes ended.
enum Run {
    /// At its terminating code, the run's pixels summed, and that code's
    /// bits.
    Ran(u32, u32),
    /// At a lookup that found no code, its bits taken: the row ends, and a
    /// row coded alone takes the bits through the next one too.
    NoCode,
    /// At a sum past the width, or at the data's end: the row ends there.
    Ended,
}

/// Reads a run of a color, its make-up codes and its terminating code
/// summed. A sum past `columns` ends it at the code that passes, said
/// ([`FaultKind::Overrun`]); so does a code the data's end cuts
/// ([`FaultKind::Truncated`]), and a lookup that finds no code
/// ([`no_code`]).
#[inline]
fn run<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    white: bool,
    columns: u32,
    row: u32,
    sink: &mut S,
) -> Run {
    run_from(reader, white, 0, columns, row, sink)
}

/// Reads the rest of a run of a color, `made` pixels of it read already,
/// no more than `columns`, as [`run`] reads a run, `made` counted in the
/// sum.
#[inline]
fn run_from<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    white: bool,
    made: u32,
    columns: u32,
    row: u32,
    sink: &mut S,
) -> Run {
    let mut sum = made;
    loop {
        reader.step();
        let window = reader.peek(RUN_BITS);
        let code = if white {
            tables::white_run(window)
        } else {
            tables::black_run(window)
        };
        let (run, len, last) = match code {
            RunCode::Terminating { run, len } => (run, len, true),
            RunCode::MakeUp { run, len } => (run, len, false),
            RunCode::Zeros => return no_code(reader, white, window, row, sink),
        };
        reader.consume(len.into());
        if reader.past_end() {
            cut(reader, row, sink);
            return Run::Ended;
        }
        // No more than the width and a make-up code: within a `u32`.
        sum += u32::from(run);
        if sum > columns {
            let bit = reader.bits_read() - u64::from(len);
            note(sink, FaultKind::Overrun, row, bit);
            return Run::Ended;
        }
        if last {
            return Run::Ran(sum, len.into());
        }
    }
}

/// A run's lookup that found no code, the eight zeros no run code opens
/// with next in `window`: it takes the bits of the longest code of its
/// color, and is no code ([`FaultKind::Code`]), or an end-of-line code
/// where eleven zeros are next ([`FaultKind::ShortRow`]); where the data
/// ends first, every bit to its end ([`FaultKind::Truncated`]).
#[cold]
#[inline(never)]
fn no_code<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    white: bool,
    window: u32,
    row: u32,
    sink: &mut S,
) -> Run {
    let takes = if white { WHITE_NO_CODE } else { BLACK_NO_CODE };
    let at = reader.bits_read();
    let left = reader.bits_left();
    if left < u64::from(takes) {
        // Fewer than 13.
        reader.consume(left as u32);
        note(sink, FaultKind::Truncated, row, reader.data_bits());
        return Run::Ended;
    }
    reader.consume(takes);
    let kind = if window >> (RUN_BITS - END_OF_LINE_ZEROS) == 0 {
        FaultKind::ShortRow
    } else {
        FaultKind::Code
    };
    note(sink, kind, row, at);
    Run::NoCode
}

/// Reads a row coded alone from `reader` into `coding`, `columns` wide, as
/// PDFium does: runs from white, each painted where it's black, to the
/// width at most, until they come to the width or pass it, or the row ends
/// early. `coding` is then the row's changes, closed by its sentinels,
/// however the row ended; where a change would hold it to more than `most`
/// changes, it's [`Full`], and no row. The two colors are read in turn by a
/// reader of each ([`alone`]), so that neither tests the color it reads.
fn one_dimensional<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
) -> Result<(), Full> {
    coding.clear();
    let mut start = 0u32;
    while let Some(black) = alone::<true, S>(reader, coding, start, columns, most, row, sink)? {
        let Some(white) = alone::<false, S>(reader, coding, black, columns, most, row, sink)?
        else {
            break;
        };
        start = white;
    }
    coding.close(columns);
    Ok(())
}

/// Reads the run from `start` of a row coded alone, white where `WHITE`
/// is, and paints it where it's black, to the width at most: where the
/// next run begins, or none where the row ends, at the run's coming to the
/// width or passing it, or at the run's ending early. A lookup that found
/// no code takes every bit through the next one too.
#[inline(always)]
fn alone<const WHITE: bool, S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    coding: &mut Line,
    start: u32,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
) -> Result<Option<u32>, Full> {
    match run_of::<WHITE, S>(reader, columns, row, sink) {
        Run::Ran(sum, len) => {
            // Below the width and no more than it: within a `u32`.
            let end = start + sum;
            if !WHITE {
                toggle(coding, start, most)?;
                if end < columns {
                    // Right of the line's last where the run has pixels,
                    // so put with no look at it.
                    put(coding, end, sum, most)?;
                }
            }
            if end >= columns {
                if end > columns {
                    let bit = reader.bits_read() - u64::from(len);
                    note(sink, FaultKind::Overrun, row, bit);
                }
                return Ok(None);
            }
            Ok(Some(end))
        }
        Run::NoCode => {
            through_the_next_one(reader);
            Ok(None)
        }
        Run::Ended => Ok(None),
    }
}

/// After a lookup that found no code in a row coded alone: every bit
/// through the next one, or to the data's end where none comes.
#[cold]
#[inline(never)]
fn through_the_next_one(reader: &mut Reader<'_>) {
    reader.skip_zeros();
    if reader.bits_left() > 0 {
        reader.consume(1);
    }
}

/// The run code of the color `WHITE` says, or the zeros, that `window`,
/// the next [`RUN_BITS`] bits, begins with.
#[inline(always)]
fn code<const WHITE: bool>(window: u32) -> RunCode {
    if WHITE {
        tables::white_run(window)
    } else {
        tables::black_run(window)
    }
}

/// Reads a run of the color `WHITE` says as [`run`] does, a run's first
/// two codes from one look at the next 32 bits, which hold any two: a
/// terminating code alone, or a make-up code and the terminating code
/// after it. Where the code after a make-up code is another, or none, the
/// rest of the run is read by [`run_on`].
#[inline(always)]
fn run_of<const WHITE: bool, S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    columns: u32,
    row: u32,
    sink: &mut S,
) -> Run {
    reader.step();
    let window = reader.peek(32);
    let first = window >> (32 - RUN_BITS);
    let (made, len) = match code::<WHITE>(first) {
        RunCode::Terminating { run, len } => {
            return ended(reader, u32::from(run), len, columns, row, sink);
        }
        RunCode::MakeUp { run, len } => (u32::from(run), len),
        RunCode::Zeros => return no_code(reader, WHITE, first, row, sink),
    };
    reader.take(len.into());
    if reader.past_end() {
        cut(reader, row, sink);
        return Run::Ended;
    }
    if made > columns {
        let bit = reader.bits_read() - u64::from(len);
        note(sink, FaultKind::Overrun, row, bit);
        return Run::Ended;
    }
    // A make-up code is 13 bits at the most, and so is the code after it.
    match code::<WHITE>(window << len >> (32 - RUN_BITS)) {
        RunCode::Terminating { run, len } => {
            reader.step();
            // At most a make-up code's 2,560 and 63.
            ended(reader, made + u32::from(run), len, columns, row, sink)
        }
        _ => run_on(reader, WHITE, made, columns, row, sink),
    }
}

/// A run's terminating code, `len` bits that [`run_of`]'s look loaded,
/// taken, the run `sum` pixels with it: as [`run`] ends a run there, at the
/// data's end where the code passes it, at `columns` where the sum passes
/// them.
#[inline(always)]
fn ended<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    sum: u32,
    len: u8,
    columns: u32,
    row: u32,
    sink: &mut S,
) -> Run {
    reader.take(len.into());
    if reader.past_end() {
        cut(reader, row, sink);
        return Run::Ended;
    }
    if sum > columns {
        let bit = reader.bits_read() - u64::from(len);
        note(sink, FaultKind::Overrun, row, bit);
        return Run::Ended;
    }
    Run::Ran(sum, len.into())
}

/// The rest of a run of which a make-up code of `made` pixels is read,
/// read a code at a time ([`run_from`]): the code next is another make-up
/// code, or no run code.
#[cold]
#[inline(never)]
fn run_on<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    white: bool,
    made: u32,
    columns: u32,
    row: u32,
    sink: &mut S,
) -> Run {
    run_from(reader, white, made, columns, row, sink)
}

/// Reads a row coded against `reference`, the row above it, from `reader`
/// into `coding`, both `columns` wide, as PDFium does (the module's head).
/// `coding` is then the row's changes, closed by its sentinels, however the
/// row ended; where a change would hold it to more than `most` changes,
/// it's [`Full`], and no row.
///
/// b1 is found as the strict row decoder finds it, by a cursor on the row
/// above that is always on a change to the color a0 isn't, a change to
/// black at an even index, and that moves forward two at a time past those
/// no further right than a0; where a vertical code turns a0's color, it
/// goes back one first, as the changes of the other color left of there
/// are left of the last b1, so of a0. A stretch of `V(0)` codes copies a
/// stretch of the row above, as in the strict row decoder: after a `V(0)`
/// b1 is the next change above.
fn two_dimensional<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    reference: &Line,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
) -> Result<(), Full> {
    let b = reference.with_sentinels();
    let above = reference.len();
    coding.clear();
    let wide = i64::from(columns);
    // a0, before the first pixel at the start; whether a0's color is black;
    // and the cursor whose change is b1, the first right of a0 that turns
    // to the color a0 isn't. With the sentinels, b1 and b2 are within the
    // line.
    let mut a0: i64 = -1;
    let mut black = false;
    let mut bi = 0;
    loop {
        reader.step();
        if bi < above && reader.peek(8) == 0xff {
            let take = (reader.ones() as usize).min(above - bi);
            if !coding.copy(&b[bi..bi + take], most) {
                return Err(Full);
            }
            reader.consume(take as u32);
            a0 = i64::from(b[bi + take - 1]);
            black ^= take % 2 == 1;
            bi += take;
            continue;
        }
        // Whether the row ends here with a black run open at a0 painted no
        // further: so it's closed at a0, and where it opened there, it's
        // none.
        let early = match tables::mode(reader.peek(MODE_BITS)) {
            ModeCode::Mode { mode, len } => {
                let len = u32::from(len);
                reader.consume(len);
                if reader.past_end() {
                    cut(reader, row, sink);
                    true
                } else {
                    match mode {
                        Mode::Vertical(a1b1) => {
                            let a1 = i64::from(b[bi]) + i64::from(a1b1);
                            if a1 > a0 && a1 < wide {
                                // Right of a0, so of the line's last.
                                if !coding.push(a1 as u32, most) {
                                    return Err(Full);
                                }
                                a0 = a1;
                                black = !black;
                                bi = if bi > 0 { bi - 1 } else { 1 };
                                false
                            } else if a1 >= wide {
                                // A black run open at a0 is painted to the width.
                                if a1 > wide {
                                    let bit = reader.bits_read() - u64::from(len);
                                    note(sink, FaultKind::Overrun, row, bit);
                                }
                                break;
                            } else {
                                let kind = if a1 == a0 && a1 >= 0 {
                                    FaultKind::ZeroRun
                                } else {
                                    FaultKind::Backwards
                                };
                                note(sink, kind, row, reader.bits_read() - u64::from(len));
                                true
                            }
                        }
                        Mode::Pass => {
                            let b2 = b[bi + 1];
                            if b2 >= columns {
                                // A black run open at a0 is painted to the width.
                                let bit = reader.bits_read() - u64::from(len);
                                note(sink, FaultKind::Pass, row, bit);
                                break;
                            }
                            a0 = i64::from(b2);
                            bi += 2;
                            false
                        }
                        Mode::Horizontal => {
                            match horizontal(reader, coding, columns, most, row, sink, (a0, black))?
                            {
                                Some(a2) => {
                                    a0 = a2;
                                    false
                                }
                                None => break,
                            }
                        }
                    }
                }
            }
            ModeCode::Extension => {
                extension(reader, row, sink);
                false
            }
            ModeCode::Zeros => {
                seven_zeros(reader, row, sink);
                true
            }
        };
        if early {
            if black {
                // At or right of the line's last.
                toggle(coding, a0 as u32, most)?;
            }
            break;
        }
        // a0 is within the row, so a sentinel stops the cursor.
        while i64::from(b[bi]) <= a0 {
            reader.step();
            bi += 2;
        }
    }
    coding.close(columns);
    Ok(())
}

/// A horizontal pair at a0, its color black where the second of `at` says:
/// a run in a0's color, then one in the other, each painted into `coding`
/// where it's black, to the width at most; the second is read even where
/// the first passed the width. Gives a2, where the row goes on from it, or
/// `None` where the row ends: at a2 at or past the width, or at either run
/// ending early, a black first run's pixels then painted and closed.
fn horizontal<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
    (a0, black): (i64, bool),
) -> Result<Option<i64>, Full> {
    let wide = i64::from(columns);
    let from = a0.max(0);
    let Run::Ran(first, first_len) = run(reader, !black, columns, row, sink) else {
        if black {
            // Painted to a0, and no further.
            toggle(coding, a0 as u32, most)?;
        }
        return Ok(None);
    };
    let a1 = from + i64::from(first);
    if a1 > wide {
        let bit = reader.bits_read() - u64::from(first_len);
        note(sink, FaultKind::Overrun, row, bit);
    }
    if black && a1 < wide {
        // The black run a0a1 painted, and closed.
        put(coding, a1 as u32, first, most)?;
    }
    let Run::Ran(second, second_len) = run(reader, black, columns, row, sink) else {
        return Ok(None);
    };
    let a2 = a1 + i64::from(second);
    if a2 > wide && a1 <= wide {
        let bit = reader.bits_read() - u64::from(second_len);
        note(sink, FaultKind::Overrun, row, bit);
    }
    if !black && a1 < wide {
        put(coding, a1 as u32, first, most)?;
    }
    if a2 < wide {
        // The black run a1a2 closed; or, after a black a0a1, a black run
        // opened at a2.
        put(coding, a2 as u32, second, most)?;
        Ok(Some(a2))
    } else {
        Ok(None)
    }
}

/// The two-dimensional extension's prefix (T.4, Table 4), its seven bits
/// the data's: it and the three bits after it are taken, whatever they are
/// and past the data's end too, and the row goes on. It's said by the
/// three, the entrance to uncompressed mode where they're 111
/// ([`FaultKind::Uncompressed`]), else [`FaultKind::Extension`]; where the
/// data ends before them, the row's end at the data's says it.
#[cold]
#[inline(never)]
fn extension<S: Sink + ?Sized>(reader: &mut Reader<'_>, row: u32, sink: &mut S) {
    let at = reader.bits_read();
    reader.consume(MODE_BITS);
    if sink.wants() && reader.bits_left() >= u64::from(EXTENSION_BITS) {
        let kind = if reader.peek(EXTENSION_BITS) == 0b111 {
            FaultKind::Uncompressed
        } else {
            FaultKind::Extension
        };
        sink.fault(Fault { kind, row, bit: at });
    }
    reader.consume(EXTENSION_BITS);
}

/// Seven zeros where a mode code is, which begin none: they and five bits
/// more are taken, past the data's end too, and the row ends. Said as no
/// code ([`FaultKind::Code`]), or as an end-of-line code where eleven zeros
/// are next ([`FaultKind::ShortRow`]), or where the data ends among the
/// twelve as its end ([`FaultKind::Truncated`]), which is all that's taken
/// where it ends among the seven.
#[cold]
#[inline(never)]
fn seven_zeros<S: Sink + ?Sized>(reader: &mut Reader<'_>, row: u32, sink: &mut S) {
    let at = reader.bits_read();
    let left = reader.bits_left();
    let end = reader.data_bits();
    if left < u64::from(MODE_BITS) {
        // Fewer than 7, and none where the reader is past the end already.
        reader.consume(left as u32);
        note(sink, FaultKind::Truncated, row, end);
        return;
    }
    let twelve = reader.peek(MODE_BITS + ZEROS_BITS);
    reader.consume(MODE_BITS + ZEROS_BITS);
    if left < u64::from(MODE_BITS + ZEROS_BITS) {
        note(sink, FaultKind::Truncated, row, end);
    } else if twelve >> (MODE_BITS + ZEROS_BITS - END_OF_LINE_ZEROS) == 0 {
        note(sink, FaultKind::ShortRow, row, at);
    } else {
        note(sink, FaultKind::Code, row, at);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::decoder::row::tests::Stream;
    use crate::decoder::runs::tests::{codes_of, lengths_about_the_make_up_codes};
    use crate::fuzz::Unwanted;
    use crate::params::{Align, Params, Polarity};
    use crate::pdf::DecodeParms;
    use crate::tables::END_OF_LINE;
    use crate::{
        Decoded, Decoder, Error, Limits, Options, Reading, Refused, decode, decode_into_with, scan,
    };

    use FaultKind::{
        Backwards, Code, Extension, Fill, MissingRows, Overrun, Pass, ShortRow, Truncated,
        Uncompressed, ZeroRun,
    };

    /// A fault of `kind` in row `row` at `bit`.
    fn fault(kind: FaultKind, row: u32, bit: u64) -> Fault {
        Fault { kind, row, bit }
    }

    /// One row of `data` from bit `lead`, `columns` wide, coded alone or
    /// against the row above, `above`'s changes: its changes, the faults it
    /// gave a collecting sink, and the bits read. Under `()`, and under a
    /// sink that wants none, which is given none, the same row from the
    /// same bits.
    fn row_from(
        columns: u32,
        above: &[u32],
        alone: bool,
        data: &[u8],
        lead: u32,
    ) -> (Vec<u32>, Vec<Fault>, u64) {
        fn once<S: Sink>(
            columns: u32,
            above: &[u32],
            alone: bool,
            data: &[u8],
            lead: u32,
            sink: &mut S,
        ) -> (Vec<u32>, u64) {
            let reference = Line::of(columns, above);
            let mut reader = Reader::new(data);
            reader.consume(lead);
            let mut coding = Line::white(columns);
            let most = columns as usize;
            let got = if alone {
                one_dimensional(&mut reader, &mut coding, columns, most, 0, sink)
            } else {
                two_dimensional(&mut reader, &reference, &mut coding, columns, most, 0, sink)
            };
            assert!(got.is_ok(), "a line full under no cap");
            let changes = coding.with_sentinels()[..coding.len()].to_vec();
            (changes, reader.bits_read())
        }
        let mut faults = Vec::new();
        let kept = once(columns, above, alone, data, lead, &mut faults);
        assert_eq!(
            once(columns, above, alone, data, lead, &mut ()),
            kept,
            "under ()"
        );
        let mut unwanted = Unwanted::default();
        assert_eq!(once(columns, above, alone, data, lead, &mut unwanted), kept);
        assert_eq!(unwanted.0, [], "faults given to a sink that wants none");
        (kept.0, faults, kept.1)
    }

    /// A row coded against `above`, 16 wide, from the first bit.
    fn against(above: &[u32], data: &[u8]) -> (Vec<u32>, Vec<Fault>, u64) {
        row_from(16, above, false, data, 0)
    }

    /// A row coded alone, `columns` wide, from the first bit.
    fn alone(columns: u32, data: &[u8]) -> (Vec<u32>, Vec<Fault>, u64) {
        row_from(columns, &[], true, data, 0)
    }

    /// PDFium's reading.
    const PDFIUM: Options = Options::DEFAULT.with_reading(Reading::Pdfium);

    /// `data` decoded under PDFium's reading as `params` say, a 1 bit black:
    /// the rows, the decode and its faults; and the bits read after each
    /// row, by a decoder driven by hand, which gives the same, and the same
    /// where it's finished at its last row with no call after it and the
    /// decode ended at the rows stated.
    fn read(data: &[u8], params: &Params) -> (Vec<u8>, Decoded, Vec<Fault>, Vec<u64>) {
        read_under(data, params, &PDFIUM)
    }

    fn read_under(
        data: &[u8],
        params: &Params,
        options: &Options,
    ) -> (Vec<u8>, Decoded, Vec<Fault>, Vec<u64>) {
        let mut pixels = Vec::new();
        let mut faults = Vec::new();
        let decoded = decode_into_with(data, params, options, &mut pixels, &mut faults).unwrap();
        let mut decoder = Decoder::with_sink(data, params, options, Vec::new()).unwrap();
        let (mut by_hand, mut bits) = (Vec::new(), Vec::new());
        while let Some(row) = decoder.next_row() {
            row.append_to(&mut by_hand);
            assert!(!row.is_replacement());
            bits.push(decoder.bits_read());
        }
        let (again, sink) = decoder.finish_with_sink();
        assert_eq!(
            (by_hand.as_slice(), again, sink.as_slice()),
            (pixels.as_slice(), decoded, faults.as_slice())
        );
        assert_eq!(scan(data, params, options), Ok(decoded));
        assert!(decoded.read <= data.len());
        assert_eq!(decoded.replaced, 0);
        let mut counted = Decoder::new(data, params, options).unwrap();
        for _ in 0..decoded.rows {
            assert!(counted.next_row().is_some());
        }
        let at_last = counted.finish();
        if decoded.end == End::Rows {
            assert_eq!(at_last, decoded, "finished at the last row stated");
        } else {
            assert_eq!(at_last.end, End::Unfinished);
            assert!(!at_last.is_complete());
        }
        (pixels, decoded, faults, bits)
    }

    /// `columns` wide in `coding`, a 1 bit black, `rows` rows stated.
    fn params(coding: Coding, columns: u32, rows: u32) -> Params {
        Params::new(coding, columns, Polarity::BlackIs1).with_rows(rows)
    }

    #[test]
    fn each_vertical_code_puts_a1_at_b1_and_its_offset() {
        for a1b1 in -3..=3 {
            let data = Stream::new().v(a1b1).v(0).v(0).bytes();
            let len = [7, 6, 3, 1, 3, 6, 7][(a1b1 + 3) as usize];
            let a1 = (6 + a1b1) as u32;
            assert_eq!(
                against(&[6, 10], &data),
                (vec![a1, 10], vec![], len + 2),
                "{a1b1}"
            );
        }
    }

    /// A black run open at a0 is painted to a1, to the width at most; a1 at
    /// the width ends the row, and past it too, said.
    #[test]
    fn a_vertical_code_at_or_past_the_width_ends_the_row() {
        let data = Stream::new().v(-1).v(0).bytes();
        assert_eq!(against(&[], &data), (vec![15], vec![], 4));
        let data = Stream::new().v(1).v(0).bytes();
        assert_eq!(against(&[], &data), (vec![], vec![fault(Overrun, 0, 0)], 3));
        let data = Stream::new().v(-3).v(1).v(0).bytes();
        assert_eq!(
            against(&[], &data),
            (vec![13], vec![fault(Overrun, 0, 7)], 10)
        );
    }

    /// On a0, or left of it, a1 ends the row; a black run open at a0 is
    /// then what was painted of it, none where it opened at a0.
    #[test]
    fn a_vertical_code_on_a0_or_left_of_it_ends_the_row() {
        let data = Stream::new().v(0).v(-2).v(0).bytes();
        assert_eq!(
            against(&[6, 8], &data),
            (vec![], vec![fault(ZeroRun, 0, 1)], 7)
        );
        let data = Stream::new().v(0).v(-3).v(0).bytes();
        assert_eq!(
            against(&[6, 8], &data),
            (vec![], vec![fault(Backwards, 0, 1)], 8)
        );
        // Left of the row's start.
        let data = Stream::new().v(-1).v(0).bytes();
        assert_eq!(
            against(&[0, 4], &data),
            (vec![], vec![fault(Backwards, 0, 0)], 3)
        );
        // A black run painted by a pass to a0 stays painted to it.
        let data = Stream::new().v(0).pass().v(-2).v(0).bytes();
        let above = [2, 4, 10, 12];
        assert_eq!(
            against(&above, &data),
            (vec![2, 10], vec![fault(ZeroRun, 0, 5)], 11)
        );
    }

    #[test]
    fn a_pass_takes_a0_to_b2_and_ends_the_row_where_there_is_no_b2() {
        let above = [2, 4, 10, 12];
        let data = Stream::new().pass().v(0).v(0).v(0).bytes();
        assert_eq!(against(&above, &data), (vec![10, 12], vec![], 7));
        let data = Stream::new().pass().v(0).bytes();
        assert_eq!(against(&[], &data), (vec![], vec![fault(Pass, 0, 0)], 4));
        // A black run open at a0 is painted to the width.
        let data = Stream::new().v(0).pass().v(0).bytes();
        assert_eq!(
            against(&[2, 4], &data),
            (vec![2], vec![fault(Pass, 0, 1)], 5)
        );
    }

    #[test]
    fn a_horizontal_pair_counts_from_the_first_pixel_at_the_start() {
        let data = Stream::new().h().run(true, 3).run(false, 2).v(0).bytes();
        assert_eq!(against(&[], &data), (vec![3, 5], vec![], 10));
        // Runs of no pixels are runs like any other.
        let data = Stream::new().h().run(true, 0).run(false, 0).v(0).bytes();
        assert_eq!(against(&[], &data), (vec![], vec![], 22));
    }

    /// The second run is read even where the first passed the width, which
    /// is said once.
    #[test]
    fn a_horizontal_pair_reads_its_second_run_past_the_width() {
        let mut stream = Stream::new();
        stream
            .h()
            .run(true, 4)
            .run(false, 2)
            .h()
            .run(true, 4)
            .run(false, 3)
            .v(0);
        let data = stream.bytes();
        assert_eq!(
            row_from(8, &[], false, &data, 0),
            (vec![4, 6], vec![fault(Overrun, 0, 12)], 18)
        );
    }

    /// In black, a0a1 is painted and closed, and a black run opens at a2;
    /// a black first run that ends early is painted to a0, and none where
    /// it opened there.
    #[test]
    fn a_horizontal_pair_in_black_closes_its_run_and_opens_one_at_a2() {
        let data = (Stream::new().v(0).h().run(false, 2).run(true, 3).v(0).v(0)).bytes();
        assert_eq!(against(&[4, 12], &data), (vec![4, 6, 9, 12], vec![], 12));
        let data = Stream::new().v(0).h().zeros(8).ones(5).bytes();
        assert_eq!(
            against(&[4, 12], &data),
            (vec![], vec![fault(Code, 0, 4)], 17)
        );
        let data = Stream::new()
            .v(0)
            .h()
            .run(false, 2)
            .zeros(8)
            .ones(5)
            .bytes();
        assert_eq!(
            against(&[4, 12], &data),
            (vec![4, 6], vec![fault(Code, 0, 6)], 18)
        );
    }

    #[test]
    fn the_extension_prefix_takes_three_bits_more_and_the_row_goes_on() {
        let data = Stream::new()
            .bits(0b000_0001, 7)
            .bits(0b111, 3)
            .v(0)
            .bytes();
        assert_eq!(
            against(&[], &data),
            (vec![], vec![fault(Uncompressed, 0, 0)], 11)
        );
        let data = Stream::new()
            .bits(0b000_0001, 7)
            .bits(0b000, 3)
            .v(-1)
            .v(0)
            .bytes();
        assert_eq!(
            against(&[], &data),
            (vec![15], vec![fault(Extension, 0, 0)], 14)
        );
    }

    /// Seven zeros where a mode code is take twelve bits, an end-of-line
    /// code's where eleven are zeros, and end the row.
    #[test]
    fn seven_zeros_take_twelve_bits_and_end_the_row() {
        let data = Stream::new().zeros(7).ones(6).bytes();
        assert_eq!(against(&[], &data), (vec![], vec![fault(Code, 0, 0)], 12));
        let data = Stream::new().code(END_OF_LINE).v(0).bytes();
        assert_eq!(
            against(&[], &data),
            (vec![], vec![fault(ShortRow, 0, 0)], 12)
        );
        let data = Stream::new().v(0).pass().zeros(7).ones(6).bytes();
        let above = [2, 4, 10, 12];
        assert_eq!(
            against(&above, &data),
            (vec![2, 10], vec![fault(Code, 0, 5)], 17)
        );
    }

    /// The data's end inside a code ends the row there: zeros past it
    /// complete no code.
    #[test]
    fn a_code_cut_by_the_datas_end_ends_the_row_at_the_end() {
        // VL1's first two bits, then the end.
        let data = [0b0000_0001];
        assert_eq!(
            row_from(16, &[], false, &data, 6),
            (vec![], vec![fault(Truncated, 0, 8)], 8)
        );
        // A white run's first three bits.
        let data = [0b1001_1010];
        assert_eq!(
            row_from(8, &[], true, &data, 5),
            (vec![], vec![fault(Truncated, 0, 8)], 8)
        );
        // Seven zeros cut, a black run open at a0 painted to it.
        let data = [0b1000_1000];
        let above = [2, 4, 10, 12];
        assert_eq!(
            row_from(16, &above, false, &data, 0),
            (vec![2, 10], vec![fault(Truncated, 0, 8)], 8)
        );
    }

    #[test]
    fn a_row_coded_alone_is_runs_from_white() {
        let data = Stream::new()
            .run(true, 2)
            .run(false, 4)
            .run(true, 2)
            .bytes();
        assert_eq!(alone(8, &data), (vec![2, 6], vec![], 11));
        let data = Stream::new()
            .run(true, 0)
            .run(false, 2)
            .run(true, 6)
            .bytes();
        assert_eq!(alone(8, &data), (vec![0, 2], vec![], 14));
    }

    /// A row coded alone takes one turn of the decoder's loops a code, and
    /// its codes' bits, whatever its runs: a terminating code alone, a
    /// make-up code and its terminating code, which are read from one look
    /// at the bits, and 2560 once or more before them; a white run, a
    /// black one, and a black one after a white of none. Each paints its
    /// runs.
    #[test]
    fn a_row_coded_alone_takes_a_turn_a_code() {
        for n in lengths_about_the_make_up_codes() {
            for runs in [&[n, 4][..], &[4, n, 4], &[0, n, 4]] {
                let columns = runs.iter().sum();
                let mut s = Stream::new();
                let mut want = Vec::new();
                let mut at = 0;
                for (i, &len) in runs.iter().enumerate() {
                    s.run(i % 2 == 0, len);
                    if i % 2 == 1 && len > 0 {
                        // A black run, closed where it ends before the width.
                        want.push(at);
                        if at + len < columns {
                            want.push(at + len);
                        }
                    }
                    at += len;
                }
                let data = s.bytes();
                let mut reader = Reader::new(&data);
                let mut coding = Line::white(columns);
                let most = columns as usize;
                assert!(
                    one_dimensional(&mut reader, &mut coding, columns, most, 0, &mut ()).is_ok()
                );
                let codes: u64 = runs.iter().map(|&len| codes_of(len)).sum();
                assert_eq!(reader.steps(), codes, "{runs:?}: the turns");
                assert_eq!(reader.bits_read(), s.at(), "{runs:?}: the bits read");
                let changes = &coding.with_sentinels()[..coding.len()];
                assert_eq!(changes, want, "{runs:?}");
            }
        }
    }

    /// A lookup that finds no code takes 12 bits for white and 13 for
    /// black, then every bit through the next one, and ends the row.
    #[test]
    fn a_lookup_that_finds_no_code_takes_its_bits_and_every_bit_through_the_next_one() {
        let data = Stream::new()
            .run(true, 2)
            .code(END_OF_LINE)
            .bits(0b01, 2)
            .bytes();
        assert_eq!(alone(8, &data), (vec![], vec![fault(ShortRow, 0, 4)], 18));
        let mut stream = Stream::new();
        stream
            .run(true, 2)
            .run(false, 4)
            .zeros(8)
            .ones(4)
            .bits(0b001, 3);
        assert_eq!(
            alone(8, &stream.bytes()),
            (vec![2, 6], vec![fault(Code, 0, 7)], 22)
        );
        // No one before the data's end: to it.
        let data = Stream::new().run(true, 2).zeros(8).ones(4).zeros(4).bytes();
        assert_eq!(alone(8, &data), (vec![], vec![fault(Code, 0, 4)], 24));
    }

    /// A run's sum past the width ends the row at the code that passes,
    /// nothing more taken, a make-up code's too; a row's last run that
    /// passes the width ends the row as read, said.
    #[test]
    fn a_run_past_the_width_ends_the_row() {
        let data = Stream::new().run(true, 9).ones(8).bytes();
        assert_eq!(alone(8, &data), (vec![], vec![fault(Overrun, 0, 0)], 5));
        let data = Stream::new().make_up(true, 64).run(true, 0).bytes();
        assert_eq!(alone(32, &data), (vec![], vec![fault(Overrun, 0, 0)], 5));
        let data = Stream::new().run(true, 2).run(false, 7).bytes();
        assert_eq!(alone(8, &data), (vec![2], vec![fault(Overrun, 0, 4)], 9));
        let data = Stream::new()
            .run(true, 2)
            .run(false, 2)
            .run(true, 5)
            .bytes();
        assert_eq!(
            alone(8, &data),
            (vec![2, 4], vec![fault(Overrun, 0, 6)], 10)
        );
    }

    /// After the rows stated nothing is read, no end-of-block pattern
    /// among it: here the pattern is a row's start and a row's codes.
    #[test]
    fn the_rows_stated_end_the_decode_and_no_pattern_is_read() {
        let data = Stream::new()
            .v(0)
            .v(0)
            .code(END_OF_LINE)
            .code(END_OF_LINE)
            .bytes();
        let two = params(Coding::Group4, 16, 2);
        let (pixels, decoded, faults, bits) = read(&data, &two);
        assert_eq!((pixels, faults, bits), (vec![0; 4], vec![], vec![1, 2]));
        assert_eq!((decoded.rows, decoded.read, decoded.end), (2, 1, End::Rows));
        assert!(decoded.is_complete() && decoded.ended());
        let (pixels, decoded, faults, bits) = read(&data, &two.with_rows(3));
        assert_eq!(
            (pixels, faults, bits),
            (vec![0; 6], vec![fault(ShortRow, 2, 14)], vec![1, 2, 26])
        );
        assert_eq!((decoded.rows, decoded.read, decoded.end), (3, 4, End::Rows));
        // No rows stated is no decode; none is the end at once.
        let decoder = Decoder::new(&data, &Params::group4(16, Polarity::BlackIs1), &PDFIUM);
        assert_eq!(decoder.err(), Some(Refused::Pdfium));
        let (pixels, decoded, faults, _) = read(&data, &two.with_rows(0));
        assert_eq!((pixels, faults), (vec![], vec![]));
        assert_eq!((decoded.rows, decoded.read, decoded.end), (0, 0, End::Rows));
    }

    /// The last row stated ends the decode as it's given: a caller that
    /// counts its rows and finishes after the last has the whole decode,
    /// with no call that gives no row; a row short of them it's unfinished,
    /// and where the data ran out first only the call that finds that ends
    /// it.
    #[test]
    fn the_last_row_stated_ends_the_decode_as_it_is_given() {
        // Three white rows, a V(0) each.
        let three = params(Coding::Group4, 16, 3);
        let mut decoder = Decoder::new(&[0xe0], &three, &PDFIUM).unwrap();
        while decoder.next_row().is_some() {}
        let whole = decoder.finish();
        assert_eq!((whole.rows, whole.read, whole.end), (3, 1, End::Rows));
        assert!(whole.is_complete() && whole.ended());
        let after = |rows: u32, data: &[u8], params: &Params| {
            let mut decoder = Decoder::new(data, params, &PDFIUM).unwrap();
            for _ in 0..rows {
                assert!(decoder.next_row().is_some());
            }
            decoder.finish()
        };
        assert_eq!(after(3, &[0xe0], &three), whole);
        let short = after(2, &[0xe0], &three);
        assert_eq!((short.rows, short.end), (2, End::Unfinished));
        assert!(!short.is_complete());
        assert_eq!(after(0, &[0xe0], &three).end, End::Unfinished);
        // No rows stated: ended as it's made, nothing read.
        let none = after(0, &[0xe0], &three.with_rows(0));
        assert_eq!((none.rows, none.read, none.end), (0, 0, End::Rows));

        // Two rows of data where three are stated: the second row doesn't
        // end the decode, and the call after it finds the data's end.
        let short = after(2, &[0xc0], &three);
        assert_eq!((short.rows, short.end), (2, End::Unfinished));
        let (_, decoded, _, _) = read(&[0xc0], &three);
        assert_eq!((decoded.rows, decoded.end), (2, End::Data));
        assert!(!decoded.is_complete());
        // Stated as two, the same two rows end it.
        let two = after(2, &[0xc0], &three.with_rows(2));
        assert_eq!((two.rows, two.read, two.end), (2, 1, End::Rows));
    }

    /// The output cap counts a scan's rows though none is made, so under
    /// the default one a scan of an inline image's data can end short of
    /// PDFium's decoder, which has none; under a cap the rows stated fit it
    /// ends where that does.
    #[test]
    fn the_output_cap_can_end_a_scan_short_of_pdfiums_stop() {
        // An image 65,535 by 65,535, its data a V(0) a row and more.
        let parms = DecodeParms {
            k: -1,
            columns: 65_535,
            ..DecodeParms::default()
        };
        let inline = parms.pdfium_inline_params(65_535, 65_535).unwrap();
        let data = vec![0xff; 9_000];
        let capped = scan(&data, &inline, &PDFIUM).unwrap();
        let rows = (Limits::DEFAULT.output / inline.stride() as u64) as u32;
        assert_eq!(
            (capped.rows, capped.read, capped.end),
            (rows, 4_096, End::Cap(Cap::Output))
        );
        assert!(!capped.is_complete());
        let options = Options::for_params(&inline).with_reading(Reading::Pdfium);
        assert!(
            options.limits.output < 512 << 20 && options.limits.output > Limits::DEFAULT.output
        );
        let whole = scan(&data, &inline, &options).unwrap();
        assert_eq!(
            (whole.rows, whole.read, whole.end),
            (65_535, 8_192, End::Rows)
        );
    }

    /// The output cap ends the decode before anything of a row is read, at
    /// the data's end too.
    #[test]
    fn the_output_cap_is_met_before_anything_of_a_row_is_read() {
        let capped = Options::new(Limits::DEFAULT.with_output(2)).with_reading(Reading::Pdfium);
        let three = params(Coding::Group4, 16, 3);
        let (pixels, decoded, faults, bits) = read_under(&[0b1110_0000], &three, &capped);
        assert_eq!((pixels, faults, bits), (vec![0; 2], vec![], vec![1]));
        assert_eq!(
            (decoded.rows, decoded.read, decoded.end),
            (1, 1, End::Cap(Cap::Output))
        );
        let (_, decoded, faults, _) = read_under(&[0x80], &three, &capped);
        assert_eq!((decoded.end, faults), (End::Cap(Cap::Output), vec![]));
        let (_, decoded, faults, _) = read(&[0x80], &three);
        assert_eq!((decoded.rows, decoded.read, decoded.end), (1, 1, End::Data));
        assert_eq!(faults, [fault(MissingRows, 1, 8)]);
    }

    /// A row with more changes than the working cap allows ends the decode,
    /// and isn't given.
    #[test]
    fn a_row_past_the_working_cap_ends_the_decode() {
        let mut stream = Stream::new();
        stream
            .v(0)
            .h()
            .run(true, 2)
            .run(false, 2)
            .h()
            .run(true, 2)
            .run(false, 2)
            .v(0);
        let small = Options::new(Limits::DEFAULT.with_working(16)).with_reading(Reading::Pdfium);
        let (pixels, decoded, _, _) =
            read_under(&stream.bytes(), &params(Coding::Group4, 16, 2), &small);
        assert_eq!(
            (pixels, decoded.rows, decoded.end),
            (vec![0; 2], 1, End::Cap(Cap::Working))
        );
        assert_eq!(decoded.read, 1);
    }

    /// Before each row, whatever `/EndOfLine` says: eleven zeros or more
    /// and the one after them are taken, nothing where a one comes within
    /// eleven bits, and every bit to the data's end where none comes; at
    /// the data's end no row comes.
    #[test]
    fn the_look_for_a_code_before_a_row() {
        let one = params(Coding::Group3, 8, 1);
        for flagged in [false, true] {
            let one = one.with_end_of_line(flagged);
            let data = Stream::new().code(END_OF_LINE).run(true, 8).bytes();
            let (pixels, decoded, faults, bits) = read(&data, &one);
            let after = if flagged { 24 } else { 17 };
            assert_eq!(
                (pixels, decoded.read, faults, bits),
                (vec![0], 3, vec![], vec![after])
            );
            let data = Stream::new().zeros(20).ones(1).run(true, 8).bytes();
            let (pixels, _, faults, bits) = read(&data, &one);
            let after = if flagged { 32 } else { 26 };
            assert_eq!((pixels, faults, bits), (vec![0], vec![], vec![after]));
            // Ten zeros and a one are the row's: no code.
            let data = Stream::new().zeros(10).ones(1).run(true, 8).bytes();
            let (pixels, _, faults, bits) = read(&data, &one);
            assert_eq!(
                (pixels, faults, bits),
                (vec![0], vec![fault(Code, 0, 0)], vec![15])
            );
        }
        let (pixels, decoded, faults, bits) = read(&[0, 0], &one);
        assert_eq!(
            (pixels, faults, bits),
            (vec![], vec![fault(MissingRows, 0, 16)], vec![])
        );
        assert_eq!((decoded.rows, decoded.read, decoded.end), (0, 2, End::Data));
        assert!(!decoded.is_complete() && !decoded.ended());
        let (_, decoded, faults, _) = read(&[], &one);
        assert_eq!(
            (decoded.read, decoded.end, faults),
            (0, End::Data, vec![fault(MissingRows, 0, 0)])
        );
    }

    /// Where codes are promised, one is taken after each row, the last
    /// too.
    #[test]
    fn a_code_is_taken_after_a_row_where_codes_are_promised() {
        let data = Stream::new().run(true, 8).code(END_OF_LINE).bytes();
        let one = params(Coding::Group3, 8, 1);
        let (_, decoded, _, bits) = read(&data, &one);
        assert_eq!((decoded.read, bits), (1, vec![5]));
        let (_, decoded, _, bits) = read(&data, &one.with_end_of_line(true));
        assert_eq!((decoded.read, bits), (3, vec![17]));
    }

    /// Where rows start on a byte, the bits to it are taken after each row
    /// where they're zeros; where they aren't, nothing is, and no row is put
    /// on a byte again. `Align::EndOfLine` is read as no alignment.
    #[test]
    fn rows_on_a_byte_stop_being_put_on_one_where_the_bits_to_it_arent_zeros() {
        let aligned = params(Coding::Group3, 8, 5).with_align(Align::RowStart);
        let mut stream = Stream::new();
        stream.run(true, 8).pad();
        stream.run(true, 2).run(false, 4).run(true, 2);
        stream.run(true, 8);
        stream.run(true, 2).run(false, 4).run(true, 2).pad();
        stream.run(true, 8);
        let (pixels, decoded, faults, bits) = read(&stream.bytes(), &aligned);
        assert_eq!(pixels, [0, 0x3c, 0, 0x3c, 0]);
        assert_eq!(faults, [fault(Fill, 1, 19), fault(Overrun, 4, 35)]);
        assert_eq!((bits, decoded.read), (vec![8, 19, 24, 35, 43], 6));
        let mut stream = Stream::new();
        stream.run(true, 8).run(true, 8);
        for align in [Align::Unaligned, Align::EndOfLine] {
            let two = params(Coding::Group3, 8, 2).with_align(align);
            let (pixels, _, faults, bits) = read(&stream.bytes(), &two);
            assert_eq!(
                (pixels, faults, bits),
                (vec![0, 0], vec![], vec![5, 10]),
                "{align:?}"
            );
        }
    }

    /// In the mixed coding a tag bit opens each row, the cadence isn't
    /// read, a first row tagged 0 is read against a white row and said in
    /// no fault, and a row coded alone is the row above for the next.
    #[test]
    fn the_mixed_coding_reads_a_tag_before_each_row() {
        let mut stream = Stream::new();
        stream.ones(1).run(true, 2).run(false, 4).run(true, 2);
        stream.zeros(1).v(0).v(0).v(0);
        stream.ones(1).run(true, 8);
        let data = stream.bytes();
        for k in [1, 2, 1000] {
            let (pixels, decoded, faults, bits) =
                read(&data, &params(Coding::Group3Mixed { k }, 8, 3));
            assert_eq!(
                (pixels, faults, bits),
                (vec![0x3c, 0x3c, 0], vec![], vec![12, 16, 22])
            );
            assert_eq!(decoded.read, 3);
        }
        let data = Stream::new().zeros(1).v(0).bytes();
        let (pixels, _, faults, _) = read(&data, &params(Coding::Group3Mixed { k: 2 }, 8, 1));
        assert_eq!((pixels, faults), (vec![0], vec![]));
    }

    /// However a row ended, it's given, and it's the row above for the
    /// next.
    #[test]
    fn every_row_given_is_the_row_above_for_the_next() {
        let mut stream = Stream::new();
        stream.h().run(true, 4).run(false, 2).zeros(7).ones(5);
        stream.v(0).v(0).v(0);
        let (pixels, decoded, faults, _) = read(&stream.bytes(), &params(Coding::Group4, 16, 2));
        assert_eq!(pixels, [0x0c, 0, 0x0c, 0]);
        assert_eq!((decoded.end, faults), (End::Rows, vec![fault(Code, 0, 9)]));
    }

    /// The extension's three bits past the data's end: the row ends at the
    /// data's end, which `read` never passes.
    #[test]
    fn bits_taken_blind_past_the_end_are_never_read() {
        let (pixels, decoded, faults, bits) = read(&[0b0000_0010], &params(Coding::Group4, 16, 2));
        assert_eq!((pixels, bits), (vec![0, 0], vec![8]));
        assert_eq!((decoded.rows, decoded.read, decoded.end), (1, 1, End::Data));
        assert_eq!(faults, [fault(Truncated, 0, 8), fault(MissingRows, 1, 8)]);
    }

    /// `/DamagedRowsBeforeError` applies to nothing under PDFium's reading.
    #[test]
    fn damaged_rows_tolerated_change_nothing() {
        let mut stream = Stream::new();
        stream
            .code(END_OF_LINE)
            .run(true, 2)
            .run(false, 4)
            .run(true, 2);
        stream.code(END_OF_LINE).zeros(9).ones(3);
        stream.code(END_OF_LINE).run(true, 8);
        let data = stream.bytes();
        let codes = params(Coding::Group3, 8, 3).with_end_of_line(true);
        let none = read(&data, &codes);
        for tolerated in [1, 5, u32::MAX] {
            let options = PDFIUM.with_damaged_rows(tolerated);
            assert_eq!(read_under(&data, &codes, &options), none, "{tolerated}");
        }
        assert_eq!(none.0, [0x3c, 0, 0]);
        assert_eq!(none.2, [fault(Code, 1, 35)]);
    }

    /// No fault ends a decode: `decode` gives every row the reading gave,
    /// and is clean where every row stated came and no fault was met.
    #[test]
    fn decode_is_clean_where_every_row_came_with_no_fault() {
        let two = params(Coding::Group4, 16, 2);
        let clean = Stream::new()
            .v(0)
            .h()
            .run(true, 3)
            .run(false, 2)
            .v(0)
            .bytes();
        assert_eq!(decode(&clean, &two, &PDFIUM), Ok(vec![0, 0, 0x18, 0]));
        let damaged = Stream::new().zeros(7).ones(5).v(0).v(0).bytes();
        let Err(Error::Unclean {
            pixels,
            decoded,
            fault: first,
        }) = decode(&damaged, &two, &PDFIUM)
        else {
            panic!("clean");
        };
        assert_eq!(
            (pixels, decoded.end, first),
            (vec![0; 4], End::Rows, Some(fault(Code, 0, 0)))
        );
        let short = Stream::new().v(0).bytes();
        let Err(Error::Unclean {
            pixels,
            decoded,
            fault: first,
        }) = decode(&short, &two, &PDFIUM)
        else {
            panic!("clean");
        };
        assert_eq!(
            (pixels, decoded.end, first),
            (vec![0; 2], End::Data, Some(fault(MissingRows, 1, 8)))
        );
    }

    /// No row count, or more than 65,535 columns, is refused under the
    /// reading, after what's refused under either; any count of rows is
    /// taken.
    #[test]
    fn what_the_reading_refuses() {
        let group4 = Params::group4(16, Polarity::BlackIs1);
        assert_eq!(scan(&[], &group4, &PDFIUM), Err(Refused::Pdfium));
        let wide = Params::group4(65_536, Polarity::BlackIs1).with_rows(1);
        assert_eq!(scan(&[], &wide, &PDFIUM), Err(Refused::Pdfium));
        assert!(scan(&[], &wide, &Options::DEFAULT).is_ok());
        let widest = Params::group4(65_535, Polarity::BlackIs1).with_rows(1);
        assert_eq!(scan(&[0x80], &widest, &PDFIUM).map(|d| d.rows), Ok(1));
        let none = Params::group4(0, Polarity::BlackIs1);
        assert_eq!(scan(&[], &none, &PDFIUM), Err(Refused::Columns));
        // 70,000 white rows of 3 pixels, a V(0) each.
        let tall = Params::group4(3, Polarity::BlackIs1).with_rows(70_000);
        let decoded = scan(&vec![0xff; 8_750], &tall, &PDFIUM).unwrap();
        assert_eq!(
            (decoded.rows, decoded.read, decoded.end),
            (70_000, 8_750, End::Rows)
        );
    }

    /// `DecodeParms::pdfium_params` at each end of the 32-bit integers it reads.
    #[test]
    fn pdfiums_parameters_hold_each_integer_in_32_bits() {
        let parms = DecodeParms {
            columns: 20,
            rows: 6,
            ..DecodeParms::default()
        };
        let at = |k: i64| {
            DecodeParms { k, ..parms }
                .pdfium_params(20, 6)
                .unwrap()
                .coding
        };
        let mixed = |k| Coding::Group3Mixed { k };
        for (k, coding) in [
            (-(1 << 32), Coding::Group3),
            (i64::from(i32::MIN) - 1, Coding::Group3),
            (i64::from(i32::MIN), Coding::Group4),
            (-1, Coding::Group4),
            (0, Coding::Group3),
            (1, mixed(1)),
            (i64::from(i32::MAX), mixed(i32::MAX as u32)),
            (1 << 31, Coding::Group4),
            ((1 << 32) - 1, Coding::Group4),
            (1 << 32, Coding::Group3),
            ((1 << 32) + 2, Coding::Group3),
            (i64::MAX, Coding::Group3),
        ] {
            assert_eq!(at(k), coding, "{k}");
        }
        // The columns, the rows the decoder is made with, which an inline
        // image's end is found with, and the rows an image is drawn from,
        // its height: the two calls the same but in their rows, and refused
        // alike.
        let size = |columns: i64, rows: i64, width: u32, height: u32| {
            let parms = DecodeParms {
                columns,
                rows,
                ..parms
            };
            let inline = parms.pdfium_inline_params(width, height);
            let drawn = parms.pdfium_params(width, height);
            assert_eq!(drawn, inline.map(|p| p.with_rows(height)));
            inline.map(|p| (p.columns, p.rows.unwrap(), drawn.unwrap().rows.unwrap()))
        };
        let refused = Err(Refused::Pdfium);
        assert_eq!(size(0, 0, 20, 6), Ok((20, 6, 6)));
        assert_eq!(size(65_535, 65_535, 20, 6), Ok((65_535, 65_535, 6)));
        assert_eq!(size(65_536, 6, 20, 6), refused);
        assert_eq!(size(20, 65_536, 20, 6), Ok((20, 6, 6)));
        assert_eq!(size(20, 70_000, 20, 70_000), refused);
        assert_eq!(size(-1, 6, 20, 6), refused);
        assert_eq!(size(20, -1, 20, 6), refused);
        assert_eq!(size(1 << 31, 6, 20, 6), refused);
        assert_eq!(size(20, 1 << 31, 20, 6), refused);
        assert_eq!(size((1 << 32) - 1, 6, 20, 6), refused);
        assert_eq!(size(1 << 32, 6, 20, 6), Ok((20, 6, 6)));
        assert_eq!(size(20, 1 << 32, 20, 6), Ok((20, 6, 6)));
        assert_eq!(size(i64::MIN, 6, 20, 6), Ok((20, 6, 6)));
        assert_eq!(size(0, 6, 0, 6), refused);
        assert_eq!(size(0, 6, 65_536, 6), refused);
        assert_eq!(size(1, 1, 1, 1), Ok((1, 1, 1)));
        // An image taller than its /Rows, and shorter: drawn from its own
        // height of rows, its end as an inline image found by /Rows. One
        // taller than PDFium's decoder takes is drawn to its last row where
        // /Rows is within it, and one of no rows from none.
        assert_eq!(size(20, 3, 20, 6), Ok((20, 3, 6)));
        assert_eq!(size(20, 9, 20, 6), Ok((20, 9, 6)));
        assert_eq!(size(3, 40_000, 3, 70_000), Ok((3, 40_000, 70_000)));
        assert_eq!(size(20, 3, 20, 0), Ok((20, 3, 0)));
        assert_eq!(size(20, 0, 20, 0), refused);
        // The flags as given, the polarity, and no damaged row taken.
        let flagged = DecodeParms {
            end_of_line: true,
            encoded_byte_align: true,
            end_of_block: false,
            black_is_1: true,
            damaged_rows_before_error: 9,
            ..parms
        };
        let params = flagged.pdfium_params(20, 6).unwrap();
        assert_eq!(
            params,
            Params::new(Coding::Group3, 20, Polarity::BlackIs1)
                .with_rows(6)
                .with_end_of_line(true)
                .with_align(Align::RowStart)
                .with_end_of_block(false)
        );
        assert_eq!(flagged.pdfium_inline_params(20, 6), Ok(params));
        assert_eq!(parms.pdfium_params(20, 6).unwrap(), Params::from(parms));
    }
}
