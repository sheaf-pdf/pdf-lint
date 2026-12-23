//! cff-font timed on fonts built here, so that a change can be judged before
//! and after it, by `cargo bench -p cff-font`:
//!
//! - `read`: a font set read and its font read, of a name-keyed font and of
//!   a CIDFont, by each reading;
//! - `glyph`: every glyph's analysis;
//! - `closure`: the closure of every glyph;
//! - `outline`: every glyph drawn into a path that counts what it's told, by
//!   each reading, and read-fonts' drawing of the same glyphs beside it;
//! - `outlines`: every glyph drawn through a handle made once;
//! - `subset`: a CIDFont of 65,535 glyphs with subroutines subset to one
//!   glyph, to a tenth of them and to all;
//! - `long-charstring`: a glyph of a charstring near the format's longest,
//!   analysed and drawn, and drawn by read-fonts beside it.
//!
//! The fonts are built by the crate's own test builder, with glyphs of
//! stem hints, a hint mask, lines, curves and calls of local and global
//! subroutines, from a fixed seed, so they're the same on every run. Each
//! glyph group's throughput is in glyphs. `CFF_FONT_BENCH_TABLES` names a
//! folder of bare CFF tables (`*.cff`), each timed in the `read`, `glyph`,
//! `outline` and `subset` groups beside the built fonts, for a local run on
//! real fonts; without it nothing is read from disk.

extern crate alloc;

use std::hint::black_box;

use cff_font::charstring::Operator;
use cff_font::{Budget, Cids, Collection, FontSet, Keying, Path, Point, Reading};
use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, BenchmarkId, Criterion, Throughput};
use fixture::charstring::{T, program};
use read_fonts::ps::cff::CffFontRef;
use read_fonts::ps::charstring::CommandSink;
use read_fonts::types::{Fixed, GlyphId};

/// The crate's test builder, which names the crate's public items alone, as
/// `crate::dict` and `crate::charstring` below give them: what the
/// benchmarks don't use of it, and its own tests' imports, which a
/// benchmark's build reads without the tests, go unused here.
#[allow(dead_code, unused_imports)]
#[path = "../src/fixture.rs"]
mod fixture;

/// The builder's `crate::dict`.
mod dict {
    pub use cff_font::dict::*;
}

/// The builder's `crate::charstring`.
mod charstring {
    pub use cff_font::charstring::*;
}

/// A plain generator: what's built only has to vary, and a seed gives the
/// same fonts each run.
fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// A number from -`most` to `most`.
fn delta(state: &mut u64, most: i32) -> i32 {
    (xorshift(state) % (2 * most as u64 + 1)) as i32 - most
}

/// The bias of a Subr INDEX of `count` subroutines (Technical Note #5176,
/// §16).
fn bias(count: usize) -> i32 {
    match count {
        0..1240 => 107,
        1240..33_900 => 1131,
        _ => 32_768,
    }
}

/// A glyph's charstring of `segments` lines, curves and calls: a width, two
/// horizontal and two vertical stem hints, a hint mask, a moveto, then each
/// segment a line, a curve, a call of one of `local` local subroutines or
/// of `global` global ones (each a line or a curve, [`subroutine`]), or
/// now and then another hint mask; and `endchar`.
fn glyph(state: &mut u64, segments: usize, local: usize, global: usize) -> Vec<u8> {
    use Operator as O;
    let mut tokens = vec![
        T::N(400 + delta(state, 200)),
        T::N(delta(state, 50)),
        T::N(40),
        T::N(500),
        T::N(40),
        T::Op(O::Hstemhm),
        T::N(50 + delta(state, 20)),
        T::N(60),
        T::N(300),
        T::N(60),
        T::Op(O::Vstemhm),
        T::Op(O::Hintmask),
        T::Raw(vec![0xA0]),
        T::N(delta(state, 100)),
        T::N(delta(state, 100)),
        T::Op(O::Rmoveto),
    ];
    for _ in 0..segments {
        match xorshift(state) % 16 {
            0..5 => {
                tokens.extend([T::N(delta(state, 300)), T::N(delta(state, 300))]);
                tokens.push(T::Op(O::Rlineto));
            }
            5..10 => {
                tokens.extend((0..6).map(|_| T::N(delta(state, 300))));
                tokens.push(T::Op(O::Rrcurveto));
            }
            10..13 if local > 0 => {
                let n = (xorshift(state) % local as u64) as i32;
                tokens.extend([T::N(n - bias(local)), T::Op(O::Callsubr)]);
            }
            13..15 if global > 0 => {
                let n = (xorshift(state) % global as u64) as i32;
                tokens.extend([T::N(n - bias(global)), T::Op(O::Callgsubr)]);
            }
            _ => tokens.extend([T::Op(O::Hintmask), T::Raw(vec![0x50])]),
        }
    }
    tokens.push(T::Op(O::Endchar));
    program(&tokens)
}

