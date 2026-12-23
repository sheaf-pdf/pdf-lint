//! The writer's parts (Technical Note #5176): an INDEX (§5), a DICT's
//! integers and operators (§4), and a charset (§13), an FDSelect (§19) and an
//! encoding (§12) in each of their formats, each with the chooser of the
//! smallest. Each is laid out by its size before it's written, and written to
//! an [`Out`], which a layout counts ([`Count`]) and the emit fills (a
//! `Vec<u8>`), so that what's written is what was laid out, byte for byte.
//!
//! No real number is written anew: a DICT's real is copied as its bytes,
//! so there is no writer of Table 5's nibbles.

use alloc::vec::Vec;

use crate::dict::Operator;

/// Where a part is written: counted, or written.
pub(crate) trait Out {
    /// Takes `bytes`.
    fn put(&mut self, bytes: &[u8]);

    /// Takes one byte.
    fn byte(&mut self, byte: u8) {
        self.put(&[byte]);
    }

    /// Takes `value` as a DICT integer of `width` bytes ([`int_at`]): a
    /// layout's offset, which a count takes as its width whatever its value,
    /// as the layout's widths are what its sizes are found from.
    fn int_at(&mut self, value: i32, width: u8) {
        int_at(self, value, width);
    }
}

/// Counts what's written, saturating: a layout's sizes, which the caller
/// holds to the output's limits before a byte is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Count(pub(crate) u64);

impl Out for Count {
    fn put(&mut self, bytes: &[u8]) {
        self.0 = self.0.saturating_add(bytes.len() as u64);
    }

    fn int_at(&mut self, _: i32, width: u8) {
        self.0 = self.0.saturating_add(u64::from(width));
    }
}

/// What `write` writes, counted.
pub(crate) fn count(write: impl FnOnce(&mut Count)) -> u64 {
    let mut count = Count(0);
    write(&mut count);
    count.0
}

impl Out for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// The least offSize (§5, Table 2) that holds `largest`: 1 to 4 bytes.
pub(crate) const fn off_size(largest: u64) -> u8 {
    match largest {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    }
}

/// The size of an INDEX (§5, Table 7) of `count` objects of `data` bytes in
/// all: its count alone, 2 bytes, where it's empty; else its count, its
/// offSize, the least that holds its last offset (`data` + 1), its count and
/// one offsets, and the objects.
pub(crate) fn index_size(count: usize, data: u64) -> u64 {
    if count == 0 {
        return 2;
    }
    let size = u64::from(off_size(data.saturating_add(1)));
    let offsets = (count as u64 + 1).saturating_mul(size);
    3_u64.saturating_add(offsets).saturating_add(data)
}

/// Writes an INDEX's head (§5, Table 7): its count, and where it has an
/// object, its offSize, the least for `data` bytes of objects, and its
/// offsets, from 1, by the objects' `lengths`, which sum to `data`; the
/// caller writes the objects after it, in order. The count is a Card16 and
/// `data` + 1 fits 4 bytes, as the layout held them.
pub(crate) fn index_head(
    out: &mut impl Out,
    count: u16,
    data: u64,
    lengths: impl Iterator<Item = usize>,
) {
    out.put(&count.to_be_bytes());
    if count == 0 {
        return;
    }
    let size = off_size(data.saturating_add(1));
    out.byte(size);
    let mut offset: u64 = 1;
    index_offset(out, offset, size);
    for length in lengths {
        offset = offset.saturating_add(length as u64);
        index_offset(out, offset, size);
    }
}

/// Writes an INDEX's offset of `size` bytes, big-endian, an offset that fits
/// 4 bytes, as the layout held it.
fn index_offset(out: &mut impl Out, offset: u64, size: u8) {
    let bytes = (offset as u32).to_be_bytes();
    out.put(&bytes[4 - usize::from(size)..]);
}

/// The width in bytes of the smallest of Table 3's forms that holds `value`
/// (§4): 1 for −107 to 107, 2 for ±108 to ±1,131, 3 for a 16-bit integer,
/// and 5 for the rest.
pub(crate) const fn int_width(value: i32) -> u8 {
    match value {
        -107..=107 => 1,
        108..=1131 | -1131..=-108 => 2,
        -32_768..=32_767 => 3,
        _ => 5,
    }
}

/// The width an offset or a size of `value` takes at the least (§4): its
/// [`int_width`], and 5 for a value past an `i32`, which no DICT can write
/// and the layout refuses.
pub(crate) fn offset_width(value: u64) -> u8 {
    match i32::try_from(value) {
        Ok(value) => int_width(value),
        Err(_) => 5,
    }
}

/// Whether `width`'s form holds `value`: 1 for −107 to 107; 2 for ±108 to
/// ±1,131 (the two-byte forms hold no smaller number); 3 for a 16-bit
/// integer; 5 for any.
pub(crate) const fn holds(width: u8, value: i32) -> bool {
    match width {
        1 => matches!(value, -107..=107),
        2 => matches!(value, 108..=1131 | -1131..=-108),
        3 => matches!(value, -32_768..=32_767),
        5 => true,
        _ => false,
    }
}

