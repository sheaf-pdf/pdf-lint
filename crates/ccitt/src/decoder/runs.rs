//! The one-dimensional row decoder: a row coded alone, T.4's runs of white
//! and black in turn (4.1.1), read into the row's changing elements.

use crate::bits::Reader;
use crate::line::Line;
use crate::tables::{self, RUN_BITS, RunCode};

use super::row::{
    Stop, at_start, ends, full, on_a0, run_from, said, truncated, zero, zeros_for_run,
};
use super::{FaultKind, Sink};

/// Reads a row coded alone from `reader` into `coding`, `columns` wide:
/// `coding` is then the row's changes, closed by its sentinels. The row is
/// row `row` of the data, from 0, which the faults it finds name.
///
/// A row is runs of white and black in turn, the first white, each a
/// run's code words (T.4, 4.1.1): its make-up codes, those both colors
/// share among them, then its terminating code, summed and refused the
/// moment the sum passes what's left of the row. The row ends where a
/// terminating code brings it to the width, and nothing after that code is
/// read. The two colors are read in turn by a reader of each
/// ([`turn`]), so that neither tests the color it reads.
///
/// A first white run of no pixels is the row starting black, as T.4 has a
/// writer send it. **Any other run of no pixels** is
/// [`FaultKind::ZeroRun`], given to `sink` as it's met, where it wants
/// faults, and the row goes on: it cancels the change before it where that
/// is on the same pixel, and is a change of its own where not, as a run of
/// none in a horizontal pair is, so that the line stays strictly ascending
/// and the row's pixels are determined. Where every change is cancelled
/// and a0 is back at 0, the row is at its start again, and a white run of
/// none there is the row starting black once more.
///
/// A fault that ends decoding is the `Err`, with the bit its code begins
/// at, by the two-dimensional decoder's helpers: bits that are no code
/// word ([`FaultKind::Code`]), the one-dimensional extension prefix
/// ([`FaultKind::Uncompressed`] or [`FaultKind::Extension`]), a run past
/// the width ([`FaultKind::Overrun`]), an end-of-line code where a run's
/// code is to begin ([`FaultKind::ShortRow`]), the data's end inside the
/// row ([`FaultKind::Truncated`]). Bits past the data's end are read as
/// zeros, which can complete a code, so where a bit past the end was
/// taken the row, or the fault met, is `Truncated` instead. Where a change
/// would hold `coding` to more than `most` changes, it's
/// [`Stop::Working`]. On an `Err`, `coding` holds what was decoded,
/// unclosed: it's no row.
pub(super) fn one_dimensional<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
) -> Result<(), Stop> {
    let mut ignored = None;
    one_dimensional_inner::<false, S>(reader, coding, columns, most, row, sink, &mut ignored)
}

/// Like [`one_dimensional`], and on replaceable `Err(Stop::Fault)` faults
/// (where an EOL can follow in the stream; `Truncated` after valid codes never
/// recovers) records in `open_black` the pixel position of any open black run
/// in `coding` (`Some(a1)` with `a1 < columns`) so
/// [`close_partial`](super::row::close_partial) can close the partially
/// decoded row.
pub(super) fn one_dimensional_partial<S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    coding: &mut Line,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
    open_black: &mut Option<u32>,
) -> Result<(), Stop> {
    one_dimensional_inner::<true, S>(reader, coding, columns, most, row, sink, open_black)
}

fn one_dimensional_inner<const TRACK_PARTIAL: bool, S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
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
    coding.clear();
    // Where the next run begins, a white run's.
    let mut a0 = 0;
    while let Some(a1) = turn::<true, S>(reader, coding, a0, columns, most, row, sink)? {
        let Some(a2) = (match turn::<false, S>(reader, coding, a1, columns, most, row, sink) {
            Ok(a2) => a2,
            Err(stop) => {
                if TRACK_PARTIAL {
                    *open_black = Some(a1);
                }
                return Err(stop);
            }
        }) else {
            break;
        };
        a0 = a2;
    }
    if reader.past_end() {
        return Err(Stop::Fault(truncated(reader, row)));
    }
    coding.close(columns);
    Ok(())
}

