//! The bit writer and the bit reader the coders stand on. Coded data is a
//! string of bits, held in bytes high bit first ([`BitOrder::MsbFirst`]) or
//! low bit first ([`BitOrder::LsbFirst`], TIFF `FillOrder = 2`), and a code
//! word is put or taken whole, its first bit the highest of its value.
//!
//! Both hold the bits between the data and the codes in a `u64`: the writer
//! appends four bytes at a time, and the reader loads up to eight at a time
//! from wherever it is, so neither goes to memory for each code. In
//! [`BitOrder::LsbFirst`] the bit order within each byte is reversed at byte
//! load and flush boundaries with `reverse_bits`, leaving the MSB-first
//! internal accumulator and hot loops unchanged.

use alloc::vec::Vec;

use crate::params::BitOrder;

/// Puts code words into a caller's `Vec<u8>`, in either [`BitOrder`].
pub(crate) struct Writer {
    /// The bits not yet appended, left-aligned, zeros below them.
    acc: u64,
    /// How many bits of `acc` are pending: fewer than 32 between calls.
    n: u32,
    /// Whether each emitted byte is bit-reversed ([`BitOrder::LsbFirst`]).
    lsb: bool,
}

impl Writer {
    /// A writer with nothing pending, high bit first ([`BitOrder::MsbFirst`]).
    #[cfg(any(test, fuzzing))]
    pub(crate) const fn new() -> Writer {
        Writer::with_order(BitOrder::MsbFirst)
    }

    /// A writer with nothing pending in `bit_order`.
    pub(crate) const fn with_order(bit_order: BitOrder) -> Writer {
        Writer {
            acc: 0,
            n: 0,
            lsb: matches!(bit_order, BitOrder::LsbFirst),
        }
    }

    /// Puts the low `len` bits of `bits`, 1 to 32 of them, the highest of
    /// them first. Four bytes go to `out` once 32 or more are pending, so a
    /// whole number of four bytes leaves at a time and fewer than 32 bits
    /// are held after any call.
    #[inline]
    pub(crate) fn put(&mut self, bits: u32, len: u32, out: &mut Vec<u8>) {
        debug_assert!((1..=32).contains(&len), "a code of {len} bits");
        debug_assert!(u64::from(bits) >> len == 0, "bits above a code's length");
        // At most 31 pending and 32 new, so the shift is at least 1.
        self.acc |= u64::from(bits) << (64 - self.n - len);
        self.n += len;
        if self.n >= 32 {
            let word = (self.acc >> 32) as u32;
            let bytes = if self.lsb {
                reverse_word(word)
            } else {
                word.to_be_bytes()
            };
            out.extend_from_slice(&bytes);
            self.acc <<= 32;
            self.n -= 32;
        }
    }

    /// Appends the whole bytes pending to `out`. Fewer than 8 bits, the
    /// start of a byte not yet whole, stay.
    pub(crate) fn flush(&mut self, out: &mut Vec<u8>) {
        let whole = self.n / 8;
        let bytes = if self.lsb {
            self.acc.reverse_bits().to_le_bytes()
        } else {
            self.acc.to_be_bytes()
        };
        out.extend_from_slice(&bytes[..whole as usize]);
        self.acc <<= whole * 8;
        self.n -= whole * 8;
    }

    /// Puts zero bits to the end of the byte, if one is begun, and appends
    /// all that's pending to `out`, so nothing is held after.
    pub(crate) fn pad(&mut self, out: &mut Vec<u8>) {
        // The bits below the pending ones are zeros already.
        self.n = self.n.next_multiple_of(8);
        self.flush(out);
    }

    /// How many bits of a byte begun are pending, 0 to 7: the place in the
    /// byte that the next bit is put at, as every byte appended is whole.
    #[inline]
    pub(crate) fn place_in_byte(&self) -> u32 {
        self.n % 8
    }

    /// The bits put, where all the writer appended went to `out` and `out`
    /// began empty: for the fuzz bodies' writer, which ends a code on a
    /// byte.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn bits_put(&self, out: &[u8]) -> u64 {
        out.len() as u64 * 8 + u64::from(self.n)
    }
}