/// Writes `value` as a DICT integer in the smallest of Table 3's forms.
pub(crate) fn int<O: Out + ?Sized>(out: &mut O, value: i32) {
    int_at(out, value, int_width(value));
}

/// Writes `value` as a DICT integer in the form of `width` bytes (1, 2, 3 or
/// 5), which holds it ([`holds`]: the layout's widths do); a form that
/// doesn't is written as Table 3's five-byte one, which holds any.
pub(crate) fn int_at<O: Out + ?Sized>(out: &mut O, value: i32, width: u8) {
    let width = if holds(width, value) { width } else { 5 };
    match width {
        1 => out.byte((value + 139) as u8),
        2 => {
            let (first, n) = match value {
                108.. => (247, value - 108),
                _ => (251, -value - 108),
            };
            out.put(&[first + (n >> 8) as u8, n as u8]);
        }
        3 => {
            let [high, low] = (value as i16).to_be_bytes();
            out.put(&[28, high, low]);
        }
        _ => {
            out.byte(29);
            out.put(&value.to_be_bytes());
        }
    }
}

/// Writes `value` as a Type 2 charstring integer in the smallest of §3.2's
/// forms (Technical Note #5177): its bytes are those of the DICT forms of
/// the same widths ([`int_at`]), as the two notes give the one, two and
/// three byte forms alike (#5176's Table 3, #5177's Table 1).
pub(crate) fn charstring_int<O: Out + ?Sized>(out: &mut O, value: i16) {
    let value = i32::from(value);
    int_at(out, value, int_width(value));
}

/// Writes `operator`'s bytes (§4): its byte, or the escape, 12, and its
/// second.
pub(crate) fn operator(out: &mut impl Out, operator: Operator) {
    match operator.code().to_be_bytes() {
        [0, code] => out.byte(code),
        [_, code] => out.put(&[12, code]),
    }
}

/// An operand of a DICT entry a writer writes (§4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operand<'b> {
    /// An integer, in its smallest form: a SID, a size.
    Int(i32),
    /// An offset, in the form of the width the layout gives it.
    At(i32, u8),
    /// A token copied as the data holds it: a real is never written anew.
    Token(&'b [u8]),
}

/// Writes a DICT entry (§4): its `operands`, each in its form, then its
/// `operator`.
pub(crate) fn entry<'b>(
    out: &mut impl Out,
    operands: impl IntoIterator<Item = Operand<'b>>,
    op: Operator,
) {
    for operand in operands {
        match operand {
            Operand::Int(value) => int(out, value),
            Operand::At(value, width) => out.int_at(value, width),
            Operand::Token(bytes) => out.put(bytes),
        }
    }
    operator(out, op);
}

/// A charset's format (§13): 0, a key a glyph; 1, ranges of up to 256 keys
/// in order (a Card8 `nLeft`); 2, ranges of up to 65,536 (a Card16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CharsetForm {
    /// Format 0 (Table 17).
    Format0,
    /// Format 1 (Tables 18, 19).
    Format1,
    /// Format 2 (Tables 20, 21).
    Format2,
}

/// How many ranges `keys` take where a range holds at most `most` keys, each
/// one more than the one before it.
fn ranges(keys: impl Iterator<Item = u16>, most: u32) -> u64 {
    let mut ranges = 0;
    let mut previous: Option<(u16, u32)> = None;
    for key in keys {
        previous = match previous {
            Some((last, length)) if length < most && last.checked_add(1) == Some(key) => {
                Some((key, length + 1))
            }
            _ => {
                ranges += 1;
                Some((key, 1))
            }
        };
    }
    ranges
}

/// The smallest form of a charset of `keys` (the glyphs' names from GID 1,
/// SIDs or CIDs) and its size in bytes, its format byte with it: format 0's
/// 2 a key, format 1's 3 a range of up to 256, format 2's 4 a range of up to
/// 65,536, the lower format where two are the same size. It reads `keys`
/// three times.
pub(crate) fn charset_form(keys: impl Iterator<Item = u16> + Clone) -> (CharsetForm, u64) {
    let format0 = 1 + 2 * keys.clone().count() as u64;
    let format1 = 1 + 3 * ranges(keys.clone(), 256);
    let format2 = 1 + 4 * ranges(keys, 65_536);
    if format0 <= format1 && format0 <= format2 {
        (CharsetForm::Format0, format0)
    } else if format1 <= format2 {
        (CharsetForm::Format1, format1)
    } else {
        (CharsetForm::Format2, format2)
    }
}

