# cff-font

A reader, outline drawer and subsetter for Adobe's Compact Font Format (CFF, Technical Note #5176) and its Type 2 charstrings (Technical Note #5177), written for untrusted input: safe `no_std` Rust (`#![forbid(unsafe_code)]`), every call bounded by limits you set, and one dependency (`thiserror`, without `std`).

- **Reading.** `FontSet::read` reads a font set and `FontSet::font` one of its fonts whole, name-keyed or a CIDFont: its DICTs, charset, encoding, Private DICTs, subroutines, Font DICTs and FDSelect. Each structure is checked once, at the read, so every lookup after it can't fail.
- **Analysing a glyph.** `Font::glyph` runs a glyph's charstring and every subroutine it calls on Technical Note #5177's machine, and gives its stem hints, its advance width and a `seac`'s components. `Font::closure` does it for a set of glyphs, giving the subroutines they call.
- **Drawing.** `Font::outline` tells a `Path` of yours the glyph's outline: moves, lines, cubic curves and closes, each point an exact 16.16 sum in the charstring's own units. `Font::outlines` keeps what a drawing needs apart from the font, for a caller that owns the bytes.
- **Subsetting.** `Font::subset` writes a font set of one font that keeps the glyphs you ask for, their `seac` components and `.notdef`, with the subroutines they call renumbered most-called first, keyed as the font is or as a CIDFont of your CIDs.
- **Two readings.** `Reading::Strict`, the Technical Notes', by default; `Reading::Pdfium`, a font read and drawn as PDFium reads and draws it where the two part, as of chromium/8152.
- **The format's tables:** the 391 standard strings (`Sid`), the predefined charsets and encodings, and the 52 DICT operators with their defaults (`dict::Operator`).

## Install

```toml
[dependencies]
cff-font = "=0.1.0-alpha.1"
```

An alpha is named exactly, as any alpha may change the API.

## Quickstart

Read a font set and a font, and find a glyph by name, by code and by GID:

```rust
use cff_font::charstring::Width;
use cff_font::dict::Number;
use cff_font::{Budget, EncodingFormat, Fault, FontSet, Limits, Place};
use cff_font::{PredefinedEncoding, Sid};

// A font set of one font, `Tiny`, of three glyphs, `.notdef`, `A` and `B`,
// typed byte by byte. An integer from -107 to 107 is one byte, 139 more.
let data: &[u8] = &[
    1, 0, 4, 1, // the header: version 1.0, of 4 bytes, offsets of 1 byte
    0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX: one name
    0, 1, 1, 1, 8, // the Top DICT INDEX: one DICT, of 7 bytes:
    168, 15, // the charset at 29,
    173, 17, // the CharStrings INDEX at 34,
    142, 183, 18, // and the Private DICT, of 3 bytes, at 44
    0, 0, // the String INDEX, empty: the glyphs are named by standard strings
    0, 0, // the Global Subr INDEX, empty
    0, 0, 34, 0, 35, // the charset, format 0: glyphs 1 and 2 are SIDs 34 and 35
    0, 3, 1, 1, 2, 3, 4, 14, 14, 14, // the CharStrings INDEX: each `endchar`
    248, 136, 20, // the Private DICT: defaultWidthX, 500
];

// Read under the default limits, the first fault kept, were there one.
let mut budget = Budget::new(Limits::DEFAULT);
let mut fault: Option<(Place, Fault)> = None;
let set = FontSet::read(data, &mut budget, &mut fault).unwrap();
assert_eq!(set.name(0), Some(b"Tiny".as_slice()));
let font = set.font(0, &mut budget, &mut fault).unwrap();
assert_eq!(fault, None);
assert_eq!(font.glyph_count(), 3);

// A glyph by its name: SID 35 is the standard string `B`, which the charset
// gives glyph 2.
assert_eq!(Sid::new(35).standard(), Some(b"B".as_slice()));
assert_eq!(font.charset().sid_to_gid(Sid::new(35)), Some(2));
assert_eq!(font.glyph_name(2), Some(b"B".as_slice()));

// A glyph by its code: a font without an Encoding takes the Standard
// Encoding, whose code 65 is `A`; its code 97, `a`, shows no glyph here.
let encoding = font.encoding().unwrap();
let standard = EncodingFormat::Predefined(PredefinedEncoding::Standard);
assert_eq!(encoding.format(), standard);
assert_eq!(encoding.gid(65), Some(1));
assert_eq!(encoding.gid(97), None);

// Its charstring, as bytes, and its Private DICT's default width.
assert_eq!(font.charstring(1), Some([14].as_slice()));
let private = font.private_for(1).unwrap();
assert_eq!(private.default_width_x(), Number::Integer(500));

// Its charstring analysed: `endchar` alone, so no stem hints, and no
// width of its own, so the Private DICT's default.
let glyph = font.glyph(1, &mut budget, &mut fault).unwrap();
assert_eq!((glyph.gid(), glyph.stems()), (1, 0));
assert_eq!(glyph.width(), Width::Default(Number::Integer(500)));
assert_eq!(fault, None);

// What the reading spent: work, and the memory the font holds, which
// `release` gives back.
assert!(budget.work_used() > 0);
assert_eq!(budget.working_used(), font.held());
font.release(&mut budget);
assert_eq!(budget.working_used(), 0);
```

