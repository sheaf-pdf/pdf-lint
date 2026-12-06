//! The encoder, [`encode`] and [`Encoder`], and what they refuse,
//! [`Unencodable`]. In Group 4 each row is coded against the row above it
//! by T.6's two-dimensional coding (2.2.4), over the two rows' changing
//! elements; in Group 3 ([`group3`]) each row is coded alone (T.4, 4.1.1)
//! or, in the mixed coding, alone or against the row above by a cadence,
//! and framed by end-of-line codes, their tag bits, fill and the return to
//! control.

use alloc::vec::Vec;
use core::fmt;

use crate::bits::Writer;
use crate::codes::Code;
use crate::line::{self, Line};
use crate::params::{Align, Coding, Params};
use crate::tables::{BLACK_ENCODE, END_OF_LINE, HORIZONTAL, PASS, VERTICAL, WHITE_ENCODE};

pub(crate) mod group3;

/// Why pixels can't be encoded as asked. Each is about the shape of what's
/// given (the parameters, a length, a count), never about the pixels'
/// values, and each is found before a bit is written: a refused push
/// leaves the buffer and the encoder as they were, and a refused
/// [`Encoder::finish`] leaves the buffer as it was and has used the
/// encoder up.
///
/// `#[non_exhaustive]`: what a later version writes may bring its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unencodable {
    /// A row of no pixels: [`Params::columns`] is 0.
    #[error("a row has no pixels")]
    Columns,
    /// Parameters this encoder doesn't write ([`Encoder::new`] lists those
    /// it does), each for a reason. In Group 4, end-of-line codes
    /// ([`Params::end_of_line`]) or any [`Align`] but
    /// [`Unaligned`](Align::Unaligned), which readers of Group 4 don't agree
    /// on: some stop at an end-of-line code there, and some don't read rows
    /// padded to a byte. In Group 3: end-of-line codes with rows that start
    /// on a byte ([`Align::RowStart`]), since files lay out the pad and the
    /// code more than one way and readers don't agree on them all, where
    /// codes ended on a byte ([`Align::EndOfLine`]) are read by each;
    /// [`Align::EndOfLine`] with no end-of-line codes, which leaves no code
    /// to fill before; the mixed coding with no end-of-line codes, as T.4
    /// has its tag bit follow a code (4.2.2); and a
    /// [`Group3Mixed`](Coding::Group3Mixed) `k` of 0, which is no cadence
    /// (4.2.1.1).
    #[error("the parameters aren't ones it writes")]
    Format,
    /// Pixels that aren't whole rows: the last short by `missing` bytes.
    #[error("the last row is {missing} bytes short")]
    PartialRow {
        /// How many bytes the last row lacks.
        missing: usize,
    },
    /// A stride shorter than a row's bytes.
    #[error("a stride of {stride} bytes is short of a row's {least}")]
    Stride {
        /// The stride given.
        stride: usize,
        /// The least a row takes ([`Params::stride`]).
        least: usize,
    },
    /// A row count stated ([`Params::rows`]) that isn't the rows given:
    /// more at a push, or fewer at the end.
    #[error("{stated} rows stated, {given} given")]
    Rows {
        /// The count stated.
        stated: u32,
        /// The rows given, those of the call refused among them.
        given: u64,
    },
    /// More rows than a `u32` counts, where no count is stated.
    #[error("more rows than 4,294,967,295")]
    TooManyRows,
}

/// `pixels` encoded as `params` say and appended to `out`, the block
/// ended. Gives the parameters that read it back: `params` with its rows
/// counted, whose
/// [`DecodeParms::from_params`](crate::pdf::DecodeParms::from_params) is the
/// `/DecodeParms`.
///
/// `pixels` is whole rows of [`Params::stride`] bytes, one bit a pixel, the
/// leftmost in a byte's high bit, black the bit value [`Params::polarity`]
/// says. The bits past `columns` in a row's last byte are padding, not
/// pixels (ISO 32000-2, 8.9.3), and aren't read, whatever they hold. No
/// rows is allowed: the block is then its end-of-block pattern alone, or
/// nothing.
///
/// In Group 4 the bytes are those T.6's coding procedure (2.2.4) fixes, as
/// it leaves an encoder no choice: the same on every target, and the same
/// as any encoder's that follows it. Then the end-of-facsimile block where
/// [`Params::end_of_block`] says, which is the default (T.6, 2.4.1.1), and
/// zero bits to a whole byte (2.4.1.2). No end-of-line code and no pad
/// between rows is written.
///
/// In Group 3 a row coded alone is its runs (T.4, 4.1.1), which leave no
/// choice either, and in the mixed coding the rows coded alone are the
/// first and every `k`th after it, the rest coded against the row above by
/// T.6's procedure (T.4, 4.2.1): the bytes are a function of the pixels
/// and the parameters. Around the rows, the framing the parameters say
/// ([`Encoder::new`]), then zero bits to a whole byte (ISO 32000-2,
/// 7.4.6).
///
/// # Errors
///
/// [`Unencodable`], and then `out` is as it was: every refusal is found
/// before a bit is written. Given parameters it writes ([`Encoder::new`]),
/// whole rows, no more of them than a `u32` counts, and as many as are
/// stated where a count is, there's none: every bit pattern is an image.
pub fn encode(pixels: &[u8], params: &Params, out: &mut Vec<u8>) -> Result<Params, Unencodable> {
    let mut encoder = Encoder::new(params)?;
    let rows = encoder.rows_in(pixels, params.stride())?;
    // Fewer rows than stated would otherwise be found by `finish`, once the
    // rows were written.
    match params.rows {
        Some(stated) if (rows as u64) < u64::from(stated) => {
            return Err(Unencodable::Rows {
                stated,
                given: rows as u64,
            });
        }
        _ => {}
    }
    encoder.push(pixels, out)?;
    encoder.finish(out)
}

/// An encoder given rows as they come: bands from a scanner, or a page that
/// isn't held whole, its height known or not. Its bytes are [`encode`]'s
/// however the rows fall into pushes: the mixed coding's cadence is counted
/// over the block.
///
/// Each push codes its rows and appends every whole byte coded so far, so
/// that fewer than 8 bits are held between calls, and none where rows start
/// on a byte ([`Align::RowStart`]). It holds two rows' changes, whatever the
/// page's height (Group 3's one-dimensional coding uses one of them), and
/// allocates no more once they have room for its densest row.
///
/// **How the block ends.** Told its rows ([`Params::rows`]), the encoder
/// ends the block itself in the push that brings the last of them: the
/// end-of-block pattern, the pad, and nothing held. Not told, it's ended by
/// [`finish`](Encoder::finish), which consumes it and gives the rows it
/// counted. `finish` is always right to call, and where the block has ended
/// itself it writes nothing more. An encoder not told its rows and dropped
/// without `finish` loses up to 7 bits of its last row and the end of its
/// block.
///
/// `Debug` prints its parameters and its row count, never a pixel or a
/// coded bit.
#[must_use = "an encoder codes nothing until it's given rows, and its block ends in `finish`"]
pub struct Encoder {
    params: Params,
    /// The row above the next one, as its changes.
    reference: Line,
    /// The next row's changes, kept to keep their room.
    coding: Line,
    writer: Writer,
    /// The rows coded.
    rows: u32,
    /// How a Group 3 block is framed; none in Group 4.
    framing: Option<group3::Framing>,
    /// In the mixed coding, the rows that may still be coded against the
    /// row above before one is coded alone: 0 where the next is.
    before_alone: u32,
}

