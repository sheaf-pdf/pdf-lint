//! A row as its changing elements, the terms T.6 defines its coding in
//! (2.2.2); the finder that takes them from a packed row, and the painter
//! that puts them back.
//!
//! A [`Line`] is the positions where a row's color changes, strictly
//! ascending and each below the width, a change to black at an even index;
//! then four sentinels equal to the width. The sentinels stand where T.6
//! puts the imaginary changing element just after the last pixel
//! (2.2.5.2), and they are what keeps the row coders' reads inside the
//! line: with `n` changes they read no further than `n + 2`.
//!
//! A row decoded is written into a line a change at a time: while it is,
//! the line holds the row's changes so far and no sentinels, which
//! [`Line::close`] puts after the last.

use alloc::vec::Vec;

use crate::params::Polarity;

/// The sentinels after a line's changes.
pub(crate) const SENTINELS: usize = 4;

/// The changes a line holds room for at first: 16 KiB of them with the
/// sentinels. A row with more grows it, to no more than a row's every
/// pixel.
pub(crate) const FIRST_ROOM: u32 = 4092;

/// A row's changing elements, then four sentinels equal to its width.
pub(crate) struct Line {
    changes: Vec<u32>,
}

impl Line {
    /// An empty line with no heap allocation, for an unused [`Scratch`](crate::Scratch).
    pub(crate) const fn empty() -> Line {
        Line {
            changes: Vec::new(),
        }
    }

    /// The imaginary white row above a page's first row (T.6, 2.2.1): no
    /// change, only the sentinels, with room for the changes of a row
    /// `columns` wide up to 4,092 of them.
    pub(crate) fn white(columns: u32) -> Line {
        let mut changes = Vec::with_capacity(columns.min(FIRST_ROOM) as usize + SENTINELS);
        changes.extend_from_slice(&[columns; SENTINELS]);
        Line { changes }
    }

    /// The imaginary white row as [`Line::white`] makes it, for a decoder
    /// whose lines hold no more than `most` changes: its room is for no more
    /// than that at first too, so that its cap bounds what it holds from the
    /// start, the sentinels aside.
    pub(crate) fn white_within(columns: u32, most: usize) -> Line {
        let room = (columns.min(FIRST_ROOM) as usize).min(most);
        let mut changes = Vec::with_capacity(room + SENTINELS);
        changes.extend_from_slice(&[columns; SENTINELS]);
        Line { changes }
    }

    /// Resets `self` to the imaginary white row for an encoder of `columns`
    /// pixels, keeping its allocation where it already has room for at least
    /// `min(columns, 4092) + SENTINELS` entries.
    pub(crate) fn reset_for_encoder(&mut self, columns: u32) {
        self.changes.clear();
        let want = columns.min(FIRST_ROOM) as usize + SENTINELS;
        if self.changes.capacity() < want {
            self.changes.reserve_exact(want);
        }
        self.changes.extend_from_slice(&[columns; SENTINELS]);
    }

    /// Resets `self` to the imaginary white row for a decoder of `columns`
    /// pixels whose working cap allows at most `cap` changes per line
    /// (`most = min(columns, cap)`).
    ///
    /// Keeps the existing allocation when its capacity is already in
    /// `[want, cap + SENTINELS]`. If a previous encode or higher-cap decode
    /// grew the buffer past `cap + SENTINELS`, reallocates to `want` so
    /// [`Line::push`] strictly enforces `cap`.
    pub(crate) fn reset_within(&mut self, columns: u32, most: usize, cap: usize) {
        let max_cap = cap.saturating_add(SENTINELS);
        let want = (columns.min(FIRST_ROOM) as usize).min(most) + SENTINELS;
        self.changes.clear();
        if self.changes.capacity() > max_cap {
            // Drop the oversized buffer before allocating the smaller one so
            // peak memory stays within `cap`.
            self.changes = Vec::new();
            self.changes.reserve_exact(want);
        } else if self.changes.capacity() < want {
            self.changes.reserve_exact(want);
        }
        self.changes.extend_from_slice(&[columns; SENTINELS]);
    }

