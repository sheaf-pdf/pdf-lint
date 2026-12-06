//! The two-dimensional row decoder: a row's codes read, against the row
//! above it, into the row's changing elements, T.6's coding (2.2) undone.

use crate::bits::Reader;
use crate::codes::Mode;
use crate::line::Line;
use crate::tables::{self, BLACK_ENCODE, MODE_BITS, ModeCode, RUN_BITS, RunCode, WHITE_ENCODE};

use super::{Fault, FaultKind, Sink};

/// Why a row wasn't decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// A fault that ends decoding, with the row and the bit it names.
    Fault(Fault),
    /// A change more than a line may hold under the cap it's given.
    Working,
}

/// Reads a row's codes from `reader` into `coding`, against `reference`, the
/// row above it (for a page's first row, the imaginary white row: T.6,
/// 2.2.1), both `columns` wide: `coding` is then the row's changes, closed
/// by its sentinels. The row is row `row` of the data, from 0, which the
/// faults it finds name.
///
/// It reads T.6's three modes (2.2.3) as the encoder writes them: pass, a0
/// to the pixel under b2; vertical, a1 within 3 of b1, a0 to it; horizontal,
/// the runs a0a1 and a1a2, a0 to a2. a0 starts before the first pixel,
/// white, so that a row's first run is a0a1 - 1 (2.2.5.1), and it stays
/// there for as long as no pixel of the row is decoded: where a row that
/// starts black has its change at 0 cancelled, it starts again, and b1 may
/// be a change at 0 again. The row ends once a change at the width has been
/// decoded, as a1 or a2 (2.2.5.2). b1 is found as the encoder finds it, by
/// a cursor on the row above that moves forward two at a time, but for one
/// step back after a vertical code (T.4, 4.2.1.3.1). Positions are `u32`s,
/// `b1 + 3` is taken in an `i64` and a run's sum in a `u64`, so that no
/// width overflows.
///
/// **The line stays strictly ascending whatever the codes say**, which the
/// search for b1 and the painter rest on. A change on a0 (a run of no
/// pixels: a vertical code that lands there, or a run of 0 in a horizontal
/// pair) cancels the line's last change where that's on a0 too, and is put
/// after it where not, after a pass. Either way the row's pixels are
/// determined, and it's [`FaultKind::ZeroRun`], but at the row's start,
/// where a change at 0 is the row starting black, and for the second run
/// of a pair that ends the row. So is a pass with no b2,
/// [`FaultKind::Pass`]: the row ends there, in a0's color. Each of these is
/// given to `sink` as it's met, where it wants faults, and the row goes on.
///
/// A fault that ends decoding is the `Err`, with the bit its code begins at:
/// bits that are no code word, an extension code, a change past the width
/// or left of the one before it, an end-of-line code inside the row. So is
/// the data's end inside the row, [`FaultKind::Truncated`]: bits past the
/// end are read as zeros, which can complete a code that ends in zeros, so
/// where a bit past the end was taken the row, or the fault met, is
/// `Truncated` instead. Zeros that begin no code are counted inside the
/// data alone, and a run's sum is refused the moment it passes what's left
/// of the row, before another code is read, so the bits read past the end
/// are a code's at most, and the work follows the bits read. Where a
/// change would hold `coding` to more than `most` changes, it's
/// [`Stop::Working`]. On an `Err`, `coding` holds what was decoded,
/// unclosed: it's no row.
///
/// **A run of `V(0)` codes is a stretch of the row above, copied.** A
/// `V(0)` is one bit, a one, and after it b1 is the next change of the row
/// above. So where the next eight bits are ones, as many changes as there
/// are ones held are copied at once, and their bits taken, no further than
/// the last change above: a `V(0)` there ends the row, and the ones after
/// it may be the next row's.
pub(super) fn two_dimensional<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    reference: &Line,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
) -> Result<(), Stop> {
    let mut ignored = None;
    two_dimensional_inner::<false, S>(
        reader,
        reference,
        coding,
        columns,
        most,
        row,
        sink,
        &mut ignored,
    )
}

/// Like [`two_dimensional`], and on replaceable `Err(Stop::Fault)` faults
/// (where an EOL can follow in the stream; `Truncated` after valid codes never
/// recovers) records in `open_black` the pixel position of any open black run
/// in `coding` (`Some(at)` with `at < columns`) so [`close_partial`] can close
/// the partially decoded row.
#[allow(clippy::too_many_arguments)]
pub(super) fn two_dimensional_partial<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    reference: &Line,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
    open_black: &mut Option<u32>,
) -> Result<(), Stop> {
    two_dimensional_inner::<true, S>(
        reader, reference, coding, columns, most, row, sink, open_black,
    )
}

/// Closes an unclosed `coding` line left by a mid-row fault so that the
/// decoded prefix stands and the remainder of the row paints white, preserving
/// `Line`'s strictly ascending invariant and working cap `most`.
#[cold]
#[inline(never)]
pub(super) fn close_partial(coding: &mut Line, open_black: Option<u32>, columns: u32, most: usize) {
    if let Some(at) = open_black {
        debug_assert!(at < columns, "open black run at {at} >= {columns}");
        if coding.last() == Some(at) {
            coding.pop();
        } else if !coding.push(at, most) {
            // `Pass` advanced `a0` past `last` while `coding` was already at
            // `most`: drop the unclosed black run so the remainder stays white
            // without exceeding the working cap.
            coding.pop();
        }
    }
    coding.close(columns);
}