impl Encoder {
    /// An encoder of rows as `params` say, none given yet. A row count they
    /// state is held to: no more at a push, no fewer at the end.
    ///
    /// What it writes, each with the end-of-block pattern where
    /// [`Params::end_of_block`] says and without it, and the bytes a
    /// function of the pixels and these:
    ///
    /// - **Group 4**, with no end-of-line codes and [`Align::Unaligned`]:
    ///   every row coded against the row above it, the first against a
    ///   white row (T.6, 2.2.1), and the end-of-facsimile block, two
    ///   end-of-line codes (2.4.1.1).
    /// - **Group 3, one-dimensional**: every row coded alone, its runs from
    ///   white (T.4, 4.1.1). With no end-of-line codes, the rows one after
    ///   another, or under [`Align::RowStart`] each padded to the byte so
    ///   that the next starts on one, TIFF's compression 2 (TIFF 6.0,
    ///   section 10). With them ([`Params::end_of_line`]), a code before
    ///   each row, as T.4 has one before a page's first row and one after
    ///   each row (4.1.2), but none after the last where no end-of-block
    ///   pattern follows, so that the block ends with its last row; under
    ///   [`Align::EndOfLine`] each code, the first among them, after the
    ///   zeros that end it on a byte, TIFF's fill (section 11, T4Options
    ///   bit 2).
    /// - **Group 3, mixed** ([`Coding::Group3Mixed`], `k` 1 or more), with
    ///   end-of-line codes, [`Align::Unaligned`] or [`Align::EndOfLine`]:
    ///   as above, each code followed by the tag bit of the row after it, 1
    ///   for a row coded alone (4.2.2). The block's first row is coded alone
    ///   and so is every `k`th after it, and no other, the rest against the
    ///   row above (4.2.1.1), however the rows fall into pushes.
    ///
    /// The end-of-block pattern in Group 3 is the return to control, six
    /// end-of-line codes after the last row, the first of them the last
    /// row's own, each tagged 1 in the mixed coding (4.1.4, 4.2.4); under
    /// [`Align::EndOfLine`] the first is filled like any other code and the
    /// five after it follow with none, and under [`Align::RowStart`] the
    /// six start on the byte. With no rows, the block is the pattern alone,
    /// or nothing. Every block ends with zero bits to a whole byte.
    ///
    /// It allocates its two rows' changes here, each with room for 4,092
    /// changes (16 KiB) or for a row's every pixel where that's fewer; a row
    /// with more grows its room, by doubling and to no more than a change
    /// for each of its pixels, 4 bytes each. In Group 3's one-dimensional
    /// coding only one of them is ever used or grown.
    ///
    /// # Errors
    ///
    /// [`Unencodable::Columns`] for no columns, whatever the coding, and
    /// [`Unencodable::Format`] for parameters it doesn't write, the rest,
    /// each for the reason that variant's own words give: the value names
    /// none. Every refusal about the parameters comes here, before a row is
    /// given.
    pub fn new(params: &Params) -> Result<Encoder, Unencodable> {
        if params.columns == 0 {
            return Err(Unencodable::Columns);
        }
        let framing = match params.coding {
            Coding::Group4 if params.end_of_line || !matches!(params.align, Align::Unaligned) => {
                return Err(Unencodable::Format);
            }
            Coding::Group4 => None,
            Coding::Group3 | Coding::Group3Mixed { .. } => {
                Some(group3::Framing::of(params).ok_or(Unencodable::Format)?)
            }
        };
        Ok(Encoder {
            params: *params,
            reference: Line::white(params.columns),
            coding: Line::white(params.columns),
            writer: Writer::with_order(params.bit_order),
            rows: 0,
            framing,
            before_alone: 0,
        })
    }

    /// Whole rows of [`Params::stride`] bytes, none or any number, encoded,
    /// and every whole byte coded so far appended to `out`, so that fewer
    /// than 8 bits are held after. The push that brings the last row of a
    /// count stated ends the block (the type's docs).
    ///
    /// # Errors
    ///
    /// [`Unencodable::PartialRow`] where `rows` isn't a whole number of
    /// rows; [`Unencodable::Rows`] where they'd pass the count stated; and
    /// [`Unencodable::TooManyRows`] where none is stated and the count would
    /// pass `u32::MAX`. Each is found before a bit is written: `out` and the
    /// encoder are as they were.
    pub fn push(&mut self, rows: &[u8], out: &mut Vec<u8>) -> Result<(), Unencodable> {
        self.push_strided(rows, self.params.stride(), out)
    }

    /// Whole rows `stride` bytes apart, encoded as [`Encoder::push`] does:
    /// for a buffer whose rows are padded past [`Params::stride`], the
    /// padding not read. The last row may end at its own bytes, anywhere
    /// from a row's bytes to `stride` after its start.
    ///
    /// # Errors
    ///
    /// As [`Encoder::push`], and [`Unencodable::Stride`] where `stride` is
    /// shorter than a row's bytes.
    pub fn push_strided(
        &mut self,
        rows: &[u8],
        stride: usize,
        out: &mut Vec<u8>,
    ) -> Result<(), Unencodable> {
        let count = self.rows_in(rows, stride)?;
        let after = self.counted(count)?;
        let least = self.params.stride();
        // The coding chosen once a push, so that each loop is its own.
        match self.framing {
            None => {
                for row in rows.chunks(stride) {
                    self.code(&row[..least], out);
                }
            }
            Some(framing) => {
                for row in rows.chunks(stride) {
                    self.code_group3(framing, &row[..least], out);
                }
            }
        }
        self.rows = after;
        if count > 0 && self.ended() {
            self.close(out);
        } else {
            self.writer.flush(out);
        }
        Ok(())
    }

    /// Ends the block where it hasn't ended itself: its end-of-block pattern
    /// where [`Params::end_of_block`] says (in Group 3, after the last row
    /// coded), then zero bits to a whole byte, appended to `out`. Gives the
    /// parameters that read the block back, the encoder's with its rows
    /// counted.
    ///
    /// # Errors
    ///
    /// [`Unencodable::Rows`] where a count was stated and fewer rows came.
    /// Nothing is written, and the encoder is used up, the bits it held
    /// (fewer than 8) with it: the block can't then be ended, so a count
    /// is stated only where it's sure.
    ///
    /// # After it
    ///
    /// `finish` takes the encoder, so a push after it doesn't compile:
    ///
    /// ```compile_fail,E0382
    /// use ccitt::{Encoder, Params, Polarity};
    ///
    /// let mut encoder = Encoder::new(&Params::group4(8, Polarity::BlackIs1)).unwrap();
    /// let mut coded = Vec::new();
    /// encoder.push(&[0b0011_1100], &mut coded).unwrap();
    /// encoder.finish(&mut coded).unwrap();
    /// encoder.push(&[0b0011_1100], &mut coded).unwrap();
    /// ```
    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<Params, Unencodable> {
        match self.params.rows {
            Some(stated) if self.rows < stated => {
                return Err(Unencodable::Rows {
                    stated,
                    given: u64::from(self.rows),
                });
            }
            _ => {}
        }
        if !self.ended() {
            self.close(out);
        }
        Ok(self.params.with_rows(self.rows))
    }

    /// How many rows `rows` holds `stride` bytes apart, the last ending at
    /// the stride or at its own bytes before it.
    fn rows_in(&self, rows: &[u8], stride: usize) -> Result<usize, Unencodable> {
        // At least 1, as `new` refuses no columns.
        let least = self.params.stride();
        if stride < least {
            return Err(Unencodable::Stride { stride, least });
        }
        match rows.len() % stride {
            0 => Ok(rows.len() / stride),
            part if part >= least => Ok(rows.len() / stride + 1),
            part => Err(Unencodable::PartialRow {
                missing: least - part,
            }),
        }
    }

    /// The rows coded once `more` are, held to the count stated or to a
    /// `u32`.
    fn counted(&self, more: usize) -> Result<u32, Unencodable> {
        // A slice is at most `isize::MAX` bytes and a row 1 or more, so the
        // sum is inside a `u64`.
        let given = u64::from(self.rows) + more as u64;
        match self.params.rows {
            Some(stated) if given > u64::from(stated) => Err(Unencodable::Rows { stated, given }),
            _ => u32::try_from(given).map_err(|_| Unencodable::TooManyRows),
        }
    }

