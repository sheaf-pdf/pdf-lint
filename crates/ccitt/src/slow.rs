//! PDFium's reading of fax data ([`Reading::Pdfium`]) a second time, slow
//! on purpose and written apart from the decoder's: a bit at a time, each
//! code word grown a bit at a time and looked for among `codes`' rows, the
//! row above kept as its pixels and b1 and b2 found on it by their
//! definitions (T.4, 4.2.1.3.1), each pixel painted one at a time. It
//! shares nothing with the decoder but the code list, which the tables'
//! own tests hold, so that the two agreeing on any bytes is evidence for
//! each. Its tests hold the two alike on every case of the set the
//! decoder's offline test holds the decoder to PDFium's own answers on, and
//! on the encoder's every pair of narrow rows; the fuzz body, on any bytes.
//!
//! It gives rows and where it stopped, and no fault: PDFium says none. It
//! takes no cap but the rows asked, holds a row a `bool` a pixel, and scans
//! the row above from a0 for b1, and b2, at each code that needs them: it's
//! for the tests and the fuzz bodies alone, which ask it for a few million
//! pixels at the most.
//!
//! [`Reading::Pdfium`]: crate::Reading::Pdfium

use alloc::vec;
use alloc::vec::Vec;

use crate::codes::{self, Mode};
use crate::params::{Align, Coding, Params, Polarity};

/// What [`read`] makes of data.
pub(crate) struct Slow {
    /// The rows given.
    pub(crate) rows: u32,
    /// The rows, each [`Params::stride`] bytes, black the bit value the
    /// polarity says, the bits past the width 0.
    pub(crate) pixels: Vec<u8>,
    /// The bits read, after the last row given and what's read with it, and
    /// never past the data's end.
    pub(crate) bits: u64,
    /// The bytes read: the bits, rounded up to a byte.
    pub(crate) read: usize,
}

/// The data, a bit at a time, and the bit reached, which passes the data's
/// end where bits are taken blind.
struct Bits<'d> {
    data: &'d [u8],
    at: u64,
    end: u64,
}

impl Bits<'_> {
    /// The bit at `at`, which is inside the data.
    fn bit(&self, at: u64) -> bool {
        self.data[(at / 8) as usize] >> (7 - at % 8) & 1 == 1
    }

    /// The next bit, taken; or none, where the data has ended, and nothing
    /// is taken.
    fn next(&mut self) -> Option<bool> {
        if self.at >= self.end {
            return None;
        }
        let bit = self.bit(self.at);
        self.at += 1;
        Some(bit)
    }
}

/// What a code word read where a mode code is to be is.
#[derive(Clone, Copy)]
enum Word {
    /// A mode code (T.4, Table 4; T.6, Table 1).
    Mode(Mode),
    /// The extension's prefix, `0000001`: three bits more are taken,
    /// whatever they are, and the row goes on.
    Extension,
    /// Seven zeros, which begin no mode code nor the extension: five bits
    /// more are taken, twelve in all, and the row ends.
    Zeros,
}

/// Seven zeros where a mode code is read.
const SEVEN_ZEROS: &[u8] = b"0000000";

/// What's read where a mode code is to be: the mode codes, the extension's
/// prefix and seven zeros, each by its digits. Every seven bits begin one
/// of them.
const MODE_WORDS: [(Word, &[u8]); 11] = {
    assert!(codes::MODES.len() == 9);
    let mut words = [(Word::Zeros, SEVEN_ZEROS); 11];
    let mut i = 0;
    while i < codes::MODES.len() {
        let (mode, digits) = codes::MODES[i];
        words[i] = (Word::Mode(mode), digits);
        i += 1;
    }
    words[9] = (Word::Extension, codes::EXTENSION_2D);
    words
};

/// White's run codes: its terminating codes, its make-up codes, and the
/// make-up codes both colors share.
const WHITE: [&[(u16, &[u8])]; 3] = [
    codes::WHITE_TERMINATING,
    codes::WHITE_MAKE_UP,
    codes::SHARED_MAKE_UP,
];

/// Black's run codes, as [`WHITE`] has white's.
const BLACK: [&[(u16, &[u8])]; 3] = [
    codes::BLACK_TERMINATING,
    codes::BLACK_MAKE_UP,
    codes::SHARED_MAKE_UP,
];