    /// Whether this line's allocation fits within a decoder working cap of
    /// `cap` changes per line (plus the sentinels).
    pub(crate) fn fits_cap(&self, cap: usize) -> bool {
        self.changes.capacity() <= cap.saturating_add(SENTINELS)
    }

    /// The raw element capacity of this line's buffer (changes plus sentinels).
    pub(crate) fn capacity(&self) -> usize {
        self.changes.capacity()
    }

    /// Replaces `self` with a copy of `other` (including its four sentinels),
    /// keeping `self`'s allocation where it suffices and growing capped at
    /// `columns + SENTINELS` otherwise.
    #[inline]
    pub(crate) fn copy_from(&mut self, other: &Line, columns: u32) {
        self.changes.clear();
        let needed = other.changes.len();
        if self.changes.capacity() < needed {
            grow(&mut self.changes, columns, needed);
        }
        self.changes.extend_from_slice(&other.changes);
    }

    /// How many changes the line has room for, the sentinels not counted.
    #[cfg(test)]
    pub(crate) fn room(&self) -> usize {
        self.changes.capacity() - SENTINELS
    }

    /// A line of `changes`, which must be strictly ascending and below
    /// `columns`, for the tests that code rows too wide to pack.
    #[cfg(test)]
    pub(crate) fn of(columns: u32, changes: &[u32]) -> Line {
        assert!(changes.windows(2).all(|w| w[0] < w[1]), "{changes:?}");
        assert!(changes.iter().all(|&c| c < columns), "{changes:?}");
        let mut line = Line {
            changes: changes.to_vec(),
        };
        line.changes.extend_from_slice(&[columns; SENTINELS]);
        line
    }

    /// The changes and the four sentinels after them.
    #[inline]
    pub(crate) fn with_sentinels(&self) -> &[u32] {
        &self.changes
    }

    /// How many changes the row has, the sentinels not counted.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.changes.len() - SENTINELS
    }
}

// The decoder's writing, each for a line being written: no sentinels until
// `close`. A decoder's line has room for no more than `cap` changes (the
// working cap, `working / 8`) plus the sentinels; `most = min(columns, cap)`.
// Reused `Scratch` lines on narrower strips (`columns < cap`) may keep
// capacity up to `cap + SENTINELS`, which is still sound because strictly
// ascending changes below `columns` can never exceed `columns == most`. When
// `cap <= columns` (`most == cap`), capacity is at most `most + SENTINELS`, so
// a change that would pass the cap always hits the growth path where `most` is
// compared.
impl Line {
    /// Empties the line for a row to be written into it, its room kept.
    #[inline]
    pub(crate) fn clear(&mut self) {
        self.changes.clear();
    }

    /// The last change written, or none before the first.
    #[inline]
    pub(crate) fn last(&self) -> Option<u32> {
        self.changes.last().copied()
    }

    /// Puts `change`, which must be right of the last, after it. False, and
    /// nothing put, where the line holds `most` changes already.
    #[inline]
    pub(crate) fn push(&mut self, change: u32, most: usize) -> bool {
        debug_assert!(
            self.last().is_none_or(|last| last < change),
            "a change not right of the one before"
        );
        if self.changes.len() + SENTINELS >= self.changes.capacity()
            && !grow_within(&mut self.changes, 1, most)
        {
            return false;
        }
        self.changes.push(change);
        debug_assert!(self.changes.len() <= most, "a line past its cap");
        true
    }

    /// Takes the last change off: a run of no pixels cancels the change
    /// before it.
    #[inline]
    pub(crate) fn pop(&mut self) {
        let popped = self.changes.pop();
        debug_assert!(popped.is_some(), "no change to take off");
    }

    /// Puts `changes`, strictly ascending and the first right of the last,
    /// after it: a stretch of another line. False, and nothing put, where
    /// that would hold more than `most` changes.
    #[inline]
    pub(crate) fn copy(&mut self, changes: &[u32], most: usize) -> bool {
        debug_assert!(
            (self.last().zip(changes.first())).is_none_or(|(last, &first)| last < first),
            "a stretch not right of the change before"
        );
        if self.changes.len() + changes.len() + SENTINELS > self.changes.capacity()
            && !grow_within(&mut self.changes, changes.len(), most)
        {
            return false;
        }
        self.changes.extend_from_slice(changes);
        debug_assert!(self.changes.len() <= most, "a line past its cap");
        true
    }

