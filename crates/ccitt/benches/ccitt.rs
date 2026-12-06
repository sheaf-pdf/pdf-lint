//! ccitt's encoder and decoder, each of Group 4 and Group 3, timed on
//! pages made here, so that a change to either, the code tables, the bit
//! I/O or the painter can be judged before and after it, by `cargo bench
//! -p ccitt`:
//!
//! - `encode/g4`: a page a call to `encode`, into one buffer. `blank`, a
//!   white page 2,550 by 3,300 (a letter page at 300 dpi); `text300`, text
//!   at 300 dpi on that page; `text600`, text at 600 dpi, 5,100 by 6,600;
//!   `halftone`, a clustered-dot screen of a field that darkens and
//!   lightens, 2,550 by 1,024; `alt`, every other pixel black, each row the
//!   one above; `checker`, a checkerboard of single pixels; `noise`, every
//!   pixel drawn at random, those three 2,550 by 512; and `wide`, text at
//!   300 dpi 100,000 by 256.
//! - `encode/rows`: `text300` through an `Encoder`, a row a push, then
//!   `finish`.
//! - `encode/strips`: `text300` in strips of 32 rows, as a TIFF's strips
//!   are, each its own block from an `Encoder` of its own.
//! - `encode/strips-scratch`: the same 32-row strips reusing one
//!   [`Scratch`].
//! - `encode/white-is-1`: `text300` complemented, a 1 bit white.
//! - `encode/g4-lsb`: `text300` encoded in `BitOrder::LsbFirst` (TIFF
//!   `FillOrder = 2`).
//! - `encode/g3`: each page a call to `encode` in Group 3 (ITU-T T.4) as
//!   T.4 lays out a page, each row coded alone, an end-of-line code before
//!   it and the return to control after the last row, into one buffer.
//! - `encode/g3-aligned`: `text300` and `text600` each row coded alone from
//!   a byte, with no end-of-line code: TIFF's compression 2.
//! - `encode/g3-mixed`: each page in the mixed coding, a row coded alone
//!   then three against the row above, each after an end-of-line code and
//!   its tag bit, the return to control after the last.
//! - `encode/g3-rows`: `text300` as `encode/g3` codes it, through an
//!   `Encoder`, a row a push, then `finish`.
//! - `decode/g4`: each page's coded bytes a call to `decode_into`, into one
//!   buffer kept from call to call.
//! - `decode/rows`: `text300` through a `Decoder`, each row painted into
//!   its place in the caller's image by `Row::paint`.
//! - `decode/white-is-1`: `text300` decoded to its complement, a 1 bit
//!   white.
//! - `decode/sink`: `text300` through `decode_into_with` a `Vec<Fault>`,
//!   which a clean page leaves empty.
//! - `decode/g4-lsb`: `text300` decoded from `BitOrder::LsbFirst` (TIFF
//!   `FillOrder = 2`) bytes.
//! - `decode/strips` and `decode/strips-scratch`: `text300` decoded from
//!   104 Group 4 strips of 32 rows, each strip with a fresh decoder vs reusing
//!   one [`Scratch`].
//! - `transcode/g3-to-g4/{paint-push,push-row}` and
//!   `transcode/mh-to-g4/{paint-push,push-row}`: transcoding `text300` from
//!   Group 3 1D and TIFF Compression 2 (Modified Huffman) into Group 4 via
//!   `Row::paint` + `Encoder::push` vs direct `Encoder::push_row`.
//! - `decode/g3`: each page's bytes as `encode/g3` codes them, a call to
//!   `decode_into`, into one buffer.
//! - `decode/g3-aligned`: `text300` and `text600` as `encode/g3-aligned`
//!   codes them.
//! - `decode/g3-mixed`: `text300`, `text600`, `halftone` and `noise` as
//!   `encode/g3-mixed` codes them.
//! - `decode/g3-replaced`: `decode/g3`'s `text300` with the line of every
//!   sixteenth row holding the code of a run more than the row, a line
//!   longer than its row, which is damage where damaged rows are tolerated:
//!   decoded tolerating every one (`Options::damaged_rows`), each given as
//!   the row before it.
//! - `scan/g4`: `text300`, `text600`, `halftone` and `noise` through
//!   `scan`, the rows counted and no pixel made.
//! - `scan/g3`: `decode/g3`'s `text300` and `text600` through `scan`.
//! - `hostile`: streams made to be slow, each read through `decode_into`
//!   as a page is: `zero-runs`, a megabyte of horizontal pairs of two runs
//!   of no pixels, a row that never ends; `make-up`, a megabyte of white
//!   make-up codes of 64 after a horizontal code, one run that never ends,
//!   in a row of 2³⁰ pixels; `ones`, a megabyte of one bits, a white row
//!   each, under an output cap of `text300`'s bytes, which ends it there;
//!   `zeros`, a megabyte of zero bits; and `cut`, `text300`'s coded bytes
//!   cut in half, a row's codes cut short.
//! - `baseline/fax`: `text300` and `text600` through the `fax` crate's
//!   encoder, each row given as an iterator of its pixels' colors, the form
//!   it takes. It writes Group 4 alone, each row coded against the row
//!   above, so no cell of it stands beside `encode/g3`.
//! - `baseline/hayro`: each page through hayro-ccitt, an outside decoder,
//!   not strict, its rows painted a black run at a time by a row sink of
//!   the benchmarks' own into one image filled with the background each
//!   call.
//! - `baseline/hayro-strict`: `text300` and `text600` the same way, strict.
//! - `baseline/hayro-g3`, `baseline/hayro-g3-aligned` and
//!   `baseline/hayro-g3-mixed`: the data of `decode/g3`, `decode/g3-aligned`
//!   and `decode/g3-mixed` through hayro-ccitt as `baseline/hayro` reads
//!   Group 4, not strict, page for page.
//! - `pdfium/decode`: each page and block `decode/g4`, `decode/g3`,
//!   `decode/g3-aligned` and `decode/g3-mixed` read, a call to
//!   `decode_into` under PDFium's reading (`Reading::Pdfium`), into one
//!   buffer, their rows stated as the encoder gives them back; but the
//!   wide page's, past the 65,535 columns the reading takes. So
//!   `pdfium/decode/g4/text300` stands beside `decode/g4/text300`, and so
//!   on.
//! - `pdfium/scan`: `text300` and `text600` through `scan` under the
//!   reading, in Group 4 and as `decode/g3` codes them.
//! - `pdfium/hostile`: streams made to be slow, each read under the reading
//!   through `decode_into` as a page is, each stating more rows than it
//!   comes to (the reading needs a count) but the cut, which states the
//!   page's: `zero-runs`, `ones`, `zeros` and `cut`, `hostile`'s bytes,
//!   which the reading reads as the strict one does, but that it gives a
//!   row the data's end cuts, as far as it was read; `make-up`, rows 65,535
//!   pixels wide, each a horizontal code and the white make-up codes of 64
//!   to the one that passes the width, which ends the row there, a
//!   megabyte of them; and `extension`, a megabyte of the extension's code
//!   and its three bits, which the strict reading reads no further than and
//!   this one takes, the row going on.
//!
//! Throughput is in bytes of the packed rows, so a page's cells read alike,
//! but for `hostile`'s and `pdfium/hostile`'s, which is in the bytes of
//! each stream: `ones` reads no further than the cap's rows, a byte for
//! every 8 rows, so its time is the cap's.
//!
//! The ratios worth reading, each within one run: `baseline/hayro` over
//! `decode/g4` on the same page, the decoder against the outside one,
//! above 1 on every page but `blank`, and
//! `baseline/hayro-strict` over it the same; `baseline/fax` over
//! `encode/g4` on the same page, the encoder against another; `blank` over
//! `text300` in pixels a second, a row with no change against rows of text;
//! `wide` against `text300` a pixel, a wide row against a narrow one;
//! `noise`, `alt` and `checker` against `text300` a changing element, as
//! the cost follows a row's changes, not its pixels; `scan/g4` over
//! `decode/g4` on the same page, what painting costs, under 0.8 on text;
//! `decode/rows`, `decode/white-is-1` and `decode/sink` over
//! `decode/g4/text300`, a row at a time, the other polarity and a sink,
//! each of which should cost nothing; `hostile`'s cells against
//! `decode/g4/noise` a coded byte, no stream made to be slow much slower a
//! byte than random pixels; `encode/rows` and `encode/strips` over
//! `encode/g4/text300`, the cost of a push a row, and of a new encoder and
//! a block's end every 32 rows; and `encode/white-is-1` over
//! `encode/g4/text300`, the other polarity, which should cost nothing. In
//! Group 3: `encode/g3` over `encode/g4` on the same page, each row coded
//! alone after a code against each coded as Group 4 codes it, and
//! `encode/g3-mixed` over each, one row in four coded alone and the rest as
//! Group 4 codes them; `encode/g3-aligned` over `encode/g3` on the same
//! page, rows on a byte against rows after a code; `encode/g3-rows` over
//! `encode/g3/text300`, the cost of a push a row; `baseline/hayro-g3`,
//! `-g3-aligned` and `-g3-mixed` over `decode/g3`, `-g3-aligned` and
//! `-g3-mixed` on the same page, the decoder against the outside one;
//! `decode/g3` over `decode/g4` on the same page, rows coded
//! alone between codes against rows coded as Group 4 codes them, in fewer
//! bits on all but the halftone and the noise; `decode/g3-aligned` and
//! `decode/g3-mixed` over `decode/g3` on the same page, rows on a byte with
//! no code, and rows coded against the row above, each against rows coded
//! alone between codes; `decode/g3-replaced` over `decode/g3/text300`, what
//! the damaged-row rule costs, a look after each row and, for each of the
//! 206 damaged rows of 3,300, its line read again to the code that ends it;
//! and `scan/g3` over `decode/g3` on the same page, what painting costs.
//! Under PDFium's reading: `pdfium/decode` and `pdfium/scan` over the
//! strict cells of the same page and coding, what the reading costs beside
//! the strict one on sound data, which should be little, as its rows are
//! read alike; and `pdfium/hostile`'s cells against
//! `pdfium/decode/g4/noise` a coded byte, as `hostile`'s against
//! `decode/g4/noise`.
//!
//! The ratio that says the decoder reads no slower than the outside one,
//! not strict and its rows painted, in either reading: `baseline/hayro`,
//! `-g3`, `-g3-aligned` and `-g3-mixed` over `decode/g4`, `/g3`,
//! `/g3-aligned` and `/g3-mixed` on the same page, and over the
//! `pdfium/decode` cell of the same page and
//! coding, on `text300`, `text600` and `noise` (the aligned coding's on the
//! text pages), each within one run: 1 or above on every one, the median
//! of three runs, under this profile and again with thin LTO and one
//! codegen unit (`CARGO_PROFILE_BENCH_LTO=thin` and
//! `CARGO_PROFILE_BENCH_CODEGEN_UNITS=1`). `blank` is behind in Group 4 and
//! in rows coded alone, each row a code or two, so that what a row costs
//! beside its codes is all there is.
//!
//! Before anything is timed, each page's bytes are held to the `fax`
//! crate's (but the wide page's, which is past the 32,767 pixels its
//! encoder takes) and to reading back whole through hayro-ccitt to the
//! page's rows, and, for each page made by exact arithmetic (all but the
//! halftone, whose screen is drawn with `sin` and `cos`), to the length it
//! codes to; the rows, the strips and the complement are held to the same
//! bytes. Each page's bytes are held to decoding back to the page, every
//! byte read and no fault met, by `decode_into`, by a `Decoder`'s rows
//! and, to its complement, under the other polarity; `scan` to the same
//! `Decoded`; and hayro-ccitt's rows, painted by the baseline's row sink,
//! to the page, strict and not. Each hostile stream is held to the end it
//! comes to: its rows, the bytes read, and the fault or the cap that ends
//! it. Each Group 3 block is the encoder's, and the parameters it gives
//! back, those that read the block, are held to the form's with the rows
//! counted; each is held to the length the page codes to in its coding
//! where that's recorded (as T.4 lays out a page, one-dimensional and
//! mixed, for every page but the halftone), which a slow writer written
//! apart from the encoder gives alike; to decoding back to its page, every
//! byte read and no fault met, at the end its form has, by `decode_into`
//! through a collecting sink and with none, and by `scan`; and to
//! hayro-ccitt reading it to the page, painted by that row sink, strict
//! and not, every byte read. `encode/g3-rows`' rows are held to the
//! same bytes. The damaged block, a line longer than its row, which the
//! encoder never writes, is written by that slow writer, the one the unit
//! tests hold the encoder and the decoder to (`src/reference.rs`, taken
//! here by its path with the code words), its rows coded alone a run at a
//! time by T.4's code words; it's held to what the damaged-row rule makes
//! of it: every row and every byte read, each damaged row said
//! (`FaultKind::Overrun`, then `FaultKind::Replaced`), counted, and given
//! as the row before it, the rest the page's. Under PDFium's reading, each
//! page and Group 3 block the `pdfium` cells read is held to decoding back
//! to its page, every row stated given and no fault met, by `decode_into`
//! through a collecting sink and with none and by `scan`, and to reading no
//! end-of-block pattern: the bytes read are those to the last row's last
//! code, as a `Decoder` under the strict reading finds it, then to the
//! end-of-line code after it where codes are promised, or to its byte's end
//! where rows start on one; the wide page is refused (`Refused::Pdfium`).
//! Each of its hostile streams is held to the end it comes to, its rows,
//! the bytes read and its faults. Nothing is read from disk, and the pages
//! are the same on every run.
//! The set-up holds in any profile, so `cargo bench -p ccitt -- --test`
//! runs it and each cell once, and `cargo test --benches` runs it too.