#[allow(clippy::too_many_arguments)]
fn two_dimensional_inner<const TRACK_PARTIAL: bool, S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    reference: &Line,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
    open_black: &mut Option<u32>,
) -> Result<(), Stop> {
    if TRACK_PARTIAL {
        *open_black = None;
    }
    let b = reference.with_sentinels();
    let above = reference.len();
    debug_assert_eq!(b[above], columns, "a row above of another width");
    coding.clear();
    // a0, whether its color is black, and the cursor whose change is b1.
    let mut a0 = 0;
    let mut black = false;
    let mut bi = 0;
    loop {
        debug_assert!(bi <= above + 1, "b1's cursor past the line's bound");
        let before = reader.bits_read();
        reader.step();
        if reader.peek(8) == 0xff && bi < above {
            let take = (reader.ones() as usize).min(above - bi);
            if !coding.copy(&b[bi..bi + take], most) {
                return Err(full(reader, row));
            }
            reader.consume(take as u32);
            a0 = b[bi + take - 1];
            black ^= take % 2 == 1;
            bi += take;
        } else {
            match tables::mode(reader.peek(MODE_BITS)) {
                ModeCode::Mode {
                    mode: Mode::Vertical(a1b1),
                    len,
                } => {
                    reader.consume(len.into());
                    let back = u32::from(len);
                    let a1 = i64::from(b[bi]) + i64::from(a1b1);
                    if a1 > i64::from(a0) && a1 < i64::from(columns) {
                        a0 = a1 as u32;
                        if !coding.push(a0, most) {
                            return Err(full(reader, row));
                        }
                    } else if a1 == i64::from(columns) {
                        break;
                    } else {
                        if a1 > i64::from(columns) {
                            if TRACK_PARTIAL && black {
                                *open_black = Some(a0);
                            }
                            return Err(ends(reader, FaultKind::Overrun, row, back));
                        }
                        if a1 < i64::from(a0) {
                            if TRACK_PARTIAL && black {
                                *open_black = Some(a0);
                            }
                            return Err(ends(reader, FaultKind::Backwards, row, back));
                        }
                        if !at_start(a0, coding)
                            && let Err(stop) = said(reader, sink, FaultKind::ZeroRun, row, back)
                        {
                            if TRACK_PARTIAL && black {
                                *open_black = Some(a0);
                            }
                            return Err(stop);
                        }
                        if !on_a0(coding, a0, most) {
                            return Err(full(reader, row));
                        }
                    }
                    black = !black;
                    if at_start(a0, coding) {
                        bi = 0;
                    } else {
                        bi = if bi > 0 { bi - 1 } else { 1 };
                        while b[bi] <= a0 {
                            reader.step();
                            bi += 2;
                        }
                    }
                }
                ModeCode::Mode {
                    mode: Mode::Pass,
                    len,
                } => {
                    reader.consume(len.into());
                    let b2 = b[bi + 1];
                    if b2 >= columns {
                        if let Err(stop) = said(reader, sink, FaultKind::Pass, row, len.into()) {
                            if TRACK_PARTIAL && black {
                                *open_black = Some(a0);
                            }
                            return Err(stop);
                        }
                        break;
                    }
                    a0 = b2;
                    bi += 2;
                }
                ModeCode::Mode {
                    mode: Mode::Horizontal,
                    len,
                } => {
                    reader.consume(len.into());
                    let start = at_start(a0, coding);
                    let first_run = match run(reader, !black, columns - a0, row) {
                        Ok(len) => len,
                        Err(stop) => {
                            if TRACK_PARTIAL && black {
                                *open_black = Some(a0);
                            }
                            return Err(stop);
                        }
                    };
                    let a1 = a0 + first_run;
                    if a1 == a0 {
                        if !start
                            && let Err(stop) =
                                said(reader, sink, FaultKind::ZeroRun, row, zero(!black))
                        {
                            if TRACK_PARTIAL && black {
                                *open_black = Some(a0);
                            }
                            return Err(stop);
                        }
                        if !on_a0(coding, a1, most) {
                            return Err(full(reader, row));
                        }
                    } else if a1 < columns && !coding.push(a1, most) {
                        return Err(full(reader, row));
                    }
                    let second_run = match run(reader, black, columns - a1, row) {
                        Ok(len) => len,
                        Err(stop) => {
                            if TRACK_PARTIAL && !black && a1 < columns {
                                *open_black = Some(a1);
                            }
                            return Err(stop);
                        }
                    };
                    let a2 = a1 + second_run;
                    if a2 == columns {
                        break;
                    }
                    if a2 == a1 {
                        if let Err(stop) = said(reader, sink, FaultKind::ZeroRun, row, zero(black))
                        {
                            if TRACK_PARTIAL && !black {
                                *open_black = Some(a1);
                            }
                            return Err(stop);
                        }
                        if !on_a0(coding, a2, most) {
                            return Err(full(reader, row));
                        }
                    } else if !coding.push(a2, most) {
                        return Err(full(reader, row));
                    }
                    a0 = a2;
                    if at_start(a0, coding) {
                        bi = 0;
                    } else {
                        while b[bi] <= a0 {
                            reader.step();
                            bi += 2;
                        }
                    }
                }
                ModeCode::Extension => {
                    if TRACK_PARTIAL && black {
                        *open_black = Some(a0);
                    }
                    return Err(extension_for_mode(reader, row));
                }
                ModeCode::Zeros => {
                    if TRACK_PARTIAL && black {
                        *open_black = Some(a0);
                    }
                    return Err(zeros_for_mode(reader, row));
                }
            }
        }
        debug_assert!(reader.bits_read() > before, "a turn that took no bit");
    }
    if reader.past_end() {
        return Err(Stop::Fault(truncated(reader, row)));
    }
    coding.close(columns);
    Ok(())
}

/// Whether a0 is still before the row's first pixel: on 0, with no change
/// decoded, or every one cancelled.
#[inline]
pub(super) fn at_start(a0: u32, coding: &Line) -> bool {
    a0 == 0 && coding.last().is_none()
}

/// A change on a0, from a run of no pixels: it cancels the line's last
/// change where that's on a0 too, and is put after it where not (after a
/// pass, or at the row's start), so that the line stays strictly ascending.
/// False where it's put and the line is full.
#[inline]
pub(super) fn on_a0(coding: &mut Line, a0: u32, most: usize) -> bool {
    if coding.last() == Some(a0) {
        coding.pop();
        true
    } else {
        coding.push(a0, most)
    }
}

/// The bits of a run of no pixels of a color: its terminating code alone.
#[inline]
pub(super) fn zero(white: bool) -> u32 {
    let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
    codes.terminating[0].len.into()
}

/// Reads a run of a color: its make-up codes and then its terminating code
/// (T.4, 4.1.1), their runs summed. The sum is refused the moment it passes
/// `left`, at the code that passes it ([`FaultKind::Overrun`]), before
/// another is read.
#[inline]
pub(super) fn run(reader: &mut Reader<'_>, white: bool, left: u32, row: u32) -> Result<u32, Stop> {
    run_from(reader, white, 0, left, row)
}

/// Reads the rest of a run of a color, `made` pixels of it read already,
/// as [`run`] reads a run, `made` counted in the sum.
#[inline]
pub(super) fn run_from(
    reader: &mut Reader<'_>,
    white: bool,
    made: u32,
    left: u32,
    row: u32,
) -> Result<u32, Stop> {
    let mut sum = u64::from(made);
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
            RunCode::Zeros => return Err(zeros_for_run(reader, row)),
        };
        reader.consume(len.into());
        sum += u64::from(run);
        if sum > u64::from(left) {
            return Err(ends(reader, FaultKind::Overrun, row, len.into()));
        }
        if last {
            // At most `left`, a `u32`.
            return Ok(sum as u32);
        }
    }
}

/// The fault of `kind` that ends the row, at the code that ends `back` bits
/// before the reader; or `Truncated` where a bit past the data's end was
/// taken, since the code can then be one the zeros past it complete.
#[cold]
#[inline(never)]
pub(super) fn ends(reader: &Reader<'_>, kind: FaultKind, row: u32, back: u32) -> Stop {
    if reader.past_end() {
        return Stop::Fault(truncated(reader, row));
    }
    let bit = reader.bits_read() - u64::from(back);
    Stop::Fault(Fault { kind, row, bit })
}

/// A change the line hasn't room for under its cap; or `Truncated` where a
/// bit past the data's end was taken, as for a fault.
#[cold]
#[inline(never)]
pub(super) fn full(reader: &Reader<'_>, row: u32) -> Stop {
    if reader.past_end() {
        Stop::Fault(truncated(reader, row))
    } else {
        Stop::Working
    }
}

/// Gives `sink` the fault of `kind`, which doesn't end the row, at the code
/// that ends `back` bits before the reader, where it wants faults; its
/// place is worked out only there. Where a bit past the data's end was
/// taken, the code can be one the zeros past it complete, so nothing is
/// given and the row ends, `Truncated`, as it would at its end.
#[cold]
#[inline(never)]
pub(super) fn said<S: Sink + ?Sized>(
    reader: &Reader<'_>,
    sink: &mut S,
    kind: FaultKind,
    row: u32,
    back: u32,
) -> Result<(), Stop> {
    if reader.past_end() {
        return Err(Stop::Fault(truncated(reader, row)));
    }
    if sink.wants() {
        let bit = reader.bits_read() - u64::from(back);
        sink.fault(Fault { kind, row, bit });
    }
    Ok(())
}

/// The data's end inside a row.
pub(super) fn truncated(reader: &Reader<'_>, row: u32) -> Fault {
    Fault {
        kind: FaultKind::Truncated,
        row,
        bit: reader.data_bits(),
    }
}

/// Which extension the three bits at the low end of `bits` say: 111 the
/// entrance to uncompressed mode (T.6, 2.3.1), the rest none T.6 defines
/// (2.4.1.3).
fn extension(bits: u32) -> FaultKind {
    if bits & 0b111 == 0b111 {
        FaultKind::Uncompressed
    } else {
        FaultKind::Extension
    }
}

