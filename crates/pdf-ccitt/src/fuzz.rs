//! What the fuzz target checks, which the unit tests check too: the
//! encoder's promises on any rows, and those the bit writer and the bit
//! reader make with the code tables, on any input. It's compiled only for
//! tests and under cargo-fuzz's `--cfg fuzzing`.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::bits::{Reader, Writer};
use crate::codes::{MODES, Mode};
use crate::params::{Params, Polarity};
use crate::reference;
use crate::tables::{
    self, BLACK_ENCODE, END_OF_LINE, HORIZONTAL, MODE_BITS, ModeCode, PASS, RUN_BITS, RunCode,
    VERTICAL, WHITE_ENCODE,
};
use crate::{Encoder, Unencodable, encode};

/// Each row an outside decoder reads, as its changing elements (where a
/// pixel's color isn't the one before it, white before the first; strictly
/// ascending, each below the width), and how many bytes it read; or why it
/// can't read them.
pub type Decoded = Result<(Vec<Vec<u32>>, usize), String>;

/// The widths about a word's and a four-word block's ends, which the
/// encoder's finder reads differently on each side of, and about a second
/// block's, where a block follows one that can end black.
const EDGES: [u32; 15] = [
    63, 64, 65, 127, 128, 129, 255, 256, 257, 319, 320, 321, 511, 512, 513,
];

/// What the first four bytes of an input to [`encoder`] choose.
struct Layout {
    columns: u32,
    polarity: Polarity,
    end_of_block: bool,
    /// Whether the row count is stated.
    stated: bool,
    /// A row's bytes.
    least: usize,
    /// The bytes from a row's start to the next's: a row's and 0 to 3 more.
    stride: usize,
    /// Which refusal is tried.
    refusal: u8,
    /// Where the rows' split into pushes starts.
    bands: u8,
}

impl Layout {
    fn of(head: [u8; 4]) -> Layout {
        let columns = match head[0] % 8 {
            0 => EDGES[usize::from(head[1]) % EDGES.len()],
            _ => 1 + u32::from(u16::from_be_bytes([head[0], head[1]]) % 200),
        };
        let flags = head[2];
        let least = (columns as usize).div_ceil(8);
        Layout {
            columns,
            polarity: Polarity::from_black_is_1(flags & 1 == 0),
            end_of_block: flags & 2 == 0,
            stated: flags & 4 != 0,
            least,
            stride: least + usize::from(flags >> 3 & 3),
            refusal: flags >> 5,
            bands: head[3],
        }
    }
}