    /// Ends the line: the four sentinels after its changes, each `columns`,
    /// the width.
    #[inline]
    pub(crate) fn close(&mut self, columns: u32) {
        debug_assert!(
            self.last().is_none_or(|last| last < columns),
            "a change at or past the width"
        );
        self.changes.extend_from_slice(&[columns; SENTINELS]);
    }
}

/// Grows `changes` for `more` changes more and the sentinels: to twice its
/// room, or to `most` changes and the sentinels where that's fewer. False,
/// and nothing grown, where it would then hold more than `most`.
#[cold]
#[inline(never)]
fn grow_within(changes: &mut Vec<u32>, more: usize, most: usize) -> bool {
    let len = changes.len();
    let needed = len.saturating_add(more);
    if needed > most {
        return false;
    }
    let full = most.saturating_add(SENTINELS);
    let twice = changes.capacity().saturating_mul(2);
    let room = twice.max(needed.saturating_add(SENTINELS)).min(full);
    changes.reserve_exact(room - len);
    true
}

/// Fills `line` with the changes of `row`, a packed row `columns` wide:
/// one bit a pixel, the leftmost the high bit of the first byte, black the
/// bit value `polarity` says. `row` is the row's bytes, `columns` over 8
/// rounded up; the bits past `columns` in the last aren't read.
///
/// Eight bytes at a time are a big-endian `u64`, inverted where a 0 bit is
/// black, so that a 1 is black: its changes are the set bits of the word
/// XORed with itself a pixel to the right, the last pixel of the word before
/// shifted in (white before the first). They're taken lowest first from the
/// word bit-reversed, by `trailing_zeros`: on a baseline x86-64 build,
/// `leading_zeros` is the slower instruction. Four words at a time are
/// tested for no change before any is scanned, as they're stored, and only
/// the words scanned are put in big-endian order: a baseline x86-64 build
/// swaps a word's bytes an instruction a word, and a blank row is mostly
/// the test. The bits of the last word at and past the width are masked
/// off.
///
/// The line's room is seen to before a block of words or the row's last
/// words are scanned ([`make_room`]), so that no push grows it: left to
/// itself a `Vec` doubles, and a line would hold up to twice the changes a
/// row can have.
pub(crate) fn find(row: &[u8], columns: u32, polarity: Polarity, line: &mut Line) {
    debug_assert_eq!(row.len(), (columns as usize).div_ceil(8), "a row's bytes");
    let invert = match polarity {
        Polarity::WhiteIs1 => u64::MAX,
        Polarity::BlackIs1 => 0,
    };
    let out = &mut line.changes;
    out.clear();
    let whole = (columns / 64) as usize;
    let (words, tail) = row.split_at(whole * 8);
    let (words, _) = words.as_chunks::<8>();
    let (blocks, words) = words.as_chunks::<4>();
    // The last pixel of the word before, 1 where it's black.
    let mut carry = 0u64;
    let mut base = 0u32;
    for block in blocks {
        let raw = block.map(u64::from_ne_bytes);
        // A word of no change is all the carry's color as stored: all ones
        // or all zeros, the same in either byte order.
        let same = 0u64.wrapping_sub(carry) ^ invert;
        if (raw[0] ^ same) | (raw[1] ^ same) | (raw[2] ^ same) | (raw[3] ^ same) == 0 {
            base += 256;
            continue;
        }
        make_room(out, columns, base, 256);
        for raw in raw {
            let x = u64::from_be(raw) ^ invert;
            push_changes(x ^ (x >> 1 | carry << 63), base, out);
            carry = x & 1;
            base += 64;
        }
    }
    // The row's last words, fewer than five, and the sentinels after them.
    make_room(out, columns, base, columns - base);
    for &word in words {
        let x = u64::from_be_bytes(word) ^ invert;
        push_changes(x ^ (x >> 1 | carry << 63), base, out);
        carry = x & 1;
        base += 64;
    }
    let left = columns % 64;
    if left != 0 {
        let mut word = [0; 8];
        word[..tail.len()].copy_from_slice(tail);
        let x = u64::from_be_bytes(word) ^ invert;
        let at_or_past_width = u64::MAX >> left;
        push_changes((x ^ (x >> 1 | carry << 63)) & !at_or_past_width, base, out);
    }
    out.extend_from_slice(&[columns; SENTINELS]);
}