/// Where a mode code was to begin and the extension prefix is (T.6,
/// 2.4.1.3): its three bits after it say which, and the data's end before
/// them is `Truncated`.
#[cold]
#[inline(never)]
fn extension_for_mode(reader: &mut Reader<'_>, row: u32) -> Stop {
    let bit = reader.bits_read();
    // The prefix's seven bits, then the three.
    if reader.bits_left() < 10 {
        return Stop::Fault(truncated(reader, row));
    }
    let kind = extension(reader.peek(10));
    Stop::Fault(Fault { kind, row, bit })
}

/// Where a mode code was to begin and seven zeros begin none: then more
/// zeros and a one, which is no code ([`FaultKind::Code`]), or from eleven
/// zeros an end-of-line code inside the row ([`FaultKind::ShortRow`]); or
/// the data's end among them, `Truncated`. The zeros are counted inside the
/// data alone.
#[cold]
#[inline(never)]
fn zeros_for_mode(reader: &mut Reader<'_>, row: u32) -> Stop {
    let bit = reader.bits_read();
    let zeros = reader.skip_zeros();
    if reader.bits_left() == 0 {
        return Stop::Fault(truncated(reader, row));
    }
    debug_assert!(zeros >= 7, "{zeros} zeros where a mode code begins none");
    let kind = if zeros >= 11 {
        FaultKind::ShortRow
    } else {
        FaultKind::Code
    };
    Stop::Fault(Fault { kind, row, bit })
}

/// Where a run's code was to begin and eight zeros begin none: then a one
/// and three bits, the one-dimensional extension prefix and which extension
/// it is (T.4, Table 4); nine or ten zeros and a one, no code; from eleven,
/// an end-of-line code inside the row; or the data's end among them or
/// before the three bits, `Truncated`. The zeros are counted inside the
/// data alone.
#[cold]
#[inline(never)]
pub(super) fn zeros_for_run(reader: &mut Reader<'_>, row: u32) -> Stop {
    let bit = reader.bits_read();
    let zeros = reader.skip_zeros();
    if reader.bits_left() == 0 {
        return Stop::Fault(truncated(reader, row));
    }
    debug_assert!(zeros >= 8, "{zeros} zeros where a run's code begins none");
    let kind = match zeros {
        0..=8 => {
            // The one, then the three.
            if reader.bits_left() < 4 {
                return Stop::Fault(truncated(reader, row));
            }
            extension(reader.peek(4))
        }
        9 | 10 => FaultKind::Code,
        _ => FaultKind::ShortRow,
    };
    Stop::Fault(Fault { kind, row, bit })
}