extern crate alloc;

use std::hint::black_box;

use ccitt::pdf::PDFIUM_MAX_DIMENSION;
use ccitt::{
    Align, BitOrder, Cap, Coding, Decoded, Decoder, Encoder, End, Fault, FaultKind, Limits,
    Options, Params, Polarity, Reading, Refused, Scratch, Unencodable, decode_into,
    decode_into_with, encode, scan,
};
use criterion::{Criterion, Throughput};

// The unit tests use all of it; these, the standard pages and the wide one.
#[allow(dead_code)]
#[path = "../src/pages.rs"]
mod pages;

// The code words, and the slow writer the unit tests hold the encoder and
// the decoder to, which writes the damaged block. The tests' own helpers
// in each file, and most of the writer, go unused here.
#[allow(dead_code, unused_imports)]
#[path = "../src/codes.rs"]
mod codes;
#[allow(dead_code, unused_imports)]
#[path = "../src/reference.rs"]
mod reference;

use pages::Page;

/// The rows of a strip in `encode/strips`.
const STRIP_ROWS: usize = 32;

/// The widest row the `fax` crate's encoder takes: where two positions
/// straddle 32,767 it takes the difference of two `i16`s, which overflows.
const FAX_WIDEST: u32 = 32_767;

/// The pages by the names their benchmarks carry, the standard pages in
/// the order they're made.
const STANDARD: [&str; 7] = [
    "blank", "text300", "text600", "halftone", "alt", "checker", "noise",
];

/// The pages `scan/g4` counts the rows of.
const SCANNED: [&str; 4] = ["text300", "text600", "halftone", "noise"];

/// The pages `baseline/hayro-strict` reads, and those `encode/g3-aligned`
/// codes and `decode/g3-aligned` and `scan/g3` read in Group 3.
const STRICT: [&str; 2] = ["text300", "text600"];

/// The pages `decode/g3-mixed` reads, of those `encode/g3-mixed` codes.
const MIXED: [&str; 4] = ["text300", "text600", "halftone", "noise"];

/// In `decode/g3-replaced`, one row in this many is damaged: the last of
/// each run of this many.
const DAMAGED_EVERY: usize = 16;

/// The bytes of each hostile stream but the cut: a megabyte.
const HOSTILE_BYTES: usize = 1 << 20;

/// The row `hostile/make-up`'s codes are in: wider than a megabyte of
/// make-up codes of 64 sums to, and its bytes within the default output
/// cap, so the run is read to the data's end.
const MAKE_UP_COLUMNS: u32 = 1 << 30;

/// The options the `pdfium` cells decode under: PDFium's reading, the
/// default caps.
const PDFIUM: Options = Options::DEFAULT.with_reading(Reading::Pdfium);

/// The rows `pdfium/hostile`'s streams state, but the cut's: more than any
/// of them comes to, as PDFium's reading needs a count, so that each ends
/// at the data's end or a cap.
const ANY_ROWS: u32 = u32::MAX;

/// The white make-up codes of 64 in a row of `pdfium/hostile/make-up`: the
/// fewest that pass the widest row PDFium's reading takes, which ends the
/// row at the code that passes.
const MAKE_UP_A_ROW: usize = (PDFIUM_MAX_DIMENSION / 64 + 1) as usize;

/// A page's parameters: Group 4, a 1 bit black, the end-of-block pattern
/// written.
fn params(page: &Page) -> Params {
    Params::group4(page.width, Polarity::BlackIs1)
}

/// The parameters the encoder gives back for a page: its own, its rows
/// counted.
fn written(page: &Page) -> Params {
    params(page).with_rows(page.height)
}

/// `rows`, `width` pixels each and `stride` bytes apart, coded by the
/// `fax` crate's encoder, the end-of-facsimile block after them: each row
/// given as the colors of its pixels, no more than the width (it would
/// read the bits past it), and no wider than `FAX_WIDEST`.
fn by_fax(rows: &[u8], width: u32, stride: usize) -> Vec<u8> {
    use fax::encoder::Encoder;
    use fax::{Color, VecWriter, slice_bits};
    assert!(width <= FAX_WIDEST, "{width} pixels: too wide for fax");
    // Room for an eighth of the rows' bytes: its writer counts in bits.
    let mut encoder = Encoder::new(VecWriter::with_capacity(rows.len()));
    for row in rows.chunks(stride) {
        let pixels = (slice_bits(row).take(width as usize))
            .map(|black| if black { Color::Black } else { Color::White });
        encoder.encode_line(pixels, width).unwrap();
    }
    encoder.finish().unwrap().finish()
}

/// hayro-ccitt's settings for data under `params`, strict or not: the
/// coding, the alignment and the end-of-line codes as `params` say.
fn settings(params: &Params, strict: bool) -> hayro_ccitt::DecodeSettings {
    let encoding = match params.coding {
        Coding::Group4 => hayro_ccitt::EncodingMode::Group4,
        Coding::Group3 => hayro_ccitt::EncodingMode::Group3_1D,
        Coding::Group3Mixed { .. } => hayro_ccitt::EncodingMode::Group3_2D,
    };
    hayro_ccitt::DecodeSettings {
        columns: params.columns,
        rows: params.rows.unwrap_or(0),
        end_of_block: params.end_of_block,
        end_of_line: params.end_of_line,
        rows_are_byte_aligned: params.align == Align::RowStart,
        encoding,
        strict,
    }
}

/// A block's rows as hayro-ccitt reads them, each as its changes.
struct Rows(Vec<Vec<u32>>);

impl hayro_ccitt::Decoder for Rows {
    fn push_row(&mut self, changes: &[u32]) {
        self.0.push(changes.to_vec());
    }
}