/// Reverses bits within each of the four big-endian bytes of `word`, keeping
/// byte order (`[b0, b1, b2, b3]` -> `[b0.rev, b1.rev, b2.rev, b3.rev]`).
/// Out of line so the MSB-first `Writer::put` path stays compact.
#[cold]
#[inline(never)]
fn reverse_word(word: u32) -> [u8; 4] {
    word.reverse_bits().to_le_bytes()
}

#[cold]
#[inline(never)]
fn reverse_u64(bytes: [u8; 8]) -> u64 {
    u64::from_le_bytes(bytes).reverse_bits()
}

/// Takes bits from borrowed data, in either [`BitOrder`]. Past the data's end
/// it reads zero bits, as many as are asked for, and says so
/// ([`past_end`](Reader::past_end)). It never allocates, and no width from 0
/// to 32 makes it panic, whatever the data. A copy is a look ahead: what it
/// takes, the reader it was copied from hasn't.
#[derive(Clone)]
pub(crate) struct Reader<'d> {
    data: &'d [u8],
    /// The next byte to load; past the data's end, a byte of zeros not
    /// there.
    pos: usize,
    /// The bits loaded and not yet taken, left-aligned. The bits below them
    /// are zeros or the bits that follow, never others.
    acc: u64,
    /// How many bits of `acc` are loaded and not taken: 0 to 64.
    n: u32,
    /// Whether each loaded byte is bit-reversed ([`BitOrder::LsbFirst`]).
    lsb: bool,
    /// The turns the decoder's loops took over these bits
    /// ([`step`](Reader::step)), so that the tests and the fuzz bodies can
    /// hold its work to the bits it takes.
    #[cfg(any(test, fuzzing))]
    steps: u64,
}