/// Reads the run from `a0`, white where `WHITE` is, and puts its change in
/// `coding`: where the next run begins, or none where the run comes to the
/// width and ends the row.
#[inline(always)]
fn turn<const WHITE: bool, S: Sink + ?Sized>(
    reader: &mut Reader<'_>,
    coding: &mut Line,
    a0: u32,
    columns: u32,
    most: usize,
    row: u32,
    sink: &mut S,
) -> Result<Option<u32>, Stop> {
    let a1 = a0 + run::<WHITE>(reader, columns - a0, row)?;
    if a1 == columns {
        return Ok(None);
    }
    if a1 == a0 {
        // At the row's start, where every change is cancelled, the run is
        // white: the row starting black.
        if !at_start(a0, coding) {
            said(reader, sink, FaultKind::ZeroRun, row, zero(WHITE))?;
        }
        if !on_a0(coding, a0, most) {
            return Err(full(reader, row));
        }
    } else if !coding.push(a1, most) {
        return Err(full(reader, row));
    }
    Ok(Some(a1))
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

/// Reads a run of the color `WHITE` says, as the two-dimensional decoder's
/// run reader does ([`run`](super::row::run)): its make-up codes and then
/// its terminating code, summed, the sum refused at the code that passes
/// `left` ([`FaultKind::Overrun`]), before another is read. A run's first
/// two codes are read from one look at the next 32 bits, which hold any
/// two: a terminating code alone, or a make-up code and the terminating
/// code after it, a run of up to 2,623 pixels. Where the code after a
/// make-up code is another, or none, the rest of the run is read by
/// [`run_on`].
#[inline(always)]
fn run<const WHITE: bool>(reader: &mut Reader<'_>, left: u32, row: u32) -> Result<u32, Stop> {
    reader.step();
    let window = reader.peek(32);
    let (made, len) = match code::<WHITE>(window >> (32 - RUN_BITS)) {
        RunCode::Terminating { run, len } => {
            reader.take(len.into());
            let run = u32::from(run);
            if run > left {
                return Err(ends(reader, FaultKind::Overrun, row, len.into()));
            }
            return Ok(run);
        }
        RunCode::MakeUp { run, len } => (u32::from(run), len),
        RunCode::Zeros => return Err(zeros_for_run(reader, row)),
    };
    reader.take(len.into());
    if made > left {
        return Err(ends(reader, FaultKind::Overrun, row, len.into()));
    }
    // A make-up code is 13 bits at the most, and so is the code after it.
    match code::<WHITE>(window << len >> (32 - RUN_BITS)) {
        RunCode::Terminating { run, len } => {
            reader.step();
            reader.take(len.into());
            // At most a make-up code's 2,560 and 63.
            let run = made + u32::from(run);
            if run > left {
                return Err(ends(reader, FaultKind::Overrun, row, len.into()));
            }
            Ok(run)
        }
        _ => run_on(reader, WHITE, made, left, row),
    }
}

/// The rest of a run of which a make-up code of `made` pixels is read,
/// read a code at a time ([`run_from`]): the code next is another make-up
/// code, or no run code.
#[cold]
#[inline(never)]
fn run_on(
    reader: &mut Reader<'_>,
    white: bool,
    made: u32,
    left: u32,
    row: u32,
) -> Result<u32, Stop> {
    run_from(reader, white, made, left, row)
}

#[cfg(test)]
pub(super) mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::decoder::Fault;
    use crate::decoder::row::tests::Stream;
    use crate::fuzz::{Unwanted, holds_a_row};
    use crate::params::{Coding, Params, Polarity};
    use crate::reference;
    use crate::tables::{BLACK_ENCODE, WHITE_ENCODE};
    use crate::witnesses;

    use FaultKind::{
        Code as NoCode, Extension, Overrun, ShortRow, Truncated, Uncompressed, ZeroRun,
    };

    /// A closed line's changes.
    fn changes(line: &Line) -> Vec<u32> {
        line.with_sentinels()[..line.len()].to_vec()
    }

    /// A row's changes from its pixels, black `true`, a pixel at a time.
    fn changes_of(pixels: &[bool]) -> Vec<u32> {
        let mut before = false;
        let mut changes = Vec::new();
        for (x, &pixel) in pixels.iter().enumerate() {
            if pixel != before {
                changes.push(x as u32);
                before = pixel;
            }
        }
        changes
    }

    /// One row of `data`, from bit `lead`, under a cap of `most` changes:
    /// its changes or why it stopped, and the bits read. A row decoded is
    /// held to what a line promises.
    fn once<S: Sink>(
        columns: u32,
        most: usize,
        data: &[u8],
        lead: u32,
        sink: &mut S,
    ) -> (Result<Vec<u32>, Stop>, u64) {
        let mut reader = Reader::new(data);
        reader.consume(lead);
        let mut coding = Line::white(columns);
        let got = one_dimensional(&mut reader, &mut coding, columns, most, 0, sink);
        let got = got.map(|()| {
            holds_a_row(&coding, columns);
            changes(&coding)
        });
        (got, reader.bits_read())
    }

    /// What the row decoder makes of `data` from bit `lead`, `columns`
    /// wide: the row's changes or why it stopped, the faults it gave a
    /// collecting sink in order, and the bits it read. Under `()`, and
    /// under a sink that wants none, which is given none, the same row or
    /// stop from the same bits.
    fn decoded_from(
        columns: u32,
        data: &[u8],
        lead: u32,
    ) -> (Result<Vec<u32>, Stop>, Vec<Fault>, u64) {
        let most = columns as usize;
        let mut faults = Vec::new();
        let kept = once(columns, most, data, lead, &mut faults);
        assert_eq!(once(columns, most, data, lead, &mut ()), kept, "under ()");
        let mut unwanted = Unwanted::default();
        assert_eq!(once(columns, most, data, lead, &mut unwanted), kept);
        assert_eq!(unwanted.0, [], "faults given to a sink that wants none");
        (kept.0, faults, kept.1)
    }

    fn decoded(columns: u32, data: &[u8]) -> (Result<Vec<u32>, Stop>, Vec<Fault>, u64) {
        decoded_from(columns, data, 0)
    }

    /// A fault at `bit` of row 0.
    fn fault(kind: FaultKind, bit: u64) -> Fault {
        Fault { kind, row: 0, bit }
    }

    /// The stop of a fault that ends the row, at `bit` of row 0.
    fn stop(kind: FaultKind, bit: u64) -> Result<Vec<u32>, Stop> {
        Err(Stop::Fault(fault(kind, bit)))
    }

    /// Every row of 1 to 16 pixels, 131,070 of them, coded by the reference
    /// coder from its pixels: each decodes to its changes, taking its own
    /// bits and no more; and hayro-ccitt, strict, reads the same bytes as
    /// a one-row Group 3 block to the same row, every byte read.
    #[test]
    fn every_row_to_16_wide_decodes_back_and_an_outside_decoder_reads_it_the_same() {
        let mut faults = Vec::new();
        let mut coding = Line::white(16);
        let mut bits = Vec::new();
        for columns in 1..=16u32 {
            let params = Params::new(Coding::Group3, columns, Polarity::BlackIs1).with_rows(1);
            for value in 0..1u32 << columns {
                let pixels: Vec<bool> = (0..columns)
                    .map(|x| value >> (columns - 1 - x) & 1 == 1)
                    .collect();
                let want = changes_of(&pixels);
                bits.clear();
                reference::one_dimensional(&pixels, &mut bits);
                let data = reference::bytes(&bits);
                let mut reader = Reader::new(&data);
                let most = columns as usize;
                one_dimensional(&mut reader, &mut coding, columns, most, 0, &mut faults)
                    .unwrap_or_else(|stop| panic!("{columns} {value:#x}: {stop:?}"));
                holds_a_row(&coding, columns);
                assert_eq!(changes(&coding), want, "{columns} {value:#x}");
                assert_eq!(
                    reader.bits_read(),
                    bits.len() as u64,
                    "{columns} {value:#x}"
                );
                let (rows, used) = witnesses::decoded(&data, &params)
                    .unwrap_or_else(|e| panic!("{columns} {value:#x}: {e}"));
                assert_eq!(rows, [want], "{columns} {value:#x}: hayro-ccitt");
                assert_eq!(used, data.len(), "{columns} {value:#x}: the bytes read");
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

    /// `runs`, white first, written as the encoder's run writer puts them,
    /// decoded as a row as wide as they come to: the changes they make, no
    /// fault, every bit read and no more.
    fn decodes_back(runs: &[u64]) {
        let columns = u32::try_from(runs.iter().sum::<u64>()).unwrap();
        let mut s = Stream::new();
        let mut want = Vec::new();
        let mut at = 0;
        for (i, &len) in runs.iter().enumerate() {
            s.run(i % 2 == 0, len as u32);
            // Each run but the first begins with a change, the second at 0
            // where the first is of none.
            if i > 0 {
                want.push(at as u32);
            }
            at += len;
        }
        let data = s.bytes();
        let (got, faults, read) = decoded(columns, &data);
        assert_eq!(got, Ok(want), "{runs:?}");
        assert_eq!((faults, read), (vec![], s.at()), "{runs:?}");
    }

    /// Every run of 0 to 10,500 pixels in each color, and the lengths past
    /// it to the top of a `u32`, in rows of one run (white `n`; white 0,
    /// black `n`) and of three (white 4, black `n`, white 4; white 0,
    /// black 4, white `n`, black 4), and white `n` then black 4, white `n`
    /// of none among them: each decodes back.
    #[test]
    fn every_run_to_10_500_and_past_it_to_the_top_decodes_back() {
        for n in (0..=10_500).chain(PAST_10_500) {
            if n > 0 {
                decodes_back(&[n]);
                decodes_back(&[0, n]);
            }
            if n > 0 && n + 8 <= u64::from(u32::MAX) {
                decodes_back(&[4, n, 4]);
                decodes_back(&[0, 4, n, 4]);
            }
            if n + 4 <= u64::from(u32::MAX) {
                decodes_back(&[n, 4]);
            }
        }
    }

    /// The codes the encoder's run writer puts for a run of `len` pixels:
    /// 2560 while 2560 or more is left, a make-up code where 64 or more is,
    /// then the terminating code.
    pub(crate) fn codes_of(len: u32) -> u64 {
        u64::from(len / 2560) + u64::from(len % 2560 >= 64) + 1
    }

    /// Runs of each length about the make-up codes' and 2560's, for the
    /// tests of the turns a code: a terminating code alone, a make-up code
    /// and its terminating code, and one, two or three of 2560 before them.
    pub(crate) fn lengths_about_the_make_up_codes() -> impl Iterator<Item = u32> {
        (0..=200)
            .chain(2_480..=2_700)
            .chain(5_050..=5_250)
            .chain([7_680, 7_743, 7_744])
    }

    /// A row coded alone takes one turn of the decoder's loops a code, and
    /// no more of its bits than its codes', whatever its runs: a
    /// terminating code alone, a make-up code and its terminating code,
    /// which are read from one look at the bits, and 2560 once or more
    /// before them; a white run, a black one, and a black one after a
    /// white of none.
    #[test]
    fn a_row_coded_alone_takes_a_turn_a_code() {
        for n in lengths_about_the_make_up_codes() {
            for runs in [&[n, 4][..], &[4, n, 4], &[0, n, 4]] {
                let columns = runs.iter().sum();
                let mut s = Stream::new();
                for (i, &len) in runs.iter().enumerate() {
                    s.run(i % 2 == 0, len);
                }
                let data = s.bytes();
                let mut reader = Reader::new(&data);
                let mut coding = Line::white(columns);
                let most = columns as usize;
                one_dimensional(&mut reader, &mut coding, columns, most, 0, &mut ())
                    .unwrap_or_else(|stop| panic!("{runs:?}: {stop:?}"));
                let codes: u64 = runs.iter().map(|&len| codes_of(len)).sum();
                assert_eq!(reader.steps(), codes, "{runs:?}: the turns");
                assert_eq!(reader.bits_read(), s.at(), "{runs:?}: the bits read");
            }
        }
    }

    /// At the widest width, `u32::MAX` columns, with overflow checks on: a
    /// white run of 2^32 - 1 and a black one, a black pixel at the end, and
    /// a run past the width by a terminating code and by a make-up code.
    #[test]
    fn rows_of_the_widest_width_decode_with_nothing_overflowing() {
        let top = u32::MAX;
        decodes_back(&[top.into()]);
        decodes_back(&[0, top.into()]);
        decodes_back(&[(top - 1).into(), 1]);
        decodes_back(&[(top - 3).into(), 1, 2]);

        let mut s = Stream::new();
        s.run(true, top - 1);
        let at = s.at();
        s.run(false, 2);
        assert_eq!(decoded(top, &s.bytes()).0, stop(Overrun, at));
        let mut s = Stream::new();
        s.run(true, top - 100);
        let at = s.at();
        s.make_up(false, 128).run(false, 0);
        assert_eq!(decoded(top, &s.bytes()).0, stop(Overrun, at));
    }

    /// A run past the width ends the row at the code that makes it: a
    /// white run, a black one after a white, a later run, and a black
    /// make-up code; and the bits read end at that code.
    #[test]
    fn a_run_past_the_width_ends_the_row_at_its_code() {
        let cases: [(&[u32], bool, u32); 5] = [
            // White 11 in a row of 10.
            (&[], true, 11),
            // White 6, black 5.
            (&[6], false, 5),
            // White 2, black 2, white 2, black 5.
            (&[2, 2, 2], false, 5),
            // White 4, black 64, by its make-up code.
            (&[4], false, 64),
            // White 0, black 8, white 3.
            (&[0, 8], true, 3),
        ];
        for (before, white, past) in cases {
            let mut s = Stream::new();
            for (i, &len) in before.iter().enumerate() {
                s.run(i % 2 == 0, len);
            }
            let at = s.at();
            if past >= 64 {
                s.make_up(white, past);
            } else {
                s.run(white, past);
            }
            let end = s.at();
            s.run(!white, 1);
            let (got, faults, read) = decoded(10, &s.bytes());
            assert_eq!(got, stop(Overrun, at), "{before:?} {past}");
            assert_eq!((faults, read), (vec![], end), "{before:?} {past}");
        }
        // White 10 is the row, and the codes after it aren't read.
        let mut s = Stream::new();
        s.run(true, 10);
        let end = s.at();
        s.run(false, 1).zeros(12);
        assert_eq!(decoded(10, &s.bytes()), (Ok(vec![]), vec![], end));
    }

    /// A chain of make-up codes is refused at the code whose run first
    /// passes what's left of the row, and nothing after it is read:
    /// whether more make-up codes follow, bits that are no code, or the
    /// data's end. In each color, and in a second run.
    #[test]
    fn a_make_up_chain_is_refused_at_the_code_that_passes_the_width() {
        for white in [true, false] {
            for after in 0..3 {
                let mut s = Stream::new();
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
                let (got, _, read) = decoded(200, &s.bytes());
                assert_eq!(got, stop(Overrun, at), "{white} {after}");
                assert_eq!(read, end, "{white} {after}");
            }
        }
    }

    /// Zeros that begin no run code, where a white run's code is to begin
    /// and where a black run's is, at the row's start and after a run:
    /// nine or ten then a one, no code (`Code`); eleven or more then a one,
    /// an end-of-line code inside the row (`ShortRow`). At the first zero.
    #[test]
    fn zeros_that_begin_no_code_end_the_row_where_they_begin() {
        for zeros in 9..=40 {
            let kind = if zeros >= 11 { ShortRow } else { NoCode };
            for before in BEFORE {
                let mut s = Stream::new();
                for (i, &len) in before.iter().enumerate() {
                    s.run(i % 2 == 0, len);
                }
                let at = s.at();
                s.zeros(zeros).ones(1).run(true, 1);
                let (got, faults, _) = decoded(10, &s.bytes());
                assert_eq!(got, stop(kind, at), "{zeros} {before:?}");
                assert_eq!(faults, [], "{zeros} {before:?}");
            }
        }
    }

    /// Runs before the place a fault's bits are put, white first: a white
    /// run's place at the row's start and after a black run, and a black
    /// run's after a white run and after the white 0 that starts a row
    /// black.
    const BEFORE: [&[u32]; 4] = [&[], &[3, 2], &[3], &[0]];

    /// The one-dimensional extension prefix, eight zeros and a one, where
    /// either color's run is to begin, with each three bits after it: 111
    /// the entrance to uncompressed mode, the rest an extension, at the
    /// prefix's first bit (T.4, Table 4). Where a code before it ends in
    /// zeros, white 3's `1000`, the prefix is read at its own place all the
    /// same: the code boundary is known, so its zeros aren't counted with
    /// the prefix's (as Table 4's Note 4 has a reader that looks for an
    /// end-of-line code on bits count them).
    #[test]
    fn the_one_dimensional_extension_prefix_ends_the_row_at_its_first_bit() {
        for which in 0..8u64 {
            let kind = if which == 7 { Uncompressed } else { Extension };
            for before in BEFORE {
                let mut s = Stream::new();
                for (i, &len) in before.iter().enumerate() {
                    s.run(i % 2 == 0, len);
                }
                let at = s.at();
                s.bits(0b0_0000_0001, 9).bits(which, 3).ones(8);
                let (got, faults, _) = decoded(10, &s.bytes());
                assert_eq!(got, stop(kind, at), "{which} {before:?}");
                assert_eq!(faults, [], "{which} {before:?}");
            }
        }
    }

    /// The two-dimensional extension prefix, `0000001`, isn't one where a
    /// run's code is to begin: its bits begin run codes of the run's
    /// color, which are read. Where a white run is to begin, `00000011` is
    /// white 30; where a black run is, `0000001000` is black 18 and
    /// `0000001111` black's make-up code of 64.
    #[test]
    fn the_two_dimensional_extension_prefix_is_run_codes_in_a_row_coded_alone() {
        // White 30, then black 10: the row of 40.
        let mut s = Stream::new();
        s.bits(0b0000_0011, 8).run(false, 10);
        let (got, faults, read) = decoded(40, &s.bytes());
        assert_eq!((got, faults, read), (Ok(vec![30]), vec![], s.at()));
        // White 3, black 18, white 79.
        let mut s = Stream::new();
        s.run(true, 3).bits(0b00_0000_1000, 10).run(true, 79);
        let (got, faults, read) = decoded(100, &s.bytes());
        assert_eq!((got, faults, read), (Ok(vec![3, 21]), vec![], s.at()));
        // White 3, black 64 and 0, white 33.
        let mut s = Stream::new();
        s.run(true, 3)
            .bits(0b00_0000_1111, 10)
            .run(false, 0)
            .run(true, 33);
        let (got, faults, read) = decoded(100, &s.bytes());
        assert_eq!((got, faults, read), (Ok(vec![3, 67]), vec![], s.at()));
    }

    /// A run's code is read in its run's color, as T.4 has the two tables
    /// apart (4.1.1, Tables 2 and 3): a white make-up code where a black
    /// run is to begin is read as the black codes its bits begin, never as
    /// white's. Black's codes, with the eight zeros that begin none, leave
    /// no bits unread, so it isn't bits that are no code there: white 64's
    /// `11011` is black 2, `11`, then white's `011` and a one after it,
    /// white 2, `0111`.
    #[test]
    fn a_white_make_up_code_where_a_black_run_is_read_is_read_as_black() {
        let mut s = Stream::new();
        s.run(true, 3).make_up(true, 64).ones(1).run(false, 3);
        let (got, faults, read) = decoded(10, &s.bytes());
        // White 3, black 2, white 2, black 3: to 10.
        assert_eq!((got, faults, read), (Ok(vec![3, 5, 7]), vec![], s.at()));
        let white_64 = WHITE_ENCODE.make_up[1];
        assert_eq!((white_64.bits, white_64.len), (0b11011, 5));
        let black_2 = BLACK_ENCODE.terminating[2];
        assert_eq!((black_2.bits, black_2.len), (0b11, 2));
    }

    /// Runs of no pixels where none belongs, each place: a black run after
    /// a white one, a white run after a black one, and a black run after
    /// the white 0 that starts a row black. Each is given to the sink at
    /// its code, cancels the change before it, and the row goes on, its
    /// line strictly ascending.
    #[test]
    fn a_run_of_no_pixels_is_said_and_cancels_the_change_before_it() {
        // Each row as its runs, white first, where the faults are and the
        // changes it makes.
        let cases: [(&[u32], &[usize], &[u32]); 6] = [
            // White 3, black 0, white 7: white to 10.
            (&[3, 0, 7], &[1], &[]),
            // White 3, black 2, white 0, black 5: black from 3 to 10.
            (&[3, 2, 0, 5], &[2], &[3]),
            // White 0, black 0, white 10: white, the row back at its start.
            (&[0, 0, 10], &[1], &[]),
            // White 0, black 4, white 0, black 6: black to 10.
            (&[0, 4, 0, 6], &[2], &[0]),
            // White 2, black 0, white 0, black 8: a change of its own after
            // the cancel, black from 2.
            (&[2, 0, 0, 8], &[1, 2], &[2]),
            // White 2, black 3, white 0, black 0, white 5: black from 2 to 5.
            (&[2, 3, 0, 0, 5], &[2, 3], &[2, 5]),
        ];
        for (runs, at, row) in cases {
            let mut s = Stream::new();
            let mut want = Vec::new();
            for (i, &len) in runs.iter().enumerate() {
                if at.contains(&i) {
                    want.push(fault(ZeroRun, s.at()));
                }
                s.run(i % 2 == 0, len);
            }
            let (got, faults, read) = decoded(10, &s.bytes());
            assert_eq!(got.as_deref(), Ok(row), "{runs:?}");
            assert_eq!(faults, want, "{runs:?}");
            assert_eq!(read, s.at(), "{runs:?}");
        }
    }

    /// A row's first white run of no pixels is the row starting black, no
    /// fault: black to the width, black then white, and a row that ends
    /// black.
    #[test]
    fn a_first_white_run_of_no_pixels_starts_the_row_black() {
        let cases: [(&[u32], &[u32]); 3] = [
            (&[0, 10], &[0]),
            (&[0, 4, 6], &[0, 4]),
            (&[0, 2, 3, 5], &[0, 2, 5]),
        ];
        for (runs, row) in cases {
            let mut s = Stream::new();
            for (i, &len) in runs.iter().enumerate() {
                s.run(i % 2 == 0, len);
            }
            let (got, faults, read) = decoded(10, &s.bytes());
            assert_eq!((got.as_deref(), faults, read), (Ok(row), vec![], s.at()));
        }
    }

    /// Ten thousand pairs of runs of none: after a run, each run of each
    /// pair a fault, a cancel and the change put back; at the row's start,
    /// the white run of each pair the row starting black and its black run
    /// the cancel that puts the row back at its start, a fault a pair.
    /// Either way the row is the same as without them.
    #[test]
    fn a_flood_of_runs_of_no_pixels_changes_nothing_of_the_row() {
        let mut s = Stream::new();
        let mut want = Vec::new();
        s.run(true, 3);
        for _ in 0..10_000 {
            want.push(fault(ZeroRun, s.at()));
            s.run(false, 0);
            want.push(fault(ZeroRun, s.at()));
            s.run(true, 0);
        }
        s.run(false, 2).run(true, 15);
        let (got, faults, read) = decoded(20, &s.bytes());
        assert_eq!(got, Ok(vec![3, 5]));
        assert_eq!(faults, want);
        assert_eq!(read, s.at());

        let mut s = Stream::new();
        let mut want = Vec::new();
        for _ in 0..10_000 {
            s.run(true, 0);
            want.push(fault(ZeroRun, s.at()));
            s.run(false, 0);
        }
        s.run(true, 3).run(false, 2).run(true, 15);
        let (got, faults, read) = decoded(20, &s.bytes());
        assert_eq!(got, Ok(vec![3, 5]));
        assert_eq!(faults, want);
        assert_eq!(read, s.at());
    }

    /// Rows that decode into their changes, each as the reference coder
    /// writes them: make-up codes of each color and of both, the code of
    /// 2560 again, runs of 64 and its multiples, each a make-up code and
    /// the terminating code of 0, a row that starts black, one whose last
    /// code ends in three zeros (white 3, `1000`), and a run of one pixel.
    fn rows_of_every_kind() -> [(u32, &'static [u32]); 7] {
        [
            (2000, &[10, 15, 300, 302, 1500, 1600]),
            (300, &[0, 200]),
            (50, &[2, 47]),
            (6000, &[5130]),
            (4000, &[0, 1900, 1901]),
            (2000, &[64, 128, 1792]),
            (9, &[8]),
        ]
    }

    /// A row as its pixels, black `true`.
    fn as_pixels(columns: u32, changes: &[u32]) -> Vec<bool> {
        (0..columns)
            .map(|x| changes.iter().filter(|&&c| c <= x).count() % 2 == 1)
            .collect()
    }

    /// The rows the reference coder writes of each kind decode, and
    /// hayro-ccitt, strict, reads each as a one-row block to the same row;
    /// and the row named in a fault is the row given.
    #[test]
    fn the_rows_of_every_kind_decode_and_a_fault_names_its_row() {
        for (columns, row) in rows_of_every_kind() {
            let mut bits = Vec::new();
            reference::one_dimensional(&as_pixels(columns, row), &mut bits);
            let data = reference::bytes(&bits);
            let params = Params::new(Coding::Group3, columns, Polarity::BlackIs1).with_rows(1);
            let read = witnesses::decoded(&data, &params);
            assert_eq!(
                read,
                Ok((vec![row.to_vec()], data.len())),
                "{columns}: hayro-ccitt"
            );
            let (got, faults, read) = decoded(columns, &data);
            assert_eq!(got.as_deref(), Ok(row), "{columns}");
            assert_eq!((faults, read), (vec![], bits.len() as u64), "{columns}");
        }
        let data = Stream::new().run(true, 11).bytes();
        let mut reader = Reader::new(&data);
        let mut coding = Line::white(10);
        let got = one_dimensional(&mut reader, &mut coding, 10, 10, 9, &mut ());
        let fault = Fault {
            kind: Overrun,
            row: 9,
            bit: 0,
        };
        assert_eq!(got, Err(Stop::Fault(fault)));
    }

    /// The data ending at each bit of a row, the data before the row a lead
    /// of ones that puts its end on a byte's: the row is `Truncated`, at the
    /// data's end, wherever that is, inside a code or in a code's trailing
    /// zeros, which the zeros past the end would complete; and at the row's
    /// last bit, the row.
    #[test]
    fn the_data_ending_at_any_bit_of_a_row_truncates_it() {
        for (columns, row) in rows_of_every_kind() {
            let mut bits = Vec::new();
            reference::one_dimensional(&as_pixels(columns, row), &mut bits);
            for cut in 0..=bits.len() {
                let lead = (8 - cut % 8) % 8;
                let mut cut_bits = vec![true; lead];
                cut_bits.extend_from_slice(&bits[..cut]);
                let data = reference::bytes(&cut_bits);
                assert_eq!(data.len() * 8, lead + cut);
                let (got, _, read) = decoded_from(columns, &data, lead as u32);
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
                // A code at most is read past the end.
                let past = read.saturating_sub((lead + cut) as u64);
                assert!(past <= 13, "{columns} {cut}: {past} bits past the end");
            }
        }
    }

    /// Data that ends among zeros that begin no code, or before the
    /// one-dimensional extension prefix's three bits: `Truncated`, at the
    /// data's end, and the zeros aren't counted past it. At a white run's
    /// place and at a black one's.
    #[test]
    fn the_data_ending_among_zeros_or_an_extensions_bits_truncates_the_row() {
        for zeros in 1..=24 {
            for black in [false, true] {
                let mut s = Stream::new();
                s.run(true, 3);
                if !black {
                    s.run(false, 2);
                }
                s.zeros(zeros);
                let data = s.bytes();
                let (got, _, read) = decoded(10, &data);
                let end = data.len() as u64 * 8;
                assert_eq!(got, stop(Truncated, end), "{zeros} {black}");
                assert!(read <= end, "{zeros} {black}: {read}");
            }
        }
        // The prefix whole and its three bits cut, the data's end on a
        // byte's by a lead of ones before the row.
        for cut in 0..3 {
            for black in [false, true] {
                let before = if black { 4 } else { 4 + 2 };
                let lead = (8 - (before + 9 + cut) % 8) % 8;
                let mut s = Stream::new();
                s.ones(lead).run(true, 3);
                if !black {
                    s.run(false, 2);
                }
                s.bits(0b0_0000_0001, 9).ones(cut);
                let data = s.bytes();
                assert_eq!(data.len() as u32 * 8, lead + before + 9 + cut);
                let (got, _, _) = decoded_from(10, &data, lead);
                assert_eq!(got, stop(Truncated, data.len() as u64 * 8), "{cut} {black}");
            }
        }
    }

    /// A row whose last code the zeros past the data's end complete looks
    /// whole and isn't the data's: white 3's `1000` cut after each of its
    /// first three bits ends a row of 3, and black 3's `10` cut after its
    /// one ends white 2, black 3: each is `Truncated` at the data's end,
    /// the data's end on a byte's by a lead of ones before the row.
    #[test]
    fn a_row_the_zeros_past_the_end_complete_is_truncated() {
        let white_3 = WHITE_ENCODE.terminating[3];
        let black_3 = BLACK_ENCODE.terminating[3];
        assert_eq!((white_3.bits, white_3.len), (0b1000, 4));
        assert_eq!((black_3.bits, black_3.len), (0b10, 2));
        for kept in 1..=3 {
            let lead = 8 - kept;
            let data = Stream::new().ones(lead).bits(1 << (kept - 1), kept).bytes();
            assert_eq!(data.len(), 1);
            let (got, faults, _) = decoded_from(3, &data, lead);
            assert_eq!((got, faults), (stop(Truncated, 8), vec![]), "{kept}");
        }
        // White 2, `0111`, then black 3's one: 5 bits, after a lead of 3.
        let data = Stream::new().ones(3).run(true, 2).ones(1).bytes();
        assert_eq!(data.len(), 1);
        let (got, faults, _) = decoded_from(5, &data, 3);
        assert_eq!((got, faults), (stop(Truncated, 8), vec![]));
    }

    /// A row with more changes than its cap stops short, `Working`; with
    /// room for them, it decodes. Where the change past the cap is put by a
    /// code the zeros past the data's end complete, the cap isn't met in
    /// the data: `Truncated`.
    #[test]
    fn a_row_with_more_changes_than_the_cap_stops_short() {
        let columns = 20_000;
        // White 1, black 2, and again: 5,000 changes, then white to the
        // width.
        let mut s = Stream::new();
        let mut row = Vec::new();
        for i in 0..2_500 {
            s.run(true, 1).run(false, 2);
            row.extend([3 * i + 1, 3 * i + 3]);
        }
        s.run(true, columns - 7_500);
        let data = s.bytes();
        for most in [4_500, 4_999, 5_000, 5_001] {
            let (got, _) = once(columns, most, &data, 0, &mut ());
            if most < 5_000 {
                assert_eq!(got, Err(Stop::Working), "{most}");
            } else {
                assert_eq!(got.as_ref(), Ok(&row), "{most}");
            }
        }
        // After 4,500 changes, by white 1 and black 2 again and again, the
        // 4,501st by white 3, `1000`: whole, `Working`; cut after its `1`,
        // the data's end on a byte's by a lead of ones before the row,
        // `Truncated` at the data's end.
        for (bits, len) in [(0b1000, 4), (0b1, 1)] {
            // White 1, `000111`, and black 2, `11`: a byte a pair.
            let lead = (8 - len) % 8;
            let mut s = Stream::new();
            s.ones(lead);
            for _ in 0..2_250 {
                s.run(true, 1).run(false, 2);
            }
            assert_eq!(s.at(), u64::from(lead) + 2_250 * 8);
            let data = s.bits(bits, len).bytes();
            let (got, _) = once(columns, 4_500, &data, lead, &mut ());
            let want = if len == 1 {
                Err(Stop::Fault(fault(Truncated, data.len() as u64 * 8)))
            } else {
                Err(Stop::Working)
            };
            assert_eq!(got, want, "{len}");
        }
    }
}