/// `data` read by hayro-ccitt, strict, under `params`: its rows as their
/// changes, and the bytes read.
fn decoded(data: &[u8], params: &Params) -> Result<(Vec<Vec<u32>>, usize), String> {
    let mut read = Rows(Vec::new());
    let mut context = hayro_ccitt::DecoderContext::new(settings(params, true));
    let used = hayro_ccitt::decode(data, &mut read, &mut context).map_err(|e| e.to_string())?;
    Ok((read.0, used))
}

/// A page's rows as their changes, found a pixel at a time.
fn changes(page: &Page) -> Vec<Vec<u32>> {
    (0..page.height as usize)
        .map(|y| {
            let mut before = false;
            let mut changes = Vec::new();
            for x in 0..page.width as usize {
                if page.get(x, y) != before {
                    changes.push(x as u32);
                    before = !before;
                }
            }
            changes
        })
        .collect()
}

/// `page` encoded and its bytes held: the `fax` crate's where it takes the
/// page's width, read back whole by hayro-ccitt to the page's rows, and as
/// long as the page is known to code to, where it's known. A page too wide
/// for `fax` is one whose length is known.
fn held(page: &Page) -> Vec<u8> {
    let name = &page.name;
    let mut out = Vec::new();
    let given = encode(&page.data, &params(page), &mut out);
    let given = given.unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(given, written(page), "{name}: the parameters given back");
    if page.width <= FAX_WIDEST {
        let theirs = by_fax(&page.data, page.width, page.stride);
        assert!(out == theirs, "{name}: fax's bytes");
    } else {
        assert!(page.coded.is_some(), "{name}: neither fax nor a length");
    }
    let (rows, read) = decoded(&out, &given).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(read, out.len(), "{name}: the bytes read");
    assert!(rows == changes(page), "{name}: the rows read back");
    if let Some(coded) = page.coded {
        assert_eq!(out.len(), coded, "{name}: its length");
    }
    out
}

/// `routine` timed as `id` in `group`, in `bytes` of packed rows, or of
/// coded data for `hostile`.
fn time<O>(c: &mut Criterion, group: &str, id: &str, bytes: usize, mut routine: impl FnMut() -> O) {
    let mut group = c.benchmark_group(group);
    group.throughput(Throughput::Bytes(bytes as u64));
    group.bench_function(id, |b| b.iter(&mut routine));
    group.finish();
}

/// The page named `name`.
fn named<'a>(pages: &'a [(&str, Page, Vec<u8>)], name: &str) -> (&'a Page, &'a [u8]) {
    let (_, page, coded) =
        (pages.iter().find(|(n, ..)| *n == name)).unwrap_or_else(|| panic!("no page {name}"));
    (page, coded)
}

/// `page` encoded through an `Encoder` a row a push, into `out`.
fn by_rows(page: &Page, params: &Params, out: &mut Vec<u8>) -> Result<Params, Unencodable> {
    out.clear();
    let mut encoder = Encoder::new(params)?;
    for row in page.data.chunks(page.stride) {
        encoder.push(black_box(row), out)?;
    }
    encoder.finish(out)
}

/// `page` encoded in strips of `STRIP_ROWS` rows, each its own block from
/// an `Encoder` of its own, one after another into `out`.
fn by_strips(page: &Page, params: &Params, out: &mut Vec<u8>) -> Result<(), Unencodable> {
    out.clear();
    for rows in page.data.chunks(STRIP_ROWS * page.stride) {
        let mut encoder = Encoder::new(params)?;
        encoder.push(black_box(rows), out)?;
        encoder.finish(out)?;
    }
    Ok(())
}

/// `page` in strips of [`STRIP_ROWS`] rows, each its own block, reusing one
/// [`Scratch`].
fn by_strips_scratch(
    page: &Page,
    params: &Params,
    ws: &mut Scratch,
    out: &mut Vec<u8>,
) -> Result<(), Unencodable> {
    out.clear();
    for rows in page.data.chunks(STRIP_ROWS * page.stride) {
        let mut encoder = ws.encoder(params)?;
        encoder.push(black_box(rows), out)?;
        encoder.finish(out)?;
    }
    Ok(())
}

/// `page`'s rows, strips and complement held to the bytes they code to:
/// the page's, `coded`, for its rows and its complement under the other
/// polarity, and the `fax` crate's for each strip's rows. Gives the
/// complement.
fn ways_held(page: &Page, coded: &[u8]) -> Vec<u8> {
    let params = params(page);
    let mut out = Vec::new();
    by_rows(page, &params, &mut out).expect("whole rows");
    assert!(out == coded, "rows: the page's bytes");

    by_strips(page, &params, &mut out).expect("whole rows");
    let strips = page.data.chunks(STRIP_ROWS * page.stride);
    let theirs: Vec<u8> = (strips.flat_map(|rows| by_fax(rows, page.width, page.stride))).collect();
    assert!(out == theirs, "strips: fax's bytes");

    let mut ws = Scratch::new();
    let mut ws_out = Vec::new();
    by_strips_scratch(page, &params, &mut ws, &mut ws_out).expect("whole rows");
    assert!(ws_out == out, "strips-scratch: differs from strips");

    let complement: Vec<u8> = page.data.iter().map(|b| !b).collect();
    let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
    out.clear();
    encode(&complement, &white_is_1, &mut out).expect("whole rows");
    assert!(out == coded, "white-is-1: the page's bytes");

    let lsb = params.with_bit_order(BitOrder::LsbFirst);
    out.clear();
    encode(&page.data, &lsb, &mut out).expect("whole rows");
    let reversed: Vec<u8> = coded.iter().map(|b| b.reverse_bits()).collect();
    assert!(out == reversed, "g4-lsb: bytewise bit-reversed bytes");
    complement
}

/// `encode/rows`, `encode/strips` and `encode/white-is-1`, on `page` and
/// its `complement`, into one buffer.
fn ways_group(c: &mut Criterion, page: &Page, coded: &[u8], complement: &[u8]) {
    let params = params(page);
    let bytes = page.data.len();
    let mut out = Vec::with_capacity(coded.len());
    time(c, "encode", "rows/text300", bytes, || {
        by_rows(page, &params, &mut out)
    });
    time(c, "encode", "strips/text300", bytes, || {
        by_strips(page, &params, &mut out)
    });
    let mut ws = Scratch::new();
    time(c, "encode", "strips-scratch/text300", bytes, || {
        by_strips_scratch(page, &params, &mut ws, &mut out)
    });
    let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
    time(c, "encode", "white-is-1/text300", bytes, || {
        out.clear();
        encode(black_box(complement), &white_is_1, &mut out)
    });
    let lsb = params.with_bit_order(BitOrder::LsbFirst);
    time(c, "encode", "g4-lsb/text300", bytes, || {
        out.clear();
        encode(black_box(&page.data), &lsb, &mut out)
    });
}

/// `encode/g4`: each page encoded a call, into one buffer.
fn g4_group(c: &mut Criterion, pages: &[(&str, Page, Vec<u8>)]) {
    for (name, page, coded) in pages {
        let params = params(page);
        let mut out = Vec::with_capacity(coded.len());
        time(c, "encode", &format!("g4/{name}"), page.data.len(), || {
            out.clear();
            encode(black_box(&page.data), &params, &mut out)
        });
    }
}

/// `coded` decoded under `params` into `out` by `decode_into`, `out`
/// cleared first.
fn into(coded: &[u8], params: &Params, out: &mut Vec<u8>) -> Decoded {
    out.clear();
    decode_into(coded, params, &Options::DEFAULT, out).expect("Group 4")
}

/// `coded` decoded under `params` by a `Decoder`, each row painted into its
/// place in `image`, which is a row's bytes for each row.
fn by_rows_painted(coded: &[u8], params: &Params, image: &mut [u8]) -> Decoded {
    let stride = params.stride();
    let mut decoder = Decoder::new(coded, params, &Options::DEFAULT).expect("Group 4");
    while let Some(row) = decoder.next_row() {
        let at = row.index() as usize * stride;
        row.paint(&mut image[at..at + stride])
            .expect("a row's bytes");
    }
    decoder.finish()
}

/// What a page's coded bytes decode to: every row, every byte read, at the
/// end-of-block pattern.
fn whole(page: &Page, coded: &[u8]) -> (u32, usize, End) {
    (page.height, coded.len(), End::EndOfBlock)
}

/// The rows, the bytes read and the end of `decoded`, for its comparison
/// with what it should be.
fn came_to(decoded: &Decoded) -> (u32, usize, End) {
    (decoded.rows, decoded.read, decoded.end)
}

/// `page`'s pixels complemented within its width, the bits past it 0: what
/// its coded bytes decode to under the other polarity.
fn complemented(page: &Page) -> Vec<u8> {
    let pad = page.stride * 8 - page.width as usize;
    let mut rows: Vec<u8> = page.data.iter().map(|b| !b).collect();
    for row in rows.chunks_mut(page.stride) {
        row[page.stride - 1] &= 0xff << pad;
    }
    rows
}

/// `page`'s coded bytes held to decoding back to the page, whole, with no
/// fault: by `decode_into`, with no sink and through a collecting one, by a
/// `Decoder`'s rows painted over an image of other bytes, and, under the
/// other polarity, to its complement; and `scan` to the same `Decoded`.
fn decode_held(page: &Page, coded: &[u8]) {
    let name = &page.name;
    let params = written(page);
    let mut out = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let decoded = decode_into_with(coded, &params, &Options::DEFAULT, &mut out, &mut faults);
    let decoded = decoded.expect("Group 4");
    assert_eq!(came_to(&decoded), whole(page, coded), "{name}: decode_into");
    assert!(decoded.is_complete(), "{name}: complete");
    assert_eq!(faults, [], "{name}: the faults");
    assert!(out == page.data, "{name}: decode_into's rows");
    let alone = into(coded, &params, &mut out);
    assert_eq!(alone, decoded, "{name}: with no sink");
    assert!(out == page.data, "{name}: decode_into's rows with no sink");

    let mut image = vec![0xa5; page.data.len()];
    let by_decoder = by_rows_painted(coded, &params, &mut image);
    assert_eq!(by_decoder, decoded, "{name}: a Decoder");
    assert!(image == page.data, "{name}: a Decoder's rows");

    let scanned = scan(coded, &params, &Options::DEFAULT);
    assert_eq!(scanned, Ok(decoded), "{name}: scan");

    let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
    let other = into(coded, &white_is_1, &mut out);
    assert_eq!(other, decoded, "{name}: white-is-1");
    assert!(out == complemented(page), "{name}: white-is-1's rows");
}