/// Writes a charset of `keys` in `form` (§13, Tables 17-21).
pub(crate) fn charset(out: &mut impl Out, form: CharsetForm, keys: impl Iterator<Item = u16>) {
    let (format, most) = match form {
        CharsetForm::Format0 => {
            out.byte(0);
            for key in keys {
                out.put(&key.to_be_bytes());
            }
            return;
        }
        CharsetForm::Format1 => (1, 256),
        CharsetForm::Format2 => (2, 65_536),
    };
    out.byte(format);
    // The range being read: its first key, and how many keys it has.
    let mut range: Option<(u16, u32)> = None;
    for key in keys {
        range = match range {
            Some((first, length))
                if length < most && u32::from(first) + length == u32::from(key) =>
            {
                Some((first, length + 1))
            }
            Some(done) => {
                charset_range(out, format, done);
                Some((key, 1))
            }
            None => Some((key, 1)),
        };
    }
    if let Some(done) = range {
        charset_range(out, format, done);
    }
}

/// Writes a charset's range of `format` (1 or 2), its first key and how many
/// keys follow it, `nLeft`, a Card8 or a Card16 (Tables 19, 21).
fn charset_range(out: &mut impl Out, format: u8, (first, length): (u16, u32)) {
    out.put(&first.to_be_bytes());
    let left = length - 1;
    match format {
        1 => out.byte(left as u8),
        _ => out.put(&(left as u16).to_be_bytes()),
    }
}

/// An FDSelect's format (§19): 0, a byte a glyph; 3, ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FdSelectForm {
    /// Format 0 (Table 27).
    Format0,
    /// Format 3 (Tables 28, 29).
    Format3,
}

/// The smaller form of an FDSelect of `fds` (each glyph's Font DICT, from
/// GID 0) and its size in bytes: format 0's byte a glyph, or format 3's
/// count, 3 bytes a range of one Font DICT and its sentinel; format 0 where
/// the two are the same size.
pub(crate) fn fd_select_form(fds: impl Iterator<Item = u8> + Clone) -> (FdSelectForm, u64) {
    let format0 = 1 + fds.clone().count() as u64;
    let mut runs = 0_u64;
    let mut previous = None;
    for fd in fds {
        if previous != Some(fd) {
            runs += 1;
            previous = Some(fd);
        }
    }
    let format3 = 1 + 2 + 3 * runs + 2;
    match format0 <= format3 {
        true => (FdSelectForm::Format0, format0),
        false => (FdSelectForm::Format3, format3),
    }
}

/// Writes an FDSelect of `fds` in `form` (§19, Tables 27-29), its sentinel
/// the glyph count, the `fds`' own; both are Card16s, as the layout held
/// them.
pub(crate) fn fd_select(
    out: &mut impl Out,
    form: FdSelectForm,
    fds: impl Iterator<Item = u8> + Clone,
) {
    match form {
        FdSelectForm::Format0 => {
            out.byte(0);
            for fd in fds {
                out.byte(fd);
            }
        }
        FdSelectForm::Format3 => {
            out.byte(3);
            let mut runs = 0_u16;
            let mut previous = None;
            for fd in fds.clone() {
                if previous != Some(fd) {
                    runs = runs.wrapping_add(1);
                    previous = Some(fd);
                }
            }
            out.put(&runs.to_be_bytes());
            let mut previous = None;
            let mut glyphs = 0_u16;
            for (gid, fd) in fds.enumerate() {
                if previous != Some(fd) {
                    out.put(&(gid as u16).to_be_bytes());
                    out.byte(fd);
                    previous = Some(fd);
                }
                glyphs = (gid as u16).wrapping_add(1);
            }
            out.put(&glyphs.to_be_bytes());
        }
    }
}

/// The most codes an encoding's main table gives (§12): format 1's, every
/// code, in at most 255 ranges (Tables 12, 13: nRanges, `first` and nLeft
/// are Card8s), as format 0 gives 255 (Table 11: nCodes is a Card8).
pub(crate) const ENCODING_CODES: usize = 256;

/// The most codes format 0's main table gives, nCodes' Card8's, and the
/// most ranges format 1's has, nRanges': 255 each (Tables 11, 12).
const FORMAT_ITEMS: usize = 255;

/// The most supplements an encoding has (Table 14: nSups is a Card8).
pub(crate) const ENCODING_SUPPLEMENTS: usize = 255;

/// An encoding of a font's own, laid out (§12): the codes of its glyphs from
/// GID 1, one each, and its supplements, more codes, each for a glyph by its
/// SID, in ascending code. Held inline: 256 codes at the most, in a form
/// that holds them, and 255 supplements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EncodingTable {
    /// The codes of glyphs 1 to `codes_len`, in GID order.
    codes: [u8; ENCODING_CODES],
    /// How many there are.
    codes_len: u16,
    /// The supplements: each a code and its glyph's SID.
    supplements: [(u8, u16); ENCODING_SUPPLEMENTS],
    /// How many there are.
    supplements_len: u8,
}