/// A color's run codes, black `true`.
fn runs_of(black: bool) -> &'static [&'static [(u16, &'static [u8])]] {
    if black { &BLACK } else { &WHITE }
}

/// The code word whose bits come next, of the lists `words`: its bits
/// taken one at a time, the digits so far looked for among the lists'
/// after each. `None` where none is found in as many bits as the longest
/// of them has, those bits taken, or where the data ends first, every bit
/// to it taken.
fn word<T: Copy>(bits: &mut Bits<'_>, words: &[&[(T, &[u8])]]) -> Option<T> {
    let all = || words.iter().flat_map(|list| list.iter());
    let longest = all().map(|(_, digits)| digits.len()).max()?;
    let mut digits = [0u8; 16];
    for len in 1..=longest {
        digits[len - 1] = if bits.next()? { b'1' } else { b'0' };
        let found = all().find(|(_, each)| *each == &digits[..len]);
        if let Some(&(word, _)) = found {
            return Some(word);
        }
    }
    None
}

/// What a run's code words came to.
enum Run {
    /// Its pixels: a chain of make-up codes and a terminating code, summed.
    Pixels(i64),
    /// A word that's none of the color's.
    NoCode,
    /// The sum so far passed the width, and no more was read.
    PastWidth,
}

/// A run's code words, of one color's, black `true`, read and summed:
/// make-up codes (64 or more) until a terminating code (below 64), the sum
/// held to `width` after each.
fn run(bits: &mut Bits<'_>, black: bool, width: i64) -> Run {
    let mut sum = 0;
    loop {
        let Some(pixels) = word(bits, runs_of(black)) else {
            return Run::NoCode;
        };
        sum += i64::from(pixels);
        if sum > width {
            return Run::PastWidth;
        }
        if pixels < 64 {
            return Run::Pixels(sum);
        }
    }
}

/// Paints the pixels of `row` from `from` to `to` black, those inside it.
fn paint(row: &mut [bool], from: i64, to: i64) {
    let width = row.len() as i64;
    for x in from.max(0)..to.min(width) {
        row[x as usize] = true;
    }
}

/// The first changing element of the row above, `above`, right of `after`
/// and of the color `black` where it's given, found by a scan from there:
/// the width where there's none (T.4, 4.2.1.3.1). A changing element is a
/// pixel of another color than the pixel before it, and before the first
/// pixel, where a0 starts, it's white: so there a change at the first pixel
/// counts.
fn change(above: &[bool], after: i64, black: Option<bool>) -> i64 {
    let width = above.len() as i64;
    let color = |x: i64| x >= 0 && above[x as usize];
    (after + 1..width)
        .find(|&x| color(x) != color(x - 1) && black.is_none_or(|black| color(x) == black))
        .unwrap_or(width)
}

/// b1 for a0 at `a0` of color `black`: the first changing element of the
/// row above right of a0 whose color isn't a0's.
fn b1(above: &[bool], a0: i64, black: bool) -> i64 {
    change(above, a0, Some(!black))
}

/// b2 for a0 at `a0` of color `black`: the first changing element of the
/// row above right of b1.
fn b2(above: &[bool], a0: i64, black: bool) -> i64 {
    change(above, b1(above, a0, black), None)
}

/// A row coded against the row above, `above`, painted into `row`. a0
/// starts before the first pixel, white. A vertical code's a1 is b1 and
/// its offset; a pass's end is b2; a horizontal code's two runs, the
/// first of a0's color, end at a1 and a2, the first counted from the first
/// pixel at the row's start. A black run open at a0 is painted to where
/// the code puts its end, and so is a horizontal code's black run. The row
/// ends at a code whose end is at or past the width, at a vertical code on
/// a0 or left of it, at a run that's no code or whose sum passes the
/// width, at seven zeros (five bits more taken), and at the data's end
/// inside a code; the extension's prefix takes three bits more, and the
/// row goes on.
fn two_dimensional(bits: &mut Bits<'_>, above: &[bool], row: &mut [bool]) {
    let width = row.len() as i64;
    let mut a0: i64 = -1;
    let mut black = false;
    loop {
        let Some(code) = word(bits, &[&MODE_WORDS]) else {
            return;
        };
        match code {
            Word::Mode(Mode::Vertical(offset)) => {
                let a1 = b1(above, a0, black) + i64::from(offset);
                if black {
                    paint(row, a0, a1);
                }
                if a1 >= width || a1 <= a0 {
                    return;
                }
                a0 = a1;
                black = !black;
            }
            Word::Mode(Mode::Pass) => {
                let b2 = b2(above, a0, black);
                if black {
                    paint(row, a0, b2);
                }
                if b2 >= width {
                    return;
                }
                a0 = b2;
            }
            Word::Mode(Mode::Horizontal) => {
                let Run::Pixels(first) = run(bits, black, width) else {
                    return;
                };
                let a1 = a0.max(0) + first;
                if black {
                    paint(row, a0, a1);
                }
                let Run::Pixels(second) = run(bits, !black, width) else {
                    return;
                };
                let a2 = a1 + second;
                if !black {
                    paint(row, a1, a2);
                }
                if a2 >= width {
                    return;
                }
                a0 = a2;
            }
            Word::Extension => bits.at += 3,
            Word::Zeros => {
                bits.at += 5;
                return;
            }
        }
    }
}

/// A row coded alone, painted into `row`: runs white and black in turn
/// from a white run at the first pixel, each a chain of code words summed.
/// The row ends where its runs come to the width or pass it; where a run's
/// sum passes the width, nothing more taken; and where a word is none of
/// its color's, after every bit through the next one bit, or to the data's
/// end.
fn one_dimensional(bits: &mut Bits<'_>, row: &mut [bool]) {
    let width = row.len() as i64;
    let mut at = 0;
    let mut black = false;
    loop {
        match run(bits, black, width) {
            Run::Pixels(pixels) => {
                if black {
                    paint(row, at, at + pixels);
                }
                at += pixels;
                if at >= width {
                    return;
                }
                black = !black;
            }
            Run::NoCode => {
                while bits.next() == Some(false) {}
                return;
            }
            Run::PastWidth => return,
        }
    }
}

/// The look for an end-of-line code: where a one comes within the next
/// eleven bits, nothing is taken; else the zeros and the one after them
/// are, however many the zeros, or every bit to the data's end where no one
/// comes.
fn look(bits: &mut Bits<'_>) {
    let from = bits.at;
    while let Some(bit) = bits.next() {
        if bit {
            if bits.at - from <= 11 {
                bits.at = from;
            }
            return;
        }
    }
}

/// Packs a row of pixels, black `true`, as `polarity` has it: a bit a
/// pixel, the first in a byte's high bit, the bits past the width 0.
fn pack(row: &[bool], polarity: Polarity, out: &mut Vec<u8>) {
    let one_is_black = polarity == Polarity::BlackIs1;
    for pixels in row.chunks(8) {
        let byte = (pixels.iter().enumerate())
            .filter(|&(_, &black)| black == one_is_black)
            .fold(0u8, |byte, (i, _)| byte | 0x80 >> i);
        out.push(byte);
    }
}

/// Up to `rows` rows of `data` as PDFium's fax decoder reads them under
/// `params` (their rows not read: `rows` is the count), and how far it
/// read. Before each row: the look for an end-of-line code ([`look`]);
/// then, where the data has ended, no row, now or after. The row: in
/// Group 4 coded against the row above, the first against a white row; in
/// Group 3's one-dimensional coding coded alone; in the mixed coding a tag
/// bit, then the row coded alone (1) or against the row above (0). Every
/// row is the row above for the next, however it was coded and however it
/// ended. After it, where end-of-line codes are promised, the look once
/// more; then, where rows are put on a byte ([`Align::RowStart`]) and the
/// data hasn't ended, the bits to the byte, where they're zeros, and where
/// they aren't, nothing, and no row is put on a byte again.
/// [`Align::EndOfLine`] puts none on a byte. No end-of-block pattern is
/// read.
pub(crate) fn read(data: &[u8], params: &Params, rows: u32) -> Slow {
    let width = params.columns as usize;
    let mut bits = Bits {
        data,
        at: 0,
        end: data.len() as u64 * 8,
    };
    let mut above = vec![false; width];
    let mut aligned = params.align == Align::RowStart;
    let mut given = 0;
    let mut pixels = Vec::new();
    while given < rows {
        look(&mut bits);
        if bits.at >= bits.end {
            break;
        }
        let mut row = vec![false; width];
        match params.coding {
            Coding::Group4 => two_dimensional(&mut bits, &above, &mut row),
            Coding::Group3 => one_dimensional(&mut bits, &mut row),
            Coding::Group3Mixed { .. } => {
                if bits.next() == Some(true) {
                    one_dimensional(&mut bits, &mut row);
                } else {
                    two_dimensional(&mut bits, &above, &mut row);
                }
            }
        }
        if params.end_of_line {
            look(&mut bits);
        }
        if aligned && bits.at < bits.end {
            let to = bits.at.next_multiple_of(8);
            if (bits.at..to).any(|at| bits.bit(at)) {
                aligned = false;
            } else {
                bits.at = to;
            }
        }
        pack(&row, params.polarity, &mut pixels);
        above = row;
        given += 1;
    }
    let read = bits.at.min(bits.end);
    Slow {
        rows: given,
        pixels,
        bits: read,
        read: read.div_ceil(8) as usize,
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::fmt::Arguments;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::string::{String, ToString};
    use std::vec::Vec;
    use std::{format, println};

    use super::*;
    use crate::encoder::group3::tests::every_framing;
    use crate::fuzz::cut_at;
    use crate::pdf::DecodeParms;
    use crate::{Decoded, Decoder, End, Fault, Options, Reading, encode};

    /// PDFium's reading, under the default caps.
    const PDFIUM: Options = Options::DEFAULT.with_reading(Reading::Pdfium);

    /// What the decoder under PDFium's reading made of data, driven by
    /// hand: the rows appended, the bits read, the decode and its faults.
    struct Table {
        pixels: Vec<u8>,
        bits: u64,
        decoded: Decoded,
        faults: Vec<Fault>,
    }

    /// The decoder under PDFium's reading on `data`, by hand; `None` where
    /// it refuses `params`.
    fn table(data: &[u8], params: &Params) -> Option<Table> {
        let mut decoder = Decoder::with_sink(data, params, &PDFIUM, Vec::new()).ok()?;
        let mut pixels = Vec::new();
        while let Some(row) = decoder.next_row() {
            row.append_to(&mut pixels);
        }
        let bits = decoder.bits_read();
        let (decoded, faults) = decoder.finish_with_sink();
        assert_eq!(decoded.read as u64, bits.div_ceil(8));
        Some(Table {
            pixels,
            bits,
            decoded,
            faults,
        })
    }

    /// The decoder and the slow reader on `data` under `params`: the same
    /// rows, and the same bits read. The slow reader is asked the rows
    /// stated, or, where a cap ended the decoder's decode, the rows it
    /// gave, as the decoder tests a cap before it reads anything of a row.
    /// What the decoder made of it, or `None` where it refused `params`.
    fn alike(data: &[u8], params: &Params, what: Arguments<'_>) -> Option<Table> {
        let table = table(data, params)?;
        let rows = match table.decoded.end {
            End::Cap(_) => table.decoded.rows,
            _ => params.rows.expect("rows stated"),
        };
        let slow = read(data, params, rows);
        assert_eq!(slow.rows, table.decoded.rows, "{what}: the rows given");
        assert!(slow.pixels == table.pixels, "{what}: the rows");
        assert_eq!(slow.bits, table.bits, "{what}: the bits read");
        assert_eq!(slow.read, table.decoded.read, "{what}: the bytes read");
        Some(table)
    }

    /// The two readers alike on `data` cut at every bit, and with every bit
    /// of it turned, one at a time. How many decodes.
    fn cut_and_turned(data: &[u8], params: &Params, what: Arguments<'_>) -> usize {
        let bits = data.len() as u64 * 8;
        for bit in 0..bits {
            alike(
                &cut_at(data, bit),
                params,
                format_args!("{what}, cut at {bit}"),
            );
            let mut turned = data.to_vec();
            turned[(bit / 8) as usize] ^= 0x80 >> (bit % 8);
            alike(&turned, params, format_args!("{what}, bit {bit} turned"));
        }
        2 * bits as usize
    }

    /// What the encoder wrote, `coded` under the parameters it gave back,
    /// read by both readers: as `pixels`, the rows it was given (their bits
    /// past the width 0), with no fault, at the rows stated.
    fn reads_back(coded: &[u8], written: &Params, pixels: &[u8], what: Arguments<'_>) {
        let got = alike(coded, written, what).expect("parameters the reading takes");
        assert_eq!(got.faults, [], "{what}: faults");
        assert_eq!(got.decoded.end, End::Rows, "{what}: the end");
        assert!(got.decoded.is_complete(), "{what}: {:?}", got.decoded);
        assert!(got.pixels == pixels, "{what}: the rows");
    }

    /// A row of `columns` pixels held in the low bits of `pixels`, the first
    /// pixel the highest of them, a 1 black, packed under `polarity` onto
    /// `out`: the bits past the width 0.
    fn pack_row(pixels: u32, columns: u32, polarity: Polarity, out: &mut Vec<u8>) {
        let row: Vec<bool> = (0..columns)
            .map(|x| pixels >> (columns - 1 - x) & 1 == 1)
            .collect();
        pack(&row, polarity, out);
    }

    /// The polarity a width's pages are tested in: each, by turns.
    fn polarity_of(columns: u32) -> Polarity {
        if columns.is_multiple_of(2) {
            Polarity::BlackIs1
        } else {
            Polarity::WhiteIs1
        }
    }

    /// Rows to this width are read cut at every bit and with every bit
    /// turned, in the pages of two rows of Group 4.
    const NARROW_PAIRS: u32 = 5;

    /// Every pair of rows to 10 pixels wide, 1,398,100 pairs, each a page of
    /// two rows the encoder codes in Group 4, its rows stated, with the
    /// end-of-facsimile block for half of them and without it for the rest,
    /// each width's in one polarity and the next width's in the other: read
    /// under PDFium's reading, each is its pixels, with no fault, at the
    /// rows stated, and the slow reader reads each alike. The pages to 5
    /// wide, cut at every bit and with every bit turned, read alike too.
    #[test]
    fn every_pair_of_rows_to_10_wide_in_group_4_reads_back_alike() {
        let (mut pages, mut damaged) = (0, 0);
        let mut pixels = Vec::new();
        let mut coded = Vec::new();
        for columns in 1..=10u32 {
            let polarity = polarity_of(columns);
            for above in 0..1u32 << columns {
                for below in 0..1u32 << columns {
                    pixels.clear();
                    pack_row(above, columns, polarity, &mut pixels);
                    pack_row(below, columns, polarity, &mut pixels);
                    let params = Params::group4(columns, polarity)
                        .with_rows(2)
                        .with_end_of_block((above ^ below) & 1 == 0);
                    coded.clear();
                    let written = encode(&pixels, &params, &mut coded).unwrap();
                    let what = format_args!("{columns} {above:#x} {below:#x} {polarity:?}");
                    reads_back(&coded, &written, &pixels, what);
                    pages += 1;
                    if columns <= NARROW_PAIRS {
                        damaged += cut_and_turned(&coded, &written, what);
                    }
                }
            }
        }
        println!("{pages} pages, {damaged} cut or turned");
        assert_eq!(pages, 1_398_100);
    }

    /// The rows of the blocks of every row are read cut at every bit and
    /// with every bit turned to this width.
    const NARROW_ROWS: u32 = 4;

    /// Every row of 1 to 16 pixels, 131,070 of them, each width's rows one
    /// block, its rows stated, in each of the twelve framings the encoder
    /// writes in Group 3, the mixed coding's by a cadence of 2: read under
    /// PDFium's reading, each block is its pixels, with no fault, at the
    /// rows stated, and the slow reader reads each alike. The blocks to 4
    /// wide, cut at every bit and with every bit turned, read alike too.
    #[test]
    fn every_row_to_16_wide_in_the_twelve_framings_reads_back_alike() {
        let (mut blocks, mut rows, mut damaged) = (0, 0, 0);
        for columns in 1..=16u32 {
            let polarity = polarity_of(columns);
            let count = 1u32 << columns;
            let mut pixels = Vec::new();
            for row in 0..count {
                pack_row(row, columns, polarity, &mut pixels);
            }
            for (n, params) in every_framing(columns, polarity, 2).into_iter().enumerate() {
                let params = params.with_rows(count);
                let mut coded = Vec::new();
                let written = encode(&pixels, &params, &mut coded).unwrap();
                let what = format_args!("{columns} framing {} {polarity:?}", n + 1);
                reads_back(&coded, &written, &pixels, what);
                blocks += 1;
                rows += count;
                if columns <= NARROW_ROWS {
                    damaged += cut_and_turned(&coded, &written, what);
                }
            }
        }
        println!("{blocks} blocks of {rows} rows, {damaged} cut or turned");
        assert_eq!((blocks, rows), (16 * 12, 12 * 131_070));
    }

    /// Rows of long runs, white first, each 5,300 pixels: make-up codes of
    /// each color, each with its terminating code, of 0 too; 2560 before
    /// them, once, twice and alone; and runs of one pixel between them.
    const LONG_RUNS: [&[u32]; 4] = [
        &[70, 2600, 64, 2566],
        &[0, 5130, 1, 169],
        &[2560, 1, 2739],
        &[5300],
    ];

    /// The rows of [`LONG_RUNS`], one block in each of the twelve framings
    /// the encoder writes in Group 3, the mixed coding's by a cadence of 2:
    /// read under PDFium's reading, each block is its pixels, with no fault,
    /// at the rows stated, and the slow reader reads each alike, cut at
    /// every bit and with every bit turned too, so that a run's codes read
    /// at one look are cut or turned at each of their bits.
    #[test]
    fn rows_of_long_runs_in_the_twelve_framings_read_alike_cut_and_turned() {
        let columns: u32 = 5_300;
        let polarity = Polarity::BlackIs1;
        let mut pixels = Vec::new();
        for runs in LONG_RUNS {
            let row: Vec<bool> = (runs.iter().enumerate())
                .flat_map(|(i, &len)| core::iter::repeat_n(i % 2 == 1, len as usize))
                .collect();
            assert_eq!(row.len(), columns as usize, "{runs:?}");
            pack(&row, polarity, &mut pixels);
        }
        let mut damaged = 0;
        for (n, params) in (every_framing(columns, polarity, 2).into_iter()).enumerate() {
            let params = params.with_rows(LONG_RUNS.len() as u32);
            let mut coded = Vec::new();
            let written = encode(&pixels, &params, &mut coded).unwrap();
            let what = format_args!("framing {}", n + 1);
            reads_back(&coded, &written, &pixels, what);
            damaged += cut_and_turned(&coded, &written, what);
        }
        println!("{damaged} cut or turned");
    }

    /// Pages of two rows to this width are read cut at every bit and with
    /// every bit turned, in the twelve framings.
    const NARROW_FRAMED_PAIRS: u32 = 3;

    /// Every pair of rows to 8 pixels wide, 87,380 pairs, each a page of two
    /// rows in each of the twelve framings the encoder writes in Group 3,
    /// its rows stated, the mixed coding's by a cadence of 1 for half of
    /// them, both rows coded alone, and of 2 for the rest, the second coded
    /// against the first: read under PDFium's reading, each block is its
    /// pixels, with no fault, at the rows stated, and the slow reader reads
    /// each alike. The pages to 3 wide, cut at every bit and with every bit
    /// turned, read alike too.
    #[test]
    fn every_pair_of_rows_to_8_wide_in_the_twelve_framings_reads_back_alike() {
        let (mut blocks, mut damaged) = (0, 0);
        let mut pixels = Vec::new();
        let mut coded = Vec::new();
        for columns in 1..=8u32 {
            let polarity = polarity_of(columns);
            let framings = [1, 2].map(|k| every_framing(columns, polarity, k));
            for above in 0..1u32 << columns {
                for below in 0..1u32 << columns {
                    pixels.clear();
                    pack_row(above, columns, polarity, &mut pixels);
                    pack_row(below, columns, polarity, &mut pixels);
                    let k = ((above ^ below) & 1) as usize;
                    for (n, params) in framings[k].iter().enumerate() {
                        let params = params.with_rows(2);
                        coded.clear();
                        let written = encode(&pixels, &params, &mut coded).unwrap();
                        let what = format_args!(
                            "{columns} {above:#x} {below:#x} framing {} k {} {polarity:?}",
                            n + 1,
                            k + 1
                        );
                        reads_back(&coded, &written, &pixels, what);
                        blocks += 1;
                        if columns <= NARROW_FRAMED_PAIRS {
                            damaged += cut_and_turned(&coded, &written, what);
                        }
                    }
                }
            }
        }
        println!("{blocks} blocks, {damaged} cut or turned");
        assert_eq!(blocks, 12 * 87_380);
    }

    /// The set of cases the decoder's offline test holds it to PDFium's own
    /// answers on (`tests/pdfium`), which a package doesn't hold.
    fn set() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium")
    }

    /// What the oracle puts after an inline image's data
    /// (`oracle/pdfium.py`, `FAX_TAIL`), which the decoder reads into for
    /// as many rows as it's asked where the data is short of them.
    const TAIL: &[u8] = b" EI 0 0 m 9 9 l S EI 5 5 m 7 7 l S";

    /// A number of a case's `/DecodeParms` as PDFium reads it into the
    /// dictionary's integer, which is the caller's to do before
    /// [`DecodeParms::pdfium_params`] (its doc has the rule): an integer written with
    /// no sign as it is; one written with a sign as it is where a signed
    /// 32-bit integer holds it, and else 0; a real, its integer part.
    fn as_pdfium(name: &str, value: &str) -> i64 {
        if value.contains('.') {
            let real: f64 = value.parse().unwrap_or_else(|_| panic!("{name}: {value}"));
            return real.trunc() as i64;
        }
        let integer: i64 = value.parse().unwrap_or_else(|_| panic!("{name}: {value}"));
        if value.starts_with(['+', '-']) {
            i32::try_from(integer).map_or(0, i64::from)
        } else {
            integer
        }
    }

    /// A case's `.dict` line, as `cases.py` writes it, read by its words:
    /// the image's width and height, and its `/DecodeParms` as PDFium
    /// reads them, each key left out Table 11's default: a flag is `true`,
    /// or a number that PDFium reads as other than 0.
    fn dictionary(name: &str, dict: &str) -> (DecodeParms, u32, u32) {
        let words: Vec<&str> = dict.split(' ').collect();
        let mut parms = DecodeParms::default();
        let (mut width, mut height) = (None, None);
        let mut i = 0;
        while i < words.len() {
            let value = words.get(i + 1).copied().unwrap_or_default();
            let int = || as_pdfium(name, value);
            let flag = || match value {
                "true" => true,
                "false" => false,
                _ => as_pdfium(name, value) != 0,
            };
            match words[i] {
                "/Width" => width = Some(int() as u32),
                "/Height" => height = Some(int() as u32),
                "/Decode" => i += 3,
                "/DecodeParms" => {}
                "/K" => parms.k = int(),
                "/Columns" => parms.columns = int(),
                "/Rows" => parms.rows = int(),
                "/EndOfLine" => parms.end_of_line = flag(),
                "/EncodedByteAlign" => parms.encoded_byte_align = flag(),
                "/EndOfBlock" => parms.end_of_block = flag(),
                "/BlackIs1" => parms.black_is_1 = flag(),
                "/DamagedRowsBeforeError" => parms.damaged_rows_before_error = int(),
                ">>" => {
                    i += 1;
                    continue;
                }
                other => panic!("{name}: {other} in its .dict"),
            }
            i += 2;
        }
        (parms, width.unwrap(), height.unwrap())
    }

    /// Every case of the decoder's offline test, read by both readers as
    /// that test reads it, each where PDFium makes a decoder: the data alone
    /// under the parameters PDFium makes, the image's height of rows asked,
    /// as an XObject is drawn; and the data with the oracle's tail after it,
    /// the decoder's own rows asked, as an inline image's end is found. Each
    /// the same rows and the same bits read. Which cases there are, and
    /// which PDFium makes no decoder of, is the offline test's to hold: a
    /// case added to the set needs nothing changed here. A package holds no
    /// set: there, it's left out, as the offline test is.
    #[test]
    fn the_slow_reader_reads_every_recorded_case_as_the_decoder_does() {
        if !set().exists() {
            println!("no set: a package holds none");
            return;
        }
        let listed = fs::read_to_string(set().join("cases.tsv")).unwrap();
        let names: Vec<String> = (listed.lines())
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.split('\t').next().unwrap().to_string())
            .collect();
        assert!(!names.is_empty(), "the set lists no case");
        let (mut decodes, mut refused) = (0, 0);
        for name in &names {
            let file = |ext: &str| set().join("cases").join(format!("{name}.{ext}"));
            let dict = fs::read_to_string(file("dict")).unwrap();
            let data = fs::read(file("fax")).unwrap();
            let (parms, width, height) = dictionary(name, dict.trim_end());
            let Ok(drawn) = parms.pdfium_params(width, height) else {
                refused += 1;
                continue;
            };
            let got = alike(&data, &drawn, format_args!("{name}, drawn"));
            assert!(got.is_some(), "{name}: refused, drawn");
            let inline = parms.pdfium_inline_params(width, height).unwrap();
            let content = [data.as_slice(), TAIL].concat();
            let got = alike(&content, &inline, format_args!("{name}, inline"));
            assert!(got.is_some(), "{name}: refused, inline");
            decodes += 2;
        }
        println!(
            "{decodes} decodes of {} cases, {refused} refused",
            names.len()
        );
        assert!(decodes > 0, "PDFium makes a decoder of no case");
    }
}