    /// Codes `row`, a row's bytes, against the row above it.
    fn code(&mut self, row: &[u8], out: &mut Vec<u8>) {
        let Params {
            columns, polarity, ..
        } = self.params;
        line::find(row, columns, polarity, &mut self.coding);
        two_dimensional(
            &self.reference,
            &self.coding,
            columns,
            &mut self.writer,
            out,
        );
        core::mem::swap(&mut self.reference, &mut self.coding);
    }

    /// Whether the block has ended itself, its last stated row coded.
    fn ended(&self) -> bool {
        matches!(self.params.rows, Some(stated) if stated > 0 && self.rows == stated)
    }

    /// Ends the block as its coding has it.
    fn close(&mut self, out: &mut Vec<u8>) {
        match self.framing {
            None => self.end(out),
            Some(framing) => self.end_group3(framing, out),
        }
    }

    /// Ends the block: the end-of-facsimile block, two end-of-line codes,
    /// where asked (T.6, 2.4.1.1), then zero bits to a whole byte (2.4.1.2).
    fn end(&mut self, out: &mut Vec<u8>) {
        if self.params.end_of_block {
            put(END_OF_LINE, &mut self.writer, out);
            put(END_OF_LINE, &mut self.writer, out);
        }
        self.writer.pad(out);
    }
}

impl fmt::Debug for Encoder {
    /// Its parameters and its row count, never a pixel or a coded bit.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Encoder")
            .field("params", &self.params)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

/// Puts `code` into `writer`.
#[inline]
fn put(code: Code, writer: &mut Writer, out: &mut Vec<u8>) {
    writer.put(code.bits.into(), code.len.into(), out);
}

/// Codes a row, `coding`, against the row above it, `reference` (for a
/// page's first row, the imaginary white row: T.6, 2.2.1), both `columns`
/// wide, by T.6's coding procedure (2.2.4): a mode for each changing element
/// until the imaginary one just after the last pixel, at the width, has been
/// coded as a1 or a2 (2.2.5.2).
///
/// With b2 left of a1 it's pass mode (2.2.3.1: not where b2 is just above
/// a1), and a0 goes under b2; else with a1 within 3 of b1 it's vertical mode,
/// and a0 goes to a1; else horizontal mode, the runs a0a1 and a1a2 each by
/// its code, and a0 goes to a2. a0 starts at 0 for the place just before the
/// first pixel, white, so that the first run, `a1 - a0`, is a0a1 - 1
/// (2.2.5.1): a row that starts black codes a white run of none first.
///
/// One cursor walks each line. b1 is the first change right of a0 on the
/// row above of the color a0 isn't, and changes to black are a line's even
/// indices, so b1 is a change to black while a0 is white and to white while
/// it's black: the cursor moves two at a time. Where a vertical code turns
/// a0's color, the cursor steps back one before it searches forward, since
/// the new b1 can be the change just before the old one: a1 left of b1 by up
/// to 3 with a change of the row above between them (T.4, 4.2.1.3.1, b1's
/// definition). It never otherwise moves back.
///
/// With `n` changes the coding line is read no further than index `n + 1`
/// and the row above's no further than `n + 2`, inside the four sentinels:
/// a1 stops at the first sentinel and a2 is the one after it; b1 stops at
/// the first sentinel or the next, by its parity, and b2 is the one after.
/// In safe code a fault in that is a panic, not a read outside the line,
/// and a debug assertion holds it.
pub(crate) fn two_dimensional(
    reference: &Line,
    coding: &Line,
    columns: u32,
    writer: &mut Writer,
    out: &mut Vec<u8>,
) {
    let a = coding.with_sentinels();
    let b = reference.with_sentinels();
    let (mut ai, mut bi) = (0, 0);
    let mut a0 = 0;
    let mut white = true;
    loop {
        debug_assert!(
            ai <= coding.len() && bi <= reference.len() + 1,
            "a cursor past the line's bound"
        );
        let a1 = a[ai];
        let b1 = b[bi];
        let b2 = b[bi + 1];
        if b2 < a1 {
            put(PASS, writer, out);
            a0 = b2;
            bi += 2;
            continue;
        }
        let a1b1 = i64::from(a1) - i64::from(b1);
        if (-3..=3).contains(&a1b1) {
            put(VERTICAL[(a1b1 + 3) as usize], writer, out);
            a0 = a1;
            ai += 1;
            white = !white;
            if a0 >= columns {
                break;
            }
            bi = if bi > 0 { bi - 1 } else { 1 };
        } else {
            let a2 = a[ai + 1];
            put(HORIZONTAL, writer, out);
            run(white, a1 - a0, writer, out);
            run(!white, a2 - a1, writer, out);
            a0 = a2;
            ai += 2;
            if a0 >= columns {
                break;
            }
        }
        while b[bi] <= a0 {
            bi += 2;
        }
    }
}

/// Puts the codes of a run of `len` pixels, white or black: the make-up
/// code of 2560 while 2560 or more is left, then the make-up code of what's
/// left where that's 64 or more, then always a terminating code, of 0 to 63
/// (T.6, 2.2.4, step 2, iii).
pub(crate) fn run(white: bool, mut len: u32, writer: &mut Writer, out: &mut Vec<u8>) {
    let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
    while len >= 2560 {
        put(codes.make_up[40], writer, out);
        len -= 2560;
    }
    if len >= 64 {
        put(codes.make_up[(len / 64) as usize], writer, out);
        len %= 64;
    }
    put(codes.terminating[len as usize], writer, out);
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::bits::Reader;
    use crate::codes::Mode;
    use crate::params::Polarity;
    use crate::reference;
    use crate::tables::{self, MODE_BITS, ModeCode, RUN_BITS, RunCode};

    /// Packed rows `columns` wide encoded at once, the end-of-facsimile block
    /// after them.
    fn coded(rows: &[u8], columns: u32, polarity: Polarity) -> Vec<u8> {
        let mut out = Vec::new();
        encode(rows, &Params::group4(columns, polarity), &mut out).unwrap();
        out
    }

    /// Rows given as their changes coded by the row coder, for rows too
    /// wide to pack: as [`coded`], without the end-of-facsimile block.
    fn coded_lines(columns: u32, rows: &[&[u32]]) -> Vec<u8> {
        let mut reference = Line::white(columns);
        let mut writer = Writer::new();
        let mut out = Vec::new();
        for changes in rows {
            let coding = Line::of(columns, changes);
            two_dimensional(&reference, &coding, columns, &mut writer, &mut out);
            reference = coding;
        }
        writer.pad(&mut out);
        out
    }

    /// The changes of a row of `columns` pixels held in the low bits of
    /// `pixels`, the first pixel the highest of them, black 1, a pixel at a
    /// time.
    fn changes_of(pixels: u32, columns: u32) -> Vec<u32> {
        let mut changes = Vec::new();
        let mut before = false;
        for x in 0..columns {
            let black = pixels >> (columns - 1 - x) & 1 == 1;
            if black != before {
                changes.push(x);
                before = black;
            }
        }
        changes
    }

    /// The rows an outside decoder gives, their changes one after another.
    #[derive(Default)]
    struct Decoded {
        changes: Vec<u32>,
        ends: Vec<usize>,
    }

    impl hayro_ccitt::Decoder for Decoded {
        fn push_row(&mut self, changes: &[u32]) {
            self.changes.extend_from_slice(changes);
            self.ends.push(self.changes.len());
        }
    }

    impl Decoded {
        fn rows(&self) -> Vec<&[u32]> {
            let mut start = 0;
            (self.ends.iter())
                .map(|&end| {
                    let row = &self.changes[start..end];
                    start = end;
                    row
                })
                .collect()
        }
    }

    /// Group 4 as hayro-ccitt reads it, strict: `rows` rows `columns` wide,
    /// the end-of-facsimile block allowed.
    fn hayro(columns: u32, rows: u32) -> hayro_ccitt::DecoderContext {
        hayro_ccitt::DecoderContext::new(hayro_ccitt::DecodeSettings {
            columns,
            rows,
            end_of_block: true,
            end_of_line: false,
            rows_are_byte_aligned: false,
            encoding: hayro_ccitt::EncodingMode::Group4,
            strict: true,
        })
    }

    /// `data` decoded by hayro-ccitt in `context`, which must read it all.
    fn decoded(data: &[u8], context: &mut hayro_ccitt::DecoderContext, what: &str) -> Decoded {
        let mut rows = Decoded::default();
        let used =
            hayro_ccitt::decode(data, &mut rows, context).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(used, data.len(), "{what}: the bytes read");
        rows
    }

    /// Every pair of rows to 10 pixels wide, 1,398,100 pairs, each a page of
    /// the two rows with its end-of-facsimile block: `encode`'s bytes are the
    /// reference coder's; hayro-ccitt, strict, reads every byte and gives the
    /// two rows back; and no row's coding is longer than 7 bits a pixel and
    /// 26 more.
    #[test]
    fn every_pair_of_rows_to_10_wide_codes_as_the_reference_and_decodes() {
        let mut bits = Vec::new();
        let mut ours = Vec::new();
        for columns in 1..=10u32 {
            let stride = (columns as usize).div_ceil(8);
            let params = Params::group4(columns, Polarity::BlackIs1);
            let white = vec![false; columns as usize];
            let mut context = hayro(columns, 2);
            let bools = |pixels: u32| -> Vec<bool> {
                (0..columns)
                    .map(|x| pixels >> (columns - 1 - x) & 1 == 1)
                    .collect()
            };
            let mut longest = 0;
            for first in 0..1u32 << columns {
                let above = bools(first);
                let first_changes = changes_of(first, columns);
                for second in 0..1u32 << columns {
                    let what = format!("{columns} {first:#x} {second:#x}");
                    let mut page = [0; 4];
                    let packed = |pixels: u32| pixels << (stride as u32 * 8 - columns);
                    page[..stride].copy_from_slice(&packed(first).to_be_bytes()[4 - stride..]);
                    page[stride..2 * stride]
                        .copy_from_slice(&packed(second).to_be_bytes()[4 - stride..]);
                    ours.clear();
                    encode(&page[..2 * stride], &params, &mut ours).unwrap();
                    let below = bools(second);
                    let theirs = reference::page(
                        columns as usize,
                        &[above.as_slice(), below.as_slice()],
                        true,
                    );
                    assert_eq!(ours, theirs, "{what}");

                    let rows = decoded(&ours, &mut context, &what);
                    let want = [first_changes.as_slice(), &changes_of(second, columns)];
                    assert_eq!(rows.rows(), want, "{what}");

                    bits.clear();
                    reference::row(&white, &above, &mut bits);
                    let one = bits.len();
                    reference::row(&above, &below, &mut bits);
                    longest = longest.max(one).max(bits.len() - one);
                }
            }
            assert!(
                longest <= 7 * columns as usize + 26,
                "{columns}: {longest} bits"
            );
        }
    }

    /// The pairs to 8 pixels wide again, each pixel the other bit value and
    /// read with the other polarity: the same bytes.
    #[test]
    fn the_complement_under_the_other_polarity_codes_the_same() {
        for columns in 1..=8u32 {
            let shift = 8 - columns;
            for first in 0..1u32 << columns {
                for second in 0..1u32 << columns {
                    let page = [(first << shift) as u8, (second << shift) as u8];
                    let complement = [!page[0], !page[1]];
                    assert_eq!(
                        coded(&page, columns, Polarity::BlackIs1),
                        coded(&complement, columns, Polarity::WhiteIs1),
                        "{columns} {first:#x} {second:#x}"
                    );
                }
            }
        }
    }

    /// A code word as the sweep's rows hold them.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Word {
        Mode(Mode),
        White(u64),
        Black(u64),
    }

