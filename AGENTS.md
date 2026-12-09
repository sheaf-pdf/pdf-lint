# Architecture & Contributor Guide (`AGENTS.md`)

This document gives developers and coding agents a fast mental model of the workspace architecture, cross-crate traits, design conventions, and test invariants.

## 1. Which Crate Should You Touch?

- **Building an application or high-level workflow?** Start in **[`pdfs`](crates/pdfs)**. It wraps the entire library family behind ergonomic `Pdf`, `Page`, and `Document` types and re-exports every underlying crate under its unprefixed name (`pdfs::gfx`, `pdfs::annots`, `pdfs::forms`, `pdfs::structure`, `pdfs::objects`, etc.); the `pdf_*` paths (`pdfs::pdf_gfx`, `pdfs::pdf_structure`, etc.) remain and name the same crates.
- **Working on PDF validation / CLI reporting?** Look at **[`pdf-lint`](crates/pdf-lint)** (rule orchestration, baseline/incremental diffing, CLI/JSON output) and **[`pdf-arlington`](crates/pdf-arlington)** (TSV grammar loader and predicate evaluator).
- **Working on a specific PDF subsystem?** Crates are layered strictly bottom-up with no circular dependencies:

```text
                    ┌──────────────┐      ┌──────────────┐
                    │     pdfs     │      │   pdf-lint   │
                    └──────┬───────┘      └──────┬───────┘
                           │                     │
        ┌──────────────────┼─────────┬───────────┼──────────────────┐
        │                  ▼         │           │                  │
        │          ┌───────────────┐ │           │                  │
        │          │  pdf-raster   │ │           │                  │
        │          └───┬───────┬───┘ │           │                  │
        │              │       ▼     │           │                  │
        │              │ ┌───────────┴───┐       │                  │
        │              │ │   pdf-forms   │       │                  │
        │              │ └───────┬───────┘       │                  │
        │              │         ▼               │                  │
        │              │ ┌───────────────┐       │                  │
        │              │ │  pdf-annots   │       │                  │
        │              │ └───────┬───────┘       │                  │
        │              │         ▼               │                  │
        │              │ ┌───────────────┐       │                  │
        │              │ │    pdf-gfx    ├─┬─────┤                  │
        │              │ └───────┬───────┘ │     │                  │
        │              ▼         ├─────────┘     │                  │
        ▼      ┌───────────────┐ ▼               ▼                  ▼
┌───────────────┐ │pdf-images│ ┌───────────────┐ ┌───────────────┐ ┌───────────────┐
│ pdf-linearize │ └────┬─────┘ │   pdf-fonts   │ │ pdf-semantics │ │ pdf-arlington │
└───────┬───────┘      │       └───────┬───────┘ └───────┬───────┘ └───────┬───────┘
        │              ├───────────────┤                 │                 │
        │              │               ▼                 │                 │
        │              │     ┌───────────────────┐       │                 │
        │              ├────►│pdf-content-streams│       │                 │
        │              │     └─────────┬─────────┘       │                 │
        ▼              │               ▼                 │                 │
┌───────────────┐      │       ┌───────────────┐         │                 │
│ pdf-structure │      │       │   pdf-color   │         │                 │
└──┬────┬────┬──┘      │       └───────┬───────┘         │                 │
   │    │    └─────────┼──┐            └────────┬────────┴─────────────────┘
   │    │              ├──┼─────────────────────┼──────────────┐
   ▼    ▼              ▼  ▼                     ▼              ▼
┌───────────┐  ┌─────────────┐            ┌───────────┐  ┌───────────┐
│ pdf-crypt │  │ pdf-filters │            │pdf-objects│  │   ccitt   │
└───────────┘  └─────────────┘            └─────┬─────┘  └───────────┘
                                                ▼
                                         ┌─────────────┐
                                         │pdf-tokenizer│
                                         └─────────────┘
```