/// A subroutine: a line or a curve, and `return`.
fn subroutine(state: &mut u64) -> Vec<u8> {
    use Operator as O;
    let mut tokens = Vec::new();
    match xorshift(state) % 2 {
        0 => {
            tokens.extend([T::N(delta(state, 300)), T::N(delta(state, 300))]);
            tokens.push(T::Op(O::Rlineto));
        }
        _ => {
            tokens.extend((0..6).map(|_| T::N(delta(state, 300))));
            tokens.push(T::Op(O::Rrcurveto));
        }
    }
    tokens.push(T::Op(O::Return));
    program(&tokens)
}

/// The programs of a font of `glyphs` glyphs of `segments` segments each,
/// `local` local subroutines and `global` global ones, from `seed`: the
/// glyphs, the local subroutines and the global ones.
fn programs(
    seed: u64,
    glyphs: usize,
    segments: usize,
    local: usize,
    global: usize,
) -> [Vec<Vec<u8>>; 3] {
    let mut state = seed;
    let glyphs = (0..glyphs)
        .map(|_| glyph(&mut state, segments, local, global))
        .collect();
    let local = (0..local).map(|_| subroutine(&mut state)).collect();
    let global = (0..global).map(|_| subroutine(&mut state)).collect();
    [glyphs, local, global]
}

/// A name-keyed font of 300 glyphs, `.notdef` and SIDs 1 to 299 by a
/// charset of format 2, 24 segments a glyph, 200 local subroutines and 100
/// global ones.
fn name_keyed() -> Vec<u8> {
    let [glyphs, local, global] = programs(0x0cff_be4c_0000_0001, 300, 24, 200, 100);
    fixture::Font {
        charset: Some(fixture::charset_2(&[(1, 298)])),
        ..fixture::charstring::font(glyphs, local, global)
    }
    .build()
    .data
}

/// A CIDFont of `glyphs` glyphs, 24 segments a glyph, two Font DICTs of
/// 1,300 local subroutines each (past §16's first step) and 400 global
/// ones.
fn cid_keyed(glyphs: usize) -> Vec<u8> {
    let [glyphs, local, global] = programs(0x0cff_be4c_0000_0002, glyphs, 24, 1300, 400);
    fixture::charstring::cid_font(glyphs, local, global)
        .build()
        .data
}

/// A name-keyed font of two glyphs, the second a charstring of some 64 KB,
/// near the longest Appendix B of Technical Note #5177 allows: 9,000 curves
/// and a line, one segment after another.
fn long_charstring() -> Vec<u8> {
    use Operator as O;
    let mut state = 0x0cff_be4c_0000_0003;
    let mut tokens = vec![T::N(500), T::N(0), T::N(0), T::Op(O::Rmoveto)];
    for _ in 0..9000 {
        tokens.extend((0..6).map(|_| T::N(delta(&mut state, 100))));
        tokens.push(T::Op(O::Rrcurveto));
    }
    tokens.extend([T::N(10), T::N(10), T::Op(O::Rlineto), T::Op(O::Endchar)]);
    let long = program(&tokens);
    assert!(long.len() <= 65_535, "{}", long.len());
    fixture::charstring::font(vec![vec![14], long], Vec::new(), Vec::new())
        .build()
        .data
}

