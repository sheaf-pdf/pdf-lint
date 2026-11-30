//! What the fuzz target checks, which the unit tests check too: the
//! encoder's promises on any rows, read back by an outside decoder and by
//! this crate's; the decoder's on any bytes under any parameters and caps,
//! and its rows beside an outside decoder's; and those the bit writer and
//! the bit reader make with the code tables, on any input. It's compiled
//! only for tests and under cargo-fuzz's `--cfg fuzzing`.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::bits::{Reader, Writer};
use crate::codes::{MODES, Mode};
use crate::decoder::ends;
use crate::encoder;
use crate::line::{self, Line};
use crate::params::{Align, Params, Polarity};
use crate::reference;
use crate::tables::{
    self, BLACK_ENCODE, END_OF_LINE, HORIZONTAL, MODE_BITS, ModeCode, PASS, RUN_BITS, RunCode,
    VERTICAL, WHITE_ENCODE,
};
use crate::{
    Decoded, Decoder, Encoder, End, Error, Fault, FaultKind, Limits, Options, Sink, Unencodable,
    decode, decode_into, decode_into_with, encode, scan, scan_with,
};

/// Each row an outside decoder reads, as its changing elements (where a
/// pixel's color isn't the one before it, white before the first; strictly
/// ascending, each below the width), and how many bytes it read; or why it
/// can't read them.
pub type Outside = Result<(Vec<Vec<u32>>, usize), String>;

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
/// row back; so does this crate's decoder, complete and with no fault, its
/// rows the page's with the bits past the width 0, which coded again are
/// the same bytes; the rows pushed in bands, padded and with a refused push
/// among them that writes nothing and changes nothing, are the same bytes
/// as the page at once, and where a count is stated they're all written by
/// the last push; the bits past the width flipped, the page coded twice,
/// and every bit complemented under the other polarity, the same bytes.
/// Panics on a broken promise.
pub fn encoder(data: &[u8], decode: impl Fn(&[u8], &Params) -> Outside) {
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

    // Read back by this crate's decoder, every byte, every row, with no
    // fault: the page, the bits past the width 0; and coded again, the
    // same bytes.
    let pad = (least * 8) as u32 - columns;
    let inside = !(((1u16 << pad) - 1) as u8);
    let mut cleared = packed.clone();
    for row in cleared.chunks_mut(least) {
        row[least - 1] &= inside;
    }
    let mut ours = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let options = Options::DEFAULT;
    let decoded = decode_into_with(&want, &written, &options, &mut ours, &mut faults)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(faults, [], "{what}: faults decoding it");
    assert!(decoded.is_complete(), "{what}: {decoded:?}");
    assert_eq!(decoded.rows, count, "{what}: the rows decoded");
    assert_eq!(decoded.read, want.len(), "{what}: the bytes decoded");
    assert_eq!(ours, cleared, "{what}: the rows decoded");
    let mut again = Vec::new();
    encode(&ours, &written, &mut again).expect("the rows it decoded");
    assert_eq!(again, want, "{what}: the rows decoded, coded again");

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

/// What [`code_words`] writes and reads back, and what [`decoder`] makes
/// coded data of: a code word, fill, or where the writer pads or flushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    /// A color's code for a run: its terminating code below 64, its
    /// make-up code from 64.
    Run { white: bool, run: u16 },
    /// A mode code.
    Mode(Mode),
    /// The end-of-line code.
    EndOfLine,
    /// An extension code: the prefix that begins one where a mode code is
    /// read (T.6, 2.4.1.3), or where a run's code is (T.4, Table 4), then
    /// the three bits that say which, 111 the entrance to uncompressed mode.
    Extension { one_dimensional: bool, which: u8 },
    /// Fill: 1 to 32 zero bits.
    Zeros(u32),
    /// Zero bits to the end of the byte, by [`Writer::pad`].
    Pad,
    /// No bits: the writer appends the whole bytes it holds.
    Flush,
}