    /// `words` as the reference coder writes them, its mode codes and run
    /// writer one after another, padded.
    fn by_reference(words: &[Word]) -> Vec<u8> {
        let mut bits = Vec::new();
        for &word in words {
            match word {
                Word::Mode(mode) => reference::mode(mode, &mut bits),
                Word::White(len) => reference::run(len as u32, true, &mut bits),
                Word::Black(len) => reference::run(len as u32, false, &mut bits),
            }
        }
        reference::bytes(&bits)
    }

    /// Reads `data` through the reader and the decode tables as `modes` mode
    /// codes, a white run and a black run after each horizontal one, each run
    /// its make-up codes and terminating code summed: so for rows whose
    /// horizontal codes all start white. Then nothing but the pad is left.
    fn read_back(data: &[u8], modes: usize) -> Vec<Word> {
        let mut reader = Reader::new(data);
        let mut words = Vec::new();
        for _ in 0..modes {
            let ModeCode::Mode { mode, len } = tables::mode(reader.peek(MODE_BITS)) else {
                panic!("no mode code at bit {}", reader.bits_read());
            };
            reader.consume(len.into());
            words.push(Word::Mode(mode));
            if mode == Mode::Horizontal {
                for white in [true, false] {
                    let lookup = if white {
                        tables::white_run
                    } else {
                        tables::black_run
                    };
                    let mut sum = 0u64;
                    loop {
                        match lookup(reader.peek(RUN_BITS)) {
                            RunCode::MakeUp { run, len } => {
                                sum += u64::from(run);
                                reader.consume(len.into());
                            }
                            RunCode::Terminating { run, len } => {
                                sum += u64::from(run);
                                reader.consume(len.into());
                                break;
                            }
                            RunCode::Zeros => panic!("no run code at {}", reader.bits_read()),
                        }
                    }
                    words.push(if white {
                        Word::White(sum)
                    } else {
                        Word::Black(sum)
                    });
                }
            }
        }
        assert!(reader.skip_to_byte(), "the pad's zeros");
        assert_eq!(reader.bits_read(), data.len() as u64 * 8, "the bits read");
        words
    }