/// An encoding's format (§12): 0, a code a glyph; 1, ranges of codes in
/// order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EncodingForm {
    /// Format 0 (Table 11).
    Format0,
    /// Format 1 (Tables 12, 13).
    Format1,
}

impl Default for EncodingTable {
    fn default() -> EncodingTable {
        EncodingTable {
            codes: [0; ENCODING_CODES],
            codes_len: 0,
            supplements: [(0, 0); ENCODING_SUPPLEMENTS],
            supplements_len: 0,
        }
    }
}

impl EncodingTable {
    /// Gives the next glyph its code; `false`, giving none, where a form
    /// can't hold it: a 257th, or a 256th of a 256th range, as 256 codes
    /// only format 1 holds, in 255 ranges at the most.
    pub(crate) fn code(&mut self, code: u8) -> bool {
        let len = usize::from(self.codes_len);
        let Some(slot) = self.codes.get_mut(len) else {
            return false;
        };
        *slot = code;
        self.codes_len += 1;
        if len == FORMAT_ITEMS && self.ranges() > FORMAT_ITEMS {
            self.codes_len -= 1;
            return false;
        }
        true
    }

    /// Takes the last glyph's code back, and gives it.
    pub(crate) fn pop(&mut self) -> Option<u8> {
        let last = self.codes().last().copied()?;
        self.codes_len -= 1;
        Some(last)
    }

    /// Adds a supplement, `code` for the glyph of `sid`, after those added,
    /// which the caller adds in ascending code; `false`, adding none, where
    /// there are 255.
    pub(crate) fn supplement(&mut self, code: u8, sid: u16) -> bool {
        let Some(slot) = self.supplements.get_mut(usize::from(self.supplements_len)) else {
            return false;
        };
        *slot = (code, sid);
        self.supplements_len += 1;
        true
    }

    /// The codes of glyphs from GID 1, in GID order.
    pub(crate) fn codes(&self) -> &[u8] {
        &self.codes[..usize::from(self.codes_len)]
    }

    /// The supplements, each a code and its glyph's SID, in ascending code.
    pub(crate) fn supplements(&self) -> &[(u8, u16)] {
        &self.supplements[..usize::from(self.supplements_len)]
    }

    /// How many ranges of codes in order the codes take (format 1's): a
    /// range ends where the next code isn't one more, so none passes 255.
    fn ranges(&self) -> usize {
        let codes = self.codes();
        let breaks = codes
            .windows(2)
            .filter(|w| u16::from(w[0]) + 1 != u16::from(w[1]))
            .count();
        usize::from(!codes.is_empty()) + breaks
    }

    /// The smaller form that holds the codes, format 0 where the two are
    /// the same size (256 codes only format 1 holds), and the encoding's
    /// size in bytes: its format byte and count, format 0's byte a code or
    /// format 1's two a range, and where it has supplements, their count
    /// and three bytes each.
    pub(crate) fn form(&self) -> (EncodingForm, u64) {
        let codes = self.codes().len();
        let format0 = 2 + codes as u64;
        let format1 = 2 + 2 * self.ranges() as u64;
        let supplements = match self.supplements().len() {
            0 => 0,
            n => 1 + 3 * n as u64,
        };
        match codes <= FORMAT_ITEMS && format0 <= format1 {
            true => (EncodingForm::Format0, format0 + supplements),
            false => (EncodingForm::Format1, format1 + supplements),
        }
    }