/// Encodes rows `data` chooses, and holds the encoder to its promises. The
/// first four bytes choose: the width (1 to 200, or one about a word's or a
/// block's end), the polarity, whether the end-of-block pattern is written,
/// whether the row count is stated, how many bytes of padding follow each
/// row (0 to 3), a refusal to try in the middle, and how the rows fall into
/// pushes; the rest are the rows, `stride` bytes apart, padding and the bits
/// past the width all as they come.
///
/// The bytes are the reference coder's; `decode`, an outside decoder given
/// the parameters the encoder gives back, reads every byte and gives each
/// row back; the rows pushed in bands, padded and with a refused push among
/// them that writes nothing and changes nothing, are the same bytes as the
/// page at once, and where a count is stated they're all written by the last
/// push; the bits past the width flipped, the page coded twice, and every
/// bit complemented under the other polarity, the same bytes. Panics on a
/// broken promise.
pub fn encoder(data: &[u8], decode: impl Fn(&[u8], &Params) -> Decoded) {
    let mut head = [0; 4];
    let take = data.len().min(4);
    head[..take].copy_from_slice(&data[..take]);
    let input = &data[take..];
    let Layout {
        columns,
        polarity,
        end_of_block,
        stated,
        least,
        stride,
        refusal,
        bands,
    } = Layout::of(head);

    // The rows, `stride` apart, the last one ending at its own bytes where
    // what's left past the whole strides is a row's bytes or more.
    let (whole, part) = (input.len() / stride, input.len() % stride);
    let (rows, buffer) = if part >= least {
        (whole + 1, input)
    } else {
        (whole, &input[..whole * stride])
    };
    let packed: Vec<u8> = (buffer.chunks(stride))
        .flat_map(|row| &row[..least])
        .copied()
        .collect();
    let count = u32::try_from(rows).expect("rows a u32 counts");
    let mut params = Params::group4(columns, polarity).with_end_of_block(end_of_block);
    if stated {
        params = params.with_rows(count);
    }
    let what = format!("{columns} {polarity:?} {rows} rows {stride} apart, {head:02x?}");

    // At once.
    let mut want = Vec::new();
    let written = encode(&packed, &params, &mut want).expect("whole rows, as many as stated");
    assert_eq!(
        written,
        params.with_rows(count),
        "{what}: the params given back"
    );

    // The reference coder's bytes.
    let pixels: Vec<Vec<bool>> = (packed.chunks(least))
        .map(|row| black(row, columns, polarity))
        .collect();
    let pixels: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    let theirs = reference::page(columns as usize, &pixels, end_of_block);
    assert_eq!(want, theirs, "{what}: the reference's bytes");

    // Read back by an outside decoder, every byte of it.
    let (read, used) = decode(&want, &written).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(used, want.len(), "{what}: the bytes read");
    let changes: Vec<Vec<u32>> = pixels.iter().map(|row| changes_of(row)).collect();
    assert_eq!(read, changes, "{what}: the rows read back");

    // Twice, into a buffer that holds bytes already.
    let mut again = vec![0xa5];
    encode(&packed, &params, &mut again).expect("the same page");
    assert_eq!(again[1..], want[..], "{what}: the page coded again");

    // In bands, the padding between rows as it came, a refused push among
    // them.
    let mut encoder = Encoder::new(&params).expect("parameters it writes");
    let mut out = vec![0x5a];
    let mut lcg = u32::from(bands);
    let refuse_at = rows / 2;
    let mut row = 0;
    let mut refused = false;
    while row < rows || !refused {
        if row >= refuse_at && !refused {
            refused = true;
            let (before, held) = (out.clone(), format!("{encoder:?}"));
            let rest = &buffer[(row * stride).min(buffer.len())..];
            let kind = Refusal::chosen(refusal, least, stated);
            let error = kind.pushed(&mut encoder, rest, stride, least, &mut out);
            let error = error.unwrap_or_else(|| panic!("{what}: {kind:?} at row {row} was taken"));
            assert_eq!(out, before, "{what}: {error} wrote");
            assert_eq!(
                format!("{encoder:?}"),
                held,
                "{what}: {error} moved the encoder"
            );
            continue;
        }
        lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let band = ((lcg >> 16) % 5) as usize;
        let end = (row + band).min(rows);
        let bytes = &buffer[row * stride..(end * stride).min(buffer.len())];
        encoder
            .push_strided(bytes, stride, &mut out)
            .expect("whole rows, within the count");
        row = end;
    }
    if stated && rows > 0 {
        assert_eq!(
            out[1..],
            want[..],
            "{what}: the block ended by its last row"
        );
    }
    let finished = encoder.finish(&mut out).expect("every row given");
    assert_eq!(finished, written, "{what}: the params given back in bands");
    assert_eq!(out[1..], want[..], "{what}: the rows in bands");

    // The bits past the width flipped.
    let pad = (least * 8) as u32 - columns;
    if pad > 0 {
        let mask = ((1u16 << pad) - 1) as u8;
        let mut flipped = packed.clone();
        for row in flipped.chunks_mut(least) {
            row[least - 1] ^= mask;
        }
        let mut out = Vec::new();
        encode(&flipped, &params, &mut out).expect("the same rows");
        assert_eq!(out, want, "{what}: the bits past the width flipped");
    }

    // Every bit complemented, read under the other polarity.
    let other = match polarity {
        Polarity::BlackIs1 => Polarity::WhiteIs1,
        Polarity::WhiteIs1 => Polarity::BlackIs1,
    };
    let complement: Vec<u8> = packed.iter().map(|b| !b).collect();
    let mut out = Vec::new();
    encode(&complement, &params.with_polarity(other), &mut out).expect("the same rows");
    assert_eq!(out, want, "{what}: the complement under {other:?}");
}

/// A push the encoder must refuse.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// A stride of none, short of any row.
    Stride,
    /// A row short by a byte, where a row has two or more.
    PartialRow,
    /// The rows left and one more, where a count is stated.
    Rows,
}

impl Refusal {
    /// The refusal `kind` chooses, where it can be made: else a stride of
    /// none.
    fn chosen(kind: u8, least: usize, stated: bool) -> Refusal {
        match kind % 4 {
            1 if least >= 2 => Refusal::PartialRow,
            2 if stated => Refusal::Rows,
            _ => Refusal::Stride,
        }
    }