/// The baseline's row sink for hayro-ccitt: each row's black runs painted
/// by `set_bit_run` into its place in an image filled with the background
/// first, its last byte's pad bits cleared, and rows past the image's
/// height dropped.
struct PackedRowSink {
    width: u32,
    height: u32,
    stride: usize,
    black_is_1: bool,
    last_byte_mask: u8,
    rows_pushed: u32,
    data: Vec<u8>,
}

impl hayro_ccitt::Decoder for PackedRowSink {
    fn push_row(&mut self, changes: &[u32]) {
        if self.rows_pushed >= self.height {
            return;
        }
        let y = self.rows_pushed as usize;
        self.rows_pushed += 1;
        let row = &mut self.data[y * self.stride..(y + 1) * self.stride];

        // `changes` alternates white -> black at even indices and black -> white at odd indices.
        let mut idx = 0;
        while idx < changes.len() {
            let start = changes[idx].min(self.width);
            let end = changes
                .get(idx + 1)
                .copied()
                .unwrap_or(self.width)
                .min(self.width);
            if start < end {
                set_bit_run(row, start as usize, end as usize, self.black_is_1);
            }
            idx += 2;
        }
        if let Some(last) = row.last_mut() {
            *last &= self.last_byte_mask;
        }
    }
}

fn set_bit_run(row: &mut [u8], start: usize, end: usize, bit_one: bool) {
    let first_byte = start >> 3;
    let last_byte = (end - 1) >> 3;
    let start_mask = 0xFF_u8 >> (start & 7);
    let end_shift = 8 - ((end - 1) & 7) - 1;
    let end_mask = !((1_u8 << end_shift) - 1);

    if first_byte == last_byte {
        let mask = start_mask & end_mask;
        if bit_one {
            row[first_byte] |= mask;
        } else {
            row[first_byte] &= !mask;
        }
        return;
    }

    if bit_one {
        row[first_byte] |= start_mask;
        row[first_byte + 1..last_byte].fill(0xFF);
        row[last_byte] |= end_mask;
    } else {
        row[first_byte] &= !start_mask;
        row[first_byte + 1..last_byte].fill(0x00);
        row[last_byte] &= !end_mask;
    }
}

impl PackedRowSink {
    /// The sink for `page`'s image, under `params`' polarity.
    fn of(page: &Page, params: &Params) -> PackedRowSink {
        let tail_bits = (page.width & 7) as u8;
        let last_byte_mask = if tail_bits == 0 {
            0xFF_u8
        } else {
            !((1_u8 << (8 - tail_bits)) - 1)
        };
        PackedRowSink {
            width: page.width,
            height: page.height,
            stride: page.stride,
            black_is_1: params.polarity.black_is_1(),
            last_byte_mask,
            rows_pushed: 0,
            data: vec![0; page.data.len()],
        }
    }

    /// `coded` read by hayro-ccitt under `params`, strict or not, into the
    /// image, filled with the background first and each row's pad bits
    /// cleared each call: the bytes read.
    fn read(&mut self, coded: &[u8], params: &Params, strict: bool) -> usize {
        let default_byte = if self.black_is_1 { 0x00_u8 } else { 0xFF_u8 };
        self.data.fill(default_byte);
        if self.width & 7 != 0 {
            for r in 0..(self.height as usize) {
                self.data[(r + 1) * self.stride - 1] &= self.last_byte_mask;
            }
        }
        self.rows_pushed = 0;
        let mut context = hayro_ccitt::DecoderContext::new(settings(params, strict));
        hayro_ccitt::decode(coded, self, &mut context).expect("hayro-ccitt reads the page")
    }
}

/// hayro-ccitt's rows of `page`, coded as `form` names and read under
/// `params`, painted by the baseline's row sink, held to the page, strict
/// and not, every byte read.
fn baseline_held(page: &Page, coded: &[u8], params: &Params, form: &str) {
    let name = &page.name;
    let mut sink = PackedRowSink::of(page, params);
    for strict in [false, true] {
        let read = sink.read(coded, params, strict);
        assert_eq!(
            read,
            coded.len(),
            "{name}, {form}: hayro-ccitt's bytes read, strict {strict}"
        );
        assert_eq!(
            sink.rows_pushed, page.height,
            "{name}, {form}: hayro-ccitt's rows"
        );
        assert!(
            sink.data == page.data,
            "{name}, {form}: hayro-ccitt's rows, strict {strict}"
        );
    }
}

/// `decode/g4`, and `decode/rows`, `decode/white-is-1` and `decode/sink` on
/// `text300`: each page decoded a call, into one buffer.
fn decode_group(c: &mut Criterion, pages: &[(&str, Page, Vec<u8>)]) {
    for (name, page, coded) in pages {
        let params = written(page);
        let mut out = Vec::with_capacity(page.data.len());
        time(c, "decode", &format!("g4/{name}"), page.data.len(), || {
            into(black_box(coded), &params, &mut out)
        });
    }
    let (page, coded) = named(pages, "text300");
    let params = written(page);
    let bytes = page.data.len();
    let mut image = vec![0; bytes];
    time(c, "decode", "rows/text300", bytes, || {
        by_rows_painted(black_box(coded), &params, &mut image)
    });
    let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
    let mut out = Vec::with_capacity(bytes);
    time(c, "decode", "white-is-1/text300", bytes, || {
        into(black_box(coded), &white_is_1, &mut out)
    });
    let mut faults: Vec<Fault> = Vec::new();
    time(c, "decode", "sink/text300", bytes, || {
        out.clear();
        faults.clear();
        decode_into_with(
            black_box(coded),
            &params,
            &Options::DEFAULT,
            &mut out,
            &mut faults,
        )
    });
    let lsb_coded: Vec<u8> = coded.iter().map(|b| b.reverse_bits()).collect();
    let lsb_params = params.with_bit_order(BitOrder::LsbFirst);
    let mut check_faults = Vec::new();
    out.clear();
    let lsb_decoded = decode_into_with(
        &lsb_coded,
        &lsb_params,
        &Options::DEFAULT,
        &mut out,
        &mut check_faults,
    )
    .expect("g4-lsb");
    assert!(
        check_faults.is_empty()
            && lsb_decoded.is_complete()
            && lsb_decoded.read == lsb_coded.len()
            && out == page.data,
        "g4-lsb: decoded pixels differ"
    );
    time(c, "decode", "g4-lsb/text300", bytes, || {
        into(black_box(&lsb_coded), &lsb_params, &mut out)
    });

    // Multi-strip Group 4 decode: fresh decoder per strip vs reused `Scratch`.
    let strip_base = Params::group4(page.width, Polarity::BlackIs1);
    let g4_strips: Vec<(Vec<u8>, Params)> = page
        .data
        .chunks(STRIP_ROWS * page.stride)
        .map(|band| {
            let count = (band.len() / page.stride) as u32;
            let p = strip_base.with_rows(count);
            let mut buf = Vec::new();
            encode(band, &p, &mut buf).expect("strip encode");
            (buf, p)
        })
        .collect();
    let mut check_strips = Vec::with_capacity(bytes);
    for (strip, p) in &g4_strips {
        let got = decode_into(strip, p, &Options::DEFAULT, &mut check_strips).expect("strip");
        assert!(got.is_complete());
    }
    assert!(check_strips == page.data, "decode/strips: pixels differ");
    let mut ws = Scratch::new();
    check_strips.clear();
    for (strip, p) in &g4_strips {
        let got = ws
            .decode_into(strip, p, &Options::DEFAULT, &mut check_strips)
            .expect("strip ws");
        assert!(got.is_complete());
    }
    assert!(
        check_strips == page.data,
        "decode/strips-scratch: pixels differ"
    );
    time(c, "decode", "strips/text300", bytes, || {
        out.clear();
        for (strip, p) in &g4_strips {
            let _ = decode_into(black_box(strip), p, &Options::DEFAULT, &mut out).expect("strip");
        }
    });
    time(c, "decode", "strips-scratch/text300", bytes, || {
        out.clear();
        for (strip, p) in &g4_strips {
            let _ = ws
                .decode_into(black_box(strip), p, &Options::DEFAULT, &mut out)
                .expect("strip scratch");
        }
    });
}