/// Sees that `out` has room for the changes of the next `pixels` pixels of
/// a row `columns` wide, `base` of them read, and for the sentinels after.
/// A row has no more changes than pixels, and those found so far are left
/// of `base`, so a line that has room for a row's every pixel never grows;
/// one that lacks it grows to twice its room, or to a row's every pixel
/// where that's fewer.
#[inline]
fn make_room(out: &mut Vec<u32>, columns: u32, base: u32, pixels: u32) {
    let needed = pixels.min(columns - base) as usize + SENTINELS;
    if out.capacity() - out.len() < needed {
        grow(out, columns, needed);
    }
}

/// Grows `out` for `needed` more: to twice its room, or to the changes of a
/// row `columns` wide with the sentinels where that's fewer.
#[cold]
#[inline(never)]
fn grow(out: &mut Vec<u32>, columns: u32, needed: usize) {
    // A row's every pixel and the sentinels; past a `usize` on a 32-bit
    // target at the widest rows, where no `Vec` is that long either.
    let most = (columns as usize).saturating_add(SENTINELS);
    let twice = out.capacity().saturating_mul(2);
    let room = twice.max(out.len() + needed).min(most);
    out.reserve_exact(room - out.len());
}

/// Pushes the positions of `changes`' set bits, the highest bit the pixel
/// at `base`, leftmost first.
#[inline]
fn push_changes(changes: u64, base: u32, out: &mut Vec<u32>) {
    let mut left_first = changes.reverse_bits();
    while left_first != 0 {
        out.push(base + left_first.trailing_zeros());
        left_first &= left_first - 1;
    }
}

/// Writes the row `line` holds into `row`, a packed row `columns` wide: one
/// bit a pixel, the leftmost the high bit of the first byte, black the bit
/// value `polarity` says. `row` is the row's bytes, `columns` over 8 rounded
/// up; the bits past `columns` in the last are written 0, under either
/// polarity. What `row` held is never read.
///
/// The row is built eight bytes at a time, a big-endian `u64` whose 1 bits
/// are the black pixels, from the black runs that touch it: from each even
/// index of the line to the change after it, the first sentinel ending a
/// last run that's black to the width. A word is written once it's whole,
/// inverted where a 0 bit is black, and the words between two that runs
/// end in are each one color, set whole: so each byte of the row is written
/// once, and there's no pass that clears it first.
pub(crate) fn paint(line: &Line, columns: u32, polarity: Polarity, row: &mut [u8]) {
    debug_assert_eq!(row.len(), (columns as usize).div_ceil(8), "a row's bytes");
    let Some(last_pixel) = columns.checked_sub(1) else {
        return;
    };
    // A word of white pixels as stored, and the row's last word, whose bits
    // past the width are 0.
    let white = match polarity {
        Polarity::WhiteIs1 => u64::MAX,
        Polarity::BlackIs1 => 0,
    };
    let (white_byte, black_byte) = (white as u8, !white as u8);
    let last = (last_pixel / 64) as usize;
    let inside = u64::MAX << (63 - last_pixel % 64);
    let changes = line.with_sentinels();
    let (runs, _) = changes[..line.len().next_multiple_of(2)].as_chunks::<2>();
    // The word being built, and its black pixels so far.
    let mut at = 0;
    let mut black = 0u64;
    for &[start, end] in runs {
        let first = (start / 64) as usize;
        let ending = ((end - 1) / 64) as usize;
        let from = u64::MAX >> (start % 64);
        let to = u64::MAX << (63 - (end - 1) % 64);
        if first > at {
            put(row, at, black ^ white);
            fill(row, at + 1, first, white_byte);
            at = first;
            black = 0;
        }
        if first == ending {
            black |= from & to;
        } else {
            put(row, at, (black | from) ^ white);
            fill(row, at + 1, ending, black_byte);
            at = ending;
            black = to;
        }
    }
    // Only here is the last word written: a run ending in it leaves it
    // the word being built.
    if at < last {
        put(row, at, black ^ white);
        fill(row, at + 1, last, white_byte);
        put(row, last, white & inside);
    } else {
        put(row, last, (black ^ white) & inside);
    }
}

