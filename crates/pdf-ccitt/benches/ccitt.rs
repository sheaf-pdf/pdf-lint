//! pdf-ccitt's Group 4 encoder timed on pages made here, so that a change
//! to the finder of a row's changes, the row coder or the bit writer can be
//! judged before and after it, by `cargo bench -p pdf-ccitt`:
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
//! - `encode/white-is-1`: `text300` complemented, a 1 bit white.
//! - `baseline/fax`: `text300` and `text600` through the `fax` crate's
//!   encoder, each row given as an iterator of its pixels' colors, the form
//!   it takes.
//!
//! Throughput is in bytes of the packed rows, so a page's cells read alike.
//! The ratios worth reading, each within one run: `baseline/fax` over
//! `encode/g4` on the same page, the encoder against another; `blank` over
//! `text300` in pixels a second, a row with no change against rows of text;
//! `wide` against `text300` a pixel, a wide row against a narrow one;
//! `noise`, `alt` and `checker` against `text300` a changing element, as
//! the cost follows a row's changes, not its pixels; `encode/rows` and
//! `encode/strips` over `encode/g4/text300`, the cost of a push a row, and
//! of a new encoder and a block's end every 32 rows; and
//! `encode/white-is-1` over `encode/g4/text300`, the other polarity, which
//! should cost nothing.
//!
//! Before anything is timed, each page's bytes are held to the `fax`
//! crate's (but the wide page's, which is past the 32,767 pixels its
//! encoder takes) and to reading back whole through hayro-ccitt to the
//! page's rows, and, for each page made by exact arithmetic (all but the
//! halftone, whose screen is drawn with `sin` and `cos`), to the length it
//! codes to; the rows, the strips and the complement are held to the same
//! bytes. Nothing is read from disk, and the pages are the same on every
//! run. The set-up holds in any profile, so `cargo test --benches` runs
//! it too.

use std::hint::black_box;

use criterion::{Criterion, Throughput};
use pdf_ccitt::{Encoder, Params, Polarity, Unencodable, encode};

// The unit tests use all of it; these, the standard pages and the wide one.
#[allow(dead_code)]
#[path = "../src/pages.rs"]
mod pages;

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

/// A page's parameters: Group 4, a 1 bit black, the end-of-block pattern
/// written.
fn params(page: &Page) -> Params {
    Params::group4(page.width, Polarity::BlackIs1)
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

/// A block's rows as hayro-ccitt reads them, each as its changes.
struct Rows(Vec<Vec<u32>>);

impl hayro_ccitt::Decoder for Rows {
    fn push_row(&mut self, changes: &[u32]) {
        self.0.push(changes.to_vec());
    }
}

/// `data` read by hayro-ccitt, strict, as Group 4 under `params`: its rows
/// as their changes, and the bytes read.
fn decoded(data: &[u8], params: &Params) -> Result<(Vec<Vec<u32>>, usize), String> {
    let settings = hayro_ccitt::DecodeSettings {
        columns: params.columns,
        rows: params.rows.unwrap_or(0),
        end_of_block: params.end_of_block,
        end_of_line: false,
        rows_are_byte_aligned: false,
        encoding: hayro_ccitt::EncodingMode::Group4,
        strict: true,
    };
    let mut read = Rows(Vec::new());
    let mut context = hayro_ccitt::DecoderContext::new(settings);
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
    let written = encode(&page.data, &params(page), &mut out);
    let written = written.unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(written.rows, Some(page.height), "{name}: the rows");
    if page.width <= FAX_WIDEST {
        let theirs = by_fax(&page.data, page.width, page.stride);
        assert!(out == theirs, "{name}: fax's bytes");
    } else {
        assert!(page.coded.is_some(), "{name}: neither fax nor a length");
    }
    let (rows, read) = decoded(&out, &written).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(read, out.len(), "{name}: the bytes read");
    assert!(rows == changes(page), "{name}: the rows read back");
    if let Some(coded) = page.coded {
        assert_eq!(out.len(), coded, "{name}: its length");
    }
    out
}

/// `routine` timed as `id` in `group`, in `bytes` of packed rows.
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

    let complement: Vec<u8> = page.data.iter().map(|b| !b).collect();
    let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
    out.clear();
    encode(&complement, &white_is_1, &mut out).expect("whole rows");
    assert!(out == coded, "white-is-1: the page's bytes");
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
    let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
    time(c, "encode", "white-is-1/text300", bytes, || {
        out.clear();
        encode(black_box(complement), &white_is_1, &mut out)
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

/// `baseline/fax`: the text pages through the `fax` crate's encoder, whose
/// bytes the set-up held the encoder's to.
fn baseline_group(c: &mut Criterion, pages: &[(&str, Page, Vec<u8>)]) {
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

    g4_group(&mut criterion, &pages);
    ways_group(&mut criterion, text, coded, &complement);
    baseline_group(&mut criterion, &pages);
    criterion.final_summary();
}
