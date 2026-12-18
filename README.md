# pdf-lint & pdfs

A workspace of Rust crates for reading, writing, and validating PDF files from raw bytes—with zero panics on untrusted input, exact byte-offset tracking, and both strict ISO 32000-2 and viewer-compatible (PDFium) reading modes.

Two main entry points sit at the top of the workspace:

- **[`pdf-lint`](crates/pdf-lint)** — A CLI and library that validates PDFs against the [Arlington PDF Model](https://github.com/pdf-association/arlington-pdf-model) (the PDF Association's machine-readable grammar of ISO 32000-2) plus ISO 32000-2 rules for content streams, page trees, name/number trees, XMP metadata, color spaces, fonts, and linearization. Every finding points to the exact bytes responsible.
- **[`pdfs`](crates/pdfs)** — A single, battery-included library dependency for reading, inspecting, extracting text and images from, rasterizing, creating, editing, encrypting, and linearizing PDFs, while re-exporting all underlying crates at matching versions.

## Quickstart

### Validating PDFs (`pdf-lint`)

Most real-world PDFs already contain minor spec violations, which creates noise when testing a tool that edits existing files. `pdf-lint` can restrict validation to only what your tool wrote:

```sh
pdf-lint out.pdf                     # check every object in the file
pdf-lint --last-update out.pdf       # check only objects touched in the latest incremental update
pdf-lint --baseline in.pdf out.pdf   # report only findings not already present in in.pdf
pdf-lint --hold objects.txt out.pdf  # check only the object IDs listed by your writer
```

See [crates/pdf-lint/README.md](crates/pdf-lint/README.md) for rule categories, CLI flags, and JSON output format.

### Reading & writing PDFs in Rust (`pdfs`)

Start with [`pdfs`](crates/pdfs) unless you only need a single low-level layer (such as zero-alloc tokenizing or standalone stream filters):

```rust
use pdfs::prelude::*;

// Create a one-page PDF in memory
let mut doc = Document::new();
let page = doc.add_page(Rect::LETTER);
page.begin_text();
page.font(standard_font(Std14::Helvetica), 24.0);
page.text_move(72.0, 700.0);
page.show(&Std14::Helvetica.codes("Hello, world").unwrap());
page.end_text();
let bytes = doc.to_bytes().unwrap();

// Open and read text back
let pdf = pdfs::from_bytes(bytes).unwrap();
let pages = pdf.pages().unwrap();
assert_eq!(pages.get(0).unwrap().text().unwrap().text(), "Hello, world");
```

See [crates/pdfs/README.md](crates/pdfs/README.md) for encryption, linearization, incremental updates, and feature flags.

## Workspace Crates

### Entry Points, File I/O, and Core Primitives

| Crate | Role |
|---|---|
| **[pdfs](crates/pdfs)** | High-level facade for opening, reading text/fonts/metadata, decoding images, rasterizing pages/tiles, creating (with Standard 14 or embedded TrueType or CFF-outline OpenType fonts), editing, encrypting, and linearizing PDFs, with the `RenderBackend` traits for swappable engines (pure-Rust `RustBackend`, optional dynamic `PdfiumBackend` behind the `pdfium` feature); re-exports the library family below. |
| **[pdf-lint](crates/pdf-lint)** | PDF validator CLI and library built on the Arlington PDF Model and ISO 32000-2 checks, with byte-accurate spans and baseline/incremental filtering. |
| **[pdf-structure](crates/pdf-structure)** | PDF file structure reader and writer: cross-reference tables/streams, object streams, lazy positional reads, damaged-file recovery, full saves, and incremental updates. |
| **[pdf-linearize](crates/pdf-linearize)** | Model-agnostic engine and `pdf-structure` adapter for writing and validating linearized ("Fast Web View", Annex F) PDFs and hint tables. |
| **[pdf-objects](crates/pdf-objects)** | Owned PDF object values with byte spans, duplicate-preserving dictionaries, text string codecs, parser/serializer, and the cross-crate `Resolve`, `Streams`, and `fault::Sink` traits. |
| **[pdf-tokenizer](crates/pdf-tokenizer)** | Lossless, zero-copy, `no_std` / zero-alloc PDF lexer supporting both ISO 32000-2 and PDFium lexical rules. |
| **[pdf-filters](crates/pdf-filters)** | Standard PDF stream filters (`FlateDecode`, `LZWDecode`, `ASCIIHexDecode`, `ASCII85Decode`, `RunLengthDecode` + TIFF/PNG predictors) with fault reporting and Flate encoding (`miniz_oxide` or `zlib-rs`). |
| **[pdf-crypt](crates/pdf-crypt)** | Standard PDF security handler (revisions 2–6: RC4, AES-128, AES-256) for password preparation, decryption, new AES-256 encryption, and permission flags. |
| **[cff-font](crates/cff-font)** | Standalone `no_std` codec for Adobe's Compact Font Format (CFF, Technical Note #5176) and Type 2 charstrings (#5177), bounded for untrusted input. It reads a font set (`FontSet`: its header and its Name, Top DICT, String and Global Subr INDEXes, each an `Index`) and each of its fonts whole (`Font`): its Top and Private DICTs (each a `dict::Dict`), charstrings as bytes, Local and Global Subrs with their bias (`Subrs`), its charset (`Charset`: each glyph's SID or CID, and each name's glyph), its encoding (`Encoding`: each code's glyph), and a CIDFont's Font DICTs and FDSelect; each structure checked once, at the read, so every lookup after it can't fail, and each departure from the format a fault at its place (`Sink`, `Place`) or an `Error`, within the caller's limits (`Limits`, spent through a `Budget`). It analyses a glyph's Type 2 charstring (`Font::glyph`: its stem hints, its advance width (`charstring::Width`), each operator's arguments held to its pattern, each subroutine call's number refused where it's computed at run time, which a subsetter couldn't rewrite, and a `seac`'s components), within Appendix B's limits and in work linear in what it reads however its subroutines call each other, and the closure of a set of glyphs (`Font::closure`: the glyphs, their `seac`s' components and the subroutines they call, which a subset keeps). It draws a glyph's outline to a caller's path (`Font::outline`, a `Path` told each `Point`; `Outlines`, a font's charstrings kept to draw without its borrow), as the note has it or, of a font read by `Reading::Pdfium`, as PDFium draws it. It writes a subset of a font, its subroutines kept and renumbered, keyed as the source or by CIDs (`Font::subset`). It holds the format's fixed tables too: the 391 standard strings (`Sid`), the predefined charsets and encodings, and the DICT operators with their operands and defaults (`dict`). |

### Zero-I/O Domain Crates

Operate over `pdf-objects`' `Resolve` and `Streams` traits without performing file I/O:

| Crate | Role |
|---|---|
| **[pdf-content-streams](crates/pdf-content-streams)** | Content stream reader, typed Annex A operator model, `q`/`Q` and marked-content analysis, safe byte-range splicing, and deterministic `ContentWriter`. |
| **[pdf-semantics](crates/pdf-semantics)** | High-level PDF data structures: dates, name/number trees, page trees (read via ISO or PDFium rules, written balanced), destinations, actions, outlines, page labels, embedded/associated files, optional content groups, viewer preferences, `/Info` dictionaries, and XMP metadata/conformance packets. |
| **[pdf-color](crates/pdf-color)** | PDF color space parser, component counting, §7.10 function evaluation (`FunctionType` 0, 2, 3, 4), CIE/ICC (`moxcms`) & PDFium color evaluation, and `/ColorSpace` resource lookup. |
| **[pdf-images](crates/pdf-images)** | Zero-I/O PDF Image XObject and inline image decoding (`DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, `JPXDecode`), mask compositing, native-space pixel scrubbing, Flate/JPEG re-encoding, and Group 4 (`CCITTFaxDecode`) encoding of 1-bit samples through [`ccitt`](https://crates.io/crates/ccitt). |
| **[pdf-fonts](crates/pdf-fonts)** | PDF font reader (character codes, CIDs, widths, encodings, CMaps, `/ToUnicode`, embedded font programs via `skrifa` and `cff-font`), Standard 14 font metrics/encoding, page text extraction, and (with `embed`) TrueType and CFF-outline OpenType font subsetting and embedding via `subsetter` and `cff-font`. |
| **[pdf-gfx](crates/pdf-gfx)** | PDF 2D geometry (`PageGeom`, `Matrix::onto`), bounded content-stream and Form XObject interpreter, position-independent text re-encoder (`encode`), spatial `TextPage` / search, and vector/text `Canvas` (with multiline `text_box`). |
| **[pdf-annots](crates/pdf-annots)** | PDF annotations (`Annot`, `TypedAnnot`), ISO 32000-2 §12.5.5 `/AP` placement and Form XObject synthesis, `BuiltAnnot` / `AnnotMut` builders, reply threads, and zero-I/O page flattening (`plan_flatten`). |
| **[pdf-forms](crates/pdf-forms)** | PDF interactive forms: the `/AcroForm` field tree (`Form`, `Field`) with inherited types, flags, values, and default appearances, and each field's widgets, under ISO 32000-2 or PDFium rules; a check box or radio button field's rules for what a press or a value turns on (`group`); and the appearance a text field's, a button's, or a choice field's widget without one shows, made as PDFium makes it (`appearance`). |
| **[pdf-raster](crates/pdf-raster)** | Zero-I/O pure-Rust 2D PDF page, tile, Form XObject, annotation, and interactive form rasterizer over `Resolve` + `Streams`: a page in, a `Pixmap` out. |
| **[pdf-arlington](crates/pdf-arlington)** | Embedded Arlington PDF Model TSV grammar and predicate evaluator over `pdf-objects`. |

### Internal Test & Oracle Crates (Unpublished)

| Crate | Role |
|---|---|
| **[pdf-fixtures](crates/pdf-fixtures)** | Test PDF, TrueType and CFF-outline OpenType program builders and `qpdf` oracle runner shared across workspace test suites. |
| **[pdf-raster-oracle](crates/pdf-raster-oracle)** | `0–100` visual/ISO conformance rubric, TSV drift baselines, and live PDFium (`chromium/8152`) test discovery and differential suites. |
| **[pdf-linearize-lopdf](crates/pdf-linearize-lopdf)** | Reference adapter demonstrating `pdf-linearize` on `lopdf` documents. |

For an architectural map of how these crates connect and conventions for contributors/agents, see [AGENTS.md](AGENTS.md).

## Development

Tasks are defined in the [justfile](justfile) and run with [just](https://github.com/casey/just) and [cargo-nextest](https://nexte.st):

```sh
just              # list all available recipes
just test-unit    # run workspace unit and integration tests via cargo-nextest
just test         # run unit tests (nextest) and doctests across feature combinations
just clippy       # run clippy across workspace feature combinations
just doc          # build rustdoc with -D warnings across feature combinations
just ci           # run the full local CI suite (all checks except cargo-semver-checks)
```

### Oracle & Cross-Target Checks

- **PDFium oracle (`just test-pdfium`):** Runs [pdfium-oracle](https://github.com/sheaf-pdf/pdfium-oracle), which fetches and verifies the PDFium build `pdfium-oracle.lock` pins (`chromium/8152` on Linux x86_64), holds each crate's PDFium cases, its build pins, every recorded answer, and the unprofiled CMYK LUT to PDFium, then runs `pdf-raster-oracle`'s live color, codec, and page-rendering suites. See [PDFium](#pdfium) below.
- **qpdf oracle (`just test-qpdf`):** Downloads a pinned `qpdf` binary on Linux x86_64 (or uses `PDF_LINT_QPDF`) to cross-check file reading, writing, encryption, and linearization.
- **Full `just ci` prerequisites:** Requires `cargo-nextest`, Rust **1.92** (workspace MSRV), `nightly` with `rust-src` (for `pdf-tokenizer`'s `core`-only build), targets `thumbv6m-none-eabi`, `x86_64-pc-windows-gnu`, and `wasm32-unknown-unknown`, and `pdfium-oracle` at the version `pdfium-oracle.lock` names, with Python 3 (for `test-pdfium`). Note that `*-package` recipes run `cargo publish --dry-run` and require network access.
- **Semver checks (`just <crate>-semver`):** Uses [`cargo-semver-checks`](https://github.com/obi1kenobi/cargo-semver-checks) to check published crates against crates.io.
- **Fuzzing (`just fuzz <target> [seconds] [features]`):** Runs [`cargo-fuzz`](https://github.com/rust-fuzz/cargo-fuzz) on nightly (`tokenize`, `filters`, `crypt`, `cff`, `charstrings`, `subset`, `objects`, `structure`, `write`, `content`, `semantics`, `color`, `images`, `fonts`, `embed`, `gfx`, `annots`, `forms`, `raster`, `linearize`, `pdfs`, `arlington`, `check`), e.g. `just fuzz content 300 simd`.

### PDFium

Several crates read as PDFium does under `Rules::Pdfium`, which ISO 32000-2 doesn't specify and which can change from one Chromium build to the next. Each keeps small cases beside PDFium's answers to them, recorded at the build `pdfium-oracle.lock` pins, so that `cargo test` holds the crate to PDFium with no PDFium at hand:

- **The sets:** `pdf-tokenizer`, `pdf-objects`, `pdf-structure`, `pdf-content-streams`, `pdf-semantics`, `pdf-color`, `pdf-fonts`, `cff-font`, `pdf-gfx`, `pdf-annots`, `pdf-forms`, and `pdf-linearize`, each in `crates/<crate>/tests/pdfium/` and named in `pdfium-oracle.toml`. `pdf-images`, `pdf-raster`, and `pdfs` (`RustBackend` and `PdfiumBackend`) are held to PDFium live, by `pdf-raster-oracle`'s suites.
- **A set's files:** `cases.py`, the generator (Python's standard library alone), which pdfium-oracle runs to write `cases/` and `cases.tsv`; `chromium-N.txt`, PDFium's answer to each case at build N; and `differ.tsv`, each case the crate reads otherwise than PDFium on purpose, with why. Where the crate reads a case more than one way, a column says which: `all`, `default` (without `image-ends`), or `image-ends` in `pdf-content-streams`, and `verified` or `pdfium`, the recovery, in `pdf-structure`. `pdf-forms`' appearance and press cases name the part of the answer that differs (`made`, `bbox`, `matrix`, `paint`, `clip`, or `text`, and for a button `states`, `as`, or `mark`; for a press `as` or `v`), as `part@N` for annotation `N` alone, every other part held, and a line under a kind's name is a rule held on each of its cases. A crate's test fails where a listed case no longer differs, so a difference that's gone doesn't stay listed.
- **`chromium-N.differs`** *(during a bump)*: answers build `N` gives that are PDFium's regressions, where the set keeps the answer recorded before.
- **A bump:** `pdfium-oracle check --build N` lists each answer that moves at build `N`. Read each against PDFium's changes: where PDFium's new reading is meant, change the crate (its code, tests, docs, and `CHANGELOG.md`); where it's PDFium's regression, list it in `chromium-N.differs`. To ask build `N` the live suites too, and so `pdf-images`, `pdf-raster`, and `pdfs`, fetch it (`pdfium-oracle fetch --build N`) and run `PDFIUM_ORACLE_LIB=target/pdfium-N/lib/libpdfium.so just test-pdfium`, which asks that library every case, the CMYK grid, and the live suites, each answer held to the record. Then lock the build (`pdfium-oracle fetch --build N` gives its SHA-256s), name it in every `as of chromium/N` (`pdfium-oracle pins` names each that says another), and run `just pdfium-answers` and `just ci`.
- **`just pdfium-answers`:** writes each set's cases anew from its generator, and its answers at the locked build, for `git diff` to show what moved.
- **The tool:** [pdfium-oracle's README](https://github.com/sheaf-pdf/pdfium-oracle#readme) says what each kind of case asks PDFium ([Kinds](https://github.com/sheaf-pdf/pdfium-oracle#kinds)), how a build is fetched and verified ([Builds](https://github.com/sheaf-pdf/pdfium-oracle#builds)), and how an answer that changes is judged ([When an answer changes](https://github.com/sheaf-pdf/pdfium-oracle#when-an-answer-changes)). `just test-pdfium` and `just pdfium-answers` run the `pdfium-oracle` on `PATH`, or the one `PDFIUM_ORACLE` names, which must be the version `pdfium-oracle.lock`'s `tool` names (where there's none, or another, they print the `cargo install` line that installs it), and Python 3 for the generators, which the tool runs. They run on Linux x86_64, the platform of the tool's releases and of the build the lock pins.
- **The library:** `pdf-raster-oracle`'s suites load the one `PDF_RASTER_PDFIUM` names (`just test-pdfium` sets it to the library `pdfium-oracle fetch` verified, or to `PDFIUM_ORACLE_LIB`'s), or the one in `PDFIUM_LIB_DIR`, then `target/pdfium-N/lib/`, where `pdfium-oracle fetch` puts it, then the OS loader's. `pdfs`' `PdfiumBackend::from_env` takes `PDF_RASTER_PDFIUM`, `PDFIUM_LIB_DIR`, then the OS loader's.

## License

- `pdf-tokenizer`, `pdf-filters`, `pdf-crypt`, `cff-font`, `pdf-objects`, `pdf-structure`, `pdf-content-streams`, `pdf-semantics`, `pdf-color`, `pdf-images`, `pdf-fonts`, `pdf-gfx`, `pdf-annots`, `pdf-forms`, `pdf-raster`, `pdf-linearize`, `pdfs`, `pdf-fixtures`, `pdf-raster-oracle`, and `pdf-linearize-lopdf` are dual-licensed under **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)) or **MIT** ([LICENSE-MIT](LICENSE-MIT)), at your option.
- `pdf-fonts` bundles Adobe Core 14 metrics, glyph lists, and code adapted from FreeType under their respective licenses, including [`FTL.TXT`](crates/pdf-fonts/FTL.TXT); see [crates/pdf-fonts/README.md](crates/pdf-fonts/README.md#license) for attribution requirements.
- `pdf-color` includes PDFium's BSD-3-Clause unprofiled `DeviceCMYK` lookup table (`crates/pdf-color/src/cmyk_lut.rs`), and `pdf-images` depends on `jpeg-encoder` (`MIT OR Apache-2.0`, with the Independent JPEG Group binary-documentation attribution notice; see [crates/pdf-images/README.md](crates/pdf-images/README.md#license)).
- `pdf-lint` and `pdf-arlington` (along with the embedded Arlington PDF Model) are licensed under **Apache-2.0** ([LICENSE-APACHE](LICENSE-APACHE)).