    /// Pushes it, after the rows before `rest` are in: the error, or `None`
    /// where the push was taken.
    fn pushed(
        self,
        encoder: &mut Encoder,
        rest: &[u8],
        stride: usize,
        least: usize,
        out: &mut Vec<u8>,
    ) -> Option<Unencodable> {
        let result = match self {
            Refusal::Stride => encoder.push_strided(rest, 0, out),
            Refusal::PartialRow => encoder.push_strided(&vec![0; least - 1], stride, out),
            Refusal::Rows => {
                // The rows left, each with its padding, then a row more.
                let mut more = vec![0; rest.len().next_multiple_of(stride) + least];
                more[..rest.len()].copy_from_slice(rest);
                encoder.push_strided(&more, stride, out)
            }
        };
        result.err()
    }
}

/// A packed row as its pixels, black `true`.
fn black(row: &[u8], columns: u32, polarity: Polarity) -> Vec<bool> {
    let one_is_black = polarity == Polarity::BlackIs1;
    (0..columns as usize)
        .map(|x| (row[x / 8] >> (7 - x % 8) & 1 == 1) == one_is_black)
        .collect()
}

/// A row's changing elements, a pixel at a time.
fn changes_of(row: &[bool]) -> Vec<u32> {
    let mut before = false;
    let mut changes = Vec::new();
    for (x, &pixel) in row.iter().enumerate() {
        if pixel != before {
            changes.push(x as u32);
            before = pixel;
        }
    }
    changes
}

/// What [`code_words`] writes and reads back: a code word, fill, or where
/// the writer pads or flushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    /// A color's code for a run: its terminating code below 64, its
    /// make-up code from 64.
    Run { white: bool, run: u16 },
    /// A mode code.
    Mode(Mode),
    /// The end-of-line code.
    EndOfLine,
    /// Fill: 1 to 32 zero bits.
    Zeros(u32),
    /// Zero bits to the end of the byte, by [`Writer::pad`].
    Pad,
    /// No bits: the writer appends the whole bytes it holds.
    Flush,
}

/// The words `data` chooses, each by two bytes: which kind of word, then
/// which of its kind.
fn words(data: &[u8]) -> Vec<Word> {
    (data.chunks(2))
        .map(|pair| {
            let which = pair.get(1).copied().unwrap_or(0);
            match pair[0] % 8 {
                0 => Word::Run {
                    white: true,
                    run: u16::from(which % 64),
                },
                1 => Word::Run {
                    white: false,
                    run: u16::from(which % 64),
                },
                2 => Word::Run {
                    white: true,
                    run: 64 * u16::from(which % 40 + 1),
                },
                3 => Word::Run {
                    white: false,
                    run: 64 * u16::from(which % 40 + 1),
                },
                4 => Word::Mode(MODES[usize::from(which) % MODES.len()].0),
                5 => Word::EndOfLine,
                6 => Word::Zeros(u32::from(which % 32) + 1),
                _ if which % 2 == 0 => Word::Flush,
                _ => Word::Pad,
            }
        })
        .collect()
}

/// A word's bits and their count, or none for a pad or a flush.
fn bits_of(word: Word) -> Option<(u32, u32)> {
    let code = match word {
        Word::Run { white, run } => {
            let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
            match run {
                0..64 => codes.terminating[usize::from(run)],
                _ => codes.make_up[usize::from(run / 64)],
            }
        }
        Word::Mode(Mode::Pass) => PASS,
        Word::Mode(Mode::Horizontal) => HORIZONTAL,
        Word::Mode(Mode::Vertical(a1b1)) => VERTICAL[(a1b1 + 3) as usize],
        Word::EndOfLine => END_OF_LINE,
        Word::Zeros(len) => return Some((0, len)),
        Word::Pad | Word::Flush => return None,
    };
    Some((u32::from(code.bits), u32::from(code.len)))
}

/// Bits put one at a time, the reference the writer is held to.
#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, bits: u32, len: u32) {
        self.0.extend((0..len).rev().map(|i| bits >> i & 1 == 1));
    }

    fn pad(&mut self) {
        self.0.resize(self.0.len().next_multiple_of(8), false);
    }

    fn bytes(&self) -> Vec<u8> {
        (self.0.chunks(8))
            .map(|byte| byte.iter().fold(0, |b, &bit| b << 1 | u8::from(bit)) << (8 - byte.len()))
            .collect()
    }
}