/// The fonts timed: the built ones, and the tables `CFF_FONT_BENCH_TABLES`
/// names, each by its name.
fn fonts() -> Vec<(String, Vec<u8>)> {
    let mut out = vec![
        ("name-keyed".to_string(), name_keyed()),
        ("cid-keyed".to_string(), cid_keyed(2000)),
    ];
    if let Some(folder) = std::env::var_os("CFF_FONT_BENCH_TABLES") {
        let mut tables: Vec<_> = std::fs::read_dir(folder)
            .expect("CFF_FONT_BENCH_TABLES names a folder")
            .map(|entry| entry.expect("a folder's entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "cff"))
            .collect();
        tables.sort();
        for table in tables {
            let name = table.file_stem().unwrap().to_string_lossy().into_owned();
            out.push((name, std::fs::read(&table).expect("a table")));
        }
    }
    out
}

/// What a path is told, counted.
#[derive(Default)]
struct Counted(u64);

impl Path for Counted {
    fn move_to(&mut self, to: Point) {
        self.0 += 1;
        black_box(to);
    }
    fn line_to(&mut self, to: Point) {
        self.0 += 1;
        black_box(to);
    }
    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        self.0 += 1;
        black_box((c1, c2, to));
    }
    fn close(&mut self) {
        self.0 += 1;
    }
}

impl CommandSink for Counted {
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.0 += 1;
        black_box((x, y));
    }
    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.0 += 1;
        black_box((x, y));
    }
    fn curve_to(&mut self, x1: Fixed, y1: Fixed, x2: Fixed, y2: Fixed, x: Fixed, y: Fixed) {
        self.0 += 1;
        black_box((x1, y1, x2, y2, x, y));
    }
    fn close(&mut self) {
        self.0 += 1;
    }
}

/// The two readings, by name.
const READINGS: [(&str, Reading); 2] = [("strict", Reading::Strict), ("pdfium", Reading::Pdfium)];

/// The glyph count of `data`'s first font, by the strict reading.
fn glyph_count(data: &[u8]) -> u16 {
    let mut budget = Budget::default();
    let set = FontSet::read(data, &mut budget, ()).expect("a font set");
    let font = set.font(0, &mut budget, ()).expect("a font");
    u16::try_from(font.glyph_count()).expect("a GID")
}

/// `read`: the set and its first font read, by each reading.
fn read(c: &mut Criterion, fonts: &[(String, Vec<u8>)]) {
    let mut group = c.benchmark_group("read");
    for (name, data) in fonts {
        for (reading_name, reading) in READINGS {
            let id = BenchmarkId::new(name, reading_name);
            group.bench_with_input(id, data, |b, data| {
                b.iter(|| {
                    let mut budget = Budget::default();
                    let set = FontSet::read(data, &mut budget, ()).unwrap();
                    let font = set.font_as(0, reading, &mut budget, ()).unwrap();
                    black_box(font.glyph_count());
                    font.release(&mut budget);
                });
            });
        }
    }
    group.finish();
}

/// `glyph` and `closure`: every glyph analysed, and the closure of all of
/// them.
fn analysis(c: &mut Criterion, fonts: &[(String, Vec<u8>)]) {
    let mut group = c.benchmark_group("glyph");
    for (name, data) in fonts {
        let count = glyph_count(data);
        group.throughput(Throughput::Elements(u64::from(count)));
        group.bench_with_input(BenchmarkId::from_parameter(name), data, |b, data| {
            let mut budget = Budget::default();
            let set = FontSet::read(data, &mut budget, ()).unwrap();
            let font = set.font(0, &mut budget, ()).unwrap();
            b.iter(|| {
                for gid in 0..count {
                    let mut budget = Budget::default();
                    black_box(font.glyph(gid, &mut budget, ()).ok());
                }
            });
        });
    }
    group.finish();
    let mut group = c.benchmark_group("closure");
    for (name, data) in fonts {
        let count = glyph_count(data);
        let glyphs: Vec<u16> = (0..count).collect();
        group.throughput(Throughput::Elements(u64::from(count)));
        group.bench_with_input(BenchmarkId::from_parameter(name), data, |b, data| {
            let mut budget = Budget::default();
            let set = FontSet::read(data, &mut budget, ()).unwrap();
            let font = set.font(0, &mut budget, ()).unwrap();
            b.iter(|| {
                let mut budget = Budget::default();
                let closure = font.closure(&glyphs, &mut budget, ()).unwrap();
                black_box(closure.held());
                closure.release(&mut budget);
            });
        });
    }
    group.finish();
}