    /// Writes the encoding in `form` (§12, Tables 11-15): its format byte,
    /// its high bit set where it has supplements.
    pub(crate) fn write(&self, out: &mut impl Out, form: EncodingForm) {
        let supplemented = if self.supplements().is_empty() {
            0
        } else {
            0x80
        };
        match form {
            EncodingForm::Format0 => {
                // 255 at the most: [`EncodingTable::form`] gives 256 codes
                // format 1.
                out.put(&[supplemented, self.codes_len as u8]);
                out.put(self.codes());
            }
            EncodingForm::Format1 => {
                out.put(&[1 | supplemented, self.ranges() as u8]);
                let codes = self.codes();
                let mut i = 0;
                while i < codes.len() {
                    let first = codes[i];
                    let mut left = 0_u8;
                    while i + 1 < codes.len() && u16::from(codes[i]) + 1 == u16::from(codes[i + 1])
                    {
                        left += 1;
                        i += 1;
                    }
                    out.put(&[first, left]);
                    i += 1;
                }
            }
        }
        if supplemented != 0 {
            out.byte(self.supplements_len);
            for &(code, sid) in self.supplements() {
                out.byte(code);
                out.put(&sid.to_be_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::dict::{Number, Token, token};
    use crate::fault::Structure;
    use crate::fixture::{self, Font as Built};
    use crate::index::Index;
    use crate::limits::{Budget, Limits};
    use crate::{CharsetFormat, EncodingFormat, Font, FontSet};

    /// What `write` writes.
    fn bytes(write: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        write(&mut out);
        out
    }

    /// A plain generator: the inputs only have to vary, and a seed gives the
    /// same ones each run.
    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// Table 4's nine examples, typed from the note.
    #[test]
    fn table_4s_examples_are_written_as_the_note_types_them() {
        let examples: [(i32, &[u8]); 9] = [
            (0, &[0x8b]),
            (100, &[0xef]),
            (-100, &[0x27]),
            (1000, &[0xfa, 0x7c]),
            (-1000, &[0xfe, 0x7c]),
            (10000, &[0x1c, 0x27, 0x10]),
            (-10000, &[0x1c, 0xd8, 0xf0]),
            (100_000, &[0x1d, 0x00, 0x01, 0x86, 0xa0]),
            (-100_000, &[0x1d, 0xff, 0xfe, 0x79, 0x60]),
        ];
        for (value, encoding) in examples {
            assert_eq!(bytes(|out| int(out, value)), encoding, "{value}");
            assert_eq!(usize::from(int_width(value)), encoding.len(), "{value}");
        }
    }

    /// Each form at its ends is the smallest that holds the value, and the
    /// crate's tokenizer reads it back; and a value is written at each
    /// wider width that holds it, but not at 2 bytes below 108, which no
    /// two-byte form holds.
    #[test]
    fn each_integer_form_is_the_smallest_at_its_ends_and_reads_back() {
        let ends = [
            (-1131, 2),
            (-1132, 3),
            (-108, 2),
            (-107, 1),
            (0, 1),
            (107, 1),
            (108, 2),
            (1131, 2),
            (1132, 3),
            (32767, 3),
            (32768, 5),
            (-32768, 3),
            (-32769, 5),
            (i32::MIN, 5),
            (i32::MAX, 5),
        ];
        for (value, width) in ends {
            let written = bytes(|out| int(out, value));
            assert_eq!(
                (written.len(), int_width(value)),
                (width, width as u8),
                "{value}"
            );
            let read = Some((Token::Operand(Number::Integer(value), false), width));
            assert_eq!(token(&written, 0), read, "{value}");
            for wider in [1, 2, 3, 5] {
                let at = bytes(|out| int_at(out, value, wider));
                match holds(wider, value) {
                    true => assert_eq!(at.len(), usize::from(wider), "{value} at {wider}"),
                    false => assert_eq!(at.len(), 5, "{value} at {wider}: the five-byte form"),
                }
                let read = Some((Token::Operand(Number::Integer(value), false), at.len()));
                assert_eq!(token(&at, 0), read, "{value} at {wider}");
            }
        }
        assert!(!holds(2, 0) && !holds(2, 107) && holds(2, 108) && !holds(2, 1132));
        assert!(!holds(4, 0) && !holds(0, 0), "no form of 4 bytes or none");
        // A count takes an offset at its width, whatever its value.
        assert_eq!(count(|out| out.int_at(5, 3)), 3);
        assert_eq!(count(|out| out.int_at(i32::MAX, 1)), 1);
        assert_eq!(offset_width(107), 1);
        assert_eq!(offset_width(1 << 31), 5);
    }

    /// A writer's output in an array, as long as Table 3's longest form, so
    /// that the exhaustive test below allocates nothing.
    #[derive(Default)]
    struct Written {
        /// The bytes written, the first `len` of them.
        bytes: [u8; 5],
        /// How many.
        len: usize,
    }

    impl Out for Written {
        fn put(&mut self, bytes: &[u8]) {
            self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        }
    }

    /// `value` written as a DICT integer in a form of each width, 1, 2, 3 and
    /// 5 bytes, is written in that form where it holds the value and in
    /// Table 3's five-byte form where it doesn't, and reads back as that
    /// integer, the reader ending where the writer did; and the width the
    /// writer picks is the least that holds it. A Type 2 charstring's
    /// integer is written by the same forms (#5177's Table 1).
    fn reads_back_in_each_form(value: i32) {
        let least = int_width(value);
        assert!(holds(least, value), "{value}");
        for width in [1, 2, 3, 5] {
            assert!(width >= least || !holds(width, value), "{value} at {width}");
            let mut out = Written::default();
            int_at(&mut out, value, width);
            let expected = if holds(width, value) { width } else { 5 };
            assert_eq!(out.len, usize::from(expected), "{value} at {width}");
            match token(&out.bytes[..out.len], 0) {
                Some((Token::Operand(Number::Integer(read), false), end)) => {
                    assert_eq!((read, end), (value, out.len), "{value} at {width}");
                }
                other => panic!("{value} at {width} reads back as {other:?}"),
            }
        }
    }

    /// [`reads_back_in_each_form`] for every `i32` (2^32 values, each at four
    /// widths), with overflow checks on, as the test profile has them; the
    /// values shared out across the machine's cores. It takes about a minute
    /// and a half on four, so it's run on its own, by name with `--ignored`;
    /// the default suite holds each form at its ends
    /// ([`each_integer_form_is_the_smallest_at_its_ends_and_reads_back`]).
    #[test]
    #[ignore = "every i32 at each width, run on its own by name"]
    fn every_dict_integer_reads_back_in_each_form() {
        const VALUES: u64 = 1 << 32;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
        let share = VALUES.div_ceil(threads);
        std::thread::scope(|scope| {
            for thread in 0..threads {
                scope.spawn(move || {
                    let (first, last) = (thread * share, ((thread + 1) * share).min(VALUES));
                    // Each `u32`'s bits as an `i32`: every `i32` once.
                    for n in first..last {
                        reads_back_in_each_form(n as u32 as i32);
                    }
                });
            }
        });
    }

    /// An entry's operands as given, its real a token copied: a `ROS` of a
    /// supplement of 20 digits keeps them, which no `Decimal` holds.
    #[test]
    fn an_entry_keeps_a_copied_tokens_bytes() {
        let real = fixture::real("12345678901234567890");
        let written = bytes(|out| {
            let operands = [
                Operand::Int(391),
                Operand::At(400, 3),
                Operand::Token(&real),
            ];
            entry(out, operands, Operator::Ros);
        });
        let expected = [
            fixture::int(391),
            vec![28, 1, 144],
            real.clone(),
            fixture::op(Operator::Ros),
        ]
        .concat();
        assert_eq!(written, expected);
        assert_eq!(bytes(|out| operator(out, Operator::CharStrings)), [17]);
        assert_eq!(bytes(|out| operator(out, Operator::Ros)), [12, 30]);
    }

    /// An INDEX of `objects`, written whole.
    fn index_of(objects: &[&[u8]]) -> Vec<u8> {
        let data: u64 = objects.iter().map(|object| object.len() as u64).sum();
        let mut out = Vec::new();
        let lengths = objects.iter().map(|object| object.len());
        index_head(&mut out, objects.len() as u16, data, lengths);
        for object in objects {
            out.extend_from_slice(object);
        }
        assert_eq!(out.len() as u64, index_size(objects.len(), data));
        out
    }

    /// Table 7's layout on two objects, typed by hand: the count, the offset
    /// size, three offsets from 1, and the objects.
    #[test]
    fn a_two_object_index_is_table_7s_layout() {
        let written = index_of(&[b"ab", b"c"]);
        assert_eq!(written, [0, 2, 1, 1, 3, 4, b'a', b'b', b'c']);
        assert_eq!(index_of(&[]), [0, 0], "an empty INDEX is its count");
        assert_eq!(index_size(0, 0), 2);
        assert_eq!(index_of(&[b""]), [0, 1, 1, 1, 1]);
    }

    /// An INDEX's offset size is the least that holds its last offset, its
    /// data and one: at each boundary, with one object and with several,
    /// read back by the crate's reader; the last by its size alone.
    #[test]
    fn an_indexs_offset_size_is_the_least_at_each_boundary() {
        for (data, size) in [(254, 1), (255, 2), (65_534, 2), (65_535, 3)] {
            let whole = vec![0x5A; data];
            let third = data / 3;
            let split: [&[u8]; 3] = [
                &whole[..third],
                &whole[third..2 * third],
                &whole[2 * third..],
            ];
            for objects in [&[whole.as_slice()][..], &split[..]] {
                let written = index_of(objects);
                assert_eq!(written[2], size, "{data} bytes");
                let mut budget = Budget::default();
                let read = Index::read(&written, 0, Structure::GlobalSubrIndex, &mut budget);
                let read = read.unwrap();
                assert_eq!((read.offset_size(), read.end()), (size, written.len()));
                assert!(read.iter().eq(objects.iter().copied()));
            }
        }
        assert_eq!(off_size((1 << 24) - 1), 3);
        assert_eq!(off_size(1 << 24), 4);
        assert_eq!(index_size(1, (1 << 24) - 2), 3 + 2 * 3 + (1 << 24) - 2);
        assert_eq!(index_size(1, (1 << 24) - 1), 3 + 2 * 4 + (1 << 24) - 1);
        assert_eq!(off_size(u64::MAX), 4);
    }

    /// Each charset format's size, by writing it.
    fn charset_sizes(keys: &[u16]) -> [u64; 3] {
        let forms = [
            CharsetForm::Format0,
            CharsetForm::Format1,
            CharsetForm::Format2,
        ];
        forms.map(|form| count(|out| charset(out, form, keys.iter().copied())))
    }

    /// A name-keyed font of `charset` and `glyphs` glyphs, read.
    fn with_charset(charset: Vec<u8>, glyphs: usize) -> fixture::FontAt {
        Built {
            charset: Some(charset),
            charstrings: vec![vec![14]; glyphs],
            ..Built::default()
        }
        .build()
    }

    /// The charset chooser gives the smallest form, ties to the lower, on
    /// seeded keys of runs and gaps; each form read back by the crate's
    /// reader names the glyphs so.
    #[test]
    fn the_charset_chooser_is_the_smallest_and_each_form_reads_back() {
        let mut state = 0x0cff_c5e7_0003_u64;
        for round in 0..300 {
            let len = (xorshift(&mut state) % 600) as usize;
            let mut keys = Vec::new();
            let mut next = 1 + (xorshift(&mut state) % 50) as u16;
            while keys.len() < len {
                let run = match round % 3 {
                    0 => 1,
                    1 => 1 + xorshift(&mut state) % 8,
                    _ => 1 + xorshift(&mut state) % 400,
                };
                for _ in 0..run {
                    keys.push(next);
                    next = next.wrapping_add(1).max(1);
                }
                next = next.wrapping_add((xorshift(&mut state) % 3) as u16).max(1);
            }
            keys.truncate(len);
            let sizes = charset_sizes(&keys);
            let (form, size) = charset_form(keys.iter().copied());
            let least = *sizes.iter().min().unwrap();
            let first = sizes.iter().position(|&s| s == least).unwrap();
            let forms = [
                CharsetForm::Format0,
                CharsetForm::Format1,
                CharsetForm::Format2,
            ];
            assert_eq!((form, size), (forms[first], least), "{keys:?}");
            for (form, format) in forms.into_iter().zip([
                CharsetFormat::Format0,
                CharsetFormat::Format1,
                CharsetFormat::Format2,
            ]) {
                let written = bytes(|out| charset(out, form, keys.iter().copied()));
                let font = with_charset(written, keys.len() + 1);
                let mut budget = Budget::default();
                let set = FontSet::read(&font.data, &mut budget, ()).unwrap();
                let read = set.font(0, &mut budget, ()).unwrap();
                assert_eq!(read.charset().format(), format);
                for (gid, &key) in (1..).zip(&keys) {
                    assert_eq!(read.charset().sid(gid).map(crate::Sid::get), Some(key));
                }
            }
        }
    }

    /// The FDSelect chooser gives the smaller form, ties to format 0; each
    /// read back by the crate's reader gives each glyph its Font DICT.
    #[test]
    fn the_fd_select_chooser_is_the_smaller_and_each_form_reads_back() {
        let mut state = 0x0cff_fd5e_1ec7_u64;
        for round in 0..200 {
            let len = 1 + (xorshift(&mut state) % 40) as usize;
            let mut fds = Vec::new();
            while fds.len() < len {
                let fd = (xorshift(&mut state) % 4) as u8;
                let run = 1 + xorshift(&mut state) % if round % 2 == 0 { 2 } else { 12 };
                fds.extend((0..run).map(|_| fd));
            }
            fds.truncate(len);
            let sizes = [FdSelectForm::Format0, FdSelectForm::Format3]
                .map(|form| count(|out| fd_select(out, form, fds.iter().copied())));
            let (form, size) = fd_select_form(fds.iter().copied());
            let least = sizes[0].min(sizes[1]);
            let chosen = match sizes[0] <= sizes[1] {
                true => FdSelectForm::Format0,
                false => FdSelectForm::Format3,
            };
            assert_eq!((form, size), (chosen, least), "{fds:?}");
            for form in [FdSelectForm::Format0, FdSelectForm::Format3] {
                let written = bytes(|out| fd_select(out, form, fds.iter().copied()));
                let cid = Built::cid();
                let font_dicts = vec![fixture::FontDict::of(Vec::new(), Vec::new()); 4];
                let font = Built {
                    charstrings: vec![vec![14]; fds.len()],
                    charset: Some(fixture::charset_0(
                        &(1..fds.len() as u16).collect::<Vec<_>>(),
                    )),
                    cid: Some(fixture::Cid {
                        fd_array_entry: true,
                        font_dicts,
                        fd_select: Some(written),
                    }),
                    ..cid
                }
                .build();
                let mut budget = Budget::default();
                let set = FontSet::read(&font.data, &mut budget, ()).unwrap();
                let read = set.font(0, &mut budget, ()).unwrap();
                for (gid, &fd) in (0..).zip(&fds) {
                    assert_eq!(read.fd_index(gid), Some(fd), "{form:?} {fds:?}");
                }
            }
        }
    }

    /// The encoding chooser gives the smaller form, ties to format 0, its
    /// supplements' size with it; each form read back by the crate's reader
    /// gives each code its glyph, a supplement's by its SID, which the
    /// ISOAdobe charset gives glyph SID.
    #[test]
    fn the_encoding_chooser_is_the_smaller_and_each_form_reads_back() {
        let mut state = 0x0cff_e2c0_d1e5_u64;
        for round in 0..300 {
            let mut table = EncodingTable::default();
            let len = (xorshift(&mut state) % 120) as usize;
            let mut code = (xorshift(&mut state) % 40) as u8;
            let mut used = [false; 256];
            for _ in 0..len {
                if used[usize::from(code)] {
                    break;
                }
                used[usize::from(code)] = true;
                assert!(table.code(code));
                let step = match round % 3 {
                    0 => 1,
                    1 => 1 + xorshift(&mut state) % 3,
                    _ => 1 + xorshift(&mut state) % 9,
                };
                match code.checked_add(step as u8) {
                    Some(next) => code = next,
                    None => break,
                }
            }
            let coded = table.codes().len();
            let supplements = (xorshift(&mut state) % 6) as usize;
            for code in (0..=u8::MAX)
                .filter(|&c| !used[usize::from(c)])
                .take(supplements)
            {
                // A glyph of the main table, by its SID, the ISOAdobe
                // charset's: its GID.
                let gid = 1 + (xorshift(&mut state) % (coded.max(1) as u64)) as u16;
                assert!(table.supplement(code, gid));
            }
            let sizes = [EncodingForm::Format0, EncodingForm::Format1]
                .map(|form| count(|out| table.write(out, form)));
            let chosen = match sizes[0] <= sizes[1] {
                true => EncodingForm::Format0,
                false => EncodingForm::Format1,
            };
            assert_eq!(table.form(), (chosen, sizes[0].min(sizes[1])));
            for (form, format) in [
                (EncodingForm::Format0, EncodingFormat::Format0),
                (EncodingForm::Format1, EncodingFormat::Format1),
            ] {
                let written = bytes(|out| table.write(out, form));
                let font = Built {
                    encoding: Some(written),
                    charstrings: vec![vec![14]; coded.max(1) + 1],
                    ..Built::default()
                }
                .build();
                let (read, faults) = read_font(&font.data);
                let encoding = read.encoding().unwrap();
                assert_eq!(encoding.format(), format);
                assert_eq!(faults, 0);
                assert_eq!(encoding.has_supplements(), !table.supplements().is_empty());
                for (gid, &code) in (1..).zip(table.codes()) {
                    assert_eq!(encoding.gid(code), Some(gid));
                }
                for &(code, sid) in table.supplements() {
                    assert_eq!(encoding.gid(code), Some(sid));
                }
            }
        }
    }

    /// The font of `data`, and how many faults its read gave.
    fn read_font(data: &[u8]) -> (Font<'_>, usize) {
        let mut budget = Budget::new(Limits::DEFAULT);
        let mut faults = Vec::new();
        let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
        let font = set.font(0, &mut budget, &mut faults).unwrap();
        (font, faults.len())
    }

    /// An encoding's table holds 255 supplements, a Card8's count, and 256
    /// codes where format 1 holds them: in one range, `first` 0 and nLeft
    /// 255, but not in 256 ranges, so the 256th of those is refused, as is
    /// a 257th; 255 codes are format 0's where that's smaller.
    #[test]
    fn an_encodings_table_holds_255_supplements_and_256_codes_in_format_1() {
        let mut table = EncodingTable::default();
        for code in 0..255 {
            assert!(table.supplement(code, 1));
        }
        assert!(!table.supplement(255, 1));
        assert_eq!(table.supplements().len(), 255);
        let mut table = EncodingTable::default();
        for code in 0..=255 {
            assert!(table.code(code));
        }
        assert!(!table.code(0), "a 257th");
        assert_eq!(table.codes().len(), 256);
        assert_eq!(table.form(), (EncodingForm::Format1, 4));
        let written = bytes(|out| table.write(out, EncodingForm::Format1));
        assert_eq!(written, [1, 1, 0, 255]);
        // Each code its glyph, read back.
        let sids: Vec<u16> = (1..=256).collect();
        let font = Built {
            charset: Some(fixture::charset_0(&sids)),
            encoding: Some(written),
            charstrings: vec![vec![14]; 257],
            ..Built::default()
        }
        .build();
        let (read, faults) = read_font(&font.data);
        assert_eq!(faults, 0);
        let encoding = read.encoding().unwrap();
        assert!((0..=255).all(|code| encoding.gid(code) == Some(u16::from(code) + 1)));
        // Descending, each code a range: 255 are held, in format 0.
        let mut table = EncodingTable::default();
        for code in (1..=255).rev() {
            assert!(table.code(code));
        }
        assert!(!table.code(0), "a 256th range");
        assert_eq!(table.codes().len(), 255);
        assert_eq!(table.form(), (EncodingForm::Format0, 2 + 255));
        assert_eq!(table.pop(), Some(1));
        assert_eq!(table.codes().len(), 254);
        // 0 and 1 in one range, then 255 down to 2 each a range: the 256th
        // code is the 255th range, which format 1 holds.
        let mut table = EncodingTable::default();
        for code in [0, 1].into_iter().chain((2..=255).rev()) {
            assert!(table.code(code), "code {code}");
        }
        assert_eq!(table.codes().len(), 256);
        assert_eq!(table.form(), (EncodingForm::Format1, 2 + 2 * 255));
    }
}