#[cfg(test)]
pub(super) mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::bits::Writer;
    use crate::codes::Code;
    use crate::encoder;
    use crate::fuzz::Unwanted;
    use crate::line;
    use crate::params::Polarity;
    use crate::reference;
    use crate::tables::{END_OF_LINE, HORIZONTAL, PASS, VERTICAL};

    use FaultKind::{
        Backwards, Code as NoCode, Extension, Overrun, Pass, ShortRow, Truncated, Uncompressed,
        ZeroRun,
    };

    /// Code words put one after another, the bits counted: streams written
    /// by hand.
    pub(crate) struct Stream {
        writer: Writer,
        out: Vec<u8>,
        bits: u64,
    }

    impl Stream {
        pub(crate) fn new() -> Stream {
            Stream {
                writer: Writer::new(),
                out: Vec::new(),
                bits: 0,
            }
        }

        /// Puts the low `len` bits of `bits`, 0 to 64 of them, the highest
        /// first.
        pub(crate) fn bits(&mut self, bits: u64, len: u32) -> &mut Stream {
            let mut left = len;
            while left > 0 {
                let take = left.min(32);
                let chunk = (bits >> (left - take)) & ((1 << take) - 1);
                self.writer.put(chunk as u32, take, &mut self.out);
                left -= take;
            }
            self.bits += u64::from(len);
            self
        }

        pub(crate) fn zeros(&mut self, len: u32) -> &mut Stream {
            for _ in 0..len {
                self.bits(0, 1);
            }
            self
        }

        pub(crate) fn ones(&mut self, len: u32) -> &mut Stream {
            for _ in 0..len {
                self.bits(1, 1);
            }
            self
        }

        pub(crate) fn code(&mut self, code: Code) -> &mut Stream {
            self.bits(code.bits.into(), code.len.into())
        }

        pub(crate) fn v(&mut self, a1b1: i8) -> &mut Stream {
            self.code(VERTICAL[(a1b1 + 3) as usize])
        }

        pub(crate) fn pass(&mut self) -> &mut Stream {
            self.code(PASS)
        }

        pub(crate) fn h(&mut self) -> &mut Stream {
            self.code(HORIZONTAL)
        }

        /// A run's codes, as the encoder's run writer puts them: 2560
        /// while 2560 or more is left, then a make-up code, then always a
        /// terminating code.
        pub(crate) fn run(&mut self, white: bool, len: u32) -> &mut Stream {
            let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
            let mut left = len;
            while left >= 2560 {
                self.code(codes.make_up[40]);
                left -= 2560;
            }
            if left >= 64 {
                self.code(codes.make_up[(left / 64) as usize]);
                left %= 64;
            }
            self.code(codes.terminating[left as usize])
        }

        /// The make-up code of `run`, alone.
        pub(crate) fn make_up(&mut self, white: bool, run: u32) -> &mut Stream {
            let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
            self.code(codes.make_up[(run / 64) as usize])
        }

        /// Zero bits to the end of the byte, if one is begun, as an encoder
        /// pads a row to start the next on a byte.
        pub(crate) fn pad(&mut self) -> &mut Stream {
            self.zeros(((8 - self.bits % 8) % 8) as u32)
        }

        /// The bits put so far.
        pub(crate) fn at(&self) -> u64 {
            self.bits
        }

        /// The bytes, padded with zeros to a whole byte.
        pub(crate) fn bytes(&mut self) -> Vec<u8> {
            self.writer.pad(&mut self.out);
            self.out.clone()
        }
    }

    /// A closed line's changes.
    fn changes(line: &Line) -> Vec<u32> {
        line.with_sentinels()[..line.len()].to_vec()
    }

    /// One row of `data`, from bit `lead`, against `reference`: its changes
    /// or why it stopped, and the bits read.
    fn once<S: Sink>(
        reference: &Line,
        columns: u32,
        data: &[u8],
        lead: u32,
        sink: &mut S,
    ) -> (Result<Vec<u32>, Stop>, u64) {
        let mut reader = Reader::new(data);
        reader.consume(lead);
        let mut coding = Line::white(columns);
        let most = columns as usize;
        let got = two_dimensional(&mut reader, reference, &mut coding, columns, most, 0, sink);
        (got.map(|()| changes(&coding)), reader.bits_read())
    }

    /// What the row decoder makes of `data` from bit `lead`, against the row
    /// above, `above`'s changes, `columns` wide: the row's changes or why it
    /// stopped, the faults it gave a collecting sink in order, and the bits
    /// it read. Under `()`, and under a sink that wants none, which is given
    /// none, the same row or stop from the same bits.
    fn decoded_from(
        columns: u32,
        above: &[u32],
        data: &[u8],
        lead: u32,
    ) -> (Result<Vec<u32>, Stop>, Vec<Fault>, u64) {
        let reference = Line::of(columns, above);
        let mut faults = Vec::new();
        let kept = once(&reference, columns, data, lead, &mut faults);
        let quiet = once(&reference, columns, data, lead, &mut ());
        assert_eq!(quiet, kept, "under ()");
        let mut unwanted = Unwanted::default();
        assert_eq!(once(&reference, columns, data, lead, &mut unwanted), kept);
        assert_eq!(unwanted.0, [], "faults given to a sink that wants none");
        (kept.0, faults, kept.1)
    }

    fn decoded(
        columns: u32,
        above: &[u32],
        data: &[u8],
    ) -> (Result<Vec<u32>, Stop>, Vec<Fault>, u64) {
        decoded_from(columns, above, data, 0)
    }

    /// A fault at `bit` of row 0.
    fn fault(kind: FaultKind, bit: u64) -> Fault {
        Fault { kind, row: 0, bit }
    }

    /// The stop of a fault that ends the row, at `bit` of row 0.
    fn stop(kind: FaultKind, bit: u64) -> Result<Vec<u32>, Stop> {
        Err(Stop::Fault(fault(kind, bit)))
    }

    /// Rows given as their changes, coded by the encoder's row coder one
    /// after another, then an end-of-line code that marks where they end,
    /// padded.
    fn coded(columns: u32, rows: &[&[u32]]) -> Vec<u8> {
        let mut reference = Line::white(columns);
        let mut writer = Writer::new();
        let mut out = Vec::new();
        for changes in rows {
            let coding = Line::of(columns, changes);
            encoder::two_dimensional(&reference, &coding, columns, &mut writer, &mut out);
            reference = coding;
        }
        writer.put(END_OF_LINE.bits.into(), END_OF_LINE.len.into(), &mut out);
        writer.pad(&mut out);
        out
    }

    /// The rows of [`coded`] decoded back, each against the one decoded
    /// before it: each the row it was coded from, no fault, and the
    /// end-of-line code next, so that each row took its own bits and no
    /// more.
    fn decodes_back(columns: u32, rows: &[&[u32]]) {
        let data = coded(columns, rows);
        let mut reader = Reader::new(&data);
        let mut reference = Line::white(columns);
        let mut coding = Line::white(columns);
        let mut faults = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let at = i as u32;
            two_dimensional(
                &mut reader,
                &reference,
                &mut coding,
                columns,
                columns as usize,
                at,
                &mut faults,
            )
            .unwrap_or_else(|stop| panic!("{columns} row {i}: {stop:?}"));
            assert_eq!(changes(&coding), *row, "{columns} row {i}");
            core::mem::swap(&mut reference, &mut coding);
        }
        assert_eq!(reader.peek(12), 1, "{columns}: the bits after the rows");
        assert_eq!(faults, [], "{columns}");
    }

    /// Every pair of rows to 10 pixels wide, 1,398,100 pairs, coded by the
    /// encoder's row coder: each row decodes back to its changes, the
    /// finder's, taking its own bits and no more; and painted under each
    /// polarity, over a row of ones and one of zeros, it's the row's pixels
    /// with the bits past the width 0.
    #[test]
    fn every_pair_of_rows_to_10_wide_decodes_back_and_paints_as_its_pixels() {
        let mut faults = Vec::new();
        let mut out = Vec::new();
        let (mut first, mut second) = (Line::white(16), Line::white(16));
        for columns in 1..=10u32 {
            let stride = (columns as usize).div_ceil(8);
            let pad = stride as u32 * 8 - columns;
            let most = columns as usize;
            let white = Line::white(columns);
            let inside = (u16::MAX << pad) << (16 - stride * 8);
            // Each row of the width, packed under each polarity, and its
            // changes.
            let rows: Vec<([u8; 2], [u8; 2], Line)> = (0..1u16 << columns)
                .map(|pixels| {
                    let black_is_1 = (pixels << pad) << (16 - stride * 8);
                    let packed = black_is_1.to_be_bytes();
                    let mut line = Line::white(columns);
                    line::find(&packed[..stride], columns, Polarity::BlackIs1, &mut line);
                    (packed, (!black_is_1 & inside).to_be_bytes(), line)
                })
                .collect();
            for (i, (_, _, above)) in rows.iter().enumerate() {
                for (j, (black_is_1, white_is_1, below)) in rows.iter().enumerate() {
                    out.clear();
                    let mut writer = Writer::new();
                    encoder::two_dimensional(&white, above, columns, &mut writer, &mut out);
                    encoder::two_dimensional(above, below, columns, &mut writer, &mut out);
                    writer.put(END_OF_LINE.bits.into(), END_OF_LINE.len.into(), &mut out);
                    writer.pad(&mut out);
                    let mut reader = Reader::new(&out);
                    two_dimensional(
                        &mut reader,
                        &white,
                        &mut first,
                        columns,
                        most,
                        0,
                        &mut faults,
                    )
                    .unwrap_or_else(|stop| panic!("{columns} {i:#x} {j:#x}: {stop:?}"));
                    two_dimensional(
                        &mut reader,
                        &first,
                        &mut second,
                        columns,
                        most,
                        1,
                        &mut faults,
                    )
                    .unwrap_or_else(|stop| panic!("{columns} {i:#x} {j:#x}: {stop:?}"));
                    assert_eq!(
                        first.with_sentinels(),
                        above.with_sentinels(),
                        "{columns} {i:#x}"
                    );
                    assert_eq!(
                        second.with_sentinels(),
                        below.with_sentinels(),
                        "{columns} {i:#x} {j:#x}"
                    );
                    assert_eq!(reader.peek(12), 1, "{columns} {i:#x} {j:#x}: the row's end");
                    for (polarity, want) in [
                        (Polarity::BlackIs1, black_is_1),
                        (Polarity::WhiteIs1, white_is_1),
                    ] {
                        for fill in [0xff, 0] {
                            let mut painted = [fill; 2];
                            line::paint(&second, columns, polarity, &mut painted[..stride]);
                            assert_eq!(
                                painted[..stride],
                                want[..stride],
                                "{columns} {j:#x} {polarity:?} over {fill:#x}"
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(faults, []);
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
    /// it to the top of a `u32`, in rows that keep it in horizontal mode
    /// (white `n` then 4 black; 4 white, black `n`, 4 white), decode back.
    #[test]
    fn every_run_to_10_500_and_past_it_to_the_top_decodes_back() {
        for n in (0..=10_500).chain(PAST_10_500) {
            if n + 4 <= u64::from(u32::MAX) {
                decodes_back((n + 4) as u32, &[&[n as u32]]);
            }
            if n > 0 && n + 8 <= u64::from(u32::MAX) {
                decodes_back((n + 8) as u32, &[&[4, (n + 4) as u32]]);
            }
        }
    }

    /// A row all black then one all white, `H`, white 0, black the width,
    /// then `H`, white the width, black 0: at widths to the top, runs of
    /// 2^32 - 1 among them.
    #[test]
    fn one_run_rows_decode_back_at_widths_to_the_top() {
        let widths = [
            1,
            2,
            4,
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
            decodes_back(columns, &[&[0], &[]]);
        }
    }

    /// Rows whose vertical codes cross 32,767, 65,535, 2^31 and run up to
    /// 2^32 - 4, and to the widest width: a first row with one change, then
    /// a row for each offset from 3 left to 3 right, each change that far
    /// from the one above, decode back.
    #[test]
    fn vertical_codes_across_the_widths_decode_back() {
        let offsets = [3i64, -3, -2, 2, 1, -1, 0];
        let edges = [
            (32_767, 32_775),
            (65_535, 65_543),
            (1 << 31, (1 << 31) + 8),
            ((1 << 32) - 4, u64::from(u32::MAX) - 1),
            ((1 << 32) - 1, u64::from(u32::MAX)),
        ];
        for (edge, columns) in edges {
            let first = (edge - 1).min(columns - 4);
            let mut at = vec![first];
            for d in offsets {
                at.push(at.last().unwrap().checked_add_signed(d).unwrap());
            }
            let rows: Vec<[u32; 1]> = at.iter().map(|&x| [x as u32]).collect();
            let rows: Vec<&[u32]> = rows.iter().map(|r| r.as_slice()).collect();
            decodes_back(columns as u32, &rows);
        }
    }

    /// Under `[0, 3]`, `V(0)` is the row starting black, and `VL(3)` lands
    /// on 0 again: it cancels the change at 0, a run of no pixels, and the
    /// row is at its start again, white, so that b1 is the change at 0 once
    /// more. Three `V(0)`s then give `[0, 3]` and the width. The same where
    /// a horizontal pair of two runs of none opens the row.
    #[test]
    fn a_second_change_at_0_puts_the_row_back_at_its_start() {
        let mut s = Stream::new();
        s.v(0);
        let cancel = s.at();
        s.v(-3).v(0).v(0).v(0);
        let (got, faults, read) = decoded(8, &[0, 3], &s.bytes());
        assert_eq!(got, Ok(vec![0, 3]));
        assert_eq!(faults, [fault(ZeroRun, cancel)]);
        assert_eq!(read, s.at());

        let mut s = Stream::new();
        s.h().run(true, 0);
        let second = s.at();
        s.run(false, 0).v(0).v(0).v(0);
        let (got, faults, read) = decoded(8, &[0, 3], &s.bytes());
        assert_eq!(got, Ok(vec![0, 3]));
        assert_eq!(faults, [fault(ZeroRun, second)]);
        assert_eq!(read, s.at());

        // Back at the start, the row starts black again by a vertical code:
        // under `[2, 3]`, `VL(2)` from 2 to 0, `VL(3)` from 3 to 0 again,
        // `VL(2)` from 2 to 0 a third time, `V(0)` at 3 and at the width.
        let mut s = Stream::new();
        s.v(-2);
        let cancel = s.at();
        s.v(-3).v(-2).v(0).v(0);
        let (got, faults, read) = decoded(8, &[2, 3], &s.bytes());
        assert_eq!(got, Ok(vec![0, 3]));
        assert_eq!(faults, [fault(ZeroRun, cancel)]);
        assert_eq!(read, s.at());
    }

    /// A pass moves a0 and adds no change, so a change then decoded on a0
    /// has nothing of the row to cancel: under `[2, 4, 5, 6]`, a pass to 4,
    /// then `VL(1)` on 4 is a change there, a run of no pixels, and `V(0)`
    /// at 6 and at the width give `[4, 6]`. The same by a horizontal pair
    /// whose first run is none.
    #[test]
    fn a_change_on_a0_after_a_pass_is_added() {
        let mut s = Stream::new();
        s.pass();
        let on_a0 = s.at();
        s.v(-1).v(0).v(0);
        let (got, faults, read) = decoded(8, &[2, 4, 5, 6], &s.bytes());
        assert_eq!(got, Ok(vec![4, 6]));
        assert_eq!(faults, [fault(ZeroRun, on_a0)]);
        assert_eq!(read, s.at());

        let mut s = Stream::new();
        s.pass().h();
        let on_a0 = s.at();
        s.run(true, 0).run(false, 2).v(0);
        let (got, faults, _) = decoded(8, &[2, 4, 5, 6], &s.bytes());
        assert_eq!(got, Ok(vec![4, 6]));
        assert_eq!(faults, [fault(ZeroRun, on_a0)]);

        // With a change of the row before the pass, which stays: under
        // `[1, 3, 5, 7, 9]`, `V(0)` at 1, a pass to 5, black, `VL(2)` from 7
        // to 5 is a change to white there, and `V(0)` at 9 and at the width.
        let mut s = Stream::new();
        s.v(0).pass();
        let on_a0 = s.at();
        s.v(-2).v(0).v(0);
        let (got, faults, read) = decoded(12, &[1, 3, 5, 7, 9], &s.bytes());
        assert_eq!(got, Ok(vec![1, 5, 9]));
        assert_eq!(faults, [fault(ZeroRun, on_a0)]);
        assert_eq!(read, s.at());
    }

    /// A pass whose b2 is the row's end has nothing to pass: the row ends
    /// there, in a0's color, `Pass`. So with b1 above and no b2, with
    /// neither, and in a black run.
    #[test]
    fn a_pass_with_no_b2_ends_the_row_in_a0s_color() {
        let cases: [(&[u32], &[i8], &[u32]); 4] = [
            // b1 at 3, no b2: a white row.
            (&[3], &[], &[]),
            // Neither: a white row.
            (&[], &[], &[]),
            // Black from 2 under `[2]`: b1 isn't there either.
            (&[2], &[0], &[2]),
            // Black from 2 under `[2, 5]`: b1 at 5, no b2.
            (&[2, 5], &[0], &[2]),
        ];
        for (above, before, row) in cases {
            let mut s = Stream::new();
            for &a1b1 in before {
                s.v(a1b1);
            }
            let pass = s.at();
            s.pass();
            let (got, faults, read) = decoded(8, above, &s.bytes());
            assert_eq!(got.as_deref(), Ok(row), "{above:?}");
            assert_eq!(faults, [fault(Pass, pass)], "{above:?}");
            assert_eq!(read, s.at(), "{above:?}");
        }
    }

    /// Each place a run of no pixels can be, and a pass with nothing to
    /// pass, in one row: each given to the sink as it's met, with its bit,
    /// and the row's pixels as they're determined.
    #[test]
    fn faults_that_dont_end_a_row_go_to_the_sink_in_order() {
        let mut s = Stream::new();
        let mut want = Vec::new();
        // Black from 3 to 5.
        s.h().run(true, 3).run(false, 2);
        // A first run of none, which cancels the change at 5, then black to
        // 9: black from 3 to 9.
        s.h();
        want.push(fault(ZeroRun, s.at()));
        s.run(true, 0).run(false, 4);
        // White 2 then black none: the change at 11 and its cancel.
        s.h().run(true, 2);
        want.push(fault(ZeroRun, s.at()));
        s.run(false, 0);
        // `VL(3)` from the width, 20, to 17, then `VL(3)` again, on a0,
        // which cancels it.
        s.v(-3);
        want.push(fault(ZeroRun, s.at()));
        s.v(-3);
        // A pass with nothing above: the row ends white from 17.
        want.push(fault(Pass, s.at()));
        s.pass();
        let (got, faults, read) = decoded(20, &[], &s.bytes());
        assert_eq!(got, Ok(vec![3, 9]));
        assert_eq!(faults, want);
        assert_eq!(read, s.at());
    }

    /// Ten thousand horizontal pairs of two runs of none, each a change on
    /// a0 and its cancel: two faults each, and the row the same as without
    /// them.
    #[test]
    fn a_flood_of_runs_of_none_changes_nothing_of_the_row() {
        let mut s = Stream::new();
        s.h().run(true, 3).run(false, 2);
        let mut want = Vec::new();
        for _ in 0..10_000 {
            s.h();
            want.push(fault(ZeroRun, s.at()));
            s.run(true, 0);
            want.push(fault(ZeroRun, s.at()));
            s.run(false, 0);
        }
        s.v(0);
        let (got, faults, read) = decoded(20, &[], &s.bytes());
        assert_eq!(got, Ok(vec![3, 5]));
        assert_eq!(faults, want);
        assert_eq!(read, s.at());
    }

    /// The runs of no pixels a row may have, and the rows that start black,
    /// are no fault: a row's first white run, by a horizontal code or a
    /// vertical one that lands on 0; and the second run of a pair that ends
    /// the row.
    #[test]
    fn the_runs_of_no_pixels_a_row_may_have_are_no_fault() {
        let mut cases: Vec<(&[u32], Stream, Vec<u32>)> = Vec::new();
        // Black from 0 to 5, then the width.
        let mut s = Stream::new();
        s.h().run(true, 0).run(false, 5).v(0);
        cases.push((&[], s, vec![0, 5]));
        // All black.
        let mut s = Stream::new();
        s.h().run(true, 0).run(false, 10);
        cases.push((&[], s, vec![0]));
        // All white, then black none at the width.
        let mut s = Stream::new();
        s.h().run(true, 10).run(false, 0);
        cases.push((&[], s, vec![]));
        // White 4, black to the width, white none at it.
        let mut s = Stream::new();
        s.h()
            .run(true, 4)
            .run(false, 2)
            .h()
            .run(true, 4)
            .run(false, 0);
        cases.push((&[], s, vec![4, 6]));
        // `V(0)` on a change at 0 above, and `VL(2)` from 2 to 0.
        let mut s = Stream::new();
        s.v(0).v(0).v(0);
        cases.push((&[0, 4], s, vec![0, 4]));
        let mut s = Stream::new();
        s.v(-2).v(0);
        cases.push((&[2], s, vec![0]));
        for (above, mut s, row) in cases {
            let (got, faults, read) = decoded(10, above, &s.bytes());
            assert_eq!(got, Ok(row), "{above:?}");
            assert_eq!(faults, [], "{above:?}");
            assert_eq!(read, s.at(), "{above:?}");
        }
    }

    /// Bits that are no code word, at a mode's place and at each color's
    /// run's place, at each count of zeros that begins none; and an
    /// end-of-line code at each: `Code` and `ShortRow` at the first zero.
    #[test]
    fn zeros_that_begin_no_code_end_the_row_where_they_begin() {
        for zeros in 7..=40 {
            let kind = if zeros >= 11 { ShortRow } else { NoCode };
            // At the row's start, and after a change.
            for before in [0, 1] {
                let mut s = Stream::new();
                if before == 1 {
                    s.v(0);
                }
                let at = s.at();
                s.zeros(zeros).ones(1).v(0);
                let (got, faults, _) = decoded(10, &[5], &s.bytes());
                assert_eq!(got, stop(kind, at), "{zeros} {before}");
                assert_eq!(faults, []);
            }
        }
        for zeros in 9..=40 {
            let kind = if zeros >= 11 { ShortRow } else { NoCode };
            for white in [true, false] {
                let mut s = Stream::new();
                s.h();
                if !white {
                    s.run(true, 2);
                }
                let at = s.at();
                s.zeros(zeros).ones(1).run(true, 1);
                let (got, _, _) = decoded(10, &[], &s.bytes());
                assert_eq!(got, stop(kind, at), "{zeros} {white}");
            }
        }
    }

    /// Both extension prefixes, at a mode's place (six zeros and a one) and
    /// at each color's run's place (eight and a one), with each three bits
    /// after them: 111 the entrance to uncompressed mode, the rest an
    /// extension, at the prefix's first bit.
    #[test]
    fn extension_codes_end_the_row_at_their_prefix() {
        for which in 0..8u64 {
            let kind = if which == 7 { Uncompressed } else { Extension };
            let mut s = Stream::new();
            s.v(0);
            let at = s.at();
            s.bits(0b000_0001, 7).bits(which, 3).v(0);
            let (got, _, _) = decoded(10, &[5], &s.bytes());
            assert_eq!(got, stop(kind, at), "{which}");
            for white in [true, false] {
                let mut s = Stream::new();
                s.h();
                if !white {
                    s.run(true, 2);
                }
                let at = s.at();
                s.bits(0b0_0000_0001, 9).bits(which, 3).ones(8);
                let (got, _, _) = decoded(10, &[], &s.bytes());
                assert_eq!(got, stop(kind, at), "{which} {white}");
            }
        }
    }

    /// A change past the width, four ways, each at the code that makes it:
    /// a run past it, a pair whose second run passes it, a second run after
    /// the first reached it, and a vertical code; and a vertical code that
    /// lands on the width ends the row.
    #[test]
    fn a_change_past_the_width_ends_the_row_at_its_code() {
        // White 11 in a row of 10.
        let mut s = Stream::new();
        s.h();
        let at = s.at();
        s.run(true, 11).run(false, 0);
        assert_eq!(decoded(10, &[], &s.bytes()).0, stop(Overrun, at));
        // White 6, black 5.
        let mut s = Stream::new();
        s.h().run(true, 6);
        let at = s.at();
        s.run(false, 5);
        assert_eq!(decoded(10, &[], &s.bytes()).0, stop(Overrun, at));
        // White 10, black 1.
        let mut s = Stream::new();
        s.h().run(true, 10);
        let at = s.at();
        s.run(false, 1);
        assert_eq!(decoded(10, &[], &s.bytes()).0, stop(Overrun, at));
        // Black from 4 to 8, then white 3 from it.
        let mut s = Stream::new();
        s.h().run(true, 4).run(false, 4).h();
        let at = s.at();
        s.run(true, 3).run(false, 0);
        assert_eq!(decoded(10, &[], &s.bytes()).0, stop(Overrun, at));
        // `VR(3)` from 8, `VR(1)` from the width, and `VR(2)` from 9 after a
        // change.
        let vertical: [(&[u32], &[i8], i8); 3] =
            [(&[8], &[], 3), (&[], &[], 1), (&[2, 9], &[0], 2)];
        for (above, before, past) in vertical {
            let mut s = Stream::new();
            for &a1b1 in before {
                s.v(a1b1);
            }
            let at = s.at();
            s.v(past);
            assert_eq!(
                decoded(10, above, &s.bytes()).0,
                stop(Overrun, at),
                "{above:?}"
            );
        }
        // `VR(3)` from 7 lands on the width: the row ends.
        let mut s = Stream::new();
        s.v(3);
        assert_eq!(decoded(10, &[7], &s.bytes()), (Ok(vec![]), vec![], 7));
    }

    /// A chain of make-up codes is refused at the code whose run first
    /// passes what's left of the row, and nothing after it is read: whether
    /// more make-up codes follow, bits that are no code, or the data's end.
    #[test]
    fn a_make_up_chain_is_refused_at_the_code_that_passes_the_width() {
        for white in [true, false] {
            for after in 0..3 {
                let mut s = Stream::new();
                s.h();
                if !white {
                    s.run(true, 2);
                }
                // 64, 128, 192: within 200 (or 198); 256 isn't.
                s.make_up(white, 64).make_up(white, 64).make_up(white, 64);
                let at = s.at();
                s.make_up(white, 64);
                let end = s.at();
                match after {
                    0 => {
                        for _ in 0..4_000 {
                            s.make_up(white, 2560);
                        }
                    }
                    1 => {
                        s.zeros(9).ones(1);
                    }
                    _ => {}
                }
                let (got, _, read) = decoded(200, &[], &s.bytes());
                assert_eq!(got, stop(Overrun, at), "{white} {after}");
                assert_eq!(read, end, "{white} {after}");
            }
        }
    }

    /// A change left of the one before it, and one left of the row's start,
    /// each by a vertical code: `Backwards`, at the code.
    #[test]
    fn a_change_left_of_a0_ends_the_row_at_its_code() {
        let cases: [(&[u32], &[i8], i8); 5] = [
            // Black from 5; then b1 is 6, and 3 is left of 5.
            (&[5, 6], &[0], -3),
            // A pass to 4; then b1 is 5, and 2 is left of 4.
            (&[2, 4, 5], &[], -3),
            // Left of 0, from 1 and from 0.
            (&[1], &[], -3),
            (&[0], &[], -1),
            (&[2], &[], -3),
        ];
        for (above, before, back) in cases {
            let mut s = Stream::new();
            if above == [2, 4, 5] {
                s.pass();
            }
            for &a1b1 in before {
                s.v(a1b1);
            }
            let at = s.at();
            s.v(back).v(0);
            assert_eq!(
                decoded(10, above, &s.bytes()).0,
                stop(Backwards, at),
                "{above:?}"
            );
        }
    }

    /// Rows that decode into their changes, each as the reference coder
    /// writes them, their bits: vertical codes each way, a pass, horizontal
    /// codes with make-up codes, a row that starts black, and one whose last
    /// code ends in three zeros (white 3, `1000`).
    fn rows_of_every_mode() -> [(u32, &'static [u32], &'static [u32]); 4] {
        [
            (
                2000,
                &[10, 15, 300, 302, 1500, 1600],
                &[10, 13, 299, 302, 1999],
            ),
            (
                2000,
                &[10, 15, 300, 302, 1500, 1600],
                &[10, 13, 299, 302, 700, 1999],
            ),
            (300, &[], &[0, 200]),
            (50, &[2, 40], &[2, 47]),
        ]
    }

    /// A row as its pixels, black `true`.
    fn pixels(columns: u32, changes: &[u32]) -> Vec<bool> {
        (0..columns)
            .map(|x| changes.iter().filter(|&&c| c <= x).count() % 2 == 1)
            .collect()
    }

    /// The data ending at each bit of a row, the data before the row a lead
    /// of ones that puts its end on a byte's: the row is `Truncated`, at the
    /// data's end, wherever that is, inside a code or in a code's trailing
    /// zeros, which the zeros past the end would complete; and at the row's
    /// last bit, the row.
    #[test]
    fn the_data_ending_at_any_bit_of_a_row_truncates_it() {
        for (columns, above, row) in rows_of_every_mode() {
            let mut bits = Vec::new();
            reference::row(&pixels(columns, above), &pixels(columns, row), &mut bits);
            for cut in 0..=bits.len() {
                let lead = (8 - cut % 8) % 8;
                let mut cut_bits = vec![true; lead];
                cut_bits.extend_from_slice(&bits[..cut]);
                let data = reference::bytes(&cut_bits);
                assert_eq!(data.len() * 8, lead + cut);
                let (got, _, _) = decoded_from(columns, above, &data, lead as u32);
                let want = if cut == bits.len() {
                    Ok(row.to_vec())
                } else {
                    stop(Truncated, (lead + cut) as u64)
                };
                assert_eq!(
                    got,
                    want,
                    "{columns} {row:?} cut at {cut} of {}",
                    bits.len()
                );
            }
        }
    }

    /// Data that ends among zeros that begin no code, or before an extension
    /// code's three bits: `Truncated`, at the data's end, and the zeros
    /// aren't counted past it.
    #[test]
    fn the_data_ending_among_zeros_or_an_extensions_bits_truncates_the_row() {
        for zeros in 1..=24 {
            // At a mode's place, and at a run's.
            for h in [false, true] {
                let mut s = Stream::new();
                s.v(0);
                if h {
                    s.h();
                }
                s.zeros(zeros);
                let data = s.bytes();
                let (got, _, read) = decoded(10, &[5], &data);
                let end = data.len() as u64 * 8;
                assert_eq!(got, stop(Truncated, end), "{zeros} {h}");
                assert!(read <= end, "{zeros} {h}: {read}");
            }
        }
        // Each prefix whole and its three bits cut, the data's end on a
        // byte's by a lead of ones before the row.
        for cut in 0..3 {
            let lead = (8 - (7 + cut) % 8) % 8;
            let mut s = Stream::new();
            s.ones(lead).bits(0b000_0001, 7).ones(cut);
            let data = s.bytes();
            assert_eq!(data.len() as u32 * 8, lead + 7 + cut);
            let (got, _, _) = decoded_from(10, &[], &data, lead);
            assert_eq!(got, stop(Truncated, data.len() as u64 * 8), "{cut}");
            for white in [true, false] {
                let before = if white { 3 } else { 3 + 4 };
                let lead = (8 - (before + 9 + cut) % 8) % 8;
                let mut s = Stream::new();
                s.ones(lead).h();
                if !white {
                    s.run(true, 2);
                }
                s.bits(0b0_0000_0001, 9).ones(cut);
                let data = s.bytes();
                assert_eq!(data.len() as u32 * 8, lead + before + 9 + cut);
                let (got, _, _) = decoded_from(10, &[], &data, lead);
                assert_eq!(got, stop(Truncated, data.len() as u64 * 8), "{cut} {white}");
            }
        }
    }

    /// A vertical code that lands on a0 is a `ZeroRun`, but the codes of a1
    /// left of b1, `VL(1)` to `VL(3)`, each end in a 0, which the zeros past
    /// the data's end complete: where the data ends before that 0, the code
    /// isn't the data's, so nothing is given and the row is `Truncated` at
    /// the data's end. Under `[4, 4 + k]`, `V(0)` at 4 and `VL(k)` back on
    /// it: whole, the `ZeroRun` at the `VL(k)`, and `V(0)` at the width ends
    /// the row white.
    #[test]
    fn a_change_on_a0_by_a_code_the_data_ends_inside_gives_no_fault() {
        for k in 1..=3u32 {
            let above = [4, 4 + k];
            let code = VERTICAL[3 - k as usize];
            assert_eq!(code.bits & 1, 0, "VL({k})");
            let mut s = Stream::new();
            s.v(0);
            let on_a0 = s.at();
            s.code(code).v(0);
            let (got, faults, read) = decoded(10, &above, &s.bytes());
            assert_eq!(got, Ok(vec![]), "VL({k})");
            assert_eq!(faults, [fault(ZeroRun, on_a0)], "VL({k})");
            assert_eq!(read, s.at(), "VL({k})");
            // The code cut before its last 0, the data's end on a byte's by
            // a lead of ones before the row.
            let len = u32::from(code.len);
            let lead = (8 - len % 8) % 8;
            let mut s = Stream::new();
            s.ones(lead).v(0).bits((code.bits >> 1).into(), len - 1);
            let data = s.bytes();
            assert_eq!(data.len() as u32 * 8, lead + len);
            let (got, faults, _) = decoded_from(10, &above, &data, lead);
            assert_eq!(got, stop(Truncated, data.len() as u64 * 8), "VL({k})");
            assert_eq!(faults, [], "VL({k})");
        }
    }

    /// The rows the reference coder writes of each mode decode: the row
    /// named in a fault is the row given.
    #[test]
    fn the_rows_of_every_mode_decode_and_a_fault_names_its_row() {
        for (columns, above, row) in rows_of_every_mode() {
            let mut bits = Vec::new();
            reference::row(&pixels(columns, above), &pixels(columns, row), &mut bits);
            let (got, faults, read) = decoded(columns, above, &reference::bytes(&bits));
            assert_eq!(got.as_deref(), Ok(row));
            assert_eq!((faults, read), (vec![], bits.len() as u64));
        }
        let reference = Line::white(10);
        let mut coding = Line::white(10);
        let data = Stream::new().v(1).bytes();
        let mut reader = Reader::new(&data);
        let got = two_dimensional(&mut reader, &reference, &mut coding, 10, 10, 9, &mut ());
        let fault = Fault {
            kind: Overrun,
            row: 9,
            bit: 0,
        };
        assert_eq!(got, Err(Stop::Fault(fault)));
    }

    /// A run of `V(0)` codes copies the row above: rows of 6,000 changes,
    /// more than a line has room for at first, each 6,001 one bits, the
    /// last at the width, the next row's ones after it; from each of a
    /// byte's eight places, so that the copies cross the reader's loads
    /// everywhere. Each row ends at its own last bit.
    #[test]
    fn a_run_of_v0_codes_copies_the_row_above_to_the_rows_end() {
        let columns = 20_000;
        let above: Vec<u32> = (0..6_000).map(|i| 3 * i + 1).collect();
        let reference = Line::of(columns, &above);
        for lead in 0..8 {
            let mut s = Stream::new();
            s.ones(lead);
            s.ones(3 * 6_001);
            s.code(END_OF_LINE);
            let data = s.bytes();
            let mut reader = Reader::new(&data);
            reader.consume(lead);
            let (mut first, mut second) = (Line::white(columns), Line::white(columns));
            two_dimensional(
                &mut reader,
                &reference,
                &mut first,
                columns,
                20_000,
                0,
                &mut (),
            )
            .unwrap();
            assert_eq!(changes(&first), above, "{lead}");
            assert_eq!(reader.bits_read(), u64::from(lead) + 6_001, "{lead}");
            for row in 1..3 {
                two_dimensional(
                    &mut reader,
                    &first,
                    &mut second,
                    columns,
                    20_000,
                    row,
                    &mut (),
                )
                .unwrap();
                assert_eq!(changes(&second), above, "{lead} {row}");
                core::mem::swap(&mut first, &mut second);
            }
            assert_eq!(reader.bits_read(), u64::from(lead) + 3 * 6_001, "{lead}");
            assert_eq!(reader.peek(12), 1, "{lead}");
        }
        // Rows like the one above but at every 97th change, moved a pixel
        // right or left, so that runs of `V(0)` of each length are broken by
        // other codes at every place in a load.
        let mut rows: Vec<Vec<u32>> = vec![above.clone()];
        for shift in [1i64, -1] {
            let moved: Vec<u32> = (above.iter().enumerate())
                .map(|(i, &c)| {
                    if i % 97 == 50 {
                        c.checked_add_signed(shift as i32).unwrap()
                    } else {
                        c
                    }
                })
                .collect();
            rows.push(moved);
            rows.push(above.clone());
        }
        let rows: Vec<&[u32]> = rows.iter().map(Vec::as_slice).collect();
        decodes_back(columns, &rows);
    }

    /// A row with more changes than its cap stops short, `Working`, by a
    /// change at a time or by a copy; with room for them, it decodes. Where
    /// the change past the cap is put by a code the zeros past the data's
    /// end complete, the cap isn't met in the data: `Truncated`.
    #[test]
    fn a_row_with_more_changes_than_the_cap_stops_short() {
        let columns = 20_000;
        let row: Vec<u32> = (0..5_000).map(|i| 3 * i + 1).collect();
        let data = coded(columns, &[&row]);
        let white = Line::white(columns);
        for most in [4_500, 4_999, 5_000, 5_001] {
            let mut first = Line::white(columns);
            let got = two_dimensional(
                &mut Reader::new(&data),
                &white,
                &mut first,
                columns,
                most,
                0,
                &mut (),
            );
            if most < 5_000 {
                assert_eq!(got, Err(Stop::Working), "{most}");
            } else {
                assert_eq!(got, Ok(()), "{most}");
                assert_eq!(changes(&first), row, "{most}");
            }
        }
        // By the copy alone: the row above again, 5,001 one bits.
        let reference = Line::of(columns, &row);
        let ones = Stream::new().ones(5_001).bytes();
        for (most, want) in [
            (4_500, Err(Stop::Working)),
            (4_999, Err(Stop::Working)),
            (5_000, Ok(())),
        ] {
            let mut coding = Line::white(columns);
            let got = two_dimensional(
                &mut Reader::new(&ones),
                &reference,
                &mut coding,
                columns,
                most,
                1,
                &mut (),
            );
            assert_eq!(got, want, "{most}");
        }
        // After the copy of 4,500, the 4,501st change by `VL(1)`, `010`, and
        // by a pair's white 3, `001` then `1000`: whole, `Working`; cut after
        // the code's last 1, the data's end on a byte's by a lead of ones
        // before the row, `Truncated` at the data's end.
        for (bits, len, kept) in [(0b010, 3, 2), (0b001_1000, 7, 4)] {
            for cut in [false, true] {
                let (bits, len) = if cut {
                    (bits >> (len - kept), kept)
                } else {
                    (bits, len)
                };
                let lead = (8 - (4_500 + len) % 8) % 8;
                let data = Stream::new().ones(lead).ones(4_500).bits(bits, len).bytes();
                let mut reader = Reader::new(&data);
                reader.consume(lead);
                let mut coding = Line::white(columns);
                let got = two_dimensional(
                    &mut reader,
                    &reference,
                    &mut coding,
                    columns,
                    4_500,
                    0,
                    &mut (),
                );
                let want = if cut {
                    Err(Stop::Fault(fault(Truncated, data.len() as u64 * 8)))
                } else {
                    Err(Stop::Working)
                };
                assert_eq!(got, want, "{bits:#b} {len}");
            }
        }
    }

    /// At the widest width, `u32::MAX` columns, with overflow checks on:
    /// vertical codes at the top and past it, a white run of 2^32 - 1 and a
    /// black pixel past it, a pass near the top and one with no b2.
    #[test]
    fn rows_of_the_widest_width_decode_with_nothing_overflowing() {
        let top = u32::MAX;
        let mut s = Stream::new();
        s.v(3).v(0);
        assert_eq!(decoded(top, &[top - 4], &s.bytes()).0, Ok(vec![top - 1]));
        let mut s = Stream::new();
        s.v(-3).v(0);
        assert_eq!(decoded(top, &[], &s.bytes()).0, Ok(vec![top - 3]));
        let mut s = Stream::new();
        s.v(3);
        assert_eq!(decoded(top, &[], &s.bytes()).0, stop(Overrun, 0));
        let mut s = Stream::new();
        s.v(0).v(3);
        assert_eq!(decoded(top, &[top - 1], &s.bytes()).0, stop(Overrun, 1));

        let mut s = Stream::new();
        s.h().run(true, top).run(false, 0);
        assert_eq!(decoded(top, &[], &s.bytes()).0, Ok(vec![]));
        let mut s = Stream::new();
        s.h().run(true, top);
        let at = s.at();
        s.run(false, 1);
        assert_eq!(decoded(top, &[], &s.bytes()).0, stop(Overrun, at));
        let mut s = Stream::new();
        s.h().run(true, top - 1).run(false, 1);
        assert_eq!(decoded(top, &[], &s.bytes()).0, Ok(vec![top - 1]));

        let mut s = Stream::new();
        s.pass().v(0);
        assert_eq!(decoded(top, &[top - 2, top - 1], &s.bytes()).0, Ok(vec![]));
        let mut s = Stream::new();
        s.pass();
        let (got, faults, _) = decoded(top, &[top - 1], &s.bytes());
        assert_eq!((got, faults), (Ok(vec![]), vec![fault(Pass, 0)]));
    }

    /// An extension code with exactly 10 bits left in the input (7-bit prefix
    /// plus 3 extension bits, zero trailing bits) reports `Uncompressed` or
    /// `Extension`, while 9 bits left reports `Truncated`.
    #[test]
    fn extension_at_exact_ten_bits_left_is_not_truncated() {
        // 6-bit V(-2) (`000010`) + 10-bit extension = 16 bits (2 exact bytes).
        let uncomp = [0b0000_1000, 0b0000_1111];
        assert_eq!(
            decoded(16, &[4], &uncomp).0,
            stop(FaultKind::Uncompressed, 6)
        );
        let ext = [0b0000_1000, 0b0000_1000];
        assert_eq!(decoded(16, &[4], &ext).0, stop(FaultKind::Extension, 6));
        // 7-bit V(-3) (`0000010`) + 9 bits remaining = 16 bits -> `Truncated`.
        let short = [0b0000_0100, 0b0000_0111];
        assert_eq!(decoded(16, &[4], &short).0, stop(FaultKind::Truncated, 16));
    }
}