/// Transcodes `src` into Group 4 via `Row::paint` + `Encoder::push` (baseline)
/// vs direct `Encoder::push_row`, reusing `dec_ws` and `enc_ws`.
fn transcode_group(c: &mut Criterion, text: &Page, g4_coded: &[u8], blocks: &[Group3]) {
    let g4_params = Params::group4(text.width, Polarity::BlackIs1).with_rows(text.height);
    let bytes = text.data.len();

    let sources = [
        ("g3-to-g4", Form::Codes, Options::DEFAULT),
        (
            "mh-to-g4",
            Form::Aligned,
            Options::DEFAULT.with_reading(Reading::Tiff),
        ),
    ];
    for (label, form, options) in sources {
        let block = of_form(blocks, form)
            .find(|b| b.name == "text300")
            .expect("text300 Group 3 block");
        let mut dec_ws = Scratch::new();
        let mut enc_ws = Scratch::new();
        let mut row_buf = vec![0u8; text.stride];
        let mut out = Vec::with_capacity(g4_coded.len());

        // Verify paint-push produces identical Group 4 bytes before timing.
        {
            let mut dec = dec_ws
                .decoder(&block.data, &block.params, &options)
                .expect("transcode dec");
            let mut enc = enc_ws.encoder(&g4_params).expect("transcode enc");
            while let Some(row) = dec.next_row() {
                row.paint(&mut row_buf).expect("paint");
                enc.push(&row_buf, &mut out).expect("push");
            }
            assert!(dec.finish().is_complete(), "{label}: paint-push dec");
            enc.finish(&mut out).expect("finish");
            assert!(out == g4_coded, "{label}: paint-push bytes differ");
        }

        // Verify push_row produces identical Group 4 bytes before timing.
        {
            out.clear();
            let mut dec = dec_ws
                .decoder(&block.data, &block.params, &options)
                .expect("transcode dec");
            let mut enc = enc_ws.encoder(&g4_params).expect("transcode enc");
            while let Some(row) = dec.next_row() {
                enc.push_row(&row, &mut out).expect("push_row");
            }
            assert!(dec.finish().is_complete(), "{label}: push-row dec");
            enc.finish(&mut out).expect("finish");
            assert!(out == g4_coded, "{label}: push-row bytes differ");
        }

        time(
            c,
            "transcode",
            &format!("{label}/paint-push/text300"),
            bytes,
            || {
                out.clear();
                let mut dec = dec_ws
                    .decoder(black_box(&block.data), &block.params, &options)
                    .expect("transcode dec");
                let mut enc = enc_ws.encoder(&g4_params).expect("transcode enc");
                while let Some(row) = dec.next_row() {
                    row.paint(&mut row_buf).expect("paint");
                    enc.push(&row_buf, &mut out).expect("push");
                }
                let _ = dec.finish();
                enc.finish(&mut out).expect("finish")
            },
        );
        time(
            c,
            "transcode",
            &format!("{label}/push-row/text300"),
            bytes,
            || {
                out.clear();
                let mut dec = dec_ws
                    .decoder(black_box(&block.data), &block.params, &options)
                    .expect("transcode dec");
                let mut enc = enc_ws.encoder(&g4_params).expect("transcode enc");
                while let Some(row) = dec.next_row() {
                    enc.push_row(&row, &mut out).expect("push_row");
                }
                let _ = dec.finish();
                enc.finish(&mut out).expect("finish")
            },
        );
    }
}

/// `scan/g4`: the pages `SCANNED` names, their rows counted a call; and
/// `scan/g3`, those `STRICT` names, coded as [`Form::Codes`] has it.
fn scan_group(c: &mut Criterion, pages: &[(&str, Page, Vec<u8>)], blocks: &[Group3]) {
    for name in SCANNED {
        let (page, coded) = named(pages, name);
        let params = written(page);
        time(c, "scan", &format!("g4/{name}"), page.data.len(), || {
            scan(black_box(coded), &params, &Options::DEFAULT)
        });
    }
    for block in of_form(blocks, Form::Codes).filter(|b| STRICT.contains(&b.name)) {
        let id = format!("g3/{}", block.name);
        time(c, "scan", &id, block.page.data.len(), || {
            scan(black_box(&block.data), &block.params, &Options::DEFAULT)
        });
    }
}

/// How a page is coded in Group 3 (ITU-T T.4) for the benchmarks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// Each row coded alone, an end-of-line code before it, and the return
    /// to control after the last row: T.4's one-dimensional coding as it
    /// frames a page (4.1.1 to 4.1.4).
    Codes,
    /// Each row coded alone from a byte, the zeros before it its pad, with
    /// no end-of-line code and nothing after the last row: TIFF's
    /// compression 2.
    Aligned,
    /// A row coded alone, then three coded against the row above, and
    /// again, each after an end-of-line code and the tag bit that says
    /// which; the return to control after the last row, each of its codes
    /// tagged 1: T.4's two-dimensional coding with a `k` of 4 (4.2).
    Mixed,
}

impl Form {
    /// The name its benchmarks carry.
    fn name(self) -> &'static str {
        match self {
            Form::Codes => "g3",
            Form::Aligned => "g3-aligned",
            Form::Mixed => "g3-mixed",
        }
    }

    /// The parameters `page` is coded under so: end-of-line codes and the
    /// return to control asked for where they're written, and no rows
    /// stated, as `encode/g4` codes a page.
    fn params(self, page: &Page) -> Params {
        let params = |coding| Params::new(coding, page.width, Polarity::BlackIs1);
        match self {
            Form::Codes => params(Coding::Group3).with_end_of_line(true),
            Form::Aligned => (params(Coding::Group3))
                .with_align(Align::RowStart)
                .with_end_of_block(false),
            Form::Mixed => params(Coding::Group3Mixed { k: 4 }).with_end_of_line(true),
        }
    }

    /// The parameters the encoder gives back for `page` so coded, which
    /// read it back: its own, its rows counted.
    fn written(self, page: &Page) -> Params {
        self.params(page).with_rows(page.height)
    }

    /// The length `page` codes to so, where it's recorded.
    fn recorded(self, page: &Page) -> Option<usize> {
        match self {
            Form::Codes => page.coded_g3,
            Form::Aligned => None,
            Form::Mixed => page.coded_g3_mixed,
        }
    }

    /// What its blocks decode to the end of: the return to control, or,
    /// where none is written, the rows stated.
    fn end(self) -> End {
        match self {
            Form::Codes | Form::Mixed => End::EndOfBlock,
            Form::Aligned => End::Rows,
        }
    }
}

/// A page coded in Group 3: how, the page and the name its benchmarks
/// carry, the parameters that read it, and its bytes.
struct Group3<'p> {
    form: Form,
    name: &'p str,
    page: &'p Page,
    params: Params,
    data: Vec<u8>,
}

/// `page`'s rows as the slow writer takes them, a `bool` a pixel, black
/// `true`.
fn bools(page: &Page) -> Vec<Vec<bool>> {
    (0..page.height as usize)
        .map(|y| (0..page.width as usize).map(|x| page.get(x, y)).collect())
        .collect()
}

/// `page`, named `name`, coded as `form` has it by `encode`: the
/// parameters given back held to the form's, its rows counted, and the
/// bytes to the length recorded, where there is one.
fn group3<'p>(name: &'p str, page: &'p Page, form: Form) -> Group3<'p> {
    let (page_name, form_name) = (&page.name, form.name());
    let mut data = Vec::new();
    let given = encode(&page.data, &form.params(page), &mut data);
    let given = given.unwrap_or_else(|e| panic!("{page_name}, {form_name}: {e}"));
    assert_eq!(
        given,
        form.written(page),
        "{page_name}, {form_name}: the parameters given back"
    );
    if let Some(recorded) = form.recorded(page) {
        assert_eq!(data.len(), recorded, "{page_name}, {form_name}: its length");
    }
    Group3 {
        form,
        name,
        page,
        params: given,
        data,
    }
}

/// Whether row `y` of `decode/g3-replaced`'s block is damaged.
fn damaged_at(y: usize) -> bool {
    y % DAMAGED_EVERY == DAMAGED_EVERY - 1
}

/// `page`, named `name`, whose rows are `rows`, coded as [`Form::Codes`]
/// has it, but for each damaged row ([`damaged_at`]), whose line holds the
/// code of a run more after the row's own, white 2's: a line longer than
/// its row, so damage under the damaged-row rule.
fn damaged<'p>(name: &'p str, page: &'p Page, rows: &[&[bool]]) -> Group3<'p> {
    let end_of_line =
        |bits: &mut Vec<bool>| bits.extend(codes::END_OF_LINE.iter().map(|&digit| digit == b'1'));
    let mut bits = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        end_of_line(&mut bits);
        reference::one_dimensional(row, &mut bits);
        if damaged_at(y) {
            reference::run(2, true, &mut bits);
        }
    }
    for _ in 0..6 {
        end_of_line(&mut bits);
    }
    Group3 {
        form: Form::Codes,
        name,
        page,
        params: Form::Codes.written(page),
        data: reference::bytes(&bits),
    }
}

/// What a Group 3 block decodes to: every row, every byte read, at the end
/// its form has.
fn whole3(block: &Group3) -> (u32, usize, End) {
    (block.page.height, block.data.len(), block.form.end())
}

/// A Group 3 block held to decoding back to its page, whole, with no
/// fault: by `decode_into`, through a collecting sink and with none; `scan`
/// to the same `Decoded`; and hayro-ccitt's rows, painted by the baseline's
/// row sink, to the page, strict and not, every byte read.
fn group3_held(block: &Group3) {
    let (page, params, data) = (block.page, &block.params, &block.data[..]);
    let (name, form) = (&page.name, block.form.name());
    let mut out = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let decoded = decode_into_with(data, params, &Options::DEFAULT, &mut out, &mut faults);
    let decoded = decoded.expect("Group 3");
    assert_eq!(came_to(&decoded), whole3(block), "{name}, {form}");
    assert!(decoded.is_complete(), "{name}, {form}: complete");
    assert_eq!(faults, [], "{name}, {form}: the faults");
    assert!(out == page.data, "{name}, {form}: the rows");
    out.clear();
    let alone = decode_into(data, params, &Options::DEFAULT, &mut out);
    assert_eq!(alone, Ok(decoded), "{name}, {form}: with no sink");
    assert!(out == page.data, "{name}, {form}: the rows with no sink");
    let scanned = scan(data, params, &Options::DEFAULT);
    assert_eq!(scanned, Ok(decoded), "{name}, {form}: scan");
    baseline_held(page, data, params, form);
}