/// The `len` bits of `data` from bit `at`, taken one at a time, zeros past
/// its end: the reference the reader is held to.
pub(crate) fn bits_at(data: &[u8], at: u64, len: u32) -> u32 {
    (0..u64::from(len)).fold(0, |bits, i| {
        let p = at + i;
        let byte = usize::try_from(p / 8).ok().and_then(|i| data.get(i));
        bits << 1 | byte.map_or(0, |b| u32::from(b >> (7 - p % 8) & 1))
    })
}

/// Writes the code words `data` chooses (each color's terminating and
/// make-up codes, the mode codes, the end-of-line code and fill, with pads
/// and flushes among them) and reads them back. Written, the bytes are
/// those of the bits put one at a time, a flush appends the whole bytes
/// held, and fewer than 32 bits are ever held. Read back through the
/// decode tables, each word is the one written, the position after each is
/// the bits written up to its end, and no bit past the end is taken.
/// Panics on a broken promise.
pub fn code_words(data: &[u8]) {
    let words = words(data);
    let mut writer = Writer::new();
    let mut out = Vec::new();
    let mut reference = Bits::default();
    for &word in &words {
        match word {
            Word::Flush => {
                writer.flush(&mut out);
                assert_eq!(out.len(), reference.0.len() / 8, "a flush's whole bytes");
            }
            Word::Pad => {
                writer.pad(&mut out);
                reference.pad();
                assert_eq!(out.len() * 8, reference.0.len(), "a pad leaves none held");
            }
            word => {
                let (bits, len) = bits_of(word).expect("a word of bits");
                writer.put(bits, len, &mut out);
                reference.put(bits, len);
            }
        }
        assert!(out.len() * 8 <= reference.0.len(), "more written than put");
        let held = reference.0.len() - out.len() * 8;
        assert!(held < 32, "{held} bits held");
    }
    let written = reference.0.len() as u64;
    writer.pad(&mut out);
    reference.pad();
    assert_eq!(out, reference.bytes(), "the bytes written");

    let mut reader = Reader::new(&out);
    let mut at = 0u64;
    for &word in &words {
        let len = bits_of(word).map_or(0, |(_, len)| len);
        let code_len = len as u8;
        match word {
            Word::Run { white, run } => {
                let lookup = if white {
                    tables::white_run
                } else {
                    tables::black_run
                };
                let code = match run {
                    0..64 => RunCode::Terminating { run, len: code_len },
                    _ => RunCode::MakeUp { run, len: code_len },
                };
                assert_eq!(lookup(reader.peek(RUN_BITS)), code, "at bit {at}");
            }
            Word::Mode(mode) => {
                let code = ModeCode::Mode {
                    mode,
                    len: code_len,
                };
                assert_eq!(tables::mode(reader.peek(MODE_BITS)), code, "at bit {at}");
            }
            Word::EndOfLine => assert_eq!(reader.peek(len), 1, "end of line at bit {at}"),
            Word::Zeros(_) => assert_eq!(reader.peek(len), 0, "fill at bit {at}"),
            Word::Pad => {
                assert!(reader.skip_to_byte(), "a pad's zeros at bit {at}");
                at = at.next_multiple_of(8);
            }
            Word::Flush => {}
        }
        reader.consume(len);
        at += u64::from(len);
        assert_eq!(reader.bits_read(), at, "the position");
    }
    assert_eq!(at, written, "the bits written");
    assert!(!reader.past_end(), "a bit past the end taken");
}