    /// Rows given as their changes, coded by the row coder: the reference's
    /// words; the words read back; and where hayro-ccitt can take the width
    /// (to 2^32 - 2), the rows it gives back.
    fn holds(columns: u32, rows: &[&[u32]], words: &[Word]) {
        let what = format!("{columns} {:?}", &words[..words.len().min(6)]);
        let ours = coded_lines(columns, rows);
        assert_eq!(ours, by_reference(words), "{what}");
        let modes = words.iter().filter(|w| matches!(w, Word::Mode(_))).count();
        assert_eq!(read_back(&ours, modes), words, "{what}");
        if columns < u32::MAX {
            let mut context = hayro(columns, rows.len() as u32);
            assert_eq!(decoded(&ours, &mut context, &what).rows(), rows, "{what}");
        }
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
    /// it to the top of a `u32`, each in a row that keeps it in horizontal
    /// mode under the white row: white `n` then 4 black is `H`, white `n`,
    /// black 4; 4 white, black `n`, then 4 white is `H`, white 4, black `n`,
    /// then `V(0)`. (A row of one run is vertical below 4: three white under
    /// a black row is `VR(3)`.)
    #[test]
    fn every_run_to_10_500_and_past_it_to_the_top_codes_as_its_length() {
        use Word::{Black, White};
        let h = Word::Mode(Mode::Horizontal);
        let v0 = Word::Mode(Mode::Vertical(0));
        for n in (0..=10_500).chain(PAST_10_500) {
            if n + 4 <= u64::from(u32::MAX) {
                let columns = (n + 4) as u32;
                holds(columns, &[&[n as u32]], &[h, White(n), Black(4)]);
            }
            if n > 0 && n + 8 <= u64::from(u32::MAX) {
                let columns = (n + 8) as u32;
                let changes = [4, (n + 4) as u32];
                holds(columns, &[&changes], &[h, White(4), Black(n), v0]);
            }
        }
    }

    /// A black run of none, and the longest runs: a row all black under the
    /// white row is `H`, white 0, black the width, and a row all white under
    /// it `H`, white the width, black 0. At 2^32 - 1 columns, where
    /// hayro-ccitt can't go, the reference and the reader hold them.
    #[test]
    fn one_run_rows_code_a_run_of_none_and_runs_to_the_top() {
        use Word::{Black, White};
        let h = Word::Mode(Mode::Horizontal);
        let widths = [
            4u32,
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
            let n = u64::from(columns);
            let words = [h, White(0), Black(n), h, White(n), Black(0)];
            holds(columns, &[&[0], &[]], &words);
        }
    }

    /// The code words of T.6's Table 1, as the Recommendation prints them,
    /// typed here apart from the code list: V(0), VR(1) to VR(3), VL(1) to
    /// VL(3), by `a1b1 + 3`.
    const TABLE_1_VERTICAL: [&str; 7] =
        ["0000010", "000010", "010", "1", "011", "000011", "0000011"];

    /// Rows whose vertical codes cross 32,767, 65,535, 2^31 and run up to
    /// 2^32 - 4: a first row with one change, then a row for each offset from
    /// 3 left to 3 right, each change that far from the one above, then
    /// `V(0)` at the width. To 65,535 the reference coder codes the page from
    /// its pixels; past it the bits are written out, the mode codes from
    /// Table 1 typed above and the runs by the reference's run writer; and
    /// hayro-ccitt gives the rows back.
    #[test]
    fn vertical_codes_across_the_widths_where_positions_overflow_narrower_types() {
        let offsets = [3i64, -3, -2, 2, 1, -1, 0];
        for edge in [32_767u64, 65_535, 1 << 31, (1 << 32) - 4] {
            let columns = (edge + 8).min(u64::from(u32::MAX) - 1) as u32;
            // The first change, 1 left of the edge or as near it as the width
            // leaves room for: H needs 4 pixels to the width, and the change
            // 3 right of it must be left of the width.
            let first = (edge - 1).min(u64::from(columns) - 4);
            let mut at = vec![first];
            for d in offsets {
                at.push(at.last().unwrap().checked_add_signed(d).unwrap());
            }
            let rows: Vec<[u32; 1]> = at.iter().map(|&x| [x as u32]).collect();
            let rows: Vec<&[u32]> = rows.iter().map(|r| r.as_slice()).collect();
            let ours = coded_lines(columns, &rows);

            let mut bits = Vec::new();
            reference::mode(Mode::Horizontal, &mut bits);
            reference::run(first as u32, true, &mut bits);
            reference::run(columns - first as u32, false, &mut bits);
            for d in offsets {
                let digits = TABLE_1_VERTICAL[(d + 3) as usize];
                bits.extend(digits.bytes().map(|b| b == b'1'));
                bits.push(true);
            }
            assert_eq!(ours, reference::bytes(&bits), "{edge}");

            if columns <= 65_543 {
                let pixels: Vec<Vec<bool>> = (at.iter())
                    .map(|&x| (0..u64::from(columns)).map(|p| p >= x).collect())
                    .collect();
                let pixels: Vec<&[bool]> = pixels.iter().map(|r| r.as_slice()).collect();
                let theirs = reference::page(columns as usize, &pixels, false);
                assert_eq!(ours, theirs, "{edge}");
            }

            let mut context = hayro(columns, rows.len() as u32);
            assert_eq!(decoded(&ours, &mut context, "edge").rows(), rows, "{edge}");
        }
    }

    /// The make-up code of 2560 again while 2560 or more is left, then one
    /// make-up code, then a terminating code: at each boundary, the codes
    /// the run writer puts, read back by the decode tables.
    #[test]
    fn a_run_is_2560s_then_one_make_up_code_then_a_terminating_code() {
        let cases: [(u32, &[RunCode]); 6] = [
            (0, &[RunCode::Terminating { run: 0, len: 8 }]),
            (63, &[RunCode::Terminating { run: 63, len: 8 }]),
            (
                64,
                &[
                    RunCode::MakeUp { run: 64, len: 5 },
                    RunCode::Terminating { run: 0, len: 8 },
                ],
            ),
            (
                2559,
                &[
                    RunCode::MakeUp { run: 2496, len: 12 },
                    RunCode::Terminating { run: 63, len: 8 },
                ],
            ),
            (
                2560,
                &[
                    RunCode::MakeUp { run: 2560, len: 12 },
                    RunCode::Terminating { run: 0, len: 8 },
                ],
            ),
            (
                5184,
                &[
                    RunCode::MakeUp { run: 2560, len: 12 },
                    RunCode::MakeUp { run: 2560, len: 12 },
                    RunCode::MakeUp { run: 64, len: 5 },
                    RunCode::Terminating { run: 0, len: 8 },
                ],
            ),
        ];
        for (len, codes) in cases {
            let mut writer = Writer::new();
            let mut out = Vec::new();
            run(true, len, &mut writer, &mut out);
            writer.pad(&mut out);
            let mut reader = Reader::new(&out);
            for &code in codes {
                let read = tables::white_run(reader.peek(RUN_BITS));
                assert_eq!(read, code, "{len}");
                let (RunCode::MakeUp { len: bits, .. } | RunCode::Terminating { len: bits, .. }) =
                    read
                else {
                    unreachable!()
                };
                reader.consume(bits.into());
            }
            assert!(reader.skip_to_byte(), "{len}");
            assert_eq!(reader.bits_read(), out.len() as u64 * 8, "{len}");
        }
    }

    // What a caller can rely on, a promise a test.

    /// A page of `rows` rows `columns` wide: noise, rows thinned to a few
    /// changes, and white rows in turn, the pad bits noise too.
    fn page(seed: &mut u64, columns: u32, rows: usize) -> Vec<u8> {
        let stride = (columns as usize).div_ceil(8);
        let mut pixels = crate::fuzz::noise(seed, stride * rows);
        for (i, row) in pixels.chunks_mut(stride).enumerate() {
            match i % 3 {
                0 => {}
                1 => row.iter_mut().for_each(|b| *b &= 0x81),
                _ => row.iter_mut().for_each(|b| *b = 0),
            }
        }
        pixels
    }

    /// A packed row as pixels, black true.
    fn bools(row: &[u8], columns: u32, polarity: Polarity) -> Vec<bool> {
        (0..columns as usize)
            .map(|x| (row[x / 8] >> (7 - x % 8) & 1 == 1) == (polarity == Polarity::BlackIs1))
            .collect()
    }

    /// The bits the reference coder gives each row of `pixels`, coded
    /// against the row above.
    fn reference_bits(pixels: &[u8], columns: u32, polarity: Polarity) -> Vec<usize> {
        let stride = (columns as usize).div_ceil(8);
        let mut above = vec![false; columns as usize];
        let mut bits = Vec::new();
        (pixels.chunks(stride))
            .map(|row| {
                let row = bools(row, columns, polarity);
                bits.clear();
                reference::row(&above, &row, &mut bits);
                above = row;
                bits.len()
            })
            .collect()
    }

    /// The page the reference coder writes of `pixels`, packed rows
    /// `columns` wide, the end-of-facsimile block after them where
    /// `end_of_block` says.
    fn reference_page(
        pixels: &[u8],
        columns: u32,
        polarity: Polarity,
        end_of_block: bool,
    ) -> Vec<u8> {
        let stride = (columns as usize).div_ceil(8);
        let rows = (pixels.chunks(stride))
            .map(|row| bools(row, columns, polarity))
            .collect::<Vec<_>>();
        let rows: Vec<&[bool]> = rows.iter().map(|r| r.as_slice()).collect();
        reference::page(columns as usize, &rows, end_of_block)
    }

    /// The bits past the width in each row's last byte, under every pattern
    /// of them and noise besides, change nothing, in either polarity.
    #[test]
    fn the_bits_past_the_width_change_nothing() {
        let mut seed = 0x510e_527f_ade6_82d1;
        for columns in (1..=24).chain([63, 65, 2550, 2551, 2557]) {
            let stride = (columns as usize).div_ceil(8);
            let pad = (stride * 8) as u32 - columns;
            let mut pixels = page(&mut seed, columns, 12);
            let pad_mask = ((1u16 << pad) - 1) as u8;
            for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
                for row in pixels.chunks_mut(stride) {
                    row[stride - 1] &= !pad_mask;
                }
                let clear = coded(&pixels, columns, polarity);
                let mut patterns: Vec<u8> = (0..=pad_mask).collect();
                patterns.push(0);
                for pattern in patterns {
                    let noise = crate::fuzz::noise(&mut seed, pixels.len() / stride);
                    for (row, n) in pixels.chunks_mut(stride).zip(noise) {
                        // Every row this pattern, or each its own.
                        let bits = if pattern == 0 { n } else { pattern };
                        row[stride - 1] = row[stride - 1] & !pad_mask | bits & pad_mask;
                    }
                    let what = format!("{columns} {pattern:#x} {polarity:?}");
                    assert_eq!(coded(&pixels, columns, polarity), clear, "{what}");
                }
            }
        }
    }

