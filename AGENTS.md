# Architecture & Contributor Guide (`AGENTS.md`)

This document gives developers and coding agents a fast mental model of the workspace architecture, cross-crate traits, design conventions, and test invariants.

## 1. Which Crate Should You Touch?

- **Building an application or high-level workflow?** Start in **[`pdfs`](crates/pdfs)**. It wraps the entire library family behind ergonomic `Pdf`, `Page`, and `Document` types and re-exports every underlying crate under its unprefixed name (`pdfs::gfx`, `pdfs::annots`, `pdfs::forms`, `pdfs::structure`, `pdfs::objects`, etc.); the `pdf_*` paths (`pdfs::pdf_gfx`, `pdfs::pdf_structure`, etc.) remain and name the same crates.
- **Working on PDF validation / CLI reporting?** Look at **[`pdf-lint`](crates/pdf-lint)** (rule orchestration, baseline/incremental diffing, CLI/JSON output) and **[`pdf-arlington`](crates/pdf-arlington)** (TSV grammar loader and predicate evaluator). `pdf-lint`'s library API is its own alone: it checks a file's bytes, re-exports no crate and names no other crate's type (`crates/pdf-lint/api.txt`, which `just api` holds it to), so the crates under it are named as themselves.
- **Working on a specific PDF subsystem?** Crates are layered strictly bottom-up with no circular dependencies. The drawing is illustrative: a line runs down from a crate to one it depends on, dashed where the dependency is optional (a feature's), and a line that crosses another doesn't join it; a dependency on a crate that one of the crate's other dependencies takes is left out. What each crate depends on is the table in "Layering" below, which a test holds to `cargo metadata`.

```text
                     ┌───────────────┐                         ┌───────────────┐
                     │     pdfs      │                         │   pdf-lint    │
                     └─┬─────┬───┬───┘                         └─┬─────┬─────┬─┘
                   ┌───┘     ┆   └──────┬─────┐       ┌──────┬───┘     │     └──────────────┐
                   │         ▼          │     ▼       ▼      │         │                    ▼
                   │ ┌───────────────┐  │ ┌───────────────┐  │         │            ┌───────────────┐
                 ┌─│─┤  pdf-raster   │  │ │ pdf-linearize ├┐ │         │            │ pdf-arlington │
                 │ │ └───────┬───────┘  │ └─┬─────┬─────┬─┘│ │         │            └───────────┬───┘
                 │ ├───┐     │        ┌┄│┄┄┄┘     ┆     ┆  │ │         │                        │
                 │ │   ▼     ▼        ┆ │         ┆     ┆  │ │         │                        │
                 │ │ ┌───────────────┐┆ │         ┆     ┆  │ │         │                        │
                 │ │ │   pdf-forms   │┆ │         ┆     ┆  │ │         │                        │
                 │ │ └───────┬───────┘┆ │         ┆     ┆  │ │         │                        │
                 │ │         │        ┆ │         ┆     ┆  │ │         │                        │
                 │ │         ▼        ┆ │         ┆     ┆  │ │         │                        │
                 │ │ ┌───────────────┐┆ │         ┆     ┆  │ │         │                        │
                 │ │ │  pdf-annots   │┆ │         ┆     ┆  │ │         │                        │
                 │ │ └───────┬───────┘┆ │         ┆     ┆  │ │         │                        │
                 │ │         │        ┆ │         ┆     ┆  │ │         │                        │
                 │ │         ▼        ┆ │         ┆     └┄┄┼┄│┄┄┄┐     │                        │
                 │ │ ┌───────────────┐┆ │         ┆        │ │   ┆     │                        │
                 │ │ │    pdf-gfx    ├┆─│─────────┆────────│─│───┆─┐   │                        │
                 │ │ └───────┬───────┘┆ │         ┆        │ │   ┆ │   │                        │
            ┌────┘ │         │     ┌──┆─│─────────┆─┬──────│─┘   ┆ │   │                        │
            ▼      │         ▼     ▼  ┆ │         ▼ ▼      │     ▼ ▼   ▼                        │
┌───────────────┐  │ ┌───────────────┐┆ │ ┌───────────────┐│   ┌───────────────┐                │
│  pdf-images   │  │┌┤   pdf-fonts   │┆ └►│ pdf-structure ││   │ pdf-semantics │                │
└─────────┬─────┘  │┆└─────────┬─────┘┆   └───────┬─────┬─┘│   └──┬────────────┘                │
          ├────────│┆──┐       │      ┆           │     │  │      │                             │
          │        │┆  ▼       ▼      ▼           │     └──│──────│───┬──────────┐              │
          │        │┆┌─────────────────────┐      │        │┌─────┘   │          │              │
          │   ┌┄┄┄┄│┆┤ pdf-content-streams │      │        ││         │          │              │
          │   ┆    │┆└───────┬───────────┬─┘      │        ││         │          │              │
    ┌─────│───┆────┘┆        │   ┌───────│────────│────────││─────────│──────────│──────────────┘
    ▼     ▼   ▼     ┆        ▼   ▼       │        │        ││         ▼          │
┌───────────────┐   ┆┌───────────────┐   │        │        ││  ┌───────────────┐ │
│     ccitt     │   ┆│   pdf-color   │   │        │  ┌─────┘│  │   pdf-crypt   │ │
└───────────────┘   ┆└───────────┬───┘   │        │  │  ┌───┘  └───────────────┘ │
                    ┆            └───────│───┐    │  │  │                        │
                    ┆                    │   ▼    ▼  ▼  ▼                        │
                    ┆                    │┌───────────────┐                      │
                    ┆                    ││  pdf-objects  ├┄┄┄┄┄┄┄┐              │
                    ┆                    │└───────┬───────┘       ┆              │
                    ┆                    └────────│───────────────┆───┐     ┌────┘
                    ▼                             ▼               ▼   ▼     ▼
            ┌───────────────┐             ┌───────────────┐    ┌───────────────┐
            │   cff-font    │             │ pdf-tokenizer │    │  pdf-filters  │
            └───────────────┘             └───────────────┘    └───────────────┘
```

*(`ccitt` lives in its own repository at https://github.com/sheaf-pdf/ccitt and is taken from crates.io, re-exported by `pdf-images` and `pdfs`. `cff-font` depends on no member; `pdf-fonts` takes it through its `programs` feature (on by default) and its optional `embed`, which `pdfs` turns on and `pdf-lint` doesn't, and no type of it is in `pdf-fonts`' API.)*

*(Internal workspace-only crates: `crates/pdf-fixtures` provides test PDF, TrueType and CFF-outline OpenType program builders and `qpdf` oracle helpers, and holds the layering test ("Layering" below); `crates/pdf-raster-oracle` provides the `0–100` visual/ISO conformance rubric, TSV drift baselines, and live PDFium `chromium/8152` oracle suites; `crates/pdf-linearize-lopdf` tests `pdf-linearize`'s model-agnostic engine against `lopdf`.)*

### Layering

What each of the workspace's crates depends on of the family's (its members and `ccitt`), and its class, which `crates/pdf-fixtures/tests/layers.rs` holds `cargo metadata` to: a dependency the table doesn't list fails it, and so does one it lists that's gone. `?` marks an optional dependency, a feature's. The last column is what a crate's tests take beyond its dependencies, besides `pdf-fixtures` and `pdf-structure`, which any crate's tests may take.

- **zero-io:** its own code reads and writes no file, and touches neither the environment, a process, the network nor the standard streams; `just zero-io` holds its library to that. What it depends on may: `pdf-crypt` draws its keys and IVs from the operating system's random number generator through `getrandom`, which reads `/dev/urandom` where the system call is missing. It takes no io or internal crate, but `pdf-linearize`, whose optional `family` feature takes `pdf-structure`, as `pdf-lint` and `pdfs` turn on.
- **io:** reads files. `pdf-structure` reads and writes PDF files, and `pdfs` opens them through it; `pdf-lint`'s library reads an allowances file (`Allowances::read`) and the model's folder (`Model::load`), and its binary the files its command line names.
- **internal:** the workspace's own, never published (`publish = false`), and taken by a published crate's tests alone, never by its library. Not drawn above.

`pdf-tokenizer` and `pdf-crypt` take no crate of the family, not even in their tests. `pdf-objects` takes `pdf-filters` only through its own `filters` feature, without the filters' default features, so that `pdf-objects` builds without a filter's backend.

<!-- layers -->
| Crate | Class | Depends on | Its tests also take |
|---|---|---|---|
| `pdf-tokenizer` | zero-io |  |  |
| `pdf-filters` | zero-io |  |  |
| `pdf-crypt` | zero-io |  |  |
| `cff-font` | zero-io |  |  |
| `pdf-objects` | zero-io | `pdf-filters?`, `pdf-tokenizer` |  |
| `pdf-structure` | io | `pdf-crypt`, `pdf-filters`, `pdf-objects`, `pdf-tokenizer` | `pdf-semantics` |
| `pdf-fixtures` | internal | `pdf-crypt`, `pdf-filters`, `pdf-objects`, `pdf-structure`, `pdf-tokenizer` | `cff-font` |
| `pdf-semantics` | zero-io | `pdf-objects` |  |
| `pdf-content-streams` | zero-io | `ccitt?`, `pdf-color`, `pdf-filters`, `pdf-objects`, `pdf-tokenizer` |  |
| `pdf-color` | zero-io | `pdf-objects` |  |
| `pdf-images` | zero-io | `ccitt`, `pdf-color`, `pdf-content-streams`, `pdf-filters`, `pdf-objects` |  |
| `pdf-fonts` | zero-io | `cff-font?`, `pdf-content-streams`, `pdf-objects` |  |
| `pdf-gfx` | zero-io | `pdf-color`, `pdf-content-streams`, `pdf-fonts`, `pdf-objects`, `pdf-semantics` |  |
| `pdf-annots` | zero-io | `pdf-content-streams`, `pdf-fonts`, `pdf-gfx`, `pdf-objects`, `pdf-semantics` |  |
| `pdf-forms` | zero-io | `pdf-annots`, `pdf-content-streams`, `pdf-fonts`, `pdf-gfx`, `pdf-objects`, `pdf-semantics` |  |
| `pdf-raster` | zero-io | `pdf-annots`, `pdf-color`, `pdf-content-streams`, `pdf-fonts`, `pdf-forms`, `pdf-gfx`, `pdf-images`, `pdf-objects`, `pdf-semantics` |  |
| `pdf-raster-oracle` | internal | `pdf-gfx`, `pdf-raster`, `pdfs` | `pdf-annots`, `pdf-color`, `pdf-content-streams`, `pdf-fonts`, `pdf-images`, `pdf-objects`, `pdf-semantics` |
| `pdfs` | io | `ccitt`, `pdf-annots`, `pdf-color`, `pdf-content-streams`, `pdf-crypt`, `pdf-filters`, `pdf-fonts`, `pdf-forms`, `pdf-gfx`, `pdf-images?`, `pdf-linearize`, `pdf-objects`, `pdf-raster?`, `pdf-semantics`, `pdf-structure`, `pdf-tokenizer` |  |
| `pdf-linearize` | zero-io | `pdf-content-streams?`, `pdf-objects`, `pdf-semantics?`, `pdf-structure?` |  |
| `pdf-linearize-lopdf` | internal | `pdf-linearize` |  |
| `pdf-arlington` | zero-io | `pdf-color`, `pdf-objects` |  |
| `pdf-lint` | io | `pdf-arlington`, `pdf-color`, `pdf-content-streams`, `pdf-fonts`, `pdf-linearize`, `pdf-objects`, `pdf-semantics`, `pdf-structure`, `pdf-tokenizer` | `pdf-crypt` |
<!-- /layers -->

## 2. Core Cross-Crate Concepts

### Zero-I/O Domain Crates (`Resolve` and `Streams`)
Only `pdf-structure` (and `pdfs` on top of it) reads or writes PDF files, and only it, `pdfs` and `pdf-lint` read files at all: `pdf-lint`'s library reads an allowances file and the Arlington model's folder (`pdf_lint::Model::load`, which gives `pdf-arlington` the tables it read), and its binary the files its command line names ("Layering" above). Opening a document with an engine is `pdfs`'s too: the `RenderBackend` / `RenderedDoc` traits, the pure-Rust `RustBackend`, and, behind its optional `pdfium` feature, `PdfiumBackend`, which dynamically loads `libpdfium` via an explicit path, `$PDF_RASTER_PDFIUM`, `$PDFIUM_LIB_DIR`, or the OS dynamic loader and has PDFium read the file itself. Every engine opens the same `pdf_structure::read::ByteSource`. Domain crates—`pdf-color`, `pdf-semantics`, `pdf-content-streams`, `pdf-images`, `pdf-fonts`, `pdf-gfx`, `pdf-annots`, `pdf-forms`, `pdf-raster`, and `pdf-arlington`—operate over two traits defined in [`pdf-objects`](crates/pdf-objects):
- **`Resolve`**: Its one method, `resolve`, gives an indirect `ObjectId`'s object as `Result<Option<&Object>, Unreadable>`: `Ok(None)` where there's none (null, ISO 32000-2 7.3.10), and `Err` where it doesn't read, its `Why` saying whose the failure is: the file's (`Damaged`), the caller's limit (`Limit`), the reading's own `Bounds` (`Bounds`, which a reading opened again with larger bounds reads), a constant cap (`Capped`), a password (`Locked`), the byte source (`Source`), a filter the reader doesn't take (`Filter`), or data held nowhere (`Detached`). Implemented for `&pdf_structure::Reading`, `&pdf_structure::Document`, `&pdf_structure::WithReading`, `&dyn pdf_structure::Source`, and any `Fn(ObjectId) -> Option<&Object>` closure through `resolve_fn`, which never says why. A read that takes an object that doesn't read for none spells it out where it's meant, saying why: `.resolve(id).ok().flatten()`, or one of `pdf_objects::access`' accessors, which read as PDFium's `GetDirect` and its kin do.
- **A keyed read is `access`':** a dictionary's entry, and a value through its references, are read through `pdf_objects::access`: its typed accessors (`dict_for_with`, `name_for_with`, `integer_for_with`, ...) by the reader's `Rules`, `follow_with` and `direct_with` for a value, and `resolve_with` for a reference at a time where a reader walks a chain itself (pdf-lint's walk, which marks each object on the way); each by the read triage (`Unreadable::triage`). A chain of references is followed there, not by hand: by ISO 32000-2's rules through `pdf_objects::limits::HOPS` references at most (7.3.10), and a loop of them, however long, names no object (`access::Fault::Loop`), told apart from a chain past them, which is the reader's cap (`Why::Capped`), by reading on past `HOPS` to `LOOP_HOPS` references in all for that alone; by PDFium's, a reference at a time as its getters follow one. A reader that reads before there's a `Resolve` (pdf-structure's open, its filter chain, its metadata stream) reads through one over what it has, its own error carried beside it. Read otherwise still: what's read as written on purpose (the open's own sections before there's a resolver, the linearization dictionary's facts, an inline image's tokens), and the writers' reads of what they're about to change (pdf-content-streams' `Reserved::read` among them), which follow their own chains, `HOPS` at most, and are yet to be brought to `access`.
- **`Streams`**: Beside `Resolve`, not over it (it has no supertrait), so a reader that needs both takes both: `decoded(id, limit)` returns decrypted, filter-decoded stream bytes up to `limit`, and `decoded_standard` decodes through the leading standard filters alone, giving back the rest (an image's codec's, say). Use `pdf_objects::WithStreams` to pair a closure resolver with a stream-decoding function in tests or custom callers.

### Strict ISO 32000-2 vs. Viewer (`PDFium`) Reading Modes
Real-world PDFs often violate ISO 32000-2 while rendering fine in viewers. Several crates support both policies explicitly:
- **Strict / ISO mode (`Rules::Iso`, `ccitt::Reading::Strict`, `cff_font::Reading::Strict`):** Follows ISO 32000-2 syntax and structure rules (in `pdf-structure`, the verified recovery and filters decoded by qpdf's reading); the default of every library crate, used by checkers (`pdf-lint`). (`ccitt` also provides `Reading::Tiff` for TIFF 6.0 §10 Compression 2 framing.)
- **One policy per reading:** `pdf_structure::read::Options::rules` picks how a file's tokens are parsed, its filters decoded and its damage recovered, together; a library crate takes `Rules` as an argument, in its place in a call's signature (below), and hard-codes `Rules::Pdfium` in a public call only where the call is named and documented as PDFium's own (such as `pdf_semantics::pages::counted`).
- **A key PDFium never reads:** by `Rules::Pdfium`, an entry no getter of PDFium's reads (a viewer preference's boolean, the catalog's `/PageLayout`, an action's `/NewWindow`, a CMap's `/UseCMap`) is read as `Rules::Iso` reads it, through its chain of references and as the type the standard gives it, since nothing of PDFium's says how it would read one; `pdf_objects::access`' PDFium reading (one reference, a boolean or a name where it's written) is for the keys PDFium's getters read.
- **Signatures:** a public call takes, in order, the resolver (`objects`), or the store it writes into ("Plans and stores" below); its targets (a page, a form and its field and widget); a cache (`&pdf_fonts::Fonts`, as `pdf_gfx::interpret` and `encode` take it); `Rules`; its options and what it shows; `&mut Budget`; and the sink last, each dropping what it doesn't take. `pdfs`' page functions and `pdf_fonts::shown` take the cache right after the resolver, and are left so.
- **PDFium mode (`Rules::Pdfium`, `ccitt::Reading::Pdfium`, `cff_font::Reading::Pdfium`):** Emulates PDFium's forgiving behavior (pinned to **`chromium/8152`** and verified against recorded outputs in `tests/pdfium/`); used by viewer-style callers (`pdfs`, the one crate that defaults to it).

### Non-Fatal `Fault`s vs. Hard `Error`s (and Zero Panics)
- **No panics on untrusted input:** Every parser, decoder, tree walker, and font/content reader is bounded, and returns a typed error, or reads on with a fault, where a bound stops it.
- **Limits by what each is for (`pdf_objects::limits`):** every limit is one of four kinds, and only the first is the caller's to set.
  1. **Hostile input:** `Bounds { stream_bytes, memory, work }`, `Bounds::DEFAULT` 256 MiB a stream or decoded item, 2 GiB of memory a call, and 2^30 units of work a call. A call makes one `Budget` of them and hands it down as `&mut Budget` through every crate it reaches (after the rules and options, before the sink; a lazy iterator owns one and gives it back, `into_budget`); running out is `BudgetExhausted`, wrapped as the crate's `Error::Budget` where the cap it replaced was an error, or the same fault and partial read where it degraded. One item past `stream_bytes` is refused alone. A reading's cache of decoded streams keeps at most `memory` in all, in its own scope. A read past a reading's own `Bounds` (a stream past `stream_bytes`, an object in an object stream they cut off) says `Why::Bounds`, which a reading opened again with larger bounds reads; one at a constant says `Why::Capped`, which nothing a caller sets moves. No crate keeps a cap of this kind of its own but for cff-font, a codec that takes no pdf-objects and so keeps its own `Limits { output, working, work }`, spent through a `Budget` of its own as `Bounds` is, and for what parsing one object builds, which pdf-objects' parser bounds by its own `parse::Limits` (2^25 values an object) and pdf-content-streams by `VALUES` for an operand read as an object, apart from `Bounds`. pdf-lint's own numbers (its color check's and content's work, its font budget, its trees' nodes) are `Bounds` it makes, but for its content budget (`Options::content_budget`), which it counts itself.
  2. **A rule of the API (constant):** such as `pdf_raster::MAX_PIXELS`, 8K's area a render.
  3. **Where PDFium or ISO 32000 stops (constant):** such as `pdf_semantics::PAGE_DEPTH` and `PAGES`, and `pdf_content_streams::FORM_DEPTH`.
  4. **What an engine or the stack can't do (constant):** such as `pdf_objects::parse::NESTING` and `pdf_objects::limits::HOPS`.

  A constant is read through a crate-private `Caps` seam that the crate's tests and fuzz body set small where reaching the constant itself is too costly.
- **Fault sinks (`pdf_objects::fault::Sink<F>`):** Recoverable spec departures (e.g., bad stream `/Length`, duplicate dict keys, malformed dates, damaged filter checksums) are reported with byte/object locations (`Place` / `Span`, or `DecodedSpan` for offsets in a stream's decoded data, as an XMP packet's or an inline image's) to a `Sink`. Passing `&mut ()` disables fault collection and skips fault-only work at zero cost while producing the exact same parsed result. A reader that hands its reads to `pdf_objects::access` maps each fault with its place (`fault::map_sink`), so it tells its own faults, at its own places, in its own order; a cache (`pdf_fonts::Fonts`) keeps a font's faults only for a caller whose sink wants them. A fault enum that `pdf-lint` reads says each fault's kind (`Fault::kind()`, a fieldless `FaultKind`, `FindingKind` in `pdf-linearize`'s check, with `ALL` and a stable kebab-case `name()`), made from one list of its variants by the crate's `kinds!` macro (`src/kinds.rs`, the same text in each crate that has it).
- **The read triage (`Unreadable::triage`):** a reader takes an object that doesn't read for absent only where the file damaged it (`Triage::Damaged`, told as a fault); past the caller's limit is `Triage::Limit`, the crate's limit error; every other reason, and any `Why` added later, propagates (`Triage::Propagate`), never read as none.
- **The use rule (`Unreadable::goes_without`):** stream data a reader uses (an image, a soft mask, a pattern's cell, a Type 3 glyph, an annotation's appearance, a font program or CMap, a color lookup) is gone without, and told, where the file broke it (`Damaged`, or a `Filter` the reader doesn't take), as PDFium draws without it. A site may also go without one item past `stream_bytes` (`Limit`), and keeps its own outcome where the budget runs out; every other reason fails the call.
- **Errors wrap by one rule:** a variant that adds nothing to a lower error is `#[error(transparent)]` (with `#[from]` where no kind of it is routed first), so it keeps that error's words and `source()`; one that adds context keeps the cause as `#[source]`, its words not repeating it. A crate that reads through a lower one as part of its own read names the lower crate's named kinds as its own (an `Unreadable` its `Unreadable`, a `Budget` its `Budget`, a cap its `Limit`); only what has no name of its own goes to a transparent arm that keeps the lower error (`pdf_annots::Error::Semantics`, `pdf_forms::Error::Annots` and `Fonts`, `pdf_gfx::Error::Font`). `pdf-raster` and `pdfs`, which call the crates below them, keep each one's error whole under an arm named for that crate (`pdf_raster::Error::Gfx`, `pdfs::Error::Semantics`, which holds each module's error of pdf-semantics' as an arm of `pdf_semantics::Error`), so `pdfs::Error::budget()`, `pdfs::Error::unreadable()` and a caller's match find its named kinds there. A transparent arm is the error it holds, not its `source()`, so an `Unreadable` (`Why::Bounds` among its reasons) is found by matching each crate's `Unreadable` arm, not by walking `source()`: `unreadable()` matches those arms, then walks `source()` for one an error holds as its cause. Text made from an error, a report's or an `Unreadable`'s message, is written through `pdf_objects::chain`, which joins an error and its sources by `": "` as anyhow's `{:#}` does, so each cause is said once; a caller that prints an error with `{}` gets its own words alone. Three kinds of value say what they hold in their own words and give no `source()`: a fault, and a reason a fault holds (pdf-structure's `read::Unwritten`, pdf-crypt's `Random`, a filter's or a date's error in a fault), which prints whole, as a report writes it; an error's own kind beside its place (pdf-content-streams' `Error`, pdf-gfx's `Unwritable`, pdf-raster's `LimitKind`, pdf-crypt's `Error`); and a variant that holds data beside a cause it adds no words to (`Unread::ContainerHeader`). `pdf_objects::serialize::Refused::Encrypt` writes its encryptor's error in its words, as `Encrypt::Error` need only print. `pdf-lint`'s library is the exception to naming a lower crate's error: its API names no other crate's type, so where it adds no words to one (`pdf_lint::grammar::LoadError::Model`, pdf-arlington's) it holds it transparently as a `Box<dyn Error + Send + Sync>`, the words and `source()` the lower error's, and its type no part of pdf-lint's API: a caller prints it, and isn't told to downcast it; it has no public `From` of a lower type, and a file that doesn't open is its own `OpenError`.

### Byte Spans & Copy-on-Write Serialization
- `pdf_objects::Object` pairs a `Value` with an optional byte `Span`, and `Dict` preserves original entry order and duplicate keys.
- Mutating an `Object` via `value_mut` or `as_*_mut` clears the `Span` on the edited node and its ancestors. When `pdf-structure` saves an edited document, untouched objects with intact `Record` hashes can be copied directly from the source bytes, while modified objects are serialized fresh.

### Plans and stores
- **`ObjectStore` (`pdf_objects::store`):** where a writer puts the objects it makes and changes, value by value: `lookup` reads an object as `Resolve::resolve` does, `reserve` gives a new number, `put` replaces a whole object, and `add` does both. Nothing is lent to change in place, it's object-safe, and it holds no policy: no `Rules`, budget or sink, and a put can't fail, so a store that may refuse what it's given holds the refusal and gives it when the call ends (pdfs' private store, which deflates each new stream put without a filter, holds the first deflate that fails). Its read isn't named `get`, which `pdf_structure::Source::get` is. `Stored` reads a store as a `Resolve`, through every accessor; `Overlay` is a store over any `Resolve`, its puts held beside it and never written into it, which a caller commits whole through `put` (a `reserve` gives no number a store holds, and a `put` takes any); `pdf_structure::Document` is one, and so is `pdfs::Document`, of its structure's objects as they stand (pages added are in it once `page_ids` or a save has placed them), a stream put held as given. A copy-on-write, transactional or undo-history store of a host's implements it alike.
- **A writer reads, then puts:** what it reads of the store it reads by the read triage, and all of it before its first put, so a call that fails has changed nothing.
- **Resources are written once a store:** pdf-content-streams' `Res::object_in` writes a resource through a `HashMap<Res, ObjectId>` the caller keeps beside the store (pdfs' `Document` keeps one), and `ResourceNeeds::bound` and `bind` bind what content draws with into a `/Resources` of its own or one there already, copying a dictionary given by reference before changing it.
- **The cache's rule:** an entry of that cache is true only while the store holds what was put at its number, so a store that rolls back (a transaction dropped, a step undone) rolls its cache back with it, and a store whose put was refused takes out the entries at the numbers it reserved in the call, as pdfs' does. A cache kept past a rollback names objects that aren't there.
- **Each plan is applied by its own crate:** pdf-annots writes an appearance (`SynthesizedAp::apply`), a built annotation onto a page (`BuiltAnnot::apply`) and a page's flattening (`FlattenPlan::apply`), and pdf-forms puts a built annotation's font in the form's default resources (`default_resources::register`, before the annotation's apply) and makes a widget's appearance one to write (`From<Appearance> for SynthesizedAp`). A target is the number of the object that is the dictionary (the page, the catalog), never a reference to it: the object is read whole, changed through `as_dict_mut`, and put back whole, and one that holds no dictionary is the crate's own error (`pdf_annots::Error::NoPage`, `pdf_forms::Error::NoCatalog`).
- **pdfs writes through them:** `pdfs::build::add_annot` and `flatten_page` (and `Document`'s) find the page, and the catalog where there's a font to register, as they always have (`Error::NoPageTree`, `Error::NoCatalog`), and give the applies the object at the end of the chain of references the number names; then call `register` and the applies through pdfs' private store, which deflates each new stream it's given and puts back as given what it didn't number. pdfs has no writer of its own of an annotation, an appearance or a flattening. A caller that applies a plan to a `pdfs::Document` keeps a cache of its own; the document's is for its pages and the annotations it adds.

### Security & `Debug` / `Display` / `tracing` Hygiene
- **Secrets never print.** Keys, passwords and cipher state are held in types whose `Debug` gives no bytes, and `pdf-crypt` wipes keys, password buffers and cipher schedules on drop via `zeroize`, as `pdf_lint::Password` wipes the password it's given.
- **Output is bounded.** Stream data, decoded bytes, pixels, font programs, ICC profiles and the input print as a length. A string or a name prints escaped, its first 64 bytes. A type holding a whole document, page tree or form prints counts and object numbers; `pdf_structure::Document` doesn't yet, and prints each object, its strings and data by their length, until that crate's `Debug`s are brought to the rule.
- **Otherwise a value prints itself.** `derive(Debug)` is the default, and every public type has a `Debug` (`missing_debug_implementations`); a hand-written `Debug` says in its doc which rule it is for. `pdf_objects` offers a structure-only view (`Object::structure`) for callers that must not log text.
- **A message (`Display`) is one line for a person.** It may quote the key, name or word at fault, through `pdf_objects::fault::quote`, escaped and cut at 40 bytes. Match an error's variant and fields, never its text.
- **The crates write nothing by themselves:** no stdout or stderr and no `dbg!` in a library (clippy's `print_stdout`, `print_stderr` and `dbg_macro`, which a test may break: `clippy.toml`), and the optional `tracing` spans carry numbers only.

## 3. Essential Commands

Run development checks via [`just`](justfile):

| Command | Purpose |
|---|---|
| `just fmt` | Check formatting (`cargo fmt --all` to fix). |
| `just clippy` | Run Clippy with `-D warnings` across workspace feature combinations. |
| `just zero-io` | Hold the zero-io crates' libraries to reading no file, environment, process, network or standard stream (`ci/zero-io/clippy.toml`). |
| `just test-unit` | Run workspace unit/integration tests via `cargo-nextest` (no doctests). |
| `just test` | Run unit tests (`cargo-nextest`) and doctests across default, `--no-default-features`, and extra features. |
| `just doc` | Build rustdoc with `RUSTDOCFLAGS="-D warnings"` across feature combinations. |
| `just test-pdfium` | Hold the crates' PDFium sets to PDFium through `pdfium-oracle`, at the version and the build (`chromium/8152`) `pdfium-oracle.lock` pins: each set's `cases.py` writes the cases committed, every `as of chromium/N` names the locked build, every recorded answer is PDFium's, and `pdf-color`'s CMYK LUT is PDFium's grid; then `pdf-raster-oracle`'s live suites (requires `pdfium-oracle` on `PATH` or in `PDFIUM_ORACLE`, at the version the lock names, Python 3, and Linux x86_64; `PDFIUM_ORACLE_LIB` names a build `pdfium-oracle fetch --build N` fetched, to ask it all). |
| `just pdfium-answers` | Write each PDFium set's cases anew from its `cases.py`, and its answers at the locked build (`chromium-N.txt`), for `git diff` to show what moved: when cases are added, and at a bump. |
| `just test-qpdf` | Run ignored cross-checks against pinned `qpdf` 12.4.2. |
| `just api` | Hold `pdf-lint`'s public API, its types' derived impls among it, to `crates/pdf-lint/api.txt`, and to naming no other crate's items (requires `cargo-public-api` 0.52.0 and `nightly-2026-10-16`; not part of `just ci`). |
| `just fuzz <target>` | Run libFuzzer target on nightly (see `fuzz/Cargo.toml`). |
| `just ci` | Full local CI suite (requires `cargo-nextest`, Rust 1.92, nightly `rust-src`, cross targets, and `pdfium-oracle` at the version `pdfium-oracle.lock` names, with Python 3). |

Every recipe builds without incremental state, as CI does: the justfile exports `CARGO_INCREMENTAL=0` unless it's set (`CARGO_INCREMENTAL=1 just …` keeps it). Every build of the workspace, a recipe's or cargo's by hand, keeps line tables alone of its debug info in the dev and test profiles (`[profile.dev]` in `Cargo.toml`, and in `fuzz/Cargo.toml`, a workspace of its own; `CARGO_PROFILE_DEV_DEBUG=full` for a debugger), but for `just package`'s, which builds each crate as it's packaged, without the workspace's profiles, and so with full debug info. A build with other settings is a second set of artifacts beside the first, not a rebuild of it. CI keeps the dependencies' builds in GitHub's cache, saved by its weekly run and a run by hand on main alone, so that the repository's caches stay well under GitHub's 10 GB beside the fuzz corpora; a cache added to a workflow is saved as rarely, its size said beside it.

## 4. Repository & Test Invariants (Watch Out!)

Several automated tests enforce strict consistency across code and documentation:

1. **Feature-matrix compilation & rustdoc (`just clippy`, `just test`, `just doc`):**
   Crates are tested and documented with `--no-default-features` (e.g., `pdf-color` with and without `icc`, `pdf-images` without default features and with `icc`/`simd`/`zlib-rs`, `pdf-semantics` without `clock`, `pdf-linearize` without `family`, `pdf-fonts` without `programs` and with `embed` alone, `pdf-gfx`, `pdf-annots`, and `pdf-forms` without `programs`/`text-layout`, `pdf-gfx` and `pdf-forms` with `embed` alone and with `embed` and `text-layout`, `pdf-raster` without `programs`/`text-layout`/`icc`, `pdfs` without default features, with `images` alone, with `raster` alone, with `embed` alone, and with `pdfium` alone, `pdf-filters` with only `zlib-rs`). Avoid unguarded `[`intra_doc_links`]` or doctests that reference feature-gated items when those features are off.
2. **README doctests & `lib.rs` first-example parity:**
   Each library crate compiles its `README.md` via `#[cfg(doctest)] #[doc = include_str!("../README.md")]`. In `pdfs`, `pdf-raster`, `pdf-forms`, `pdf-annots`, `pdf-gfx`, `pdf-fonts`, `pdf-images`, `pdf-crypt`, `cff-font`, `pdf-linearize`, `pdf-semantics`, `pdf-content-streams`, and `pdf-objects`, a unit test asserts that the **first** ` ```rust ` block in `README.md` matches the **first** ` ``` ` block in `src/lib.rs` (`//!`) line-for-line.
3. **README URLs & license links:**
   Published crates test that `README.md` contains exact GitHub `https://` links to `LICENSE-APACHE` and `LICENSE-MIT` (`LICENSE-APACHE` alone in `pdf-arlington` and `pdf-lint`, which are Apache-2.0 alone; and in `pdf-fonts`, exact links to `` [`FTL.TXT`](...) `` and `` [`assets/afm/MustRead.html`](...) ``), contains no `](../` relative paths, and in several crates uses `https://` for every Markdown link.
4. **`pdf-lint` CLI `--help` sync:**
   `crates/pdf-lint/tests/cli.rs` asserts that the ` ```text ` block immediately under `## The command line` in `crates/pdf-lint/README.md` matches `pdf-lint --help` output byte-for-byte (and stays within 80 columns).
5. **PDFium `chromium/8152` pins (`pdfium-oracle`; `pdfium-oracle.toml` and `.lock`):**
   `pdfium-oracle.lock` pins the PDFium build (pdfium-binaries' `chromium/8152`, its archive's and its library's SHA-256s) and the tool's version (`tool`), and `pdfium-oracle.toml` names the sets, the pin check's files, and `pdf-color`'s CMYK LUT. `just test-pdfium` (the tool's `cases`, `check`, and `cmyk-lut`) fails where a set's `cases.py` writes other cases than those committed; where a crate with a set (`pdf-tokenizer`, `pdf-objects`, `pdf-structure`, `pdf-content-streams`, `pdf-semantics`, `pdf-color`, `pdf-fonts`, `pdf-gfx`, `pdf-annots`, `pdf-forms`, `pdf-linearize`), or `pdf-images`, `pdf-raster`, or `pdfs`, doesn't say `as of chromium/8152` in its `README.md` (`pdf-raster-oracle` in its `README.md` or its Rust); where any `as of chromium/NNNN` in a workspace crate's `README.md`, or in a `.rs` file of its `src/` or `tests/`, names another build; where a set is recorded at another build, or an answer isn't the one recorded; and where `crates/pdf-color/src/cmyk_lut.rs` isn't PDFium's grid. `pdf-raster-oracle`'s `PINNED_CHROMIUM_BUILD` is the lock's `build`, read when the crate is built, and its tests hold the config's sets to every `crates/*/tests/pdfium` folder.
6. **Layering (`crates/pdf-fixtures/tests/layers.rs`):**
   `cargo metadata` must agree with the table in "Layering" (section 1) row for row: each crate's dependencies on the family's crates exactly, optional ones marked; what its tests take beyond those; its class; the rules under the table; and `just zero-io`'s list of crates, which is the zero-io class. A dependency added or dropped is a row of the table changed in the same commit.
7. **Lints (`[workspace.lints]`, `clippy.toml`, `ci/zero-io/clippy.toml`):**
   Every member takes the workspace's lints (`[lints] workspace = true`): no unsafe code, every public item documented and with a `Debug`, and no library printing or leaving a `dbg!` (a test may; `pdf-lint`'s binary allows its stderr where it writes it). `just zero-io` denies the zero-io crates' libraries the calls and types `ci/zero-io/clippy.toml` lists, with default features, with every feature, and as the fuzz targets build them.
8. **Fault kinds & finding codes (`kinds!`, `crates/pdf-lint/codes.txt`):**
   A variant added to a fault enum `pdf-lint` reads (`pdf-color`'s, `pdf-fonts`', `pdf-semantics`' and `pdf-content-streams`' `Fault`, the last's `ErrorKind`, `pdf-linearize`'s `check::Finding`, `pdf-structure`'s `read::Fault` and `write::KeptOut`) doesn't build until it's in that crate's `kinds!` list, with its name, its variant's in kebab case (`each_kind_is_named_as_its_variant`). It then fails `pdf-lint`'s `check::code::tests::every_kind_of_every_crates_faults_is_placed` until the check's placement for that enum names it (`placement`, `stop_placement`, `read_placement`, `packed_placement`), and, where the placement makes a finding of it, `the_codes_are_those_listed` until `crates/pdf-lint/codes.txt` has its code: the test prints the list as it is now, which is the file's new text. The list is `Code::all()`'s; a code renamed or gone is a breaking change of `pdf-lint`'s, said in its CHANGELOG.
9. **`pdf-lint`'s API list (`just api`, `crates/pdf-lint/api.txt`):**
   A public item or a derive added to, changed in or taken from `pdf-lint`'s library fails CI's Published API job until the list is taken again (`just api-list > crates/pdf-lint/api.txt`, with `cargo-public-api` 0.52.0 on `nightly-2026-10-16`), and an item of another crate in the API fails it whatever the list says.
10. **MSRV & Workspace Dependencies:**
   Published library crates target **`rust-version = "1.92"`**. Pre-release crates in `[workspace.dependencies]` use exact version pins (`=0.1.0-alpha.N`), and `just _package` enforces a strict allowlist of packaged files (`src/**/*.rs`, `README.md`, `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`, plus `pdf-fonts` assets and `pdf-arlington`'s build script and model files).