/// The options `decode/g3-replaced` decodes under: every damaged row
/// tolerated.
const TOLERANT: Options = Options::DEFAULT.with_damaged_rows(u32::MAX);

/// The damaged block held to what the damaged-row rule makes of it, by
/// `decode_into` through a collecting sink and with none, and by `scan`:
/// every row, every byte read, at the return to control; each damaged row
/// said (`Overrun` after its last code) and replaced, given as the row
/// before it, and counted; every other row the page's.
fn replaced_held(block: &Group3) {
    let (page, params, data) = (block.page, &block.params, &block.data[..]);
    let name = &page.name;
    let damaged: Vec<u32> = (0..page.height)
        .filter(|&y| damaged_at(y as usize))
        .collect();
    let mut want = page.data.clone();
    for &y in &damaged {
        let (y, stride) = (y as usize, page.stride);
        want.copy_within((y - 1) * stride..y * stride, y * stride);
    }
    let mut out = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let decoded = decode_into_with(data, params, &TOLERANT, &mut out, &mut faults);
    let decoded = decoded.expect("Group 3");
    assert_eq!(came_to(&decoded), whole3(block), "{name}, replaced");
    assert_eq!(decoded.replaced as usize, damaged.len(), "{name}: replaced");
    let said: Vec<(FaultKind, u32)> = faults.iter().map(|f| (f.kind, f.row)).collect();
    let each = |&y: &u32| [(FaultKind::Overrun, y), (FaultKind::Replaced, y)];
    let want_said: Vec<(FaultKind, u32)> = damaged.iter().flat_map(each).collect();
    assert_eq!(said, want_said, "{name}, replaced: the faults");
    assert!(out == want, "{name}, replaced: the rows");
    out.clear();
    let alone = decode_into(data, params, &TOLERANT, &mut out);
    assert_eq!(alone, Ok(decoded), "{name}, replaced: with no sink");
    assert!(out == want, "{name}, replaced: the rows with no sink");
    let scanned = scan(data, params, &TOLERANT);
    assert_eq!(scanned, Ok(decoded), "{name}, replaced: scan");
}

/// The Group 3 blocks: each page coded as [`Form::Codes`] and as
/// [`Form::Mixed`] have it, and the pages `STRICT` names as
/// [`Form::Aligned`] has it, every length recorded held; and `text300`'s
/// damaged block.
fn group3_blocks<'p>(pages: &'p [(&'p str, Page, Vec<u8>)]) -> (Vec<Group3<'p>>, Group3<'p>) {
    let mut blocks = Vec::new();
    let mut replaced = None;
    for (name, page, _) in pages {
        blocks.push(group3(name, page, Form::Codes));
        if STRICT.contains(name) {
            blocks.push(group3(name, page, Form::Aligned));
        }
        blocks.push(group3(name, page, Form::Mixed));
        if *name == "text300" {
            let rows = bools(page);
            let rows: Vec<&[bool]> = rows.iter().map(Vec::as_slice).collect();
            replaced = Some(damaged(name, page, &rows));
        }
    }
    let known = (blocks.iter()).filter(|block| block.form.recorded(block.page).is_some());
    assert_eq!(
        known.count(),
        14,
        "the Group 3 blocks whose lengths are known"
    );
    (blocks, replaced.expect("text300"))
}

/// The Group 3 blocks of `form`, in the pages' order.
fn of_form<'b>(blocks: &'b [Group3<'b>], form: Form) -> impl Iterator<Item = &'b Group3<'b>> {
    blocks.iter().filter(move |block| block.form == form)
}

/// The Group 3 blocks of `form` the decode cells read, in the pages'
/// order: of the mixed coding's, those of the pages `MIXED` names.
fn read_of_form<'b>(blocks: &'b [Group3<'b>], form: Form) -> impl Iterator<Item = &'b Group3<'b>> {
    of_form(blocks, form).filter(move |block| form != Form::Mixed || MIXED.contains(&block.name))
}

/// The Group 3 block of `form` of the page named `name`.
fn named3<'b>(blocks: &'b [Group3<'b>], form: Form, name: &str) -> &'b Group3<'b> {
    (of_form(blocks, form).find(|block| block.name == name))
        .unwrap_or_else(|| panic!("no {} block of {name}", form.name()))
}

/// `text300` coded as [`Form::Codes`] has it through an `Encoder`, a row a
/// push, held to `encode`'s bytes and the parameters it gave back.
fn g3_rows_held(blocks: &[Group3]) {
    let block = named3(blocks, Form::Codes, "text300");
    let mut out = Vec::new();
    let given = by_rows(block.page, &Form::Codes.params(block.page), &mut out);
    assert_eq!(
        given,
        Ok(block.params),
        "g3-rows: the parameters given back"
    );
    assert!(out == block.data, "g3-rows: the page's bytes");
}

/// `encode/g3`, `encode/g3-aligned` and `encode/g3-mixed`: each page coded
/// a call as its form has it, into one buffer; and `encode/g3-rows`,
/// `text300` coded as [`Form::Codes`] has it through an `Encoder`, a row a
/// push.
fn g3_group(c: &mut Criterion, blocks: &[Group3]) {
    for form in [Form::Codes, Form::Aligned, Form::Mixed] {
        for block in of_form(blocks, form) {
            let (page, params) = (block.page, form.params(block.page));
            let mut out = Vec::with_capacity(block.data.len());
            let id = format!("{}/{}", form.name(), block.name);
            time(c, "encode", &id, page.data.len(), || {
                out.clear();
                encode(black_box(&page.data), &params, &mut out)
            });
        }
    }
    let block = named3(blocks, Form::Codes, "text300");
    let (page, params) = (block.page, Form::Codes.params(block.page));
    let mut out = Vec::with_capacity(block.data.len());
    time(c, "encode", "g3-rows/text300", page.data.len(), || {
        by_rows(page, &params, &mut out)
    });
}

/// `decode/g3`, `decode/g3-aligned` and `decode/g3-mixed`: each Group 3
/// block decoded a call, into one buffer; and `decode/g3-replaced`, the
/// damaged block, every damaged row tolerated.
fn group3_group(c: &mut Criterion, blocks: &[Group3], replaced: &Group3) {
    for form in [Form::Codes, Form::Aligned, Form::Mixed] {
        for block in read_of_form(blocks, form) {
            let bytes = block.page.data.len();
            let mut out = Vec::with_capacity(bytes);
            let id = format!("{}/{}", form.name(), block.name);
            time(c, "decode", &id, bytes, || {
                out.clear();
                decode_into(
                    black_box(&block.data),
                    &block.params,
                    &Options::DEFAULT,
                    &mut out,
                )
            });
        }
    }
    let bytes = replaced.page.data.len();
    let mut out = Vec::with_capacity(bytes);
    time(c, "decode", "g3-replaced/text300", bytes, || {
        out.clear();
        decode_into(
            black_box(&replaced.data),
            &replaced.params,
            &TOLERANT,
            &mut out,
        )
    });
}

/// Code words written high bit first, as the coded data holds them.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    bits: u64,
}