    /// Each refusal is its message; `out` is as it was after it, and the
    /// encoder goes on to write what it would have without it.
    #[test]
    fn a_refusal_writes_nothing_and_the_encoder_goes_on() {
        let mut seed = 0x9b05_688c_2b3e_6c1f;
        let columns = 37;
        let pixels = page(&mut seed, columns, 8);
        let params = Params::group4(columns, Polarity::BlackIs1).with_rows(8);
        let want = reference_page(&pixels, columns, Polarity::BlackIs1, true);

        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = vec![0xa5];
        encoder.push(&pixels[..15], &mut out).unwrap();
        let held = out.clone();
        let before = format!("{encoder:?}");
        let refusals: [(Result<(), Unencodable>, Unencodable, &str); 5] = [
            (
                encoder.push(&pixels[15..22], &mut out),
                Unencodable::PartialRow { missing: 3 },
                "the last row is 3 bytes short",
            ),
            (
                encoder.push_strided(&pixels[15..], 4, &mut out),
                Unencodable::Stride {
                    stride: 4,
                    least: 5,
                },
                "a stride of 4 bytes is short of a row's 5",
            ),
            (
                encoder.push_strided(&pixels[15..19], 6, &mut out),
                Unencodable::PartialRow { missing: 1 },
                "the last row is 1 bytes short",
            ),
            (
                encoder.push(&[pixels.as_slice(), &pixels[..5]].concat(), &mut out),
                Unencodable::Rows {
                    stated: 8,
                    given: 12,
                },
                "8 rows stated, 12 given",
            ),
            (
                encoder.push_strided(&pixels[15..], 0, &mut out),
                Unencodable::Stride {
                    stride: 0,
                    least: 5,
                },
                "a stride of 0 bytes is short of a row's 5",
            ),
        ];
        for (refused, error, message) in refusals {
            assert_eq!(refused, Err(error));
            assert_eq!(error.to_string(), message);
        }
        assert_eq!(out, held);
        assert_eq!(format!("{encoder:?}"), before);
        encoder.push(&pixels[15..], &mut out).unwrap();
        assert_eq!(encoder.finish(&mut out).unwrap().rows, Some(8));
        assert_eq!(out[0], 0xa5);
        assert_eq!(out[1..], want);

        // Short at the end: nothing written, from `finish` or `encode`.
        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = Vec::new();
        encoder.push(&pixels[..35], &mut out).unwrap();
        let held = out.clone();
        let short = Unencodable::Rows {
            stated: 8,
            given: 7,
        };
        assert_eq!(encoder.finish(&mut out), Err(short));
        assert_eq!(out, held);
        assert_eq!(short.to_string(), "8 rows stated, 7 given");
        let mut out = vec![0xa5];
        assert_eq!(encode(&pixels[..35], &params, &mut out), Err(short));
        assert_eq!(out, [0xa5]);
        let partial = Unencodable::PartialRow { missing: 4 };
        assert_eq!(encode(&pixels[..36], &params, &mut out), Err(partial));
        assert_eq!(out, [0xa5]);
    }

    /// No columns, and each parameter Group 4 isn't written with, are
    /// refused by `new`, and by `encode` with nothing written.
    #[test]
    fn the_parameters_it_doesnt_write_are_refused_before_a_row() {
        let group4 = Params::group4(8, Polarity::WhiteIs1);
        let cases = [
            (Params::group4(0, Polarity::WhiteIs1), Unencodable::Columns),
            (
                Params::new(Coding::Group3, 0, Polarity::WhiteIs1),
                Unencodable::Columns,
            ),
            (
                Params::new(Coding::Group3, 8, Polarity::WhiteIs1)
                    .with_end_of_line(true)
                    .with_align(Align::RowStart),
                Unencodable::Format,
            ),
            (
                Params::new(Coding::Group3Mixed { k: 0 }, 8, Polarity::WhiteIs1),
                Unencodable::Format,
            ),
            (
                Params::new(Coding::Group3Mixed { k: 1 }, 8, Polarity::BlackIs1),
                Unencodable::Format,
            ),
            (
                Params::new(Coding::Group3Mixed { k: 4 }, 8, Polarity::BlackIs1),
                Unencodable::Format,
            ),
            (group4.with_end_of_line(true), Unencodable::Format),
            (group4.with_align(Align::RowStart), Unencodable::Format),
            (
                group4.with_align(Align::RowStart).with_end_of_line(true),
                Unencodable::Format,
            ),
        ];
        for (params, error) in cases {
            assert_eq!(Encoder::new(&params).err(), Some(error), "{params:?}");
            let mut out = vec![0xa5];
            assert_eq!(encode(&[0; 4], &params, &mut out), Err(error));
            assert_eq!(out, [0xa5], "{params:?}");
        }
        assert_eq!(Unencodable::Columns.to_string(), "a row has no pixels");
        assert_eq!(
            Unencodable::Format.to_string(),
            "the parameters aren't ones it writes"
        );
        // What it does write: without the pattern, and in either polarity,
        // the row count stated or not.
        for params in [
            group4,
            group4.with_end_of_block(false),
            group4.with_polarity(Polarity::BlackIs1).with_rows(4),
        ] {
            assert!(Encoder::new(&params).is_ok(), "{params:?}");
        }
    }

    /// A stated count is met by pushes of any sizes, and the push that
    /// brings its last row ends the block, which `finish` then leaves as it
    /// is. A push past it, then or before, is refused, but one of no rows.
    #[test]
    fn a_stated_count_ends_the_block_at_its_last_row() {
        let mut seed = 0x1f83_d9ab_fb41_bd6b;
        let columns = 70;
        let pixels = page(&mut seed, columns, 5);
        let stride = 9;
        let params = Params::group4(columns, Polarity::WhiteIs1).with_rows(5);
        let want = reference_page(&pixels, columns, Polarity::WhiteIs1, true);

        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = Vec::new();
        encoder.push(&pixels[..2 * stride], &mut out).unwrap();
        assert!(out.len() < want.len());
        let past = Unencodable::Rows {
            stated: 5,
            given: 6,
        };
        assert_eq!(encoder.push(&pixels[..4 * stride], &mut out), Err(past));
        encoder.push(&pixels[2 * stride..], &mut out).unwrap();
        // Ended: the pattern and the pad are written, nothing is held.
        assert_eq!(out, want);
        assert_eq!(encoder.push(&pixels[..stride], &mut out), Err(past));
        encoder.push(&[], &mut out).unwrap();
        assert_eq!(out, want);
        let written = encoder.finish(&mut out).unwrap();
        assert_eq!(out, want, "finish wrote after the block's end");
        assert_eq!(written, params);

        // Without the pattern, the pad alone ends it.
        let params = params.with_end_of_block(false);
        let want = reference_page(&pixels, columns, Polarity::WhiteIs1, false);
        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = Vec::new();
        encoder.push(&pixels, &mut out).unwrap();
        assert_eq!(out, want);
        assert_eq!(encoder.finish(&mut out).unwrap(), params);
        assert_eq!(out, want);
    }