/// Reads any bytes by widths the bytes choose and holds each read to the
/// data's bits taken one at a time. The first byte splits the rest into
/// the reads and the data; each read peeks, takes, or peeks and takes 0 to
/// 32 bits, or skips to a byte. Then the data is read on, past its end. A
/// peek gives the bits there are and zeros past the end and takes none;
/// `skip_to_byte` takes the bits to the byte's end and says whether they
/// were zeros; after each read the position is the bits taken, and past
/// the end is said once a bit past it is taken. Panics on a broken promise.
pub fn reader(data: &[u8]) {
    let (reads, input) = match data {
        [first, rest @ ..] => rest.split_at(usize::from(*first) % (rest.len() + 1)),
        [] => (data, data),
    };
    let end = input.len() as u64 * 8;
    let mut reader = Reader::new(input);
    let mut at = 0;
    for &read in reads {
        let len = u32::from(read >> 2) % 33;
        match read % 4 {
            0 => peeked(&mut reader, input, at, len),
            1 => {
                reader.consume(len);
                at += u64::from(len);
            }
            2 => {
                peeked(&mut reader, input, at, len);
                reader.consume(len);
                at += u64::from(len);
            }
            _ => {
                let skip = (8 - at % 8) % 8;
                let zeros = bits_at(input, at, skip as u32) == 0;
                assert_eq!(reader.skip_to_byte(), zeros, "a skip at {at}");
                at += skip;
            }
        }
        assert_eq!(reader.bits_read(), at, "the position");
        assert_eq!(reader.past_end(), at > end, "past the end at {at}");
    }
    // On past the end, by the reads' widths, 1 to 32.
    let widths: Vec<u32> = reads
        .iter()
        .map(|read| u32::from(read >> 2) % 32 + 1)
        .collect();
    for &len in widths.iter().chain(&[13]).cycle() {
        if at > end + 64 {
            break;
        }
        peeked(&mut reader, input, at, len);
        reader.consume(len);
        at += u64::from(len);
        assert_eq!(reader.bits_read(), at, "the position");
        assert_eq!(reader.past_end(), at > end, "past the end at {at}");
    }
}

/// Holds a peek of `len` bits at `at` to `input`'s bits there.
fn peeked(reader: &mut Reader<'_>, input: &[u8], at: u64, len: u32) {
    assert_eq!(
        reader.peek(len),
        bits_at(input, at, len),
        "{len} bits at {at}"
    );
    assert_eq!(reader.bits_read(), at, "a peek takes nothing");
}

/// Bytes of no pattern, from `seed`.
#[cfg(test)]
pub(crate) fn noise(seed: &mut u64, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{EDGES, Layout, code_words, encoder, noise, reader};
    use crate::witnesses;

    #[test]
    fn random_code_words_keep_every_promise() {
        let mut seed = 0x2545_f491_4f6c_dd1d;
        for i in 0..20_000 {
            code_words(&noise(&mut seed, i % 300));
        }
    }

    #[test]
    fn random_reads_keep_every_promise() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        for i in 0..20_000 {
            reader(&noise(&mut seed, i % 100));
        }
    }

    /// The encoder's promises, read back by hayro-ccitt: on rows of noise, on
    /// sparse rows, and on rows most of whose bytes are the row above's, as
    /// a page's are, so that vertical and pass codes come as well as
    /// horizontal ones; then on rows a block of the finder's four words wide
    /// and more that are one color, a stretch of the other in some, so that
    /// it passes blocks by without scanning them, after white and after
    /// black, in both polarities.
    #[test]
    fn random_rows_keep_every_promise() {
        let mut seed = 0x6a09_e667_f3bc_c908;
        for i in 0..20_000 {
            let mut data = noise(&mut seed, i % 500);
            let marks = noise(&mut seed, data.len());
            if let Some(&head) = data.first_chunk::<4>() {
                let stride = Layout::of(head).stride;
                for at in 4..data.len() {
                    match i % 4 {
                        0 => {}
                        1 => data[at] &= marks[at] & 0xc3,
                        _ if at >= 4 + stride && !marks[at].is_multiple_of(8) => {
                            data[at] = data[at - stride];
                        }
                        _ => {}
                    }
                }
            }
            encoder(&data, witnesses::decoded);
        }

        let wide: Vec<u8> = (0..EDGES.len() as u8)
            .filter(|&edge| EDGES[usize::from(edge)] >= 256)
            .collect();
        for i in 0..4_000 {
            let marks = noise(&mut seed, 4 + 4 * (1 + i % 8));
            // A first byte that's a multiple of 8 takes the width from the
            // edges; the flags and the bands are as they come.
            let head = [0, wide[i % wide.len()], marks[0], marks[1]];
            let Layout {
                columns, stride, ..
            } = Layout::of(head);
            let mut data = head.to_vec();
            for &[kind, high, low, run] in marks[4..].as_chunks::<4>().0 {
                let at = data.len();
                data.resize(at + stride, if kind & 1 == 0 { 0 } else { 0xff });
                // In three rows of four, the pixels from one place to
                // another are the other color.
                let from = u32::from(u16::from_be_bytes([high, low])) % columns;
                let to = (from + 1 + u32::from(run) * 3).min(columns);
                if kind & 6 != 0 {
                    for x in from..to {
                        data[at + x as usize / 8] ^= 0x80 >> (x % 8);
                    }
                }
            }
            encoder(&data, witnesses::decoded);
        }
    }
}
