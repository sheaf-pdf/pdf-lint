# pdf-fonts

PDF font reader, page text extractor, Standard 14 font metrics, CMap interpreter, and glyph bounding-box reader (ISO 32000-2, §9), matching PDFium's behavior as of chromium/8152; and, with `embed`, a TrueType and CFF-outline OpenType font subsetter and embedder.

`pdf-fonts` reads fonts through any [pdf-objects](https://crates.io/crates/pdf-objects) `Resolve` and `Streams` provider (such as a `pdf-structure` `&Reading` or `WithStreams`) without performing file I/O or rasterizing glyphs. Both [pdf-objects](https://crates.io/crates/pdf-objects) and [pdf-content-streams](https://crates.io/crates/pdf-content-streams) are re-exported at the crate root.

## Core Concepts

- **Font parsing & character decoding (`Font`, `Fonts`, `FontScope`):**
  - `Font::read` parses Type 1, MMType1, TrueType, Type 3, and Type 0 (CIDFont) dictionaries—including widths, encodings, `/Differences`, CMaps, `/ToUnicode` maps, and embedded font programs—by the rules it's given: ISO 32000-2's (`Rules::Iso`), each value through its chain of references and of the type the standard gives it, or PDFium's (`Rules::Pdfium`), each as the getter PDFium reads it with reads it.
  - `Font::codes` splits byte strings into character codes (`Codes`), exposing each code's CID (`cid`), advance width (`width`), vertical metrics (`vertical`), glyph bounding box (`glyph_box`, `char_box`), and Unicode text (`code_text`, `Font::text`). `Font::approx` (`FontApprox`) records whenever widths, heights, codes, or boxes had to be estimated. `Font::metrics` gives its ascent and descent held within its box, and `Font::descriptor_heights` its descriptor's `/Ascent` and `/Descent` as given, past the box, as PDFium as of chromium/8152 sets a form field's lines by them.
  - `Fonts` reads every font by PDFium's rules, and caches parsed fonts across pages while charging stream/outline costs fairly against each page's budget, keeping none a budget cut short, and keeps a font's faults for a caller whose sink wants them (`Fonts::get_with`), telling them again at each use; `FontScope` resolves named font resources within a content stream.
- **Page text extraction (`shown`, `Shown`):** Walks joined page content streams (`Tf`, `gs` `/Font`, `q`/`Q`, text-showing operators, and nested Form XObjects up to pdf-content-streams' `FORM_DEPTH` deep, a unit of the budget's work each draw and each step of it walked, each form's content and the steps read of content held in its memory while the walk lasts), yielding `ShownString` runs in content order (`Shown::text`) and reporting skipped or undecodable regions via `Unread`.
- **Standard 14 fonts & encodings (`Std14`, `Encoding`):**
  - `Std14::named` matches the 14 standard PDF fonts and PDFium's 75 alias names (such as `Arial,Bold`), providing Adobe AFM widths/boxes and building Standard 14 font dictionaries (`Std14::dict`) and encoded byte strings (`Std14::codes`, rejecting unencodable characters via `Unencodable`).
  - `Encoding`, `glyph_text`, `name_code_point`, and `cp1252` map character codes and glyph names to Unicode per the Adobe Glyph List and Windows-1252.
- **Font embedding (`embed` feature: `embed::Program`, `embed::Glyphs`, `embed::write`):**
  - `Program::open` opens a TrueType program, or an OpenType one whose outlines are CFF's (or a face of a `.ttc` collection of either), for embedding, refusing CFF2 and bitmap-only outlines (`Outlines`), tables a subset couldn't be cut from safely or whole, and a `CFF ` table that reads with a fault (`Error::Malformed`), and a CFF glyph no cut can keep as it is (`Error::Charstring`), so any glyphs of an opened program are written: cut, or, where a CFF cut would hold a charstring too long once its subroutines are renumbered, whole. A TrueType program's later work is linear in its size; a CFF program is checked by cutting it whole, within the call's `Budget` (`Program::open_within`, `Error::Budget`). `Program::embedding` reports what its licence (`OS/2` `fsType`) allows; restricted programs are refused at write time unless `Options::licensed` says the caller has the right (`Embedding::allows`, to ask first).
  - `Program::codes` encodes Unicode strings as two-byte codes for a Type 0 font over `/Identity-H`, each code the glyph's number in the program, so codes never change as more text is drawn. There is no shaping (one glyph per character, in the order given), and characters without a glyph are rejected (`Unmapped`).
  - `Glyphs` records the glyphs a document draws with their text (`Glyphs::merge` joins sets gathered apart, the same in any order; `Glyphs::iter` reads each glyph's number and text); `embed::write` (or `embed::write_within`, within a budget) writes the Type 0 font, its CIDFontType2 (`/W`, `/CIDToGIDMap`) over the program subset to the drawn glyphs as `/FontFile2` (ISO 32000-2, §9.9), or for a CFF program its CIDFontType0 (`/W`, no `/CIDToGIDMap`: each glyph's number is its CID) over the `CFF ` cut to them as `/FontFile3` `/CIDFontType0C`, named as its CFF names the font (its Type 0 font that name and `-Identity-H`, ISO 32000-2, Table 119); a `/FontDescriptor`, a `/ToUnicode` CMap, and an optional `/CIDSet`, as `pdf-objects` values ready for `Res::of`. The subset's tag is derived from the program and its glyphs, so output is deterministic; streams are left unfiltered for the file writer to compress.
- **Diagnostics & resource budgets (`Fault`, the call's `Budget`, constants):** Spec departures emit `Fault`s to a `pdf-objects` `fault::Sink<Fault>` (skipped at zero cost when `()` is passed). The caller's `pdf-objects` `Budget` bounds what a font's streams decompress to, its glyphs cost, a CFF program's keys keep and the strings `shown` keeps (memory), and its Type 1 scan, a CFF program's reading, its CMaps' and CharProcs' lexing and the forms `shown` draws (work); the crate's constants (`CMAPS`, `COMPOSITE_GLYPHS`, `COMPOSITE_DEPTH`, `FONT_FUEL`, `GLYPH_FUEL`, `OUTLINE_COMMANDS`) bound CMap chains and glyph drawing (`Error::Budget`, `Error::Unreadable`) without panicking on untrusted files. A `Fault` names its kind (`Fault::kind`, a `FaultKind`, fieldless): `FaultKind::name` is the variant's name in kebab case (`Fault::WidthsLength` is `widths-length`), which stays as it is where a fault's fields and words change, and `FaultKind::ALL` lists every kind.

## Quickstart

Read `Arial,Bold` (mapped to `Helvetica-Bold`) with a `/ToUnicode` CMap stream and verify budget accounting on capped streams:

```rust
use std::collections::BTreeMap;

use pdf_fonts::pdf_objects::limits::Bounds;
use pdf_fonts::pdf_objects::{
    Object, ObjectId, Rules, Stream, Unreadable, Why, WithStreams, dict,
};
use pdf_fonts::{Error, Font};

// Helvetica-Bold, by a name PDFium takes for it, its /ToUnicode object 1.
let font = dict! {
    "Subtype" => Object::name("Type1"), "BaseFont" => Object::name("Arial,Bold"),
    "Encoding" => Object::name("WinAnsiEncoding"), "ToUnicode" => Object::reference(1),
};
let cmap = b"1 begincodespacerange <00> <FF> endcodespacerange\n\
    1 beginbfchar <01> <FB01> endbfchar";
let stream = Stream::new(dict! {}, cmap.to_vec());
let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(stream))]);

// Its objects, and its streams' data as they hold it.
let streams = WithStreams::new(&objects, |id, _| {
    let data = objects.get(&id).and_then(Object::as_stream);
    let data = data.and_then(|stream| stream.data.bytes()).map(<[u8]>::to_vec);
    data.ok_or_else(|| Unreadable::new(id, Why::Damaged, "no such stream"))
});
let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
let mut faults = Vec::new();
let read = Font::read(streams, &font, Rules::Iso, &mut budget, &mut faults).unwrap();
assert!(faults.is_empty());
assert_eq!(budget.memory_used(), cmap.len());

// Adobe's widths; the /ToUnicode's text, then WinAnsiEncoding's; heights guessed.
assert_eq!(read.width(u32::from(b'A')), 722.0);
assert_eq!(read.codes(b"\x01A\x80").count(), 3);
assert_eq!(read.text(b"\x01A\x80").as_deref(), Some("\u{FB01}A€"));
assert!(read.approx().heights);

// A stream past the reading's bounds is the caller's to know, the budget kept.
let capped = WithStreams::new(&objects, |id, _| {
    Err(Unreadable::new(id, Why::Bounds, "past the reading's bounds"))
});
let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
let error = Font::read(capped, &font, Rules::Iso, &mut budget, &mut ()).unwrap_err();
assert!(matches!(error, Error::Unreadable(u) if u.why == Why::Bounds));
assert_eq!(budget.memory_used(), 0);
```

## Cargo Features

- **`programs`** *(default)*: Parses embedded TrueType and Type 1 font programs via [skrifa](https://crates.io/crates/skrifa), and a CFF program via [cff-font](https://crates.io/crates/cff-font) as PDFium reads it, its charset, encoding and CIDs and its glyphs' Type 2 charstrings, drawn as PDFium draws them, for glyph outline boxes (`Font::char_box`), vector glyph contours (`Font::outline`, `Font::outline_status`, `FallbackProgram`), fallback heights, and program-derived character mappings (`Font::read_for_text` and `Fonts::for_text` skip program parsing even when enabled, and `Fonts::for_rendering` retains simple-font faces for contour extraction).
- **`predefined-cmaps`** *(optional)*: Bundles Adobe's predefined CJK CMaps via [hayro-cmap](https://crates.io/crates/hayro-cmap). Without it, predefined CMaps fall back to approximate code widths and report `Fault::PredefinedNotBuilt`.
- **`tracing`** *(optional)*: Emits numeric [tracing](https://crates.io/crates/tracing) spans around font reads, program/CMap/CharProc parsing, `shown` walks, and (with `embed`) font writes.
- **`embed`** *(optional)*: Enables the `embed` module: opens TrueType programs, and OpenType programs whose outlines are CFF's, via [skrifa](https://crates.io/crates/skrifa), subsets them to the glyphs drawn, a TrueType program via [subsetter](https://crates.io/crates/subsetter) (without its `variable-fonts` feature, so variable fonts are embedded at their default instance) and a CFF one via [cff-font](https://crates.io/crates/cff-font) (its subroutines kept, keyed by the glyphs' numbers, within the call's budget), and writes them as Type 0 fonts. Independent of `programs`, which is for reading.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.

Bundled font data and derived components carry their own license terms, which downstream binaries must preserve where applicable:

- **`assets/afm`:** Adobe Core 14 font metrics, distributed under Adobe's notice in [`assets/afm/MustRead.html`](https://github.com/sheaf-pdf/pdf-lint/blob/main/crates/pdf-fonts/assets/afm/MustRead.html) (also embedded in each AFM file and exposed via `Std14::NOTICE` and `Std14::afm_text`).
- **`assets/glyphlist.txt` and `assets/zapfdingbats.txt`:** Adobe Glyph List and ITC Zapf Dingbats Glyph List under the BSD 3-Clause license (reproduced in each file's header).
- **With `predefined-cmaps`:** Adobe CMaps from `hayro-cmap` (BSD 3-Clause) and transitive `brotli` / `brotli-decompressor` / `alloc-no-stdlib` / `alloc-stdlib` notices (BSD 3-Clause / MIT).
- **With `programs` (default):** `skrifa` and its dependencies (`MIT OR Apache-2.0`, `Unicode-3.0` for `yoke`/`zerofrom`, `Zlib` for `foldhash`, and BSD 3-Clause Adobe Glyph List in `read-fonts`), and `cff-font` (`MIT OR Apache-2.0`).
- **With `embed`:** `subsetter` (`MIT OR Apache-2.0`), whose `NOTICE` credits code adapted from `ttf-parser` and `fonttools` under the MIT license, and its dependency `rustc-hash` (`Apache-2.0 OR MIT`); and `skrifa` and `cff-font` with the same notices as `programs`, as `embed` takes them too.

Portions of `src/program.rs` are translated into Rust from FreeType (copyright David Turner, Robert Wilhelm, and Werner Lemberg) under the FreeType Project License in [`FTL.TXT`](https://github.com/sheaf-pdf/pdf-lint/blob/main/crates/pdf-fonts/FTL.TXT) (reflected in the package's `(MIT OR Apache-2.0) AND FTL` license expression):

- Format 4 and format 2 `cmap` subtable parsing (`tt_cmap4_validate`, `tt_cmap4_char_index`, `tt_cmap4_char_map_linear`, `tt_cmap4_char_map_binary`, `tt_cmap2_validate`, `tt_cmap2_get_subheader`, `tt_cmap2_char_index` from `ttcmap.c`).
- Tricky-font and extra PostScript glyph-name tables (`trick_names` from `ttobjs.c`; `ft_extra_glyph_names` and `ft_extra_glyph_unicodes` from `psmodule.c`).

Binaries built with the `programs` feature must include an acknowledgment in their documentation stating that the software is based in part on the work of the FreeType Team.
