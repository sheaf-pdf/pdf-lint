//! A row as its changing elements, the terms T.6 defines its coding in
//! (2.2.2), and the finder that takes them from a packed row.
//!
//! A [`Line`] is the positions where a row's color changes, strictly
//! ascending and each below the width, a change to black at an even index;
//! then four sentinels equal to the width. The sentinels stand where T.6
//! puts the imaginary changing element just after the last pixel
//! (2.2.5.2), and they are what keeps the row coder's reads inside the
//! line: with `n` changes it reads no further than `n + 2`.

use alloc::vec::Vec;

use crate::params::Polarity;

/// The sentinels after a line's changes.
const SENTINELS: usize = 4;

/// The changes a line holds room for at first: 16 KiB of them with the
/// sentinels. A row with more grows it, to no more than a row's every
/// pixel.
const FIRST_ROOM: u32 = 4092;

/// A row's changing elements, then four sentinels equal to its width.
pub(crate) struct Line {
    changes: Vec<u32>,
}

impl Line {
    /// The imaginary white row above a page's first row (T.6, 2.2.1): no
    /// change, only the sentinels, with room for the changes of a row
    /// `columns` wide up to 4,092 of them.
    pub(crate) fn white(columns: u32) -> Line {
        let mut changes = Vec::with_capacity(columns.min(FIRST_ROOM) as usize + SENTINELS);
        changes.extend_from_slice(&[columns; SENTINELS]);
        Line { changes }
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
}