    /// A count of 0 stated has no push that brings a last row: `finish`
    /// ends it, and any row is past the count.
    #[test]
    fn a_stated_count_of_0_is_ended_by_finish() {
        let params = Params::group4(16, Polarity::BlackIs1).with_rows(0);
        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = Vec::new();
        encoder.push(&[], &mut out).unwrap();
        assert_eq!(
            encoder.push(&[0; 2], &mut out),
            Err(Unencodable::Rows {
                stated: 0,
                given: 1
            })
        );
        assert!(out.is_empty());
        assert_eq!(encoder.finish(&mut out).unwrap(), params);
        assert_eq!(out, [0x00, 0x10, 0x01]);
    }

    /// With no count stated the encoder counts, `finish` gives the count
    /// and ends the block, and no rows is the pattern alone or nothing.
    #[test]
    fn with_no_count_stated_finish_counts_and_ends_the_block() {
        let mut seed = 0x5be0_cd19_137e_2179;
        let columns = 100;
        let pixels = page(&mut seed, columns, 7);
        let params = Params::group4(columns, Polarity::BlackIs1);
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
        assert!(out.len() < want.len(), "the block ended before `finish`");
        assert_eq!(encoder.finish(&mut out).unwrap(), params.with_rows(7));
        assert_eq!(out, want);

        for (end_of_block, coded) in [(true, &[0x00, 0x10, 0x01][..]), (false, &[])] {
            let params = params.with_end_of_block(end_of_block);
            let mut out = Vec::new();
            assert_eq!(encode(&[], &params, &mut out).unwrap(), params.with_rows(0));
            assert_eq!(out, coded);
            let mut out = Vec::new();
            let written = Encoder::new(&params).unwrap().finish(&mut out).unwrap();
            assert_eq!((written, out.as_slice()), (params.with_rows(0), coded));
        }
    }

    /// The end-of-facsimile block is written where asked and only there,
    /// once, then the pad; without it, the pad alone. So whether the row
    /// count is stated or not, and where it is, by the push that brings the
    /// last row, `finish` writing nothing more.
    #[test]
    fn the_end_of_block_pattern_is_written_once_or_not_at_all() {
        let mut seed = 0x6a09_e667_bb67_ae85;
        for columns in [1, 5, 13, 64, 300] {
            let stride = (columns as usize).div_ceil(8);
            for rows in [1, 2, 9] {
                let pixels = page(&mut seed, columns, rows);
                for end_of_block in [true, false] {
                    let want = reference_page(&pixels, columns, Polarity::BlackIs1, end_of_block);
                    let unstated =
                        Params::group4(columns, Polarity::BlackIs1).with_end_of_block(end_of_block);
                    for params in [unstated, unstated.with_rows(rows as u32)] {
                        let what = format!("{columns} {rows} {params:?}");
                        let mut out = Vec::new();
                        encode(&pixels, &params, &mut out).unwrap();
                        assert_eq!(out, want, "{what}");

                        let mut encoder = Encoder::new(&params).unwrap();
                        let mut out = Vec::new();
                        for row in pixels.chunks(stride) {
                            encoder.push(row, &mut out).unwrap();
                        }
                        if params.rows.is_some() {
                            assert_eq!(out, want, "{what}: ended by the last push");
                        }
                        encoder.finish(&mut out).unwrap();
                        assert_eq!(out, want, "{what}: a row a push");
                    }
                }
            }
        }
    }

    /// After each push, every whole byte coded so far is out and fewer than
    /// 8 bits are held: the bytes out are the bits coded, over 8.
    #[test]
    fn fewer_than_8_bits_are_held_between_pushes() {
        let mut seed = 0x3c6e_f372_fe94_f82b;
        for columns in [1, 9, 33, 129, 2550] {
            let stride = (columns as usize).div_ceil(8);
            let pixels = page(&mut seed, columns, 24);
            let bits = reference_bits(&pixels, columns, Polarity::BlackIs1);
            let mut encoder = Encoder::new(&Params::group4(columns, Polarity::BlackIs1)).unwrap();
            let mut out = Vec::new();
            let mut coded = 0;
            for (row, bits) in pixels.chunks(stride).zip(bits) {
                encoder.push(row, &mut out).unwrap();
                coded += bits;
                assert_eq!(out.len(), coded / 8, "{columns}");
            }
        }
    }