/// The first `count` glyphs of `font` drawn by read-fonts into `path`.
fn read_fonts_draws(font: &CffFontRef<'_>, count: u16, path: &mut Counted) {
    for gid in 0..count {
        let glyph = GlyphId::new(u32::from(gid));
        let Some(Ok(subfont)) = font.subfont_index(glyph).map(|fd| font.subfont(fd, &[])) else {
            continue;
        };
        black_box(font.evaluate_charstring(&subfont, glyph, &[], path).ok());
    }
}

/// `outline` and `outlines`: every glyph drawn by each reading, by
/// read-fonts beside them, and through a handle.
fn outline(c: &mut Criterion, fonts: &[(String, Vec<u8>)]) {
    let mut group = c.benchmark_group("outline");
    for (name, data) in fonts {
        let count = glyph_count(data);
        group.throughput(Throughput::Elements(u64::from(count)));
        for (reading_name, reading) in READINGS {
            let id = BenchmarkId::new(name, reading_name);
            group.bench_with_input(id, data, |b, data| {
                let mut budget = Budget::default();
                let set = FontSet::read(data, &mut budget, ()).unwrap();
                let font = set.font_as(0, reading, &mut budget, ()).unwrap();
                b.iter(|| {
                    let mut path = Counted::default();
                    for gid in 0..count {
                        let mut budget = Budget::default();
                        black_box(font.outline(gid, &mut path, &mut budget, ()).ok());
                    }
                    black_box(path.0)
                });
            });
        }
        let Ok(theirs) = CffFontRef::new_cff(data, 0, None) else {
            continue;
        };
        group.bench_function(BenchmarkId::new(name, "read-fonts"), |b| {
            b.iter(|| {
                let mut path = Counted::default();
                read_fonts_draws(&theirs, count, &mut path);
                black_box(path.0)
            });
        });
    }
    group.finish();
    let mut group = c.benchmark_group("outlines");
    for (name, data) in fonts {
        let count = glyph_count(data);
        group.throughput(Throughput::Elements(u64::from(count)));
        group.bench_with_input(BenchmarkId::from_parameter(name), data, |b, data| {
            let mut budget = Budget::default();
            let set = FontSet::read(data, &mut budget, ()).unwrap();
            let font = set.font(0, &mut budget, ()).unwrap();
            let outlines = font.outlines(&mut budget).unwrap();
            b.iter(|| {
                let mut path = Counted::default();
                for gid in 0..count {
                    let mut budget = Budget::default();
                    let drawn = outlines.draw(data, gid, &mut path, &mut budget, ());
                    black_box(drawn.ok());
                }
                black_box(path.0)
            });
        });
    }
    group.finish();
}