impl<'d> Reader<'d> {
    /// A reader at the start of `data`, high bit first ([`BitOrder::MsbFirst`]).
    #[cfg(test)]
    pub(crate) const fn new(data: &'d [u8]) -> Reader<'d> {
        Reader::with_order(data, BitOrder::MsbFirst)
    }

    /// A reader at the start of `data` in `bit_order`.
    pub(crate) const fn with_order(data: &'d [u8], bit_order: BitOrder) -> Reader<'d> {
        Reader {
            data,
            pos: 0,
            acc: 0,
            n: 0,
            lsb: matches!(bit_order, BitOrder::LsbFirst),
            #[cfg(any(test, fuzzing))]
            steps: 0,
        }
    }

    /// Counts a turn of a loop that reads these bits: a code read, a
    /// stretch copied, a change passed on the row above, 32 zeros skipped.
    /// Counted only for the tests and the fuzz bodies; else it's nothing.
    #[inline]
    pub(crate) fn step(&mut self) {
        #[cfg(any(test, fuzzing))]
        {
            self.steps += 1;
        }
    }

    /// The turns counted by [`step`](Reader::step).
    #[cfg(any(test, fuzzing))]
    pub(crate) fn steps(&self) -> u64 {
        self.steps
    }

    /// Loads bits under those held, to at least 56 of them.
    #[inline]
    fn refill(&mut self) {
        if let Some(word) = self.data.get(self.pos..self.pos + 8) {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(word);
            // The whole word goes in under the bits held; those of it below
            // the whole bytes taken are the bits after them, which the next
            // load puts there again.
            let loaded = if self.lsb {
                reverse_u64(bytes)
            } else {
                u64::from_be_bytes(bytes)
            };
            self.acc |= loaded >> self.n;
            let taken = (63 - self.n) / 8;
            self.pos += taken as usize;
            self.n += taken * 8;
        } else {
            self.refill_tail();
        }
    }

    /// Loads the last seven bytes or fewer a byte at a time, and the zeros
    /// past the end after them.
    #[cold]
    #[inline(never)]
    fn refill_tail(&mut self) {
        while self.n <= 56 {
            let mut byte = self.data.get(self.pos).copied().unwrap_or(0);
            if self.lsb {
                byte = byte.reverse_bits();
            }
            self.acc |= u64::from(byte) << (56 - self.n);
            self.n += 8;
            self.pos += 1;
        }
    }

    /// The next `len` bits, 0 to 32 of them, right-aligned, without taking
    /// them. Bits past the end of the data are zeros.
    #[inline]
    pub(crate) fn peek(&mut self, len: u32) -> u32 {
        debug_assert!(len <= 32, "a peek of {len} bits");
        if self.n < len {
            self.refill();
        }
        // In two shifts, so that a width of 0 shifts by no more than 32.
        (self.acc >> 32 >> (32 - len)) as u32
    }

    /// Takes the next `len` bits, 0 to 32 of them, whether or not they
    /// were looked at, past the end of the data too.
    #[inline]
    pub(crate) fn consume(&mut self, len: u32) {
        debug_assert!(len <= 32, "a consume of {len} bits");
        if self.n < len {
            self.refill();
        }
        self.acc <<= len;
        self.n -= len;
    }

    /// Takes the next `len` bits, which are loaded already: no more than
    /// the last [`peek`](Reader::peek) asked for, less those taken since.
    /// So there's no test for a load, as [`consume`](Reader::consume) has.
    #[inline]
    pub(crate) fn take(&mut self, len: u32) {
        debug_assert!(len <= self.n, "a take of {len} bits, {} loaded", self.n);
        self.acc <<= len;
        self.n -= len;
    }

    /// How many bits have been taken, past the end of the data too. The
    /// bits loaded ahead aren't counted.
    #[inline]
    pub(crate) fn bits_read(&self) -> u64 {
        self.pos as u64 * 8 - u64::from(self.n)
    }

    /// How many bits the data has.
    #[inline]
    pub(crate) fn data_bits(&self) -> u64 {
        self.data.len() as u64 * 8
    }

    /// How many bits of the data are left to take: none once its end is
    /// reached or passed.
    #[inline]
    pub(crate) fn bits_left(&self) -> u64 {
        self.data_bits().saturating_sub(self.bits_read())
    }

    /// How many one bits come next, counted among those held, after a load
    /// where fewer than 32 are: at most 32, so that they can be taken at
    /// once. Past the data's end there are none, its bits being zeros.
    #[inline]
    pub(crate) fn ones(&mut self) -> u32 {
        if self.n < 32 {
            self.refill();
        }
        self.acc.leading_ones().min(self.n).min(32)
    }

    /// Takes the zero bits from here to the next one bit of the data, or to
    /// the data's end where none comes first, and gives how many it took.
    /// The one isn't taken, and nothing past the data's end is: so a count
    /// of zeros that reaches the end leaves no bit to take
    /// ([`bits_left`](Reader::bits_left) 0). Its work follows the zeros
    /// taken, 32 at a time.
    pub(crate) fn skip_zeros(&mut self) -> u64 {
        let mut taken = 0;
        loop {
            let left = self.bits_left();
            if left == 0 {
                return taken;
            }
            self.step();
            let zeros = self.peek(32).leading_zeros();
            // A one is a bit of the data, the bits past its end being zeros,
            // so short of 32 the zeros end inside it.
            let step = u64::from(zeros).min(left);
            self.consume(step as u32);
            taken += step;
            if zeros < 32 {
                return taken;
            }
        }
    }

    /// Takes the bits to the end of the byte, if one is begun, and gives
    /// whether they were all zeros, as fill is (so true if there were
    /// none).
    pub(crate) fn skip_to_byte(&mut self) -> bool {
        // What's loaded ends on a byte, so of the bits held, the `n % 8`
        // that aren't a whole byte are those to the end of the one begun.
        let skip = self.n % 8;
        let zeros = self.acc >> 56 >> (8 - skip) == 0;
        self.acc <<= skip;
        self.n -= skip;
        zeros
    }

    /// Whether a bit past the end of the data has been taken.
    #[inline]
    pub(crate) fn past_end(&self) -> bool {
        self.bits_read() > self.data.len() as u64 * 8
    }

    /// Goes to bit `bit` of the data, back or ahead of where it is, as if
    /// the bits before it had been taken and no others; the turns counted
    /// stay. For a look whose bits are taken only where it finds what it
    /// looks for: a copy of the reader looks, and the reader goes where the
    /// look says, or back where it was. `bit` is within the data, at its
    /// end, or past it by no more than a reader takes there, a code's bits;
    /// past the end it reads zeros, as anywhere.
    pub(crate) fn seek(&mut self, bit: u64) {
        debug_assert!(
            bit <= self.data_bits() + 64,
            "a seek to bit {bit}, far past the end"
        );
        // Within a few bytes of the data's, so within a `usize`.
        self.pos = (bit / 8) as usize;
        self.acc = 0;
        self.n = 0;
        self.consume((bit % 8) as u32);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::fuzz::{bits_at, noise};

    #[test]
    fn empty_data_reads_as_zeros_past_its_end() {
        let mut reader = Reader::new(&[]);
        for len in 0..=32 {
            assert_eq!(reader.peek(len), 0, "{len}");
        }
        assert_eq!((reader.bits_read(), reader.past_end()), (0, false));
        reader.consume(0);
        assert_eq!((reader.bits_read(), reader.past_end()), (0, false));
        assert!(reader.skip_to_byte());
        assert_eq!(reader.bits_read(), 0);
        reader.consume(1);
        assert_eq!((reader.bits_read(), reader.past_end()), (1, true));
        assert!(reader.skip_to_byte());
        assert_eq!(reader.bits_read(), 8);
        reader.consume(32);
        assert_eq!((reader.bits_read(), reader.past_end()), (40, true));
        assert_eq!(reader.peek(32), 0);
    }

    /// Data of each length to 16 bytes, read by each width to 32: each peek
    /// the data's bits, to the exact end and then past it.
    #[test]
    fn every_length_reads_by_every_width_to_the_end_and_past_it() {
        let mut seed = 0x2545_f491_4f6c_dd1d;
        for len in 0..=16 {
            let data = noise(&mut seed, len);
            let end = len as u64 * 8;
            for width in 1..=32 {
                let mut reader = Reader::new(&data);
                let mut at = 0;
                while end - at >= u64::from(width) {
                    assert_eq!(
                        reader.peek(width),
                        bits_at(&data, at, width),
                        "{len} {width} {at}"
                    );
                    reader.consume(width);
                    at += u64::from(width);
                    assert_eq!(reader.bits_read(), at);
                }
                // The rest, which is less than a width, to the exact end.
                let rest = (end - at) as u32;
                assert_eq!(
                    reader.peek(width),
                    bits_at(&data, at, width),
                    "{len} {width}"
                );
                reader.consume(rest);
                assert_eq!(
                    (reader.bits_read(), reader.past_end()),
                    (end, false),
                    "{len} {width}"
                );
                assert_eq!(reader.peek(width), 0, "{len} {width}");
                // And past it.
                reader.consume(width);
                assert_eq!(reader.bits_read(), end + u64::from(width));
                assert!(reader.past_end(), "{len} {width}");
                assert_eq!(reader.peek(width), 0, "{len} {width}");
            }
        }
    }

    /// The 32 bits a peek loads, from each lead into data of each length
    /// to 16 bytes, taken in two parts of each split: each part where the
    /// peek had it, and the bits read, the end and what follows as
    /// `consume` leaves them, to the data's end and past it.
    #[test]
    fn a_peeks_bits_taken_in_two_parts_read_as_consumed() {
        let mut seed = 0x6a09_e667_f3bc_c908;
        for len in 0..=16 {
            let data = noise(&mut seed, len);
            for lead in 0..=32 {
                for first in 0..=32 {
                    let mut taking = Reader::new(&data);
                    taking.consume(lead);
                    let mut consuming = taking.clone();
                    let window = taking.peek(32);
                    assert_eq!(window, bits_at(&data, lead.into(), 32), "{len} {lead}");
                    taking.take(first);
                    consuming.consume(first);
                    let rest = 32 - first;
                    // The second part's bits are the window's after the first.
                    let after = window & u32::MAX.checked_shr(first).unwrap_or(0);
                    assert_eq!(taking.peek(rest), after, "{len} {lead} {first}");
                    taking.take(rest);
                    consuming.consume(rest);
                    let what = std::format!("{len} {lead} {first}");
                    assert_eq!(taking.bits_read(), u64::from(lead) + 32, "{what}");
                    assert_eq!(taking.bits_read(), consuming.bits_read(), "{what}");
                    assert_eq!(taking.past_end(), consuming.past_end(), "{what}");
                    assert_eq!(taking.peek(32), consuming.peek(32), "{what}");
                }
            }
        }
    }

    /// From each of a byte's eight bits, `skip_to_byte` takes the bits to
    /// its end and says whether they were zeros.
    #[test]
    fn skip_to_byte_from_each_of_the_eight_offsets() {
        let data = [0b1111_0000, 0b1010_0101, 0];
        for offset in 0..8 {
            let mut reader = Reader::new(&data);
            reader.consume(offset);
            let zeros = reader.skip_to_byte();
            // Bits 4 to 7 of the first byte are its zeros.
            assert_eq!(zeros, offset == 0 || offset >= 4, "{offset}");
            assert_eq!(reader.bits_read(), if offset == 0 { 0 } else { 8 });
            if offset > 0 {
                assert_eq!(reader.peek(8), 0b1010_0101, "{offset}");
            }
            // At a byte's start it takes nothing.
            assert!(reader.skip_to_byte());
            assert_eq!(reader.bits_read(), if offset == 0 { 0 } else { 8 });
        }
        // From each offset in the second byte, whose low bits aren't zeros.
        for offset in 1..8 {
            let mut reader = Reader::new(&data);
            reader.consume(8 + offset);
            assert!(!reader.skip_to_byte(), "{offset}");
            assert_eq!(reader.bits_read(), 16);
        }
    }

    /// The bits left fall as bits are taken, to none at the data's end and
    /// past it.
    #[test]
    fn the_bits_left_are_the_datas_less_those_taken() {
        let data = [0xa5; 11];
        let mut reader = Reader::new(&data);
        assert_eq!((reader.data_bits(), reader.bits_left()), (88, 88));
        for taken in 1..=100u64 {
            reader.consume(1);
            assert_eq!(reader.bits_left(), 88u64.saturating_sub(taken), "{taken}");
            assert_eq!(reader.data_bits(), 88);
        }
        assert_eq!(Reader::new(&[]).bits_left(), 0);
    }

    /// From each place in data of each length to 16 bytes, the ones that
    /// come next are counted, at most 32, none past the end; and the zeros
    /// that come next are taken to the next one or to the data's end, which
    /// they never pass. Each against the bits taken one at a time.
    #[test]
    fn the_ones_and_the_zeros_next_are_counted_inside_the_data() {
        let mut seed = 0x6c07_8965_9d2c_5f2b;
        for len in 0..=16 {
            for kind in 0..4 {
                let mut data = noise(&mut seed, len);
                // Long runs of each bit, as well as noise.
                for byte in &mut data {
                    match kind {
                        1 if *byte < 0xc0 => *byte = 0,
                        2 if *byte < 0xc0 => *byte = 0xff,
                        3 => *byte = 0,
                        _ => {}
                    }
                }
                let end = len as u64 * 8;
                for at in 0..=end + 9 {
                    let ones = (0..32)
                        .take_while(|&i| at + i < end && bits_at(&data, at + i, 1) == 1)
                        .count() as u32;
                    let mut reader = Reader::new(&data);
                    reader.consume((at % 32) as u32);
                    for _ in 0..at / 32 {
                        reader.consume(32);
                    }
                    assert_eq!(reader.ones(), ones, "{len} {kind} {at}");
                    assert_eq!(reader.bits_read(), at, "a count takes nothing");

                    let zeros = (at..end).take_while(|&p| bits_at(&data, p, 1) == 0).count();
                    let taken = reader.skip_zeros();
                    assert_eq!(taken, zeros as u64, "{len} {kind} {at}");
                    let next = at.max(end.min(at + taken));
                    assert_eq!(reader.bits_read(), next, "{len} {kind} {at}");
                    if at + taken < end {
                        assert_eq!(reader.peek(1), 1, "{len} {kind} {at}: the one");
                    } else {
                        assert_eq!(reader.bits_left(), 0, "{len} {kind} {at}");
                    }
                }
            }
        }
    }

    /// From each place in data of each length to 16 bytes, after any bits
    /// taken, a seek to each bit of the data, to its end and past it reads
    /// from there as a reader that took the bits before it, by each width,
    /// to the end and past it; and keeps the turns counted.
    #[test]
    fn a_seek_reads_from_the_bit_it_goes_to() {
        let mut seed = 0x51ed_270b_2735_0f43;
        for len in 0..=16 {
            let data = noise(&mut seed, len);
            let end = len as u64 * 8;
            for from in [0, 5, 13, end, end + 9] {
                for to in 0..=end + 9 {
                    let mut reader = Reader::new(&data);
                    reader.consume((from % 32) as u32);
                    for _ in 0..from / 32 {
                        reader.consume(32);
                    }
                    reader.step();
                    reader.seek(to);
                    assert_eq!(reader.bits_read(), to, "{len} {from} {to}");
                    let left = end.saturating_sub(to);
                    assert_eq!(reader.bits_left(), left, "{len} {from} {to}");
                    assert_eq!(reader.past_end(), to > end, "{len} {from} {to}");
                    assert_eq!(reader.steps(), 1, "the turns counted stay");
                    let mut at = to;
                    for width in [1, 7, 32, 9] {
                        assert_eq!(
                            reader.peek(width),
                            bits_at(&data, at, width),
                            "{len} {from} {to} {at}"
                        );
                        reader.consume(width);
                        at += u64::from(width);
                    }
                }
            }
        }
    }

    /// A million zeros are taken in one call, then the one after them.
    #[test]
    fn zeros_without_end_are_taken_to_the_data_end() {
        let mut data = vec![0; 125_000];
        data.push(0x10);
        let mut reader = Reader::new(&data);
        assert_eq!(reader.skip_zeros(), 1_000_003);
        assert_eq!((reader.peek(1), reader.bits_left()), (1, 5));
        data.pop();
        let mut reader = Reader::new(&data);
        assert_eq!(reader.skip_zeros(), 1_000_000);
        assert_eq!(reader.bits_left(), 0);
        assert!(!reader.past_end());
        assert_eq!(reader.skip_zeros(), 0);
    }

    #[test]
    fn the_writer_appends_four_bytes_once_32_bits_are_pending() {
        let mut writer = Writer::new();
        let mut out = Vec::new();
        writer.put(0x7fff_ffff, 31, &mut out);
        assert!(out.is_empty(), "31 bits pending");
        writer.put(0, 1, &mut out);
        assert_eq!(out, [0xff, 0xff, 0xff, 0xfe]);
        // 32 bits at once, with none pending.
        writer.put(0x8000_0001, 32, &mut out);
        assert_eq!(out[4..], [0x80, 0, 0, 1]);
        // 32 bits with 31 pending: four bytes go, and 31 bits stay.
        writer.put(0, 31, &mut out);
        writer.put(0xffff_ffff, 32, &mut out);
        assert_eq!(out[8..], [0, 0, 0, 1]);
        assert_eq!(out.len(), 12);
        writer.pad(&mut out);
        assert_eq!(out[12..], [0xff, 0xff, 0xff, 0xfe]);
    }

    #[test]
    fn flush_appends_the_whole_bytes_and_keeps_the_rest() {
        let mut writer = Writer::new();
        let mut out = Vec::new();
        writer.put(0b1_0110_0111_0011, 13, &mut out);
        writer.flush(&mut out);
        assert_eq!(out, [0b1011_0011]);
        // Five bits stay, and a second flush has no whole byte to append.
        writer.flush(&mut out);
        assert_eq!(out, [0b1011_0011]);
        writer.put(0b101, 3, &mut out);
        writer.flush(&mut out);
        assert_eq!(out, [0b1011_0011, 0b1001_1101]);
        // Nothing pending: a flush and a pad append nothing.
        writer.flush(&mut out);
        writer.pad(&mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn pad_puts_zeros_to_the_end_of_the_byte() {
        for len in 1..=16 {
            let mut writer = Writer::new();
            let mut out = Vec::new();
            writer.put((1 << len) - 1, len, &mut out);
            writer.pad(&mut out);
            let mut expected = vec![0xff; len as usize / 8];
            if len % 8 != 0 {
                expected.push(0xff << (8 - len % 8));
            }
            assert_eq!(out, expected, "{len}");
            // A code after the pad starts on a byte.
            writer.put(1, 1, &mut out);
            writer.pad(&mut out);
            assert_eq!(out[expected.len()..], [0x80], "{len}");
        }
    }

    /// The place in the byte is the bits put, over 8, whatever the writer
    /// has appended: after each length of code at each place, after a
    /// flush, and after a pad.
    #[test]
    fn the_place_in_the_byte_is_the_bits_put_over_8() {
        for lead in 0..8 {
            for len in 1..=32 {
                let mut writer = Writer::new();
                let mut out = Vec::new();
                if lead > 0 {
                    writer.put(0, lead, &mut out);
                }
                assert_eq!(writer.place_in_byte(), lead);
                for times in 1..=5u32 {
                    writer.put(1, len, &mut out);
                    let put = lead + times * len;
                    assert_eq!(writer.place_in_byte(), put % 8, "{lead} {len} {times}");
                    assert_eq!(writer.bits_put(&out), u64::from(put));
                }
                writer.flush(&mut out);
                assert_eq!(writer.place_in_byte(), (lead + 5 * len) % 8);
                writer.pad(&mut out);
                assert_eq!(writer.place_in_byte(), 0);
            }
        }
    }

    /// Codes written after 0 to 7 bits read back as they were, whatever the
    /// byte boundaries they cross.
    #[test]
    fn codes_after_each_lead_read_back_the_same() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let draws = noise(&mut seed, 2_000);
        let codes: Vec<(u32, u32)> = draws
            .chunks(4)
            .map(|c| {
                let len = u32::from(c[0]) % 32 + 1;
                let bits = u32::from_be_bytes([c[0], c[1], c[2], c[3]]) >> (32 - len);
                (bits, len)
            })
            .collect();
        for lead in 0..8 {
            let mut writer = Writer::new();
            let mut out = Vec::new();
            if lead > 0 {
                writer.put((1 << lead) - 1, lead, &mut out);
            }
            for &(bits, len) in &codes {
                writer.put(bits, len, &mut out);
            }
            writer.pad(&mut out);
            let mut reader = Reader::new(&out);
            assert_eq!(reader.peek(lead), (1 << lead) - 1);
            reader.consume(lead);
            for (i, &(bits, len)) in codes.iter().enumerate() {
                assert_eq!(reader.peek(len), bits, "{lead} {i}");
                reader.consume(len);
            }
            assert!(reader.skip_to_byte(), "{lead}");
            assert_eq!(reader.bits_read(), out.len() as u64 * 8, "{lead}");
            assert!(!reader.past_end());
        }
    }

    /// `BitOrder::LsbFirst` writer output is the exact bytewise bit-reversal
    /// of `BitOrder::MsbFirst`, across word flushes, explicit byte flushes,
    /// pads, and every bit lead; and `BitOrder::LsbFirst` reader reads every
    /// code back identically, including seeks, skips, ones, zeros, and tail
    /// reads past the end.
    #[test]
    fn lsb_first_matches_bytewise_bit_reversal_in_writer_and_reader() {
        let mut seed = 0x3b8f_42c1_9e0d_7a53;
        let draws = noise(&mut seed, 2_000);
        let codes: Vec<(u32, u32)> = draws
            .chunks(4)
            .map(|c| {
                let len = u32::from(c[0]) % 32 + 1;
                let bits = u32::from_be_bytes([c[0], c[1], c[2], c[3]]) >> (32 - len);
                (bits, len)
            })
            .collect();
        for lead in 0..8 {
            let mut msb_w = Writer::with_order(BitOrder::MsbFirst);
            let mut lsb_w = Writer::with_order(BitOrder::LsbFirst);
            let (mut msb_out, mut lsb_out) = (Vec::new(), Vec::new());
            if lead > 0 {
                msb_w.put((1 << lead) - 1, lead, &mut msb_out);
                lsb_w.put((1 << lead) - 1, lead, &mut lsb_out);
            }
            for (i, &(bits, len)) in codes.iter().enumerate() {
                msb_w.put(bits, len, &mut msb_out);
                lsb_w.put(bits, len, &mut lsb_out);
                if i % 17 == 5 {
                    msb_w.flush(&mut msb_out);
                    lsb_w.flush(&mut lsb_out);
                    assert_eq!(lsb_out.len(), msb_out.len(), "{lead} {i}");
                }
                if i % 29 == 11 {
                    msb_w.pad(&mut msb_out);
                    lsb_w.pad(&mut lsb_out);
                }
            }
            msb_w.pad(&mut msb_out);
            lsb_w.pad(&mut lsb_out);
            let expected: Vec<u8> = msb_out.iter().map(|b| b.reverse_bits()).collect();
            assert_eq!(lsb_out, expected, "writer lead {lead}");

            // Read back through LsbFirst reader and verify every code.
            let mut reader = Reader::with_order(&lsb_out, BitOrder::LsbFirst);
            assert_eq!(reader.peek(lead), (1 << lead) - 1);
            reader.consume(lead);
            for (i, &(bits, len)) in codes.iter().enumerate() {
                assert_eq!(reader.peek(len), bits, "reader {lead} {i}");
                reader.consume(len);
                if i % 29 == 11 {
                    assert!(reader.skip_to_byte(), "pad {lead} {i}");
                }
            }
            assert!(reader.skip_to_byte(), "end {lead}");
            assert_eq!(reader.bits_read(), lsb_out.len() as u64 * 8, "{lead}");
            assert!(!reader.past_end());
        }

        // Reader parity across lengths 0..=16, every width, ones, skip_zeros,
        // skip_to_byte, and seek to every bit including past-end.
        for len in 0..=16 {
            let msb_data = noise(&mut seed, len);
            let lsb_data: Vec<u8> = msb_data.iter().map(|b| b.reverse_bits()).collect();
            let end = len as u64 * 8;
            for width in 1..=32 {
                let mut msb_r = Reader::with_order(&msb_data, BitOrder::MsbFirst);
                let mut lsb_r = Reader::with_order(&lsb_data, BitOrder::LsbFirst);
                while msb_r.bits_read() <= end + 32 {
                    assert_eq!(lsb_r.peek(width), msb_r.peek(width), "{len} {width}");
                    assert_eq!(lsb_r.ones(), msb_r.ones(), "ones {len} {width}");
                    msb_r.consume(width);
                    lsb_r.consume(width);
                    assert_eq!(lsb_r.bits_read(), msb_r.bits_read());
                    assert_eq!(lsb_r.past_end(), msb_r.past_end());
                }
            }
            for at in 0..=end + 9 {
                let mut msb_r = Reader::with_order(&msb_data, BitOrder::MsbFirst);
                let mut lsb_r = Reader::with_order(&lsb_data, BitOrder::LsbFirst);
                msb_r.seek(at);
                lsb_r.seek(at);
                assert_eq!(lsb_r.peek(32), msb_r.peek(32), "seek {len} {at}");
                assert_eq!(lsb_r.skip_zeros(), msb_r.skip_zeros(), "zeros {len} {at}");
                assert_eq!(lsb_r.bits_read(), msb_r.bits_read());
                msb_r.seek(at);
                lsb_r.seek(at);
                assert_eq!(
                    lsb_r.skip_to_byte(),
                    msb_r.skip_to_byte(),
                    "skip {len} {at}"
                );
                assert_eq!(lsb_r.bits_read(), msb_r.bits_read());
            }
        }
    }
}