## Drawing a glyph

A `Path` of yours (a rasterizer, a bounding box, an SVG writer) is told each subpath as the charstring draws it, in the charstring's units, which `Font::matrix` takes to text space.

```rust
use cff_font::{Budget, FontSet, Limits, Path, Point};

/// Keeps what a path is told, as text.
#[derive(Debug, Default)]
struct Told(String);

impl Path for Told {
    fn move_to(&mut self, to: Point) {
        self.0 += &format!("M {} {} ", to.x, to.y);
    }
    fn line_to(&mut self, to: Point) {
        self.0 += &format!("L {} {} ", to.x, to.y);
    }
    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        self.0 += &format!("C {} {} {} {} {} {} ", c1.x, c1.y, c2.x, c2.y, to.x, to.y);
    }
    fn close(&mut self) {
        self.0 += "Z ";
    }
}

// The Quickstart's `Tiny`, its `A` now a triangle:
// `100 0 rmoveto 300 700 300 -700 rlineto endchar`.
let data: &[u8] = &[
    1, 0, 4, 1, 0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', 0, 1, 1, 1, 8, 168, 15, 173, 17,
    142, 195, 18, 0, 0, 0, 0, 0, 0, 34, 0, 35, // the Private DICT now at 56
    0, 3, 1, 1, 2, 15, 16, // the CharStrings INDEX: three charstrings,
    14, // `.notdef`: `endchar`
    239, 139, 21, // `A`: 100 0 rmoveto
    247, 192, 249, 80, 247, 192, 253, 80, 5, // 300 700 300 -700 rlineto
    14, // endchar
    14, // `B`: `endchar`
    248, 136, 20,
];
let mut budget = Budget::new(Limits::DEFAULT);
let set = FontSet::read(data, &mut budget, ()).unwrap();
let font = set.font(0, &mut budget, ()).unwrap();

// `A`, glyph 1: a subpath of two lines, closed at `endchar`.
let mut told = Told::default();
let glyph = font.outline(1, &mut told, &mut budget, ()).unwrap();
assert_eq!(told.0, "M 100 0 L 400 700 L 700 0 Z ");
assert_eq!(glyph.width().to_f64(), 500.0);
assert_eq!(font.matrix(1), Some([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]));

// A handle that borrows nothing, for a caller that owns the bytes: it
// draws over the data it's given again.
let outlines = font.outlines(&mut budget).unwrap();
font.release(&mut budget);
let mut told = Told::default();
outlines.draw(data, 1, &mut told, &mut budget, ()).unwrap();
assert_eq!(told.0, "M 100 0 L 400 700 L 700 0 Z ");
outlines.release(&mut budget);
```

Whatever the bytes, every line and curve lies in a subpath, and a `seac` is drawn as its two components. A drawing that ends `Ok` has given each `move_to` exactly one `close`; one that ends in an error (damage, a refusal, or the work run out) has told your path what was drawn before it, its last subpath perhaps without its `close`, so drop what you kept if you want a whole glyph or none. A drawing allocates nothing.

## Writing a subset

`Font::subset` appends the subset to your `Vec<u8>`, untouched where it's refused, and gives a `Subset`, each of its glyphs' GID in the font. `Keying::Source` keeps the font's own names and codes; `Keying::Cid` writes a CIDFont of the `Collection` and the CIDs you give, as a PDF's CIDFontType0C font is.