*(Not drawn: `pdf-content-streams` → `ccitt`, an edge of its optional `image-ends` feature alone, which `pdf-lint` turns on. `ccitt` lives in its own repository at https://github.com/sheaf-pdf/ccitt and is taken from crates.io, re-exported by `pdf-images` and `pdfs`.)*

*(Internal workspace-only crates: `crates/pdf-fixtures` provides test PDF and TrueType program builders and `qpdf` oracle helpers; `crates/pdf-raster-oracle` provides the `0–100` visual/ISO conformance rubric, TSV drift baselines, and live PDFium `chromium/8152` oracle suites; `crates/pdf-linearize-lopdf` tests `pdf-linearize`'s model-agnostic engine against `lopdf`.)*

## 2. Core Cross-Crate Concepts

### Zero-I/O Domain Crates (`Resolve` and `Streams`)
Only `pdf-structure` (and `pdfs` on top of it) reads or writes PDF files. Opening a document with an engine is `pdfs`'s too: the `RenderBackend` / `RenderedDoc` traits, the pure-Rust `RustBackend`, and, behind its optional `pdfium` feature, `PdfiumBackend`, which dynamically loads `libpdfium` via an explicit path, `$PDF_RASTER_PDFIUM`, `$PDFIUM_LIB_DIR`, or the OS dynamic loader and has PDFium read the file itself. Every engine opens the same `pdf_structure::read::ByteSource`. Domain crates—`pdf-color`, `pdf-semantics`, `pdf-content-streams`, `pdf-images`, `pdf-fonts`, `pdf-gfx`, `pdf-annots`, `pdf-forms`, `pdf-raster`, and `pdf-arlington`—operate over two traits defined in [`pdf-objects`](crates/pdf-objects):
- **`Resolve`**: Its one method, `resolve`, gives an indirect `ObjectId`'s object as `Result<Option<&Object>, Unreadable>`: `Ok(None)` where there's none (null, ISO 32000-2 7.3.10), and `Err` where it doesn't read, its `Why` saying whose the failure is: the file's (`Damaged`), the caller's limit (`Limit`), the reading's own `Bounds` (`Bounds`, which a reading opened again with larger bounds reads), a constant cap (`Capped`), a password (`Locked`), the byte source (`Source`), a filter the reader doesn't take (`Filter`), or data held nowhere (`Detached`). Implemented for `&pdf_structure::Reading`, `&pdf_structure::Document`, `&pdf_structure::WithReading`, `&dyn pdf_structure::Source`, and any `Fn(ObjectId) -> Option<&Object>` closure through `resolve_fn`, which never says why. A read that takes an object that doesn't read for none spells it out where it's meant, saying why: `.resolve(id).ok().flatten()`, or one of `pdf_objects::access`' accessors, which read as PDFium's `GetDirect` and its kin do.
- **`Streams`**: Extends `Resolve` with `decoded(id, limit)` to return decrypted, filter-decoded stream bytes up to `limit`. Use `pdf_objects::WithStreams` to pair a closure resolver with a stream-decoding function in tests or custom callers.

### Strict ISO 32000-2 vs. Viewer (`PDFium`) Reading Modes
Real-world PDFs often violate ISO 32000-2 while rendering fine in viewers. Several crates support both policies explicitly:
- **Strict / ISO mode (`Rules::Iso`, `ccitt::Reading::Strict`):** Follows ISO 32000-2 syntax and structure rules (in `pdf-structure`, the verified recovery and filters decoded by qpdf's reading); the default of every library crate, used by checkers (`pdf-lint`). (`ccitt` also provides `Reading::Tiff` for TIFF 6.0 §10 Compression 2 framing.)
- **PDFium mode (`Rules::Pdfium`, `ccitt::Reading::Pdfium`):** Emulates PDFium's forgiving behavior (pinned to **`chromium/8152`** and verified against recorded outputs in `tests/pdfium/`); used by viewer-style callers (`pdfs`, the one crate that defaults to it).
- **One policy per reading:** `pdf_structure::read::Options::rules` picks how a file's tokens are parsed, its filters decoded and its damage recovered, together; a library crate takes `Rules` as an argument, in its place in a call's signature (below), and hard-codes `Rules::Pdfium` in a public call only where the call is named and documented as PDFium's own (such as `pdf_semantics::pages::counted`).
- **Signatures:** a public call takes, in order, the resolver (`objects`); its targets (a page, a form and its field and widget); a cache (`&pdf_fonts::Fonts`, as `pdf_gfx::interpret` and `encode` take it); `Rules`; its options and what it shows; `&mut Budget`; and the sink last, each dropping what it doesn't take. `pdfs`' page functions and `pdf_fonts::shown` take the cache right after the resolver, and are left so.

### Non-Fatal `Fault`s vs. Hard `Error`s (and Zero Panics)
- **No panics on untrusted input:** Every parser, decoder, tree walker, and font/content reader is bounded, and returns a typed error, or reads on with a fault, where a bound stops it.
- **Limits by what each is for (`pdf_objects::limits`):** every limit is one of four kinds, and only the first is the caller's to set.
  1. **Hostile input:** `Bounds { stream_bytes, memory, work }`, `Bounds::DEFAULT` 256 MiB a stream or decoded item, 2 GiB of memory a call, and 2^30 units of work a call. A call makes one `Budget` of them and hands it down as `&mut Budget` through every crate it reaches (after the rules and options, before the sink; a lazy iterator owns one and gives it back, `into_budget`); running out is `BudgetExhausted`, wrapped as the crate's `Error::Budget` where the cap it replaced was an error, or the same fault and partial read where it degraded. One item past `stream_bytes` is refused alone. A reading's cache of decoded streams keeps at most `memory` in all, in its own scope. A read past a reading's own `Bounds` (a stream past `stream_bytes`, an object in an object stream they cut off) says `Why::Bounds`, which a reading opened again with larger bounds reads; one at a constant says `Why::Capped`, which nothing a caller sets moves. No crate keeps a cap of this kind of its own but for what parsing one object builds, which pdf-objects' parser bounds by its own `parse::Limits` (2^25 values an object) and pdf-content-streams by `VALUES` for an operand read as an object, apart from `Bounds`. pdf-lint's own numbers (its color check's and content's work, its font budget, its trees' nodes) are `Bounds` it makes, but for its content budget (`Options::content_budget`), which it counts itself.
  2. **A rule of the API (constant):** such as `pdf_raster::MAX_PIXELS`, 8K's area a render.
  3. **Where PDFium or ISO 32000 stops (constant):** such as `pdf_semantics::PAGE_DEPTH` and `PAGES`, and `pdf_content_streams::FORM_DEPTH`.
  4. **What an engine or the stack can't do (constant):** such as `pdf_objects::parse::NESTING` and `pdf_objects::limits::HOPS`.

  A constant is read through a crate-private `Caps` seam that the crate's tests and fuzz body set small where reaching the constant itself is too costly.
- **Fault sinks (`pdf_objects::fault::Sink<F>`):** Recoverable spec departures (e.g., bad stream `/Length`, duplicate dict keys, malformed dates, damaged filter checksums) are reported with byte/object locations (`Place` / `Span`, or `DecodedSpan` for offsets in a stream's decoded data, as an XMP packet's or an inline image's) to a `Sink`. Passing `&mut ()` disables fault collection and skips fault-only work at zero cost while producing the exact same parsed result. A reader that hands its reads to `pdf_objects::access` maps each fault with its place (`fault::map_sink`), so it tells its own faults, at its own places, in its own order; a cache (`pdf_fonts::Fonts`) keeps a font's faults only for a caller whose sink wants them.
- **The read triage (`Unreadable::triage`):** a reader takes an object that doesn't read for absent only where the file damaged it (`Triage::Damaged`, told as a fault); past the caller's limit is `Triage::Limit`, the crate's limit error; every other reason, and any `Why` added later, propagates (`Triage::Propagate`), never read as none.
- **The use rule (`Unreadable::goes_without`):** stream data a reader uses (an image, a soft mask, a pattern's cell, a Type 3 glyph, an annotation's appearance, a font program or CMap, a color lookup) is gone without, and told, where the file broke it (`Damaged`, or a `Filter` the reader doesn't take), as PDFium draws without it. A site may also go without one item past `stream_bytes` (`Limit`), and keeps its own outcome where the budget runs out; every other reason fails the call.
- **Errors wrap by one rule:** a variant that adds nothing to a lower error is `#[error(transparent)]` (with `#[from]` where no kind of it is routed first), so it keeps that error's words and `source()`; one that adds context keeps the cause as `#[source]`, its words not repeating it. A crate that reads through a lower one as part of its own read names the lower crate's named kinds as its own (an `Unreadable` its `Unreadable`, a `Budget` its `Budget`, a cap its `Limit`); only what has no name of its own goes to a transparent arm that keeps the lower error (`pdf_annots::Error::Semantics`, `pdf_forms::Error::Annots` and `Fonts`, `pdf_gfx::Error::Font`). `pdf-raster` and `pdfs`, which call the crates below them, keep each one's error whole under an arm named for that crate (`pdf_raster::Error::Gfx`, `pdfs::Error::Semantics`), so `pdfs::Error::budget()` and a caller's match find its named kinds there. A transparent arm is the error it holds, not its `source()`, so an `Unreadable` (`Why::Bounds` among its reasons) is found by matching each crate's `Unreadable` arm, not by walking `source()`. Text made from an error, a report's or an `Unreadable`'s message, is written through `pdf_objects::chain`, which joins an error and its sources by `": "` as anyhow's `{:#}` does, so each cause is said once; a caller that prints an error with `{}` gets its own words alone. Three kinds of value say what they hold in their own words and give no `source()`: a fault, and a reason a fault holds (pdf-structure's `read::Unwritten`, pdf-crypt's `Random`, a filter's or a date's error in a fault), which prints whole, as a report writes it; an error's own kind beside its place (pdf-content-streams' `Error`, pdf-gfx's `Unwritable`, pdf-raster's `LimitKind`, pdf-crypt's `Error`); and a variant that holds data beside a cause it adds no words to (`Unread::ContainerHeader`). `pdf_objects::serialize::Refused::Encrypt` writes its encryptor's error in its words, as `Encrypt::Error` need only print.

### Byte Spans & Copy-on-Write Serialization
- `pdf_objects::Object` pairs a `Value` with an optional byte `Span`, and `Dict` preserves original entry order and duplicate keys.
- Mutating an `Object` via `value_mut` or `as_*_mut` clears the `Span` on the edited node and its ancestors. When `pdf-structure` saves an edited document, untouched objects with intact `Record` hashes can be copied directly from the source bytes, while modified objects are serialized fresh.

### Security & `Debug` / `tracing` Hygiene
- `pdf-crypt` wipes keys, password buffers, and cipher schedules on drop via `zeroize`.
- Public `Debug` implementations and optional `tracing` spans across the workspace **never** include file plaintext, stream bytes, keys, or passwords (only counts, offsets, and IDs). Unit tests actively assert this.

## 3. Essential Commands

Run development checks via [`just`](justfile):

| Command | Purpose |
|---|---|
| `just fmt` | Check formatting (`cargo fmt --all` to fix). |
| `just clippy` | Run Clippy with `-D warnings` across workspace feature combinations. |
| `just test-unit` | Run workspace unit/integration tests via `cargo-nextest` (no doctests). |
| `just test` | Run unit tests (`cargo-nextest`) and doctests across default, `--no-default-features`, and extra features. |
| `just doc` | Build rustdoc with `RUSTDOCFLAGS="-D warnings"` across feature combinations. |
| `just test-pdfium` | Verify generated cases, doc build pins, CMYK LUT, and live PDFium (`chromium/8152`) suites. |
| `just test-qpdf` | Run ignored cross-checks against pinned `qpdf` 12.4.2. |
| `just fuzz <target>` | Run libFuzzer target on nightly (see `fuzz/Cargo.toml`). |
| `just ci` | Full local CI suite (requires `cargo-nextest`, Rust 1.92, nightly `rust-src`, and cross targets). |

## 4. Repository & Test Invariants (Watch Out!)

Several automated tests enforce strict consistency across code and documentation:

1. **Feature-matrix compilation & rustdoc (`just clippy`, `just test`, `just doc`):**
   Crates are tested and documented with `--no-default-features` (e.g., `pdf-color` with and without `icc`, `pdf-images` without default features and with `icc`/`simd`/`zlib-rs`, `pdf-semantics` without `clock`, `pdf-linearize` without `family`, `pdf-fonts` without `programs` and with `embed` alone, `pdf-gfx`, `pdf-annots`, and `pdf-forms` without `programs`/`text-layout`, `pdf-gfx` and `pdf-forms` with `embed` alone and with `embed` and `text-layout`, `pdf-raster` without `programs`/`text-layout`/`icc`, `pdfs` without default features, with `images` alone, with `raster` alone, with `embed` alone, and with `pdfium` alone, `pdf-filters` with only `zlib-rs`). Avoid unguarded `[`intra_doc_links`]` or doctests that reference feature-gated items when those features are off.
2. **README doctests & `lib.rs` first-example parity:**
   Each library crate compiles its `README.md` via `#[cfg(doctest)] #[doc = include_str!("../README.md")]`. In `pdfs`, `pdf-raster`, `pdf-forms`, `pdf-annots`, `pdf-gfx`, `pdf-fonts`, `pdf-images`, `pdf-crypt`, `pdf-linearize`, `pdf-semantics`, and `pdf-content-streams`, a unit test asserts that the **first** ` ```rust ` block in `README.md` matches the **first** ` ``` ` block in `src/lib.rs` (`//!`) line-for-line.
3. **README URLs & license links:**
   Published crates test that `README.md` contains exact GitHub `https://` links to `LICENSE-APACHE` and `LICENSE-MIT` (`LICENSE-APACHE` alone in `pdf-arlington` and `pdf-lint`, which are Apache-2.0 alone; and in `pdf-fonts`, exact links to `` [`FTL.TXT`](...) `` and `` [`assets/afm/MustRead.html`](...) ``), contains no `](../` relative paths, and in several crates uses `https://` for every Markdown link.
4. **`pdf-lint` CLI `--help` sync:**
   `crates/pdf-lint/tests/cli.rs` asserts that the ` ```text ` block immediately under `## The command line` in `crates/pdf-lint/README.md` matches `pdf-lint --help` output byte-for-byte (and stays within 80 columns).
5. **PDFium `chromium/8152` pin check (`oracle/pdfium.py` & `oracle/cmyk_lut.py`):**
   Every crate with a `tests/pdfium/` directory (`pdf-tokenizer`, `pdf-objects`, `pdf-structure`, `pdf-content-streams`, `pdf-semantics`, `pdf-color`, `pdf-fonts`, `pdf-gfx`, `pdf-annots`, `pdf-forms`, `pdf-linearize`) must include the exact phrase `as of chromium/8152` in its `README.md`, and any `as of chromium/NNNN` mention in any workspace crate's `README.md`, `src/`, or `tests/` (including `pdf-images`, `pdf-raster`, `pdf-raster-oracle`, and `pdfs`) must match the recorded `chromium-NNNN.txt` file.
6. **MSRV & Workspace Dependencies:**
   Published library crates target **`rust-version = "1.92"`**. Pre-release crates in `[workspace.dependencies]` use exact version pins (`=0.1.0-alpha.N`), and `just _package` enforces a strict allowlist of packaged files (`src/**/*.rs`, `README.md`, `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`, plus `pdf-fonts` assets and `pdf-arlington`'s build script and model files).