/// The subsets of `data`'s first font, keyed as its source: to the glyph in
/// its middle, to every tenth and to all, each timed in `group` without
/// the font's read, which is made once; none where the crate refuses its
/// subset of all (a table `CFF_FONT_BENCH_TABLES` names may hold one).
fn subsets(group: &mut BenchmarkGroup<'_, WallTime>, name: &str, data: &[u8]) {
    let count = glyph_count(data);
    let all: Vec<u16> = (0..count).collect();
    let tenth: Vec<u16> = (0..count).step_by(10).collect();
    let one = [count / 2];
    let mut budget = Budget::default();
    let set = FontSet::read(data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut out = Vec::new();
    let subset = |glyphs: &[u16], out: &mut Vec<u8>| {
        let mut budget = Budget::default();
        out.clear();
        let subset = font.subset(glyphs, Keying::Source, &mut budget, (), out);
        subset.map(|subset| {
            black_box(subset.glyph_count());
            subset.release(&mut budget);
        })
    };
    if subset(&all, &mut out).is_err() {
        return;
    }
    for (label, glyphs) in [("one", &one[..]), ("tenth", &tenth), ("all", &all)] {
        group.throughput(Throughput::Elements(glyphs.len() as u64));
        let id = BenchmarkId::new(name, label);
        group.bench_with_input(id, glyphs, |b, glyphs| {
            b.iter(|| subset(glyphs, &mut out).unwrap());
        });
    }
}

/// `subset`: the largest CIDFont the builder makes, of 65,535 glyphs, and
/// each font timed, to one glyph, a tenth and all; and keyed by its GIDs as
/// CIDs, as a PDF's `/CIDFontType0C` takes one, to all.
fn subset(c: &mut Criterion, fonts: &[(String, Vec<u8>)]) {
    let largest = cid_keyed(65_535);
    let mut group = c.benchmark_group("subset");
    group.sample_size(10);
    subsets(&mut group, "cid-keyed-65535", &largest);
    for (name, data) in fonts {
        subsets(&mut group, name, data);
    }
    let all: Vec<u16> = (0..u16::MAX).collect();
    group.throughput(Throughput::Elements(all.len() as u64));
    let id = BenchmarkId::new("cid-keyed-65535", "all-by-gid");
    group.bench_with_input(id, &largest, |b, data| {
        let mut budget = Budget::default();
        let set = FontSet::read(data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let keying = Keying::Cid {
            cids: Cids::Gid,
            collection: Collection::ADOBE_IDENTITY,
        };
        let mut out = Vec::new();
        b.iter(|| {
            let mut budget = Budget::default();
            out.clear();
            let subset = font
                .subset(&all, keying, &mut budget, (), &mut out)
                .unwrap();
            black_box(subset.glyph_count());
            subset.release(&mut budget);
        });
    });
    group.finish();
}

/// `long-charstring`: the long glyph analysed and drawn by each reading,
/// and drawn by read-fonts.
fn long(c: &mut Criterion) {
    let data = long_charstring();
    let mut group = c.benchmark_group("long-charstring");
    group.throughput(Throughput::Bytes(data.len() as u64));
    let mut budget = Budget::default();
    let set = FontSet::read(&data, &mut budget, ()).unwrap();
    for (reading_name, reading) in READINGS {
        let font = set.font_as(0, reading, &mut budget, ()).unwrap();
        group.bench_function(BenchmarkId::new("glyph", reading_name), |b| {
            b.iter(|| {
                let mut budget = Budget::default();
                black_box(font.glyph(1, &mut budget, ()).unwrap());
            });
        });
        group.bench_function(BenchmarkId::new("outline", reading_name), |b| {
            b.iter(|| {
                let mut budget = Budget::default();
                let mut path = Counted::default();
                black_box(font.outline(1, &mut path, &mut budget, ()).unwrap());
                black_box(path.0)
            });
        });
    }
    let theirs = CffFontRef::new_cff(&data, 0, None).expect("read-fonts reads it");
    group.bench_function(BenchmarkId::new("outline", "read-fonts"), |b| {
        b.iter(|| {
            let mut path = Counted::default();
            let glyph = GlyphId::new(1);
            let subfont = theirs.subfont(0, &[]).unwrap();
            black_box(
                theirs
                    .evaluate_charstring(&subfont, glyph, &[], &mut path)
                    .unwrap(),
            );
            black_box(path.0)
        });
    });
    group.finish();
}

fn main() {
    let fonts = fonts();
    let mut c = Criterion::default().configure_from_args();
    read(&mut c, &fonts);
    analysis(&mut c, &fonts);
    outline(&mut c, &fonts);
    subset(&mut c, &fonts);
    long(&mut c);
    c.final_summary();
}