    /// Eight rows given in every way they can fall into bands, the count
    /// stated or not, code as the reference coder codes the page, and a
    /// stated count's block is ended by the last band.
    #[test]
    fn every_split_of_8_rows_into_bands_codes_as_the_page() {
        let mut seed = 0xa54f_f53a_5f1d_36f1;
        for columns in [7, 37, 2550] {
            let stride = (columns as usize).div_ceil(8);
            let pixels = page(&mut seed, columns, 8);
            for params in [
                Params::group4(columns, Polarity::BlackIs1),
                Params::group4(columns, Polarity::WhiteIs1).with_rows(8),
            ] {
                let want = reference_page(&pixels, columns, params.polarity, true);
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
                        assert_eq!(out, want, "{columns} {splits:#x}: ended by the last push");
                    }
                    assert_eq!(encoder.finish(&mut out).unwrap(), params.with_rows(8));
                    assert_eq!(out, want, "{columns} {splits:#x} {params:?}");
                }
            }
        }
    }

    /// Rows padded to each stride from a row's bytes to three more, the
    /// padding noise, and the last row ending anywhere from its own bytes to
    /// the stride, code as the rows do packed.
    #[test]
    fn push_strided_reads_each_row_and_never_its_padding() {
        let mut seed = 0x0f6d_2b69_7bd4_4da8;
        for columns in [1, 8, 9, 37, 2550] {
            let least = (columns as usize).div_ceil(8);
            let rows = 6;
            let pixels = page(&mut seed, columns, rows);
            let params = Params::group4(columns, Polarity::BlackIs1);
            let mut want = Vec::new();
            encode(&pixels, &params, &mut want).unwrap();
            for stride in least..=least + 3 {
                let mut padded = crate::fuzz::noise(&mut seed, rows * stride);
                for (to, from) in padded.chunks_mut(stride).zip(pixels.chunks(least)) {
                    to[..least].copy_from_slice(from);
                }
                for end in (rows - 1) * stride + least..=rows * stride {
                    let mut encoder = Encoder::new(&params).unwrap();
                    let mut out = Vec::new();
                    encoder
                        .push_strided(&padded[..end], stride, &mut out)
                        .unwrap();
                    assert_eq!(encoder.finish(&mut out).unwrap().rows, Some(rows as u32));
                    assert_eq!(out, want, "{columns} {stride} {end}");
                }
                // And in bands, each a whole number of strides but the last.
                let mut encoder = Encoder::new(&params).unwrap();
                let mut out = Vec::new();
                encoder
                    .push_strided(&padded[..2 * stride], stride, &mut out)
                    .unwrap();
                encoder
                    .push_strided(&padded[2 * stride..], stride, &mut out)
                    .unwrap();
                encoder.finish(&mut out).unwrap();
                assert_eq!(out, want, "{columns} {stride} in bands");
            }
        }
    }

    /// The same pixels and parameters give the same bytes every time.
    #[test]
    fn the_same_page_codes_the_same_twice() {
        let mut seed = 0x2b99_2ddf_a232_49d6;
        let pixels = page(&mut seed, 2550, 30);
        let params = Params::group4(2550, Polarity::BlackIs1);
        let mut first = Vec::new();
        let mut second = Vec::new();
        encode(&pixels, &params, &mut first).unwrap();
        encode(&pixels, &params, &mut second).unwrap();
        assert_eq!(first, second);
        let mut both = Vec::new();
        encode(&pixels, &params, &mut both).unwrap();
        encode(&pixels, &params, &mut both).unwrap();
        assert_eq!(both, [first.as_slice(), &first].concat());
    }

    /// What `encode` gives back is the parameters asked with the rows
    /// counted, whose `/DecodeParms` say what was written.
    #[test]
    fn the_params_given_back_say_what_was_written() {
        let mut seed = 0xcbbb_9d5d_c105_9ed8;
        let pixels = page(&mut seed, 20, 6);
        for polarity in [Polarity::WhiteIs1, Polarity::BlackIs1] {
            for end_of_block in [true, false] {
                for stated in [None, Some(6)] {
                    let mut params = Params::group4(20, polarity).with_end_of_block(end_of_block);
                    params.rows = stated;
                    let mut out = Vec::new();
                    let written = encode(&pixels, &params, &mut out).unwrap();
                    assert_eq!(written, params.with_rows(6));
                    let parms = crate::pdf::DecodeParms::from_params(&written);
                    let want = crate::pdf::DecodeParms {
                        k: -1,
                        columns: 20,
                        rows: 6,
                        end_of_block,
                        black_is_1: polarity == Polarity::BlackIs1,
                        ..crate::pdf::DecodeParms::default()
                    };
                    assert_eq!(parms, want);
                    assert_eq!(Params::from(parms), written);
                }
            }
        }
    }

    /// `Debug` of an encoder is its parameters and its row count alone.
    #[test]
    fn an_encoders_debug_holds_no_pixel_or_coded_bit() {
        let params = Params::group4(16, Polarity::BlackIs1);
        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = Vec::new();
        encoder.push(&[0x5a, 0xc3, 0xa5, 0x3c], &mut out).unwrap();
        let want = format!("Encoder {{ params: {params:?}, rows: 2, .. }}");
        assert_eq!(format!("{encoder:?}"), want);
    }

    #[test]
    fn the_encoder_can_be_sent_and_shared_between_threads() {
        fn holds<T: Send + Sync>() {}
        holds::<Encoder>();
        holds::<Unencodable>();
    }

    /// At the widest width, `u32::MAX` columns, a row is 512 MiB: the
    /// refusals of a short row and a short stride are said in full, and no
    /// rows end in the pattern alone, with nothing in the arithmetic that
    /// overflows.
    #[test]
    fn the_widest_width_is_taken_and_its_lengths_said() {
        let params = Params::group4(u32::MAX, Polarity::BlackIs1);
        let least = 536_870_912;
        assert_eq!(params.stride(), least);
        let mut encoder = Encoder::new(&params).unwrap();
        let mut out = Vec::new();
        assert_eq!(
            encoder.push(&[0; 10], &mut out),
            Err(Unencodable::PartialRow {
                missing: least - 10
            })
        );
        assert_eq!(
            encoder.push_strided(&[0; 10], least - 1, &mut out),
            Err(Unencodable::Stride {
                stride: least - 1,
                least
            })
        );
        assert_eq!(
            encoder.push_strided(&[0; 10], usize::MAX, &mut out),
            Err(Unencodable::PartialRow {
                missing: least - 10
            })
        );
        encoder.push(&[], &mut out).unwrap();
        let written = encoder.finish(&mut out).unwrap();
        assert_eq!(out, [0x00, 0x10, 0x01]);
        assert_eq!(
            crate::pdf::DecodeParms::from_params(&written).columns,
            4_294_967_295
        );
        assert_eq!(written.rows, Some(0));
    }

    /// With no count stated, a push that would count past `u32::MAX` is
    /// refused, and one that reaches it isn't.
    #[test]
    fn rows_past_u32_max_are_too_many() {
        let params = Params::group4(8, Polarity::BlackIs1);
        let mut encoder = Encoder::new(&params).unwrap();
        encoder.rows = u32::MAX - 1;
        let mut out = Vec::new();
        assert_eq!(
            encoder.push(&[0, 0xff], &mut out),
            Err(Unencodable::TooManyRows)
        );
        assert!(out.is_empty());
        assert_eq!(
            Unencodable::TooManyRows.to_string(),
            "more rows than 4,294,967,295"
        );
        encoder.push(&[0xff], &mut out).unwrap();
        assert_eq!(encoder.push(&[0], &mut out), Err(Unencodable::TooManyRows));
        assert_eq!(encoder.finish(&mut out).unwrap().rows, Some(u32::MAX));
    }

    /// `BitOrder::LsbFirst` encodes every Group 4 and Group 3 framing to the
    /// exact bytewise bit-reversal of `BitOrder::MsbFirst`, at once and in
    /// bands, and decodes cleanly back to the same pixels.
    #[test]
    fn lsb_first_encodes_as_bit_reversed_bytes_and_decodes_cleanly() {
        use crate::{BitOrder, Options, decode_into_with};
        let mut seed = 0x91e1_0da5_c79e_7b1d;
        let width = 37u32;
        let stride = (width as usize).div_ceil(8);
        let rows = 24usize;
        let mut pixels = crate::fuzz::noise(&mut seed, rows * stride);
        let mask = !((1u8 << (stride * 8 - width as usize)) - 1);
        for row in pixels.chunks_exact_mut(stride) {
            row[stride - 1] &= mask;
        }
        let mut all = vec![
            Params::group4(width, Polarity::BlackIs1),
            Params::group4(width, Polarity::WhiteIs1).with_end_of_block(false),
        ];
        all.extend(group3::tests::every_framing(width, Polarity::BlackIs1, 3));
        for msb_params in all {
            let lsb_params = msb_params.with_bit_order(BitOrder::LsbFirst);
            let (mut msb_coded, mut lsb_coded) = (Vec::new(), Vec::new());
            let written_msb = encode(&pixels, &msb_params, &mut msb_coded).unwrap();
            let written_lsb = encode(&pixels, &lsb_params, &mut lsb_coded).unwrap();
            assert_eq!(written_lsb, written_msb.with_bit_order(BitOrder::LsbFirst));
            let expected: Vec<u8> = msb_coded.iter().map(|b| b.reverse_bits()).collect();
            assert_eq!(lsb_coded, expected, "{lsb_params:?}");

            // Pushed in bands of 3 rows.
            let mut enc = Encoder::new(&lsb_params).unwrap();
            let mut banded = Vec::new();
            for band in pixels.chunks(3 * stride) {
                enc.push(band, &mut banded).unwrap();
            }
            assert_eq!(enc.finish(&mut banded).unwrap(), written_lsb);
            assert_eq!(banded, lsb_coded, "banded {lsb_params:?}");

            // Decoded back cleanly under `written_lsb`.
            let mut decoded_pixels = Vec::new();
            let mut faults = Vec::new();
            let decoded = decode_into_with(
                &lsb_coded,
                &written_lsb,
                &Options::DEFAULT,
                &mut decoded_pixels,
                &mut faults,
            )
            .unwrap();
            assert_eq!(faults, [], "{lsb_params:?}");
            assert!(decoded.is_complete(), "{lsb_params:?}");
            assert_eq!(decoded.rows as usize, rows, "{lsb_params:?}");
            assert_eq!(decoded.read, lsb_coded.len(), "{lsb_params:?}");
            assert_eq!(decoded_pixels, pixels, "{lsb_params:?}");
        }
    }
}