/// Sets the words of `row` from the `from`th to before the `to`th, each
/// whole within it, to `byte`'s: none where there are none, and one as one
/// store, so that the short stretches between a row's runs cost no call to
/// fill each.
#[inline]
fn fill(row: &mut [u8], from: usize, to: usize, byte: u8) {
    match to - from {
        0 => {}
        1 => row[from * 8..from * 8 + 8].copy_from_slice(&[byte; 8]),
        _ => row[from * 8..to * 8].fill(byte),
    }
}

/// Writes `bits` as the `word`th eight bytes of `row`, big-endian, or as
/// many of them as the row has there.
#[inline]
fn put(row: &mut [u8], word: usize, bits: u64) {
    let at = word * 8;
    let bytes = bits.to_be_bytes();
    match row.get_mut(at..at + 8) {
        Some(whole) => whole.copy_from_slice(&bytes),
        None => {
            let tail = &mut row[at..];
            tail.copy_from_slice(&bytes[..tail.len()]);
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::fuzz::noise;

    /// The changes of a packed row a pixel at a time, as T.6 2.2.2 defines
    /// them: each pixel whose color isn't the one's before, white before the
    /// first.
    fn pixel_at_a_time(row: &[u8], columns: u32, polarity: Polarity) -> Vec<u32> {
        let mut changes = Vec::new();
        let mut before = false;
        for x in 0..columns {
            let bit = row[x as usize / 8] >> (7 - x % 8) & 1 == 1;
            let black = bit == (polarity == Polarity::BlackIs1);
            if black != before {
                changes.push(x);
                before = black;
            }
        }
        changes
    }

    /// `line` against the pixel-at-a-time changes of `row`, with the four
    /// sentinels.
    fn holds(row: &[u8], columns: u32, polarity: Polarity, line: &mut Line, what: &str) {
        find(row, columns, polarity, line);
        let mut want = pixel_at_a_time(row, columns, polarity);
        assert_eq!(line.len(), want.len(), "{what}");
        want.extend_from_slice(&[columns; 4]);
        assert_eq!(line.with_sentinels(), want, "{what}");
    }

    /// Every row of 1 to 16 pixels under every pattern of the bits past the
    /// width in its last byte, in both polarities.
    #[test]
    fn every_short_row_under_every_pad_finds_its_changes() {
        let mut line = Line::white(16);
        for columns in 1..=16u32 {
            let stride = columns.div_ceil(8) as usize;
            let pad = stride as u32 * 8 - columns;
            for pixels in 0..1u32 << columns {
                for pad_bits in 0..1u32 << pad {
                    let bits = (pixels << pad | pad_bits) << (32 - stride * 8);
                    let row = &bits.to_be_bytes()[..stride];
                    for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                        let what = std::format!("{columns} {pixels:#x} {pad_bits:#x} {polarity:?}");
                        holds(row, columns, polarity, &mut line, &what);
                    }
                }
            }
        }
    }

    /// Rows of noise at widths about each word's end and each four words'
    /// end, and at a page's width and past 100,000, the pad bits noise too.
    #[test]
    fn random_rows_about_each_word_and_block_find_their_changes() {
        let mut seed = 0x853c_49e6_748f_ea9b;
        let mut line = Line::white(1);
        let widths = [
            1, 7, 8, 9, 63, 64, 65, 127, 128, 129, 255, 256, 257, 319, 320, 321, 511, 512, 513,
            2550, 100_003,
        ];
        for columns in widths {
            for i in 0..8 {
                let mut row = noise(&mut seed, (columns as usize).div_ceil(8));
                // Sparse rows too, so that whole words and blocks go by.
                if i % 2 == 1 {
                    let mask = noise(&mut seed, row.len());
                    for (byte, m) in row.iter_mut().zip(mask) {
                        if m < 0xf0 {
                            *byte = if i % 4 == 1 { 0 } else { 0xff };
                        }
                    }
                }
                for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                    let what = std::format!("{columns} {i} {polarity:?}");
                    holds(&row, columns, polarity, &mut line, &what);
                }
            }
        }
    }

    /// Rows of one color for four words and more, with a change just before,
    /// at and after the end of a block of four words, and of each word in
    /// it, either way and in both polarities: what the four-word test skips
    /// and what it mustn't.
    #[test]
    fn uniform_stretches_with_a_change_about_a_blocks_end_find_it() {
        let mut line = Line::white(1);
        for columns in [256, 300, 512, 600, 1024] {
            let stride = (columns as usize).div_ceil(8);
            for start_black in [false, true] {
                for at in (1..columns).filter(|at| at % 64 <= 1 || at % 64 == 63) {
                    // Each pixel from `at` is the other color.
                    let mut row = vec![if start_black { 0xff } else { 0 }; stride];
                    for x in at..columns {
                        row[x as usize / 8] ^= 0x80 >> (x % 8);
                    }
                    for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                        let what = std::format!("{columns} {start_black} {at} {polarity:?}");
                        holds(&row, columns, polarity, &mut line, &what);
                    }
                    // And a lone pixel of the other color there.
                    let mut row = vec![if start_black { 0xff } else { 0 }; stride];
                    row[at as usize / 8] ^= 0x80 >> (at % 8);
                    for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                        let what = std::format!("{columns} {start_black} {at} lone {polarity:?}");
                        holds(&row, columns, polarity, &mut line, &what);
                    }
                }
            }
        }
    }

    /// A first line has room for 4,092 changes and the sentinels, or for a
    /// row's every pixel where that's fewer, at every width to the top.
    #[test]
    fn a_white_line_is_the_sentinels_with_room_for_a_rows_changes() {
        for columns in [1, 2, 4092, 4093, u32::MAX] {
            let line = Line::white(columns);
            assert_eq!(line.with_sentinels(), [columns; 4]);
            assert_eq!(line.len(), 0);
            let room = (columns.min(4092) as usize) + 4;
            assert!(line.changes.capacity() >= room, "{columns}");
            assert!(line.changes.capacity() <= 4096, "{columns}");
        }
    }

    /// A line grows by doubling, and no further than a row's every pixel
    /// and the sentinels: rows that change at every pixel leave it at that,
    /// at widths about the first room, about a block's and a word's end and
    /// past a page's, and rows with fewer changes leave it where doubling
    /// reached. A line too small for the sentinels alone grows as well.
    #[test]
    fn a_line_grows_no_further_than_a_rows_every_pixel() {
        for columns in [
            4093, 4096, 4097, 5000, 8188, 8192, 8200, 65_535, 65_536, 70_000, 100_003,
        ] {
            let stride = (columns as usize).div_ceil(8);
            let most = columns as usize + 4;
            for first in [0b1010_1010, 0b0101_0101] {
                let mut line = Line::white(columns);
                assert_eq!(line.changes.capacity(), 4096, "{columns}");
                // A black pixel every 16 first: doubling, short of the most.
                let mut sparse = vec![0; stride];
                sparse.iter_mut().step_by(2).for_each(|b| *b = 0x80);
                holds(&sparse, columns, Polarity::BlackIs1, &mut line, "sparse");
                let room = line.changes.capacity();
                assert!(room <= most, "{columns}: {room}");
                assert!(room == most || room.is_power_of_two(), "{columns}: {room}");
                assert!(room < 2 * (line.len() + 4).max(4096), "{columns}: {room}");
                for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                    let what = std::format!("{columns} {first:#x} {polarity:?}");
                    holds(&vec![first; stride], columns, polarity, &mut line, &what);
                    // A row that starts white has a change fewer than
                    // pixels, which at 4,093 columns fits the first room.
                    let room = line.changes.capacity();
                    assert!(room <= most, "{what}: {room}");
                    if line.len() == columns as usize {
                        assert_eq!(room, most, "{what}");
                    }
                }
                // One of the two started black, a change at every pixel,
                // and the line keeps its room for a row of fewer.
                holds(&sparse, columns, Polarity::BlackIs1, &mut line, "sparse");
                assert_eq!(line.changes.capacity(), most, "{columns}");
            }
        }
        for columns in [1, 63, 64, 65, 255, 256, 257, 300, 1000] {
            let stride = (columns as usize).div_ceil(8);
            let mut line = Line {
                changes: Vec::new(),
            };
            let what = std::format!("{columns} from no room");
            holds(
                &vec![0xaa; stride],
                columns,
                Polarity::BlackIs1,
                &mut line,
                &what,
            );
            assert!(line.changes.capacity() <= columns as usize + 4, "{what}");
        }
    }

    /// A line's row as packed bits, a pixel at a time: black from each even
    /// change to the one after it, or to the width, the bits past the width
    /// 0.
    fn painted_a_pixel_at_a_time(changes: &[u32], columns: u32, polarity: Polarity) -> Vec<u8> {
        let mut row = vec![0; (columns as usize).div_ceil(8)];
        let mut black = false;
        let mut next = changes.iter().peekable();
        for x in 0..columns {
            if next.next_if_eq(&&x).is_some() {
                black = !black;
            }
            if black == (polarity == Polarity::BlackIs1) {
                row[x as usize / 8] |= 0x80 >> (x % 8);
            }
        }
        row
    }

    /// `line` painted over buffers that hold ones, zeros and noise, under
    /// each polarity, against a pixel at a time.
    fn paints(line: &Line, columns: u32, what: &str) {
        let changes = &line.with_sentinels()[..line.len()];
        let stride = (columns as usize).div_ceil(8);
        for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
            let want = painted_a_pixel_at_a_time(changes, columns, polarity);
            for fill in [0xff, 0, 0xa5] {
                let mut row = vec![fill; stride];
                paint(line, columns, polarity, &mut row);
                assert_eq!(row, want, "{what} {polarity:?} over {fill:#x}");
            }
        }
    }

    /// Every row of 1 to 16 pixels, its changes found and painted back:
    /// the row itself under the polarity it was found by, with its bits
    /// past the width 0, and the other polarity's the complement.
    #[test]
    fn every_short_row_paints_back_as_its_pixels() {
        let mut line = Line::white(16);
        for columns in 1..=16u32 {
            let stride = columns.div_ceil(8) as usize;
            let pad = stride as u32 * 8 - columns;
            for pixels in 0..1u32 << columns {
                let bits = (pixels << pad) << (32 - stride * 8);
                let row = &bits.to_be_bytes()[..stride];
                find(row, columns, Polarity::BlackIs1, &mut line);
                let what = std::format!("{columns} {pixels:#x}");
                paints(&line, columns, &what);
                let mut painted = vec![0x5a; stride];
                paint(&line, columns, Polarity::BlackIs1, &mut painted);
                assert_eq!(painted, row, "{what}");
                paint(&line, columns, Polarity::WhiteIs1, &mut painted);
                let inside = (u32::MAX << pad << (32 - stride * 8)).to_be_bytes();
                let complement: Vec<u8> = (row.iter().zip(inside))
                    .map(|(b, inside)| !b & inside)
                    .collect();
                assert_eq!(painted, complement, "{what}");
            }
        }
    }

    /// Rows of noise and sparse rows at widths about each word's end and
    /// past it, their changes found and painted back.
    #[test]
    fn random_rows_about_each_words_end_paint_back() {
        let mut seed = 0x1cdb_2a79_5d8e_c3f1;
        let mut line = Line::white(1);
        let widths = [
            1, 7, 8, 9, 63, 64, 65, 127, 128, 129, 191, 192, 193, 255, 256, 257, 2550, 100_003,
        ];
        for columns in widths {
            for i in 0..8 {
                let mut row = noise(&mut seed, (columns as usize).div_ceil(8));
                if i % 2 == 1 {
                    let mask = noise(&mut seed, row.len());
                    for (byte, m) in row.iter_mut().zip(mask) {
                        if m < 0xf0 {
                            *byte = if i % 4 == 1 { 0 } else { 0xff };
                        }
                    }
                }
                find(&row, columns, Polarity::BlackIs1, &mut line);
                paints(&line, columns, &std::format!("{columns} {i}"));
            }
        }
    }

    /// Runs that start and end on each side of a word's edge, one pixel
    /// long and many words long, a row black to its width and one white,
    /// each at widths that end a word and that don't.
    #[test]
    fn runs_about_the_words_edges_paint_back() {
        for columns in [64, 65, 127, 128, 129, 200, 256, 300, 1000] {
            let mut cases: Vec<Vec<u32>> = vec![vec![], vec![0], vec![columns - 1], vec![0, 1]];
            for edge in (64..columns).step_by(64) {
                for at in [edge - 1, edge, edge + 1] {
                    if at < columns {
                        cases.push(vec![at]);
                    }
                    if at + 1 < columns {
                        cases.push(vec![at, at + 1]);
                    }
                    if at > 2 && at < columns {
                        cases.push(vec![2, at]);
                        cases.push(vec![0, 1, at - 1, at]);
                    }
                }
            }
            for changes in cases {
                let line = Line::of(columns, &changes);
                paints(&line, columns, &std::format!("{columns} {changes:?}"));
            }
        }
    }

    /// The decoder's writing: changes pushed, one taken off, a stretch
    /// copied, then the sentinels; a line cleared keeps its room.
    #[test]
    fn a_line_is_written_a_change_and_a_stretch_at_a_time() {
        let mut line = Line::white(100);
        let room = line.changes.capacity();
        line.clear();
        assert_eq!(line.last(), None);
        assert!(line.push(3, 100));
        assert!(line.push(9, 100));
        assert_eq!(line.last(), Some(9));
        line.pop();
        assert_eq!(line.last(), Some(3));
        assert!(line.copy(&[5, 6, 40], 100));
        assert!(line.copy(&[], 100));
        assert_eq!(line.last(), Some(40));
        line.close(100);
        assert_eq!(line.with_sentinels(), [3, 5, 6, 40, 100, 100, 100, 100]);
        assert_eq!(line.len(), 4);
        line.clear();
        assert_eq!(line.last(), None);
        line.close(100);
        assert_eq!(line.with_sentinels(), [100; 4]);
        assert_eq!(line.changes.capacity(), room);
    }

    /// A line being written grows by doubling, and to no more than its cap
    /// and the sentinels: a change past the cap is refused, by a push or a
    /// copy, and nothing of it is put, wherever the line's room stood.
    #[test]
    fn a_line_being_written_grows_to_its_cap_and_no_further() {
        for most in [1, 2, 5, 8, 12, 13, 100, 4092, 5000] {
            for first in [0, 1, 4, 5, 7, 16] {
                let first = first.min(most + 4);
                let mut line = Line {
                    changes: Vec::with_capacity(first),
                };
                let what = std::format!("{most} from {first}");
                let mut rooms = Vec::new();
                for change in 0..most as u32 {
                    assert!(line.push(change, most), "{what}: {change}");
                    let room = line.changes.capacity();
                    assert!(room <= most + 4, "{what}: {room}");
                    assert!(room >= line.changes.len() + 4, "{what}: {room}");
                    if rooms.last() != Some(&room) {
                        rooms.push(room);
                    }
                }
                assert!(!line.push(most as u32, most), "{what}");
                assert!(!line.copy(&[most as u32], most), "{what}");
                assert_eq!(line.changes.len(), most, "{what}");
                // Each growth after the first push doubled the room, or
                // stopped at the cap.
                for pair in rooms.windows(2) {
                    assert!(
                        pair[1] == 2 * pair[0] || pair[1] == most + 4,
                        "{what}: {rooms:?}"
                    );
                }
                line.close(u32::MAX);
                assert_eq!(line.len(), most, "{what}");
            }
        }
        // A copy that would pass the cap puts none of its stretch; one that
        // reaches it puts all.
        let mut line = Line {
            changes: Vec::with_capacity(8),
        };
        assert!(line.copy(&[1, 2, 3], 6));
        assert!(!line.copy(&[4, 5, 6, 7], 6));
        assert_eq!(line.last(), Some(3));
        assert!(line.copy(&[4, 5, 6], 6));
        assert!(line.changes.capacity() <= 10);
        assert_eq!(line.changes, [1, 2, 3, 4, 5, 6]);
        // A stretch longer than twice the room grows it to the stretch.
        let mut line = Line {
            changes: Vec::with_capacity(8),
        };
        let long: Vec<u32> = (0..100).collect();
        assert!(line.copy(&long, 1000));
        assert_eq!(line.changes.capacity(), 104);
    }
}