/// The words `data` chooses, each by two bytes: which kind of word, then
/// which of its kind. A third of them are mode codes, so that rows of them
/// decode.
fn words(data: &[u8]) -> Vec<Word> {
    (data.chunks(2))
        .map(|pair| {
            let which = pair.get(1).copied().unwrap_or(0);
            match pair[0] % 12 {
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
                4..=7 => Word::Mode(MODES[usize::from(which) % MODES.len()].0),
                8 => Word::EndOfLine,
                9 => Word::Zeros(u32::from(which % 32) + 1),
                10 if which % 2 == 0 => Word::Flush,
                10 => Word::Pad,
                _ => Word::Extension {
                    one_dimensional: which & 1 == 1,
                    which: which >> 1 & 7,
                },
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
        // Six zeros and a one where a mode is read; eight zeros and a one
        // where a run is.
        Word::Extension {
            one_dimensional: false,
            which,
        } => return Some((0b1_000 | u32::from(which), 10)),
        Word::Extension {
            one_dimensional: true,
            which,
        } => return Some((0b1_000 | u32::from(which), 12)),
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
/// make-up codes, the mode codes, the end-of-line code, the extension
/// prefixes and fill, with pads and flushes among them) and reads them
/// back. Written, the bytes are those of the bits put one at a time, a
/// flush appends the whole bytes held, and fewer than 32 bits are ever
/// held. Read back through the decode tables, each word is the one
/// written, an extension's prefix one where a mode's code and a run's
/// begin none, the position after each is the bits written up to its end,
/// and no bit past the end is taken. Panics on a broken promise.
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
            Word::Extension {
                one_dimensional,
                which,
            } => {
                let window = reader.peek(MODE_BITS);
                let mode = if one_dimensional {
                    ModeCode::Zeros
                } else {
                    ModeCode::Extension
                };
                assert_eq!(tables::mode(window), mode, "an extension at bit {at}");
                if one_dimensional {
                    let window = reader.peek(RUN_BITS);
                    for run in [tables::white_run, tables::black_run] {
                        assert_eq!(run(window), RunCode::Zeros, "an extension at bit {at}");
                    }
                }
                assert_eq!(reader.peek(len) & 7, u32::from(which), "at bit {at}");
            }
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

/// A sink that wants no faults and keeps any it's given all the same, so
/// that a decoder that gives one is seen.
#[derive(Default)]
pub(crate) struct Unwanted(pub(crate) Vec<Fault>);

impl Sink for Unwanted {
    fn fault(&mut self, fault: Fault) {
        self.0.push(fault);
    }

    fn wants(&self) -> bool {
        false
    }
}

/// What every call made of a block.
#[derive(Debug)]
pub(crate) struct Read {
    pub(crate) pixels: Vec<u8>,
    pub(crate) decoded: Decoded,
    pub(crate) faults: Vec<Fault>,
}

/// The most turns the decoder's loops take ([`Decoder::steps`]) for each
/// bit it takes, and the few beside them. A turn of the row loop takes a
/// bit or more, a run's code two or more, an end-of-line code twelve, and
/// a skip of zeros 32 but at its last; a step of the cursor on the row
/// above passes two of its changes, each put there by a bit of the row
/// before, and passes one again after a vertical code. So a bit is at most
/// one turn, half a step for the change it put and half for the code that
/// steps back, and each row and each look at zeros a turn more: under 3
/// turns a bit. On the tests' inputs it's under 1.
const STEPS_A_BIT: u64 = 3;
const STEPS_BESIDE: u64 = 8;

/// Whether a line holds a row: its changes strictly ascending and below
/// the width, then the four sentinels.
pub(crate) fn holds_a_row(line: &Line, columns: u32) {
    let all = line.with_sentinels();
    let changes = &all[..line.len()];
    assert!(changes.windows(2).all(|w| w[0] < w[1]), "{changes:?}");
    assert!(changes.iter().all(|&c| c < columns), "{changes:?}");
    assert_eq!(all[line.len()..], [columns; 4]);
}

/// Whether a decoder's work was within [`STEPS_A_BIT`] turns of its loops
/// for each bit it took.
fn steps_held<S: Sink>(decoder: &Decoder<'_, S>, what: &str) {
    let (steps, taken) = (decoder.steps(), decoder.bits_taken());
    assert!(
        steps <= STEPS_A_BIT * taken + STEPS_BESIDE,
        "{what}: {steps} turns for {taken} bits"
    );
}

/// What `data` decodes to under `params` and `options`, every call held
/// to the one answer: the rows `decode_into_with` appends after a byte
/// already there, its `Decoded`, and the faults a collecting sink is
/// given. `decode_into`, and `decode_into_with` a sink that wants none
/// (given none), give the same rows and `Decoded`; `scan` and
/// `scan_with` the same `Decoded` and faults, and a sink of the first
/// fault that one; a `Decoder` by hand the same rows, each painted over
/// ones and appended, each line a row, the same bits read and `Decoded`,
/// nothing after its end, its work within a few turns for each bit it
/// took, and a sink of its own given back with the same faults; and
/// `decode` the rows, or an error that holds them, the `Decoded` and the
/// first fault. And what a caller
/// can rely on of any decode: whole rows within the cap and the count
/// stated, the bits past the width 0, no more read than the data, the
/// faults in order, rows no more than those given and bits no more than
/// the data's, and one that ended decoding the last, the end's.
pub(crate) fn every_call(data: &[u8], params: &Params, options: &Options) -> Read {
    let what = format!("{params:?} {options:?} {} bytes", data.len());
    let mut out = vec![0xa5];
    let mut faults = Vec::new();
    let decoded = decode_into_with(data, params, options, &mut out, &mut faults).unwrap();
    assert_eq!(out[0], 0xa5, "{what}: a byte already there");
    let pixels = out.split_off(1);

    let mut quiet = Vec::new();
    let got = decode_into(data, params, options, &mut quiet);
    assert_eq!(got, Ok(decoded), "{what}: decode_into");
    assert_eq!(quiet, pixels, "{what}: decode_into's rows");
    let mut unwanted = Unwanted::default();
    let mut again = Vec::new();
    let got = decode_into_with(data, params, options, &mut again, &mut unwanted);
    assert_eq!(got, Ok(decoded), "{what}: a sink that wants none");
    assert_eq!(again, pixels, "{what}: a sink that wants none");
    assert_eq!(
        unwanted.0,
        [],
        "{what}: faults given to a sink that wants none"
    );
    assert_eq!(scan(data, params, options), Ok(decoded), "{what}: scan");
    let mut scanned = Vec::new();
    let got = scan_with(data, params, options, &mut scanned);
    assert_eq!(got, Ok(decoded), "{what}: scan_with");
    assert_eq!(scanned, faults, "{what}: scan_with's faults");
    let mut first = None;
    let got = scan_with(data, params, options, &mut first);
    assert_eq!(got, Ok(decoded), "{what}: a sink of the first fault");
    assert_eq!(first, faults.first().copied(), "{what}: the first fault");

    let mut painted = Vec::new();
    let mut appended = Vec::new();
    let mut given = Vec::new();
    let mut decoder = Decoder::with_sink(data, params, options, &mut given).unwrap();
    let mut index = 0;
    let mut buffer = vec![0; params.stride().min(options.limits.output)];
    while let Some(row) = decoder.next_row() {
        assert_eq!(row.index(), index, "{what}");
        assert_eq!(row.stride(), params.stride(), "{what}");
        holds_a_row(row.line(), params.columns);
        buffer.fill(0xff);
        row.paint(&mut buffer).unwrap();
        painted.extend_from_slice(&buffer);
        row.append_to(&mut appended);
        index += 1;
    }
    assert!(decoder.next_row().is_none(), "{what}: a row after the end");
    assert_eq!(decoder.rows(), decoded.rows, "{what}");
    assert_eq!(
        decoder.bits_read().div_ceil(8),
        decoded.read as u64,
        "{what}"
    );
    steps_held(&decoder, &what);
    assert_eq!(decoder.finish(), decoded, "{what}: by hand");
    assert_eq!(given, faults, "{what}: by hand");
    assert_eq!(painted, pixels, "{what}: painted by hand");
    assert_eq!(appended, pixels, "{what}: appended by hand");
    let mut quiet = Decoder::new(data, params, options).unwrap();
    while quiet.next_row().is_some() {}
    assert_eq!(quiet.finish(), decoded, "{what}: Decoder::new");
    let mut owning = Decoder::with_sink(data, params, options, Vec::new()).unwrap();
    while owning.next_row().is_some() {}
    assert_eq!(owning.sink(), &faults, "{what}: a sink of its own");
    let back = owning.finish_with_sink();
    assert_eq!(back, (decoded, faults.clone()), "{what}: its sink back");

    match decode(data, params, options) {
        Ok(clean) => {
            assert!(decoded.is_complete() && faults.is_empty(), "{what}");
            assert_eq!(clean, pixels, "{what}: decode");
        }
        Err(Error::Unclean {
            pixels: some,
            decoded: unclean,
            fault,
        }) => {
            assert!(!decoded.is_complete() || !faults.is_empty(), "{what}");
            assert_eq!(some, pixels, "{what}: decode's rows");
            assert_eq!(unclean, decoded, "{what}: decode");
            assert_eq!(fault, faults.first().copied(), "{what}: decode's fault");
        }
        Err(Error::Refused(refused)) => panic!("{what}: {refused}"),
    }

    // What any decode holds to.
    let stride = params.stride();
    assert_eq!(pixels.len(), decoded.rows as usize * stride, "{what}");
    assert!(
        pixels.len() <= options.limits.output,
        "{what}: past the cap"
    );
    held(data, params, &decoded, &faults, &what);
    // The bits past the width in a row's last byte.
    let pad = (8 - params.columns % 8) % 8;
    for row in pixels.chunks(stride) {
        assert_eq!(
            row[stride - 1] & ((1u16 << pad) - 1) as u8,
            0,
            "{what}: pad"
        );
    }
    Read {
        pixels,
        decoded,
        faults,
    }
}

/// What a decode with no pixel made holds to: no more read than the data,
/// no more rows than stated, the faults in order, each within the rows
/// given and the data's bits, and one that ended decoding the last, the
/// end's.
fn held(data: &[u8], params: &Params, decoded: &Decoded, faults: &[Fault], what: &str) {
    assert!(decoded.read <= data.len(), "{what}: read past the data");
    if let Some(stated) = params.rows {
        assert!(decoded.rows <= stated, "{what}: more rows than stated");
    }
    let data_bits = data.len() as u64 * 8;
    for pair in faults.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!((a.row, a.bit) <= (b.row, b.bit), "{what}: {a} before {b}");
    }
    for fault in faults {
        assert!(fault.row <= decoded.rows, "{what}: {fault}");
        assert!(fault.bit <= data_bits, "{what}: {fault}");
    }
    let ending: Vec<&Fault> = faults.iter().filter(|f| ends(f.kind)).collect();
    match decoded.end {
        End::Fault(fault) => {
            assert_eq!(ending, [&fault], "{what}");
            assert_eq!(faults.last(), Some(&fault), "{what}");
            assert_eq!(fault.row, decoded.rows, "{what}");
            assert_eq!(decoded.read as u64, fault.bit.div_ceil(8), "{what}");
        }
        _ => assert!(ending.is_empty(), "{what}: {ending:?}"),
    }
    assert_eq!(
        decoded.ended(),
        matches!(decoded.end, End::EndOfBlock | End::Rows),
        "{what}"
    );
    assert!(
        !matches!(decoded.end, End::Unfinished),
        "{what}: a decode driven to its end unfinished"
    );
}

/// `data` decoded once, by `decode_into_with` a collecting sink.
fn once(data: &[u8], params: &Params, options: &Options) -> Read {
    let mut pixels = Vec::new();
    let mut faults = Vec::new();
    let decoded = decode_into_with(data, params, options, &mut pixels, &mut faults).unwrap();
    Read {
        pixels,
        decoded,
        faults,
    }
}

/// [`every_call`], and the promises that compare one decode with another:
/// the other polarity gives the complement within the width and the same
/// pad, faults and end; the rows before a fault that ended decoding are
/// what the data gives with that many rows stated; and where a decode ended
/// at the data's own end, `after` appended to the data, or put in place of
/// what follows what was read, changes no row, and nothing at all where it
/// ended at the pattern or at the rows stated with no pattern promised
/// (where it ended at the rows stated with the pattern promised and not
/// there, bytes after can be the pattern).
pub(crate) fn promises(data: &[u8], params: &Params, options: &Options, after: &[u8]) -> Read {
    let what = match data.len() {
        0..=64 => format!("{params:?} {options:?} {data:02x?}"),
        len => format!("{params:?} {options:?} {len} bytes"),
    };
    let got = every_call(data, params, options);

    // The other polarity.
    let other = params.with_polarity(match params.polarity {
        Polarity::BlackIs1 => Polarity::WhiteIs1,
        Polarity::WhiteIs1 => Polarity::BlackIs1,
    });
    let flipped = once(data, &other, options);
    assert_eq!(flipped.decoded, got.decoded, "{what}");
    assert_eq!(flipped.faults, got.faults, "{what}");
    let stride = params.stride();
    // The bits past the width in a row's last byte.
    let pad = (8 - params.columns % 8) % 8;
    let inside = !(((1u16 << pad) - 1) as u8);
    for (a, b) in got.pixels.chunks(stride).zip(flipped.pixels.chunks(stride)) {
        for (j, (x, y)) in a.iter().zip(b).enumerate() {
            let mask = if j == stride - 1 { inside } else { 0xff };
            assert_eq!(x ^ y, mask, "{what}: the other polarity");
        }
    }

    // The rows before a fault that ended decoding.
    if let End::Fault(fault) = got.decoded.end {
        let before = Params {
            rows: Some(fault.row),
            ..*params
        };
        let mut out = Vec::new();
        let _ = decode_into(data, &before, options, &mut out).unwrap();
        assert_eq!(out, got.pixels, "{what}: the rows before {fault}");
    }

    // Bytes after the data's own end, and in place of what follows it.
    if got.decoded.ended() && !after.is_empty() {
        let unmoved = match got.decoded.end {
            End::Rows => !params.end_of_block,
            _ => true,
        };
        for kept in [data.len(), got.decoded.read] {
            let more = [&data[..kept], after].concat();
            let on = once(&more, params, options);
            assert_eq!(on.pixels, got.pixels, "{what}: bytes after its end");
            if unmoved {
                assert_eq!(on.decoded, got.decoded, "{what}: bytes after its end");
                assert_eq!(on.faults, got.faults, "{what}: bytes after its end");
            }
        }
    }
    got
}

/// `data` read under `params` and `options` with no pixel made: `scan`,
/// `scan_with`, and a `Decoder` by hand whose rows aren't painted, each
/// line a row, the same faults and `Decoded`, the same with a sink that
/// wants none, the work within a few turns for each bit taken, and what a
/// decode holds to. For rows too wide to paint, under no cap on the rows
/// given.
fn scanned(data: &[u8], params: &Params, options: &Options) {
    let what = format!("{params:?} {options:?} {} bytes, unpainted", data.len());
    let mut faults = Vec::new();
    let decoded = scan_with(data, params, options, &mut faults).unwrap();
    assert_eq!(scan(data, params, options), Ok(decoded), "{what}: scan");
    let mut unwanted = Unwanted::default();
    let got = scan_with(data, params, options, &mut unwanted);
    assert_eq!(got, Ok(decoded), "{what}: a sink that wants none");
    assert_eq!(unwanted.0, [], "{what}: a sink that wants none");
    let mut given = Vec::new();
    let mut decoder = Decoder::with_sink(data, params, options, &mut given).unwrap();
    let mut index = 0;
    while let Some(row) = decoder.next_row() {
        assert_eq!(row.index(), index, "{what}");
        holds_a_row(row.line(), params.columns);
        index += 1;
    }
    steps_held(&decoder, &what);
    assert_eq!(decoder.finish(), decoded, "{what}: by hand");
    assert_eq!(given, faults, "{what}: by hand");
    held(data, params, &decoded, &faults, &what);
}

/// The bits of `data` to `bit`, the rest of that byte zeros: the data
/// cut there.
pub(crate) fn cut_at(data: &[u8], bit: u64) -> Vec<u8> {
    let bytes = bit.div_ceil(8) as usize;
    let mut cut = data[..bytes].to_vec();
    if !bit.is_multiple_of(8) {
        cut[bytes - 1] &= 0xff << (8 - bit % 8);
    }
    cut
}

/// Packed rows coded as a writer that frames them would: each row on a
/// byte where `align`, an end-of-line code before each row but the first
/// where `eols`, the end-of-block pattern after the last where `eob`
/// (after a pad, where `align`), then zeros to a byte.
pub(crate) fn framed(
    packed: &[u8],
    columns: u32,
    polarity: Polarity,
    align: bool,
    eols: bool,
    eob: bool,
) -> Vec<u8> {
    let stride = (columns as usize).div_ceil(8);
    let mut writer = Writer::new();
    let mut out = Vec::new();
    let mut reference = Line::white(columns);
    let mut coding = Line::white(columns);
    let put = |writer: &mut Writer, out: &mut Vec<u8>| {
        writer.put(END_OF_LINE.bits.into(), END_OF_LINE.len.into(), out);
    };
    for (i, row) in packed.chunks(stride).enumerate() {
        if align {
            writer.pad(&mut out);
        }
        if eols && i > 0 {
            put(&mut writer, &mut out);
        }
        line::find(row, columns, polarity, &mut coding);
        encoder::two_dimensional(&reference, &coding, columns, &mut writer, &mut out);
        core::mem::swap(&mut reference, &mut coding);
    }
    if eob {
        if align {
            writer.pad(&mut out);
        }
        put(&mut writer, &mut out);
        put(&mut writer, &mut out);
    }
    writer.pad(&mut out);
    out
}

/// `words` written one after another, as an encoder would put them: the
/// bytes, and the bits put before the last pad.
fn coded(words: &[Word]) -> (Vec<u8>, u64) {
    let mut writer = Writer::new();
    let mut out = Vec::new();
    let mut bits = 0;
    for &word in words {
        match word {
            Word::Flush => writer.flush(&mut out),
            Word::Pad => {
                writer.pad(&mut out);
                bits = out.len() as u64 * 8;
            }
            word => {
                let (code, len) = bits_of(word).expect("a word of bits");
                writer.put(code, len, &mut out);
                bits += u64::from(len);
            }
        }
    }
    writer.pad(&mut out);
    (out, bits)
}

/// The widths about a word's and a four-word block's ends, and past what
/// a row's bytes can be painted in a few: PDFium's limit and one past it,
/// 2²⁰, 2³¹ and the widest a `u32` holds.
const HUGE: [u32; 8] = [
    4_093,
    65_535,
    65_536,
    70_000,
    1 << 20,
    1 << 31,
    u32::MAX - 1,
    u32::MAX,
];

/// A row's bytes past which a decode's rows are painted under a small
/// cap, [`SMALL_OUTPUT`], and read unpainted under none: so that no input
/// makes a body allocate past a few MiB.
const WIDE: usize = 4096;
const SMALL_OUTPUT: usize = 1 << 16;

/// What the head of an input to [`decoder`] and [`differential`] draws:
/// the parameters, the caps, the coded data, and bytes to put after it.
struct Drawn {
    params: Params,
    limits: Limits,
    data: Vec<u8>,
    after: Vec<u8>,
}

impl Drawn {
    /// The first six bytes of `input` choose: the width (mostly 1 to 40,
    /// some to 300, some about a word's end, a few to `u32::MAX`), the
    /// polarity, whether the end-of-block pattern and end-of-line codes are
    /// promised, whether rows start on a byte, the row count stated or
    /// not, the caps, and what the rest is: the coded data as it comes;
    /// code words it chooses ([`words`]), written whole or cut at a bit;
    /// or rows, packed, coded by the encoder's row coder and framed as the
    /// parameters say, then whole, cut or a bit of them flipped, or with the
    /// end-of-block pattern where it isn't promised or without it where it
    /// is.
    fn of(input: &[u8]) -> Drawn {
        let mut head = [0; 6];
        let take = input.len().min(head.len());
        head[..take].copy_from_slice(&input[..take]);
        let rest = &input[take..];
        let [high, low, flags, count, caps, at] = head;
        let wide = u32::from(u16::from_be_bytes([high, low]));
        let columns = match high % 16 {
            0..=8 => 1 + wide % 40,
            9..=11 => 1 + wide % 300,
            12 | 13 => EDGES[usize::from(low) % EDGES.len()],
            14 => HUGE[usize::from(low) % HUGE.len()],
            _ => u32::MAX - u32::from(low),
        };
        let polarity = Polarity::from_black_is_1(flags & 1 == 0);
        let mut params = Params::group4(columns, polarity)
            .with_end_of_block(flags & 2 == 0)
            .with_end_of_line(flags & 4 != 0);
        if flags & 8 != 0 {
            params = params.with_align(Align::RowStart);
        }
        let stride = params.stride();
        let mut limits = match caps % 8 {
            0 => Limits::DEFAULT.with_output(stride.saturating_mul(usize::from(caps >> 3 & 7))),
            1 => Limits::DEFAULT.with_output(usize::from(caps >> 3)),
            2 => Limits::DEFAULT.with_working(8 * usize::from(caps >> 3 & 7)),
            3 => Limits::DEFAULT.with_working(1024),
            _ => Limits::DEFAULT,
        };
        if stride > WIDE {
            limits.output = limits.output.min(SMALL_OUTPUT);
        }
        let after = [at, low, count, caps][..1 + usize::from(at % 4)].to_vec();
        let (data, rows) = match flags >> 6 {
            0 => (rest.to_vec(), None),
            1 => (coded(&words(rest)).0, None),
            2 => {
                let (bytes, bits) = coded(&words(rest));
                (cut_at(&bytes, bits * u64::from(at) / 256), None)
            }
            _ => {
                let whole = rest.len() / stride * stride;
                let rows = u32::try_from(whole / stride).expect("rows a u32 counts");
                let align = params.align == Align::RowStart;
                // The pattern written as promised, or, for one in four, the
                // other way.
                let eob = params.end_of_block != (at % 4 == 3);
                let mut block = framed(
                    &rest[..whole],
                    columns,
                    polarity,
                    align,
                    params.end_of_line,
                    eob,
                );
                let bit = u64::from(at >> 2) * block.len() as u64 * 8 / 64;
                match at % 4 {
                    1 => block = cut_at(&block, bit),
                    2 if !block.is_empty() => block[(bit / 8) as usize] ^= 0x80 >> (bit % 8),
                    _ => {}
                }
                (block, Some(rows))
            }
        };
        params.rows = match flags >> 4 & 3 {
            0 => None,
            1 => Some(u32::from(count % 16)),
            2 => Some(u32::from(count)),
            _ => rows,
        };
        Drawn {
            params,
            limits,
            data,
            after,
        }
    }
}

/// What [`decoder`] held: how the decode ended and the faults it met, for
/// a stable test to see that its inputs reached each end and each kind.
pub struct Held {
    /// What the decode came to.
    pub decoded: Decoded,
    /// The faults it met, in order.
    pub faults: Vec<Fault>,
}

/// Decodes any bytes under any parameters and caps and holds the decoder
/// to its promises. The head chooses the parameters, the caps and what the
/// rest is ([`Drawn::of`]): coded bytes, code words, or framed rows.
///
/// Every call gives the same rows, faults and end; a decode never passes
/// its cap or a row count stated, gives whole rows with the bits past the
/// width 0, and reads no more than the data; its faults are in order and
/// within the rows given and the data, one that ended decoding the last;
/// a sink that wants no faults changes nothing and is given none; each
/// line the row decoder makes is strictly ascending and below the width,
/// its sentinels after; the work is within a few turns of its loops for
/// each bit taken; the other polarity is the complement within the width;
/// the rows before a fault that ended decoding are those the data gives
/// with that count stated; and bytes after a decode that met its data's
/// end change no row. Rows too wide to paint many of are painted under a
/// small cap, and read with none, unpainted. Panics on a broken promise.
pub fn decoder(data: &[u8]) -> Held {
    let Drawn {
        params,
        limits,
        data,
        after,
    } = Drawn::of(data);
    let got = promises(&data, &params, &Options::new(limits), &after);
    if params.stride() > WIDE {
        let unpainted = Options::new(limits.with_output(usize::MAX));
        scanned(&data, &params, &unpainted);
    }
    Held {
        decoded: got.decoded,
        faults: got.faults,
    }
}

/// What [`differential`] compared, for its stable test to count.
#[derive(Clone, Copy, Debug, Default)]
pub struct Compared {
    /// Both read the data and the rows were compared, row for row.
    pub rows: bool,
    /// Rows were compared, and the parameters had them start on a byte.
    pub aligned: bool,
    /// Rows were compared, two or more, each after an end-of-line code, the
    /// codes promised.
    pub end_of_line: bool,
    /// Rows were compared, and the end-of-block pattern ended them.
    pub pattern: bool,
    /// Rows were compared, a count stated.
    pub count: bool,
    /// Rows were compared, nothing promised and no count stated.
    pub plain: bool,
    /// Rows were compared, a run of no pixels among them.
    pub zero_run: bool,
    /// Rows were compared, a pass with nothing to pass among them.
    pub pass: bool,
    /// This crate's decode ended at an end-of-block pattern not promised,
    /// and its rows were the first of the outside decoder's.
    pub stray: bool,
    /// This crate's decode was clean and complete, its end the rows stated
    /// or the pattern, so the outside decoder had to read the data too.
    pub one_way: bool,
}

/// Decodes the data an input to [`decoder`] makes, as it makes it but
/// for two things the outside decoder can't be asked (a row of `u32::MAX`
/// columns, a count of no rows, which it takes for none stated), by this
/// crate's decoder under no cap on the rows given, a row at a time and
/// unpainted, and by `outside`, and compares their rows as their changes.
/// Where both read the data, this crate's ending at neither a fault that
/// ends decoding nor a cap, the rows are the same, row for row, faults
/// that don't end decoding among them; but where this crate's ended at an
/// end-of-block pattern not promised, after which `outside` reads on, its
/// rows are the first of `outside`'s. And where this crate's decode was
/// clean and complete, ending at the rows stated or at the pattern,
/// `outside` reads it too. The bytes each read aren't compared: `outside`
/// may read end-of-line codes after the rows that this crate leaves.
/// Panics on a difference.
pub fn differential(data: &[u8], outside: impl Fn(&[u8], &Params) -> Outside) -> Compared {
    let Drawn {
        mut params, data, ..
    } = Drawn::of(data);
    params.columns = params.columns.min(u32::MAX - 1);
    if params.rows == Some(0) {
        params.rows = None;
    }
    let what = format!("{params:?} {} bytes", data.len());
    let options = Options::new(Limits::DEFAULT.with_output(usize::MAX));
    let mut faults = Vec::new();
    let mut decoder = Decoder::with_sink(&data, &params, &options, &mut faults).unwrap();
    let mut ours = Vec::new();
    while let Some(row) = decoder.next_row() {
        let line = row.line();
        ours.push(line.with_sentinels()[..line.len()].to_vec());
    }
    let decoded = decoder.finish();
    let theirs = outside(&data, &params);

    let mut compared = Compared::default();
    let accepted = !matches!(decoded.end, End::Fault(_) | End::Cap(_));
    if let (true, Ok((rows, _))) = (accepted, &theirs) {
        let differ = (ours.iter().zip(rows)).position(|(a, b)| a != b);
        if let Some(row) = differ {
            panic!(
                "{what}: row {row}: ours {:?}, theirs {:?}",
                ours[row], rows[row]
            );
        }
        if decoded.end == End::EndOfBlock && !params.end_of_block {
            assert!(
                rows.len() >= ours.len(),
                "{what}: ours {} rows, theirs {}",
                ours.len(),
                rows.len()
            );
            compared.stray = true;
        } else {
            assert_eq!(rows.len(), ours.len(), "{what}: the rows");
            let has = |kind| faults.iter().any(|f: &Fault| f.kind == kind);
            compared = Compared {
                rows: true,
                aligned: params.align == Align::RowStart,
                end_of_line: params.end_of_line && ours.len() >= 2 && !has(FaultKind::NoEndOfLine),
                pattern: decoded.end == End::EndOfBlock,
                count: params.rows.is_some(),
                plain: params.align == Align::Unaligned
                    && !params.end_of_line
                    && !params.end_of_block
                    && params.rows.is_none(),
                zero_run: has(FaultKind::ZeroRun),
                pass: has(FaultKind::Pass),
                ..compared
            };
        }
    }
    let clean = faults.is_empty() && decoded.is_complete();
    if clean && (params.rows.is_some() || decoded.end == End::EndOfBlock) {
        assert!(
            theirs.is_ok(),
            "{what}: ours {decoded:?}, theirs {theirs:?}"
        );
        compared.one_way = true;
    }
    compared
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
    extern crate std;

    use std::format;
    use std::println;
    use std::vec::Vec;

    use super::{
        Compared, EDGES, Layout, code_words, decoder, differential, encoder, noise, reader,
    };
    use crate::decoder::tests::KINDS;
    use crate::{Cap, End, witnesses};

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

    /// The decoder's promises on inputs of every kind the head chooses:
    /// coded bytes as they come, code words written whole or cut, and rows
    /// framed as the parameters say, whole, cut or a bit flipped, under
    /// every width and cap. The run reaches every end but the rows' cap and
    /// an unfinished one, every kind of fault, and blocks of more than 8
    /// rows.
    #[test]
    fn random_blocks_keep_every_promise_of_the_decoder() {
        const ENDS: [&str; 6] = ["pattern", "rows", "data", "output", "working", "fault"];
        let mut seed = 0x243f_6a88_85a3_08d3;
        let mut ends = [0; ENDS.len()];
        let mut kinds = [0; KINDS.len()];
        let mut most_rows = 0;
        for i in 0..20_000 {
            let held = decoder(&noise(&mut seed, i % 300));
            let end = match held.decoded.end {
                End::EndOfBlock => 0,
                End::Rows => 1,
                End::Data => 2,
                End::Cap(Cap::Output) => 3,
                End::Cap(Cap::Working) => 4,
                End::Fault(_) => 5,
                end => panic!("{end:?}"),
            };
            ends[end] += 1;
            for fault in &held.faults {
                let kind = KINDS.iter().position(|&(kind, ..)| kind == fault.kind);
                kinds[kind.expect("a kind listed")] += 1;
            }
            most_rows = most_rows.max(held.decoded.rows);
        }
        let reached = (ENDS.iter().zip(ends))
            .map(|(end, n)| format!("{end} {n}"))
            .chain((KINDS.iter().zip(kinds)).map(|((kind, ..), n)| format!("{kind:?} {n}")));
        println!(
            "{}; {most_rows} rows at most",
            reached.collect::<Vec<_>>().join(", ")
        );
        for (end, n) in ENDS.iter().zip(ends) {
            assert!(n > 0, "{end}: never reached");
        }
        for ((kind, ..), n) in KINDS.iter().zip(kinds) {
            assert!(n > 0, "{kind:?} never met");
        }
        assert!(most_rows > 8, "{most_rows} rows at most");
    }

    /// The decoder's rows beside hayro-ccitt's, strict, on the same inputs:
    /// the rows of both compared on inputs of each framing (rows on a byte,
    /// end-of-line codes between them, the pattern read, a count stated,
    /// none of these) and on some with a run of no pixels and some with a
    /// pass with nothing to pass among them; a pattern not promised met;
    /// and hayro-ccitt made to read what this crate read clean to its end.
    #[test]
    fn random_blocks_decode_to_an_outside_decoders_rows() {
        let mut seed = 0x1319_8a2e_0370_7344;
        let mut counts = [0; 10];
        for i in 0..20_000 {
            let Compared {
                rows,
                aligned,
                end_of_line,
                pattern,
                count,
                plain,
                zero_run,
                pass,
                stray,
                one_way,
            } = differential(&noise(&mut seed, i % 300), witnesses::decoded);
            let reached = [
                rows,
                aligned,
                end_of_line,
                pattern,
                count,
                plain,
                zero_run,
                pass,
                stray,
                one_way,
            ];
            for (n, reached) in counts.iter_mut().zip(reached) {
                *n += usize::from(reached);
            }
        }
        let names = [
            "rows compared",
            "on a byte",
            "end-of-line codes",
            "the pattern",
            "a count",
            "plain",
            "a run of no pixels",
            "a pass with nothing to pass",
            "a pattern not promised",
            "one way",
        ];
        let reached = (names.iter().zip(counts)).map(|(name, n)| format!("{name} {n}"));
        println!("{}", reached.collect::<Vec<_>>().join(", "));
        for (name, n) in names.iter().zip(counts) {
            assert!(n > 0, "{name}: never");
        }
    }
}