```rust
use cff_font::{Budget, FontSet, Keying, Limits};

// The Quickstart's `Tiny`: `.notdef`, `A` and `B`, each an `endchar`.
let data: &[u8] = &[
    1, 0, 4, 1, 0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', 0, 1, 1, 1, 8, 168, 15, 173, 17,
    142, 183, 18, 0, 0, 0, 0, 0, 0, 34, 0, 35, 0, 3, 1, 1, 2, 3, 4, 14, 14, 14, 248, 136, 20,
];
let mut budget = Budget::new(Limits::DEFAULT);
let set = FontSet::read(data, &mut budget, ()).unwrap();
let font = set.font(0, &mut budget, ()).unwrap();

// A subset that keeps `B`, glyph 2, and `.notdef`, which reads back with
// `B` as its glyph 1.
let mut out = Vec::new();
let subset = font.subset(&[2], Keying::Source, &mut budget, (), &mut out).unwrap();
assert_eq!(subset.glyphs(), [0, 2]);
let written = FontSet::read(&out, &mut budget, ()).unwrap();
let written = written.font(0, &mut budget, ()).unwrap();
assert_eq!(written.glyph_name(1), Some(b"B".as_slice()));

// What each holds, `release` gives back.
subset.release(&mut budget);
written.release(&mut budget);
font.release(&mut budget);
assert_eq!(budget.working_used(), 0);
```

The size of a subset is known before a byte of it is written, and `out` grows once, to it.

## Untrusted input

No input makes a call panic, overflow, allocate without a bound or loop without a bound; the crate is fuzzed, and its tests reach every cap.

**Limits.** A call spends a `Budget` made of `Limits`: `output`, the bytes one output may come to (64 MiB by default, held before a subset writes); `working`, the working memory a call may hold at once (128 MiB); and `work`, the units of work it may do (2^26), charged before each step a reader takes. A charge past a limit is refused (`Error::Exhausted`) and leaves what was spent as it was. The defaults read a CJK font of 65,535 glyphs, 24.5 MB of CFF, in some 1.3 million units and 630 KB, and subset all its glyphs in some 34 million more. A `Font`, `Closure`, `Outlines` or `Subset` holds what it charged until its `release`; one budget may serve many calls.

**Faults and errors.** Damage a reader can read past without a guess is a `Fault`, given to a `Sink` of yours with its `Place` (the structure and the offset, and the glyph in a charstring): `()` wants none, and a reader skips work done only for one; an `Option<(Place, Fault)>` keeps the first; a `Vec<(Place, Fault)>` keeps all; `&mut S` lends your own. Damage that leaves a structure unreadable, and a charstring the analyzer refuses (`Refusal`), is an `Error`, which names the place.

**The caps.** Each limit is one of four kinds, and only the first is yours to set:

| Kind | Cap | Value | Where | Past it |
|---|---|---|---|---|
| Your limits | `Limits::output`, `working`, `work` | 64 MiB, 128 MiB, 2^26 | `Limits::DEFAULT` | `Exhausted::Output`, `Working`, `Work` |
| A rule of the API | a glyph, a CID | `u16` | the types | a subset keeps 65,535 glyphs at most |
| Where the notes stop | `DICT_OPERANDS` | 48 | #5176 §4 | entry set aside, `Fault::TooManyOperands` |
| | `FONT_DICTS` | 256 | #5176 §19, FDSelect's Card8 | the rest left, `Fault::FontDicts` |
| | `ARGUMENT_STACK` | 48 | #5177 Appendix B | `Refusal::StackOverflow` |
| | `STEM_HINTS` | 96 | #5177 Appendix B | `Refusal::TooManyStems` |
| | `SUBR_DEPTH` | 10 | #5177 §4.7, Appendix B | `Refusal::TooDeep` |
| | `CHARSTRING_BYTES` | 65,535 | #5177 Appendix B | `Refusal::TooLong` |
| | `TRANSIENT_ARRAY` | 32 | #5177 §4.5, Appendix B | `Refusal::TransientIndex` |
| | `OUTPUT_BYTES` | 2^31 − 1 | #5176 §4, Table 3 | `Error::TooLarge` |
| What the code can't do | `DECIMAL_DIGITS` | 19 | a `u64`'s digits | 19 kept, `Fault::DecimalDigits` |

## Two readings

`FontSet::font` reads by `Reading::Strict`, the Technical Notes'. `FontSet::font_as` takes a `Reading`, and `Reading::Pdfium` reads a font as PDFium does, as of chromium/8152, where the two part, for a caller that is to show what a viewer built on PDFium shows. Its docs list each rule, each measured of PDFium:

- **Encodings and charsets:** a code given twice shows the glyph given last, not first; a charset's range past name 65,535 ends there; a predefined charset short of the font's glyphs is refused (`Error::CharsetShort`).
- **Opening:** it refuses what PDFium loads no program of (an offSize past 4, a DICT entry short of the operands PDFium reads it with, `Error::Operands`, a DICT ending in an escape, a CIDFont without FDSelect), and reads on, with a fault, a synthetic font and an FDSelect whose first range begins past glyph 0, which the strict reading refuses. PDFium also loads no program of a font whose encoding is of format 0 with no codes and ends the file it reads; your data needn't end where that file does, so that check is yours, as `Reading::Pdfium`'s docs say.
- **Drawing:** a charstring is drawn by PDFium's rules where they part from the note's, calls nested 16 deep and 20,000,000 numbers and operators at most. What it reads past is `Fault::ReadPast`; a glyph PDFium draws nothing of is `Error::Undrawn`.

The analysis, a closure and a subset are the note's under both. And damage both readings refuse is refused under `Reading::Pdfium` too, where PDFium reads on and draws all of the font's glyphs, some or none: an INDEX whose first offset is 0 or whose offsets go back, an FDSelect that gives a glyph a Font DICT the font hasn't or whose ranges end short of its glyphs, a font of no glyph, a CIDFont of no Font DICT, and, in a CIDFont of more than 256 Font DICTs, a Font DICT's Private DICT that reaches past the data or whose `Subrs` has no operand. PDFium reads none of such a CIDFont's Font DICTs and draws none of its glyphs, which both readings draw by its first 256.

## Hazards

Each is bounded by your `Limits` but costs more than its input's size suggests (a release build on an AMD EPYC 7302P, `Limits::DEFAULT`).

- **A CIDFont whose Font DICTs share one Private DICT** is read once, but analysed and subset as though each Font DICT had its own. An analysis summarises a subroutine's run for the Font DICT whose Local Subrs it calls, so `Font::closure`, and `Font::subset` through it, runs the shared subroutines once for each Font DICT its glyphs take, the Font DICTs times the shared bytes in work; and a subset writes a copy of them for each. A font of 218,596 bytes, 256 Font DICTs sharing a Private DICT of 1,001 subroutines, is read for 7,991 units of work; the closure of its glyphs takes 53.3 million units in 0.41 s, and their subset 64.5 million in 0.46 s, the closure among them, writing 53,758,174 bytes, 246 times the font, with a heap of 62 MB at its peak, the output among it. A font of that shape a little larger, 230,596 bytes, runs out of the default work in its subset, and one of 782,596 in its closure. `Limits::with_work` bounds a closure, and so a subset's time; `with_output` bounds what a subset writes, held before a byte is written but after the closure is made. Set both to what you'll give one.
- **A drawing is bounded by work alone.** A glyph's analysis summarises a subroutine that computes nothing, so it's linear in what the glyph reads; a drawing tells every call's path. A font of 310 bytes whose subroutines each call the next eight times, nine deep, is analysed for 237 units in under a millisecond, and its drawing tells your path 8,863,433 times in 0.60 s before `Exhausted::Work`. Give each glyph a budget of the work you'll spend on it.
- **A unit of work isn't a fixed time.** The two above run at 7 to 9 ns a unit; an analysis whose subroutines each do next to nothing, so that its work is mostly calls made and summarised, runs at about 56. A CIDFont of 394,962 bytes whose glyphs each call six subroutines that each call 8,000 that only return spends the default work, under one budget, on `Font::glyph` of the first 236 of its 256 glyphs, in 3.8 s. Set `with_work` by the slowest.
- **A `Vec` sink grows with the work, not the data:** a subroutine's faults are given at each call, and a font of 302 bytes gave 20 million, 800 MB of entries, before the default work stopped it. On untrusted data give a reader `()`, an `Option`, or a sink of your own that keeps what it chooses.

## What it doesn't do

- **CFF2**, OpenType's variable-font table: its major version, 2, is refused (`Error::Version`). Nor **Type 1** fonts or charstrings (`Error::CharstringType`), Appendix I's multiple master operators, or a synthetic font under the strict reading (`Error::Synthetic`).
- **Hinting:** stem hints are read and counted, never applied.
- **Rasterizing:** a `Path` is told the exact outline; scaling, flattening and filling are yours.
- **OpenType's tables:** give it the bytes of a font's `CFF ` table; `cmap`, `hmtx` and the rest are another crate's.
- **Writing a font** other than as a subset of one it read.

## Requirements & License

- **MSRV:** Rust 1.92 (`edition = "2024"`).
- **`no_std`:** `#![no_std]` with `alloc` and a global allocator, on a target whose `usize` has 32 bits or more.

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