impl Bits {
    /// The `len` low bits of `word`, the highest first.
    fn put(&mut self, word: u32, len: u32) {
        for i in (0..len).rev() {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if word >> i & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
    }

    /// `words` written again and again for as long as they fit in `bytes`
    /// bytes, then zero bits to them: the bytes, and how many times the
    /// words were written.
    fn fill(mut self, words: &[(u32, u32)], bytes: usize) -> (Vec<u8>, u64) {
        let bits: u32 = words.iter().map(|&(_, len)| len).sum();
        let mut times = 0;
        while self.bits + u64::from(bits) <= bytes as u64 * 8 {
            for &(word, len) in words {
                self.put(word, len);
            }
            times += 1;
        }
        self.bytes.resize(bytes, 0);
        (self.bytes, times)
    }
}

/// The horizontal mode's code (T.6, Table 1).
const HORIZONTAL: (u32, u32) = (0b001, 3);
/// White's terminating code for a run of no pixels (T.6, Table 2).
const WHITE_0: (u32, u32) = (0b0011_0101, 8);
/// Black's terminating code for a run of no pixels (T.6, Table 2).
const BLACK_0: (u32, u32) = (0b00_0011_0111, 10);
/// White's make-up code for a run of 64 (T.6, Table 3).
const WHITE_64: (u32, u32) = (0b1_1011, 5);
/// The extension's code, its seven bits (T.6, Table 1).
const EXTENSION: (u32, u32) = (0b000_0001, 7);
/// The three bits after the extension's code that say which, here none
/// T.6 names.
const WHICH_EXTENSION: (u32, u32) = (0b000, 3);

/// A hostile stream: its bytes, the parameters and caps it's read under,
/// what reading it comes to, and the faults a collecting sink is given, in
/// order, each kind with how many of it come one after another.
struct Hostile {
    name: &'static str,
    data: Vec<u8>,
    params: Params,
    options: Options,
    end: (u32, usize, End),
    faults: Vec<(FaultKind, u64)>,
}

/// The data's end inside a row, in row `row` of `data`, ending the decode
/// with every byte read.
fn cut_short(row: u32, data: &[u8]) -> (u32, usize, End) {
    let truncated = Fault {
        kind: FaultKind::Truncated,
        row,
        bit: data.len() as u64 * 8,
    };
    (row, data.len(), End::Fault(truncated))
}

/// The hostile streams, at `text300`'s width but for the make-up codes',
/// with no row count stated but the cut's.
fn hostile(text: &Page, coded: &[u8]) -> Vec<Hostile> {
    let width = Params::group4(text.width, Polarity::BlackIs1);

    // At a row's start a white run of none is the row starting black, and
    // the black run of none after it cancels that, a run of no pixels where
    // none belongs: the row is at its start again. The row never ends.
    let pair = [HORIZONTAL, WHITE_0, BLACK_0];
    let (zero_runs, pairs) = Bits::default().fill(&pair, HOSTILE_BYTES);
    let zero_runs = Hostile {
        name: "zero-runs",
        end: cut_short(0, &zero_runs),
        data: zero_runs,
        params: width,
        options: Options::DEFAULT,
        faults: vec![(FaultKind::ZeroRun, pairs), (FaultKind::Truncated, 1)],
    };

    // One white run of make-up codes, summed to the data's end, never past
    // the row.
    let mut make_up = Bits::default();
    make_up.put(HORIZONTAL.0, HORIZONTAL.1);
    let (make_up, codes) = make_up.fill(&[WHITE_64], HOSTILE_BYTES);
    assert!(
        codes * 64 < u64::from(MAKE_UP_COLUMNS),
        "make-up: the run passes the row"
    );
    let make_up = Hostile {
        name: "make-up",
        end: cut_short(0, &make_up),
        data: make_up,
        params: Params::group4(MAKE_UP_COLUMNS, Polarity::BlackIs1),
        options: Options::DEFAULT,
        faults: vec![(FaultKind::Truncated, 1)],
    };

    // Each one bit a V(0) under a white row, so a white row of its own,
    // until the rows come to the cap.
    let ones = vec![0xff; HOSTILE_BYTES];
    let ones = Hostile {
        name: "ones",
        end: (
            text.height,
            (text.height as usize).div_ceil(8),
            End::Cap(Cap::Output),
        ),
        data: ones,
        params: width,
        options: Options::new(Limits::DEFAULT.with_output(text.data.len() as u64)),
        faults: vec![],
    };

    // Zeros where a row's first code begins, to the data's end.
    let zeros = vec![0; HOSTILE_BYTES];
    let zeros = Hostile {
        name: "zeros",
        end: cut_short(0, &zeros),
        data: zeros,
        params: width,
        options: Options::DEFAULT,
        faults: vec![(FaultKind::Truncated, 1)],
    };

    // The page's bytes cut in half: the rows before the cut, then its row
    // cut short. Which row that is, the decode says, and the set-up holds
    // those rows to the page's.
    let cut = coded[..coded.len() / 2].to_vec();
    let rows = scan(&cut, &written(text), &Options::DEFAULT)
        .expect("Group 4")
        .rows;
    assert!(0 < rows && rows < text.height, "cut: {rows} rows");
    let cut = Hostile {
        name: "cut",
        end: cut_short(rows, &cut),
        data: cut,
        params: written(text),
        options: Options::DEFAULT,
        faults: vec![(FaultKind::Truncated, 1)],
    };
    vec![zero_runs, make_up, ones, zeros, cut]
}

/// `faults`' kinds in order, each with how many of it come one after
/// another.
fn kinds(faults: &[Fault]) -> Vec<(FaultKind, u64)> {
    let mut kinds: Vec<(FaultKind, u64)> = Vec::new();
    for fault in faults {
        match kinds.last_mut() {
            Some((kind, count)) if *kind == fault.kind => *count += 1,
            _ => kinds.push((fault.kind, 1)),
        }
    }
    kinds
}

/// Each hostile stream held to the end it comes to, by `decode_into` with
/// no sink and with a collecting one, and to its faults; its rows, for
/// those that give any, to `text`'s first rows.
fn hostile_held(streams: &[Hostile], text: &Page) {
    for stream in streams {
        let name = stream.name;
        let mut out = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let decoded = decode_into_with(
            &stream.data,
            &stream.params,
            &stream.options,
            &mut out,
            &mut faults,
        );
        let decoded = decoded.expect("Group 4");
        assert_eq!(came_to(&decoded), stream.end, "{name}");
        assert_eq!(kinds(&faults), stream.faults, "{name}: the faults");
        let rows = decoded.rows as usize * stream.params.stride();
        if name == "ones" {
            assert_eq!(out.len(), text.data.len(), "{name}: the rows' bytes");
            assert!(out.iter().all(|&b| b == 0), "{name}: white rows");
        } else {
            assert!(out == text.data[..rows], "{name}: the rows before the end");
        }
        out.clear();
        let alone = decode_into(&stream.data, &stream.params, &stream.options, &mut out);
        assert_eq!(alone, Ok(decoded), "{name}: with no sink");
    }
}

/// `hostile`: each stream read a call by `decode_into`, into one buffer, in
/// its bytes.
fn hostile_group(c: &mut Criterion, streams: &[Hostile]) {
    for stream in streams {
        let mut out = Vec::new();
        time(c, "hostile", stream.name, stream.data.len(), || {
            out.clear();
            decode_into(
                black_box(&stream.data),
                &stream.params,
                &stream.options,
                &mut out,
            )
        });
    }
}

/// Whether PDFium's reading takes `page`'s width: every page's but the
/// wide one's, which it refuses ([`Refused::Pdfium`]).
fn pdfium_reads(page: &Page) -> bool {
    page.width <= PDFIUM_MAX_DIMENSION
}

/// What `data`, sound and coded under `params` with its rows stated, comes
/// to under PDFium's reading: every row stated, at the rows stated; the
/// bytes to the last row's last code, then to the end-of-line code after
/// it where codes are promised, or to the end of its byte where rows start
/// on one; no end-of-block pattern read. The last row's last code is where
/// a `Decoder` under the strict reading has read to once it gives that row.
fn pdfium_whole(data: &[u8], params: &Params) -> (u32, usize, End) {
    let rows = params.rows.expect("the rows stated");
    let mut decoder = Decoder::new(data, params, &Options::DEFAULT).expect("sound data");
    for _ in 0..rows {
        decoder.next_row().expect("a row stated");
    }
    let code = if params.end_of_line {
        codes::END_OF_LINE.len() as u64
    } else {
        0
    };
    let read = (decoder.bits_read() + code).div_ceil(8);
    (rows, read as usize, End::Rows)
}

/// `data`, `page` coded as `form` names under `params`, its rows stated,
/// held to decoding back to the page under PDFium's reading, whole, with
/// no fault, as [`pdfium_whole`] has it: by `decode_into`, through a
/// collecting sink and with none, and by `scan`, to the same `Decoded`.
fn pdfium_held(page: &Page, data: &[u8], params: &Params, form: &str) {
    let name = &page.name;
    let mut out = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let decoded = decode_into_with(data, params, &PDFIUM, &mut out, &mut faults);
    let decoded = decoded.expect("PDFium's reading");
    let whole = pdfium_whole(data, params);
    assert_eq!(came_to(&decoded), whole, "{name}, {form}: PDFium's reading");
    assert!(decoded.is_complete(), "{name}, {form}: complete, PDFium's");
    assert_eq!(faults, [], "{name}, {form}: the faults, PDFium's");
    assert!(out == page.data, "{name}, {form}: the rows, PDFium's");
    out.clear();
    let alone = decode_into(data, params, &PDFIUM, &mut out);
    assert_eq!(alone, Ok(decoded), "{name}, {form}: with no sink, PDFium's");
    assert!(
        out == page.data,
        "{name}, {form}: the rows with no sink, PDFium's"
    );
    let scanned = scan(data, params, &PDFIUM);
    assert_eq!(scanned, Ok(decoded), "{name}, {form}: scan, PDFium's");
}

/// The pages, and the Group 3 blocks, held to decoding back to their
/// pages under PDFium's reading ([`pdfium_held`]), each whose width it
/// takes; the wide page refused.
fn pdfium_pages_held(pages: &[(&str, Page, Vec<u8>)], blocks: &[Group3]) {
    for (_, page, coded) in pages {
        let params = written(page);
        if pdfium_reads(page) {
            pdfium_held(page, coded, &params, "g4");
        } else {
            let refused = scan(coded, &params, &PDFIUM);
            assert_eq!(refused, Err(Refused::Pdfium), "{}: PDFium's", page.name);
        }
    }
    for block in blocks.iter().filter(|block| pdfium_reads(block.page)) {
        pdfium_held(block.page, &block.data, &block.params, block.form.name());
    }
}

/// The hostile streams as PDFium's reading reads them, each stating
/// `ANY_ROWS` but the cut, which states the page's: `zero-runs`, `ones`,
/// `zeros` and `cut` with `strict`'s bytes, which the reading reads as the
/// strict reading does, but that it gives a row the data's end cuts, as
/// far as it was read; `make-up`, rows the widest the reading takes, each
/// a horizontal code and the make-up codes of 64 that come to the one that
/// passes the width, where it ends the row; and `extension`, a megabyte of
/// the extension's code and its three bits, which the strict reading reads
/// no further than the first of and this one takes, the row going on, until
/// the data's end cuts the next code.
fn pdfium_hostile(text: &Page, strict: &[Hostile]) -> Vec<Hostile> {
    let of = |name: &str| (strict.iter().find(|stream| stream.name == name)).expect(name);
    let width = Params::group4(text.width, Polarity::BlackIs1).with_rows(ANY_ROWS);

    // The pairs, then zeros too few for the twelve bits seven zeros take
    // where a mode code is: the row ends at the data's end, given.
    let zero_runs = of("zero-runs");
    let zero_runs = Hostile {
        name: "zero-runs",
        data: zero_runs.data.clone(),
        params: width,
        options: PDFIUM,
        end: (1, zero_runs.data.len(), End::Data),
        faults: vec![(FaultKind::Truncated, 1), (FaultKind::MissingRows, 1)],
    };

    // Each row's make-up codes passing the width at the last; the zeros
    // after the last whole row are taken by the look for an end-of-line
    // code before the next.
    let mut row = vec![HORIZONTAL];
    row.extend([WHITE_64; MAKE_UP_A_ROW]);
    let (make_up, rows) = Bits::default().fill(&row, HOSTILE_BYTES);
    let rows = u32::try_from(rows).expect("rows");
    let make_up = Hostile {
        name: "make-up",
        end: (rows, make_up.len(), End::Data),
        data: make_up,
        params: Params::group4(PDFIUM_MAX_DIMENSION, Polarity::BlackIs1).with_rows(ANY_ROWS),
        options: PDFIUM,
        faults: vec![
            (FaultKind::Overrun, u64::from(rows)),
            (FaultKind::MissingRows, 1),
        ],
    };

    let ones = of("ones");
    let ones = Hostile {
        name: "ones",
        data: ones.data.clone(),
        params: width,
        options: ones.options.with_reading(Reading::Pdfium),
        end: ones.end,
        faults: vec![],
    };

    let zeros = of("zeros");
    let zeros = Hostile {
        name: "zeros",
        data: zeros.data.clone(),
        params: width,
        options: PDFIUM,
        end: (0, zeros.data.len(), End::Data),
        faults: vec![(FaultKind::MissingRows, 1)],
    };

    // The rows before the cut, as the strict reading gives them, and the
    // row it falls in.
    let cut = of("cut");
    let cut = Hostile {
        name: "cut",
        data: cut.data.clone(),
        params: cut.params,
        options: PDFIUM,
        end: (cut.end.0 + 1, cut.data.len(), End::Data),
        faults: vec![(FaultKind::Truncated, 1), (FaultKind::MissingRows, 1)],
    };

    // The extension's code and its three bits, again and again in one
    // row, then zeros too few for the twelve bits seven zeros take.
    let (extension, codes) = Bits::default().fill(&[EXTENSION, WHICH_EXTENSION], HOSTILE_BYTES);
    let extension = Hostile {
        name: "extension",
        end: (1, extension.len(), End::Data),
        data: extension,
        params: width,
        options: PDFIUM,
        faults: vec![
            (FaultKind::Extension, codes),
            (FaultKind::Truncated, 1),
            (FaultKind::MissingRows, 1),
        ],
    };
    vec![zero_runs, make_up, ones, zeros, cut, extension]
}

/// Each of [`pdfium_hostile`]'s streams held to the end it comes to under
/// PDFium's reading, by `decode_into` with no sink and with a collecting
/// one, and to its faults; its rows white, but the cut's, whose rows
/// before its last, the row the cut falls in, are `text`'s first rows.
fn pdfium_hostile_held(streams: &[Hostile], text: &Page) {
    for stream in streams {
        let name = stream.name;
        let mut out = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let decoded = decode_into_with(
            &stream.data,
            &stream.params,
            &stream.options,
            &mut out,
            &mut faults,
        );
        let decoded = decoded.expect("PDFium's reading");
        assert_eq!(came_to(&decoded), stream.end, "{name}, PDFium's");
        assert_eq!(
            kinds(&faults),
            stream.faults,
            "{name}: the faults, PDFium's"
        );
        let stride = stream.params.stride();
        let rows = decoded.rows as usize * stride;
        assert_eq!(out.len(), rows, "{name}: the rows' bytes, PDFium's");
        if name == "cut" {
            let before = rows - stride;
            assert!(
                out[..before] == text.data[..before],
                "cut: the rows before it"
            );
        } else {
            assert!(out.iter().all(|&b| b == 0), "{name}: white rows, PDFium's");
        }
        out.clear();
        let alone = decode_into(&stream.data, &stream.params, &stream.options, &mut out);
        assert_eq!(alone, Ok(decoded), "{name}: with no sink, PDFium's");
    }
}

/// `pdfium/decode`: each page and Group 3 block `decode/g4`, `decode/g3`,
/// `decode/g3-aligned` and `decode/g3-mixed` read, but the wide page's,
/// decoded a call under PDFium's reading, into one buffer; `pdfium/scan`,
/// the pages `STRICT` names through `scan` under it, in Group 4 and coded
/// as [`Form::Codes`] has it; and `pdfium/hostile`, each of its hostile
/// streams read a call by `decode_into`, into one buffer, in its bytes.
fn pdfium_group(
    c: &mut Criterion,
    pages: &[(&str, Page, Vec<u8>)],
    blocks: &[Group3],
    streams: &[Hostile],
) {
    for (name, page, coded) in pages.iter().filter(|(_, page, _)| pdfium_reads(page)) {
        let params = written(page);
        let mut out = Vec::with_capacity(page.data.len());
        let id = format!("decode/g4/{name}");
        time(c, "pdfium", &id, page.data.len(), || {
            out.clear();
            decode_into(black_box(coded), &params, &PDFIUM, &mut out).expect("Group 4")
        });
    }
    for form in [Form::Codes, Form::Aligned, Form::Mixed] {
        for block in read_of_form(blocks, form).filter(|block| pdfium_reads(block.page)) {
            let bytes = block.page.data.len();
            let mut out = Vec::with_capacity(bytes);
            let id = format!("decode/{}/{}", form.name(), block.name);
            time(c, "pdfium", &id, bytes, || {
                out.clear();
                decode_into(black_box(&block.data), &block.params, &PDFIUM, &mut out)
            });
        }
    }
    for name in STRICT {
        let (page, coded) = named(pages, name);
        let params = written(page);
        time(
            c,
            "pdfium",
            &format!("scan/g4/{name}"),
            page.data.len(),
            || scan(black_box(coded), &params, &PDFIUM),
        );
    }
    for block in of_form(blocks, Form::Codes).filter(|b| STRICT.contains(&b.name)) {
        let id = format!("scan/g3/{}", block.name);
        time(c, "pdfium", &id, block.page.data.len(), || {
            scan(black_box(&block.data), &block.params, &PDFIUM)
        });
    }
    for stream in streams {
        let mut out = Vec::new();
        let id = format!("hostile/{}", stream.name);
        time(c, "pdfium", &id, stream.data.len(), || {
            out.clear();
            decode_into(
                black_box(&stream.data),
                &stream.params,
                &stream.options,
                &mut out,
            )
        });
    }
}

/// `baseline/fax`: the text pages through the `fax` crate's encoder, whose
/// bytes the set-up held the encoder's to; `baseline/hayro`, each page
/// through hayro-ccitt, not strict, into the baseline's row sink, and
/// `baseline/hayro-strict`, the text pages the same, strict; and
/// `baseline/hayro-g3`, `baseline/hayro-g3-aligned` and
/// `baseline/hayro-g3-mixed`, each Group 3 block through hayro-ccitt the
/// same way, not strict.
fn baseline_group(c: &mut Criterion, pages: &[(&str, Page, Vec<u8>)], blocks: &[Group3]) {
    for name in ["text300", "text600"] {
        let (page, _) = named(pages, name);
        time(
            c,
            "baseline",
            &format!("fax/{name}"),
            page.data.len(),
            || by_fax(black_box(&page.data), page.width, page.stride),
        );
    }
    for (name, page, coded) in pages {
        let params = written(page);
        let mut sink = PackedRowSink::of(page, &params);
        time(
            c,
            "baseline",
            &format!("hayro/{name}"),
            page.data.len(),
            || sink.read(black_box(coded), &params, false),
        );
    }
    for name in STRICT {
        let (page, coded) = named(pages, name);
        let params = written(page);
        let mut sink = PackedRowSink::of(page, &params);
        time(
            c,
            "baseline",
            &format!("hayro-strict/{name}"),
            page.data.len(),
            || sink.read(black_box(coded), &params, true),
        );
    }
    for form in [Form::Codes, Form::Aligned, Form::Mixed] {
        for block in read_of_form(blocks, form) {
            let mut sink = PackedRowSink::of(block.page, &block.params);
            let id = format!("hayro-{}/{}", form.name(), block.name);
            time(c, "baseline", &id, block.page.data.len(), || {
                sink.read(black_box(&block.data), &block.params, false)
            });
        }
    }
}

/// The pages made and held, then the groups, as one benchmark binary: what
/// `criterion_group!` and `criterion_main!` would write, without the public
/// function the first makes.
fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    let standard = (STANDARD.into_iter().zip(pages::standard()))
        .inspect(|(name, page)| assert!(page.name.starts_with(name), "{name}: {}", page.name));
    let pages: Vec<(&str, Page, Vec<u8>)> = (standard.chain([("wide", pages::wide())]))
        .map(|(name, page)| {
            let coded = held(&page);
            (name, page, coded)
        })
        .collect();
    let known = pages.iter().filter(|(_, page, _)| page.coded.is_some());
    assert_eq!(known.count(), 7, "the pages whose lengths are known");
    let (text, coded) = named(&pages, "text300");
    let complement = ways_held(text, coded);
    for (_, page, coded) in &pages {
        decode_held(page, coded);
        baseline_held(page, coded, &written(page), "g4");
    }
    let streams = hostile(text, coded);
    hostile_held(&streams, text);
    let (blocks, replaced) = group3_blocks(&pages);
    for block in &blocks {
        group3_held(block);
    }
    g3_rows_held(&blocks);
    replaced_held(&replaced);
    pdfium_pages_held(&pages, &blocks);
    let pdfium_streams = pdfium_hostile(text, &streams);
    pdfium_hostile_held(&pdfium_streams, text);

    g4_group(&mut criterion, &pages);
    ways_group(&mut criterion, text, coded, &complement);
    g3_group(&mut criterion, &blocks);
    decode_group(&mut criterion, &pages);
    transcode_group(&mut criterion, text, coded, &blocks);
    group3_group(&mut criterion, &blocks, &replaced);
    scan_group(&mut criterion, &pages, &blocks);
    hostile_group(&mut criterion, &streams);
    baseline_group(&mut criterion, &pages, &blocks);
    pdfium_group(&mut criterion, &pages, &blocks, &pdfium_streams);
    criterion.final_summary();
}
