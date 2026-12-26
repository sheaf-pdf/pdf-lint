# pdfs

Read, inspect, edit, and write PDF files through a single Rust dependency.

`pdfs` combines a modular family of PDF crates behind an ergonomic, viewer-compatible API: open files lazily from disk or memory, inspect pages and metadata, extract text and fonts, draw new pages in Standard 14 or embedded TrueType and OpenType fonts, encrypt with AES-256, linearize for fast web viewing, or append incremental updates. Every underlying crate in the family is also re-exported at the root (`pdfs::structure`, `pdfs::objects`, `pdfs::gfx`, `pdfs::annots`, etc.) at matching versions when you need low-level control; the longer `pdfs::pdf_structure`, `pdfs::pdf_objects` and the rest remain and name the same crates.

## Quickstart: Write and Read Page Text

`pdfs::open(path)` opens a file on disk using positional reads (without loading the entire file into memory), and `pdfs::from_bytes` opens an in-memory buffer. Objects are parsed lazily on first access and cached safely across threads:

```rust
use pdfs::prelude::*;

// Create a one-page PDF in memory so this example runs standalone.
let mut doc = Document::new();
let page = doc.add_page(Rect::LETTER);
page.begin_text();
page.font(standard_font(Std14::Helvetica), 24.0);
page.text_move(72.0, 700.0);
page.show(&Std14::Helvetica.codes("Hello, world").unwrap());
page.end_text();
let file = doc.to_bytes().unwrap();

// Open the PDF and extract text from each page.
let pdf = pdfs::from_bytes(file).unwrap();
let pages = pdf.pages().unwrap();
assert_eq!(pages.len(), 1);
for page in &pages {
    assert_eq!(page.geom().media_box, Rect::LETTER);
    let shown = page.text().unwrap();
    assert_eq!(shown.text(), "Hello, world");
    assert!(shown.is_whole());
}
```

`Page::text` extracts strings in content-stream drawing order (including nested Form XObjects), while `Page::text_page` and `Page::search` (`text-layout` feature, enabled by default) reconstruct spatial reading order with synthetic spaces/newlines, `unicode-bidi` RTL reordering, selection quads, and search. `Page::geom` computes normalized page boundary boxes and closed-form `PageSpace <-> ViewSpace` transforms, `Page::interpret` runs the bounded graphics/text state machine to stream placed paths, glyph origins/quads, images, shadings, clips, and marked content, `Page::encode` re-encodes streams into position-independent `Tm` + `Td` operations, and `Page::content` returns the page's decoded, concatenated content streams and parsed operators.

## Drawing Pages with Standard 14 Fonts

`Document::add_page` returns a `ContentWriter` for drawing shapes and text. Shared resources (such as fonts) are automatically deduplicated when saving. `Std14::codes` encodes Unicode strings into a Standard 14 font's single-byte encoding and returns an error if a character cannot be represented:

```rust
use pdfs::prelude::*;

let mut doc = Document::new();
for title in ["Größe", "Café €5"] {
    let page = doc.add_page(Rect::LETTER);
    page.fill_color(Color::rgb8([0, 82, 155]));
    page.rect(0.0, 742.0, 612.0, 50.0);
    page.paint(Paint::Fill);
    page.fill_color(Color::Gray(0.0));
    page.begin_text();
    page.font(standard_font(Std14::TimesRoman), 18.0);
    page.text_move(72.0, 700.0);
    page.show(&Std14::TimesRoman.codes(title).unwrap());
    page.end_text();
}
assert!(Std14::TimesRoman.codes("漢字").is_err());
let file = doc.to_bytes().unwrap();

let pdf = pdfs::from_bytes(file).unwrap();
let pages = pdf.pages().unwrap();
let titles: Vec<String> = (pages.iter())
    .map(|page| page.text().unwrap().text())
    .collect();
assert_eq!(titles, ["Größe", "Café €5"]);
```

For text beyond a Standard 14 font's single-byte encoding (CJK, Hebrew, Arabic, symbols past the Basic Multilingual Plane), `Document::embed_font` (`embed` feature, enabled by default) embeds a TrueType or CFF-outline OpenType program: `EmbeddedFont::codes` encodes any string its `cmap` maps, `Canvas::text_box` lays text out in it (and `Canvas::text_box_in` in a `WithFallback` of a Standard 14 font and it, each character in the first that has it), and each save writes the program subset to the glyphs drawn, with a `/ToUnicode` map so the text reads back. An annotation's text is drawn in it too: `pdfs::annots::BuiltAnnot::free_text_with_font` and `redact_with_font` (`text-layout` feature) take `font.res()` and `&font`, and `Document::add_annot` writes their appearance streams naming the font. It also puts the font in the form's default resources (`/AcroForm /DR /Font`, a form made where the document has none) under the name the annotation's `/DA` gives (`/Helv` by default), or under the first free one after it (`/Helv1`) where that name is another font's, which `/DA` is then written to name: a viewer that draws the text again from `/DA` draws it in the same font.

`Document::save(path)` writes compressed output (Flate-encoded cross-reference and object streams by default; customizable via `Document::save_options`) under the document's own version, PDF 1.7 for a new one, raised to at least 1.5, which cross-reference and object streams need. `Document::claim` and `Document::set_metadata` attach XMP metadata and conformance claims, while `Document::set_info`, `Document::set_outlines`, `Document::set_page_labels`, `Document::add_embedded_file`, and `Document::set_catalog_view` author `/Info` dictionaries, bookmarks, page labels, embedded/associated files, and viewer preferences, through [pdf-semantics](https://crates.io/crates/pdf-semantics)' writes into a store but for `/Info`, each reading the catalog it changes by the read triage before it writes anything (read back via `Pdf::metadata`, `Pdf::outlines`, `Pdf::page_labels`, `Pdf::embedded_files`, `Pdf::associated_files`, `Pdf::optional_content`, and `Pdf::catalog_view`; `Pdf::document_scripts` finds the document's own scripts, which nothing here runs).

## Encryption and Linearization

`Document::encrypt` configures AES-256 encryption with user ("open") and owner ("permissions") passwords via `Protection`. `Document::save_linearized` writes a linearized ("Fast Web View") PDF so viewers can render the first page over HTTP before downloading the whole file:

```rust
use pdfs::prelude::*;

let mut doc = Document::new();
for n in 1..=3 {
    let page = doc.add_page(Rect::LETTER);
    page.begin_text();
    page.font(standard_font(Std14::Helvetica), 12.0);
    page.text_move(72.0, 720.0);
    page.show(&Std14::Helvetica.codes(&format!("Page {n}")).unwrap());
    page.end_text();
}
// "reader" can open the document without print permission; "owner" has full access.
let reader = Password("reader").prepared().unwrap();
let owner = Password("owner").prepared().unwrap();
let mut protection = Protection::new(&reader);
protection.owner = Some(&owner);
protection.permissions = Permissions::ALL.without(Permissions::PRINT);
doc.encrypt(&protection).unwrap();
let mut file = Vec::new();
let options = doc.linearize_options();
doc.save_linearized_to(&mut file, &options).unwrap();

// Opening without a password leaves encrypted content locked.
let locked = pdfs::from_bytes(&file[..]).unwrap();
assert_eq!(*locked.encryption(), Encryption::Locked);

// Opening with the user password unlocks content and reports permissions.
let passwords = [Password("reader")];
let mut opening = Options::DEFAULT;
opening.passwords = &passwords;
let pdf = opening.from_bytes(&file[..]).unwrap();
let Encryption::Opened { permissions, .. } = pdf.encryption() else {
    panic!("not opened");
};
assert!(!permissions.contains(Permissions::PRINT));
let third = pdf.pages().unwrap().get(2).unwrap().text().unwrap();
assert_eq!(third.text(), "Page 3");
let verdict = pdf.linearized().unwrap();
assert!(verdict.linearized && verdict.holds && verdict.judged_whole);
```

You can also unlock an already-opened locked `Pdf` later with `Pdf::unlock`. Passwords are only borrowed during key derivation and never stored.

## Editing Existing Files and Incremental Updates

`Pdf::edit` creates an editable `Document` backed by the original file. `Document::save_update` appends only modified or newly added objects as a PDF incremental update, while `Document::save` writes a clean full file (preserving existing encryption unless changed with `Document::decrypt` or `Document::encrypt`):

```rust
use pdfs::prelude::*;

let mut doc = Document::new();
let page = doc.add_page(Rect::LETTER);
page.begin_text();
page.font(standard_font(Std14::Helvetica), 12.0);
page.show(&Std14::Helvetica.codes("First").unwrap());
page.end_text();
let file = doc.to_bytes().unwrap();

// Edit the existing PDF and emit only the incremental update bytes.
let read = pdfs::from_bytes(&file[..]).unwrap();
let mut edited = read.edit().unwrap();
let page = edited.add_page(Rect::new(0.0, 0.0, 400.0, 300.0));
page.begin_text();
page.font(standard_font(Std14::Courier), 12.0);
page.show(&Std14::Courier.codes("Second").unwrap());
page.end_text();
let mut update = Vec::new();
edited.save_update_to(&mut update).unwrap();

// Concatenating the original bytes and the update yields a two-page PDF.
let updated = pdfs::from_bytes([&file[..], &update[..]].concat()).unwrap();
let pages = updated.pages().unwrap();
let texts: Vec<String> = (pages.iter())
    .map(|page| page.text().unwrap().text())
    .collect();
assert_eq!(texts, ["First", "Second"]);
```

A `Document` is also an object store of its objects ([pdf-objects](https://crates.io/crates/pdf-objects)' `ObjectStore`), so a plan of [pdf-annots](https://crates.io/crates/pdf-annots)' or [pdf-forms](https://crates.io/crates/pdf-forms)' is written into it by the crate that made it: `BuiltAnnot::apply`, `FlattenPlan::apply` and `default_resources::register` put what they write as given, where `Document::add_annot` and `Document::flatten_page`, which write through the same calls, deflate each new stream. `FlattenPlan::apply` also takes the `Balance` of the page's `q`s and `Q`s, which `Document::flatten_page` counts itself: take each operation of `Page::content` with `Balance::take`, as `Balance::default()` is only for content known to balance. A page added is in it once `Document::page_ids` or a save has placed it.

`save_update(path)` verifies file identity before appending so it will never corrupt a file modified since it was opened. Full saves refuse to overwrite the same file handle a positional `pdfs::open` is actively reading; to overwrite a file in place, load it into memory first with `pdfs::from_bytes(std::fs::read(path)?)`.

## Rendering Pages and Extracting Images

With the default `raster` and `images` features, `Page::render_pixmap` (or `Page::render` when you also want `RenderSummary`) rasterizes pages or tiles into a `Pixmap` and encodes PNG bytes via `Pixmap::to_png()`, `Page::images` lists drawn Image XObjects and inline images, `Page::decode_image` decodes any Image XObject into `RgbaImage`, and `RenderBackend` lets applications swap at runtime between pure-Rust `RustBackend` and dynamic-library `PdfiumBackend` (`pdfium` feature):

```rust
#[cfg(feature = "raster")]
{
    use std::sync::Arc;
    use pdfs::prelude::*;

    let mut doc = Document::new();
    let p = doc.add_page(Rect::new(0.0, 0.0, 144.0, 72.0));
    p.fill_color(Color::rgb8([24, 112, 200]));
    p.rect(0.0, 0.0, 144.0, 72.0);
    p.paint(Paint::Fill);
    let bytes = doc.to_bytes().unwrap();

    let pdf = pdfs::from_bytes(&bytes[..]).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap();
    let pixmap = page.render_pixmap(&RenderOpts::dpi(72.0)).unwrap();
    assert_eq!((pixmap.width(), pixmap.height()), (144, 72));
    assert_eq!(pixmap.pixel_rgba8(72, 36), Some([24, 112, 200, 255]));
    let png_bytes = pixmap.to_png().unwrap();
    assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    // Or drive rendering through the object-safe `RenderBackend` trait:
    let backend: &dyn RenderBackend = &RustBackend::new();
    let rendered = backend.open(Arc::new(bytes), &[]).unwrap();
    assert_eq!(rendered.page_count(), 1);
}
```

## Architecture & Re-exported Crates

Many of the high-level methods on `Pdf`, `Page`, and `Document` are also available as standalone functions in `pdfs::file`, `pdfs::page`, and `pdfs::build` over lower-level traits. When you need finer control, drop down to the re-exported crates directly through `pdfs`, each under its short name (`pdfs::gfx`) and its `pdf_`-prefixed name (`pdfs::pdf_gfx`) alike:

- **[pdf-tokenizer](https://crates.io/crates/pdf-tokenizer)** — `pdfs::tokenizer`. Zero-copy, `no_std` PDF lexer (`Rules::Iso` and `Rules::Pdfium`).
- **[pdf-objects](https://crates.io/crates/pdf-objects)** — `pdfs::objects`. Owned PDF objects with byte spans, object parser/writer, text string codecs, and `Resolve` / `Streams` traits.
- **[pdf-filters](https://crates.io/crates/pdf-filters)** — `pdfs::filters`. Standard stream filter decoders and Flate encoder (`miniz_oxide` and `zlib-rs`).
- **[pdf-crypt](https://crates.io/crates/pdf-crypt)** — `pdfs::crypt`. Standard security handler (RC4, AES-128, AES-256), password preparation, and permission flags.
- **[ccitt](https://crates.io/crates/ccitt)** — `pdfs::ccitt` (also `pdfs::pdf_ccitt`). `no_std` CCITT fax codec (ITU-T T.4 Group 3 and T.6 Group 4): encoder and decoder of packed 1-bit rows (`encode`, `Encoder`; `decode`, `decode_into`, `scan`, `Decoder`), read strictly or as PDFium reads them (`Reading::Strict` and `Reading::Pdfium`), and PDF `/CCITTFaxDecode` parameters in `ccitt::pdf`.
- **[pdf-structure](https://crates.io/crates/pdf-structure)** — `pdfs::structure`. Cross-reference tables/streams, object streams, lazy `Reading`, in-memory `Document`, and full/incremental writers (`Pdf::reading`, `Document::structure`).
- **[pdf-color](https://crates.io/crates/pdf-color)** — `pdfs::color`. Color space parsing, §7.10 functions, and CIE/ICC evaluation.
- **[pdf-images](https://crates.io/crates/pdf-images)** — `pdfs::images` (`images` feature, default). Image XObject and inline image decoding (`Page::decode_image`), mask compositing, pixel scrubbing, clean Flate/JPEG re-encoding, and Group 4 (`CCITTFaxDecode`) encoding of 1-bit samples (`encode_ccitt_g4`).
- **[pdf-content-streams](https://crates.io/crates/pdf-content-streams)** — `pdfs::content_streams`. Content stream lexing, typed operators, graphics-state balance, splicing, and `ContentWriter`.
- **[pdf-semantics](https://crates.io/crates/pdf-semantics)** — `pdfs::semantics`. Dates, name/number trees, page trees, destinations, actions, outlines, page labels, embedded/associated files, optional content groups, viewer preferences, `/Info` dictionaries, and XMP metadata/conformance packets.
- **[pdf-fonts](https://crates.io/crates/pdf-fonts)** — `pdfs::fonts`. Font dictionaries, encodings, CMaps, `/ToUnicode`, embedded font programs, Standard 14 metrics, text extraction, and TrueType and CFF-outline OpenType font subsetting and embedding.
- **[pdf-gfx](https://crates.io/crates/pdf-gfx)** — `pdfs::gfx`. 2D PDF geometry (`PageGeom`), bounded graphics and text state interpreter, position-independent content re-encoder, spatial `TextPage` / search, and vector/text `Canvas` (with multiline `text_box`).
- **[pdf-annots](https://crates.io/crates/pdf-annots)** — `pdfs::annots`. Page annotations (`Page::annots`, or `Page::annots_each` past one that doesn't read), typed subtype inspection, `/AP` placement and synthesis, `BuiltAnnot` / `AnnotMut` builders, reply threads, and zero-I/O page flattening (`Document::flatten_page`).
- **[pdf-forms](https://crates.io/crates/pdf-forms)** — `pdfs::forms`. Interactive forms (`Pdf::form`): the `/AcroForm` field tree with inherited types, flags, values, and default appearances, each field's widgets and where they are on the pages (by PDFium's rules, those only a page lists among them), a check box or radio button field's rules for what a press or a value turns on (`group`), the appearance a text field's, a button's, or a choice field's widget without one shows (`appearance`), and, with the `xfa` feature, a form's XFA copy (`Pdf::xfa`).
- **[pdf-signatures](https://crates.io/crates/pdf-signatures)** — `pdfs::signatures` (`signatures` feature, off by default). Digital signatures (`Pdf::signatures`, `Pdf::check_signatures`, `Pdf::signature_permits`, `Pdf::usage_rights`): which a file has, what each one's dictionary says, what its `/ByteRange` covers, whether those bytes are as they were signed, what it permits after it, and what a change would do to it (`sig_impact`). It says of none that it's valid.
- **[pdf-raster](https://crates.io/crates/pdf-raster)** — `pdfs::raster` (`raster` feature, default). Pure-Rust 2D PDF page, tile, Form XObject, annotation, and interactive form rasterizer (`Page::render`, `RenderedDoc` on `Pdf`, `RustBackend`).
- **[pdf-linearize](https://crates.io/crates/pdf-linearize)** — `pdfs::linearize`. Linearized PDF layout engine, hint tables, and validator.

## Key Guarantees

- **Viewer defaults, validator opt-in:** `Options::DEFAULT` uses forgiving PDFium-compatible parsing (as of chromium/8152) and `zlib-rs` with zero-overhead silent fault handling. Switching to strict validation takes three fields on a copy of `Options::DEFAULT`: `Rules::Iso`, `Faults::Kept`, and `Backend::MinizOxide`.
- **One set of bounds (`Options::bounds`):** `Options::bounds` (pdf-objects' `Bounds`) are the only limits a caller sets: they bound what the reading decodes, one stream and in all, and each call that spends what a file may make as large as it likes (a page's fonts, text, drawing and images, a render, a form, signatures and their checks, a tree's walk, a linearization, an edited document's reads of itself) is given a budget of them of its own; how deep a tree nests, and how many pixels a render draws (`pdf_raster::MAX_PIXELS`, 7680 × 4320 by area, on every engine), are each crate's constants. Untrusted or hostile files return typed errors or partial-read markers (`Shown::unread`, `Verdict::judged_whole`) and never panic.
- **Opt-in spec diagnostics:** Methods with `_with` suffixes (`pages_with`, `info_with`, `claims_with`) stream recoverable spec departures to any `fault::Sink`, and `linearized_with` gives a linearization's findings to pdf-linearize's `check::Sink`.
- **Explicit lock & decode states:** Password-locked streams fail with `Why::Locked` (never returning raw ciphertext as text), and damaged/unsupported content streams are recorded explicitly (`Concat::undecoded`, `Unread::Undecoded`). Document permission flags (`Permissions`) are reported to the caller rather than enforced by `edit` or `save`.
- **Thread-safe & secret-safe:** `Pdf`, `Content`, `Document`, `EmbeddedFont`, and `Shown` are `Send + Sync`. `Debug` output never holds a password or a key and gives stream data by its length, and `tracing` spans carry numbers only.

## Cargo Features

- **`images`** *(default)* — Enable `pdfs::images` (`pdf-images`) and `Page::decode_image` / `Page::decode_image_raw`.
- **`raster`** *(default; implies `images`)* — Enable `pdfs::raster` (`pdf-raster`), `Page::render` / `Page::render_pixmap`, `RenderedDoc` on `Pdf`, and `RustBackend`. Also the document-level rendering traits, `RenderBackend` and `RenderedDoc`, with `BackendError` and `Refusal`. A backend has one open, `RenderBackend::open(source, passwords)`: `source` is the reader's own `ByteSource` behind an `Arc` (bytes in memory, a file read by position, several shared buffers as `Segments`, or a host's own), read where it is with no copy of the whole, so one source serves `from_bytes` and every engine. A failed open is `BackendError::Locked`, `BackendError::Refused` (with why, and converting back to the reader's own `Error`) or the engine's own error.
- **`programs`** *(default)* — Parse embedded font programs via `skrifa` and `cff-font` for glyph bounding boxes, heights, and fallback character mappings.
- **`text-layout`** *(default)* — Enable `Page::text_page`, `Page::search`, `unicode-bidi` RTL reordering, selection quads, and multiline `Canvas::text_box` layout via `pdf-gfx/text-layout`.
- **`clock`** *(default)* — Enable `Date::now` and `Date::from_unix` in `pdf-semantics`.
- **`icc`** *(default)* — Enable pure-Rust `ICCBased` and `/OutputIntents` profile evaluation via `pdf-color/icc` (`moxcms`).
- **`embed`** *(default)* — Enable `Document::embed_font` and `EmbeddedFont`: embed a TrueType or CFF-outline OpenType program, subset to the glyphs drawn, to draw Unicode text in, via `pdf-fonts/embed` (which brings in `subsetter` and `cff-font`), `pdf-gfx/embed` (its `ProgramFont`, which `EmbeddedFont` lays text out through), and `pdf-forms/embed` (`appearance::text_with_fallback`, a text field's value drawn in a fallback program, and its like for a choice field and a push button, with `text-layout`). With a document's `EmbeddedFont` as the fallback (`Fallback::new(font.res(), font.program())`), the glyphs `text_with_fallback` returns are given to `EmbeddedFont::record`, so the next save writes the font with them; or the value is drawn by `appearance::text` in `WithFallback::new(&field_font.layout(), &font, font.res())`, where the `EmbeddedFont` records each glyph as it's drawn.
- **`image-ends`** — Find inline DCT (JPEG) and CCITTFax image boundaries by decoding image data, matching PDFium.
- **`predefined-cmaps`** — Bundle Adobe predefined CJK CMaps (via `hayro-cmap`) for CJK fonts without `/ToUnicode`.
- **`simd`** — Enable runtime SIMD dispatch in `pdf-content-streams`, `pdf-images`, and `pdf-raster`.
- **`pdfium`** *(implies `raster`)* — Enable `pdfs::pdfium` and `pdfs::PdfiumBackend`, a `#![forbid(unsafe_code)]` dynamic-library `RenderBackend` adapter over `pdfium-render` (`=0.9.6`, `thread_safe`, `pdfium_8125` ABI, verified against `chromium/8152`, re-exported as `pdfs::pdfium::pdfium_render`). `libpdfium` is not bundled: `PdfiumBackend::bind_to_library` loads an explicit path, while `PdfiumBackend::from_env` checks `$PDF_RASTER_PDFIUM`, `$PDFIUM_LIB_DIR`, and the system dynamic loader. PDFium isn't thread-safe, so the adapter holds one fair, process-wide lock across each of its operations (an open, a page's geometry, a render, a document's drop): a `RenderedDoc` it opens is safe to use from any thread, and PDFium's part of each render runs one at a time (the pixel buffer is made and finished outside the lock). A host that calls PDFium itself through `PdfiumBackend::pdfium()` holds the same lock around those calls (`PdfiumBackend::lock`), and a thread that holds it takes it again. `PdfiumBackend::open_doc` gives a document as the adapter's `pdfium::PdfiumDoc`, a `RenderedDoc` whose `document()` is the PDFium document itself, for a host's own calls on it under the same lock, so a document drawn and asked about (its text, its form) is opened once. A page drawn without widgets (`draw.forms == false`, PDFium's matrix path) under `Viewport::Page`, `Dpi` or `Tile` is placed from PDFium's own width and height of the page, where a draw with widgets places it; placed, not drawn alike, as PDFium's two entry points may draw the same content otherwise. PDFium reads the file itself, through its custom file access over the `ByteSource`: a read the source fails is told as the source's trouble (`Refusal::Source` at open, `pdfium::Error::Source` after), never as a damaged file or a page drawn without the bytes.
- **`xfa`** — Enable `Pdf::xfa` and `pdfs::forms::xfa`: the XFA copy a form made in Adobe's designer may hold beside its `/AcroForm` fields, its packets by name, its template's fields by the names the form's own have, with their tooltips and presence, the data each is bound to, and whether that's the value the form's field has (`Xfa::compare`), as far as it can be told. Off by default, and it only reads: nothing is laid out, no script is run, and no call writes, updates or removes a form's XFA. A document edited from the file keeps the XFA as it was, whatever changed in the form's fields, and no save says so.
- **`signatures`** — Enable `pdfs::signatures` (`pdf-signatures`), `Pdf::signatures`, `Pdf::check_signatures`, `Pdf::signature_permits` and `Pdf::usage_rights`. `check_signatures` gives each signature's `SignatureCheck`: its `shape` (what its `/ByteRange` covers), its `integrity` (whether those bytes hash to the digest it holds), and its `permits`, read from the revision it signed, opened as a file of its own, never from what a later update says of it. Read the three together, and as no verdict: **none of them says that a signature is valid, or whose it is.** `signature_permits` gives the shape and what's permitted alone, with nothing hashed, so it doesn't say that the revision it read is as it was signed; and `usage_rights` what the file's usage rights grant, read in the same way. `signatures_in` finds the signatures of a form that's been read already, whose fields they index (`Signature::field`). All of a call's hashing and opening is within one budget of the file's bounds. It brings in RustCrypto's digest, CMS and RSA crates, some of them release candidates pinned exactly.
- **`tracing`** — Emit `debug`-level `tracing` spans (numeric metadata only) around major read/write operations.
- **`insecure-test-writer`** — Deterministic seeded encryption keys/IVs for reproducible tests and fuzzing only (**never** enable in production builds).

## Scope & Limitations

- **Pure-Rust renderer approximations & external `libpdfium`:** In `pdfs::raster` (`Page::render`), Gouraud-shaded triangle meshes (`ShadingType 4` and `5`) and all 16 blend modes are drawn, but Coons and tensor-product patch meshes (`ShadingType 6` and `7`) fall back to `/Background` when present, non-isolated or knockout transparency `/Group`s composite as isolated `sRGB` layers, and unembedded fonts without a `FontFallback` provider draw built-in legibility contours—each flagged via `RenderSummary::approximated` and `pdfs::raster::Fault` under `_with`. `PdfiumBackend` (`pdfium` feature) requires an external `libpdfium` shared library at runtime (`Viewport::Custom` with `draw.forms == true` is refused as `BackendError::Unsupported`).
- **Annotation & Type 3 text extraction:** `Page::text` and `Page::text_page` walk page `/Contents` and drawn Form XObjects; Type 3 glyph streams and annotation `/AP` streams are not walked automatically during text extraction (`Page::render` renders all of them visually).
- **No digital signing, and no validation of signatures:** With `signatures`, a file's signatures are read and held to its bytes; nothing checks that a signer's key made its signature, or the signer's certificate, or decides whom to trust, and nothing signs. Rewriting a signed PDF whole or linearized breaks its signatures, and an update can go past what one permits: no save asks or warns. `pdfs::signatures::sig_impact` says what a change would do to a signature, by what `Pdf::signature_permits` says it permits, for a caller to ask first.
- **Font embedding is TrueType and CFF only, without shaping:** `Document::embed_font` takes programs with TrueType (`glyf`) or CFF (`CFF `) outlines, most `.ttf`, `.otf` and `.ttc` files; CFF2-outline OpenType fonts (some variable `.otf` files) and bitmap-only fonts are refused, as are a CFF program that reads with a fault or has a glyph no cut can keep (one using `random`, calling a subroutine by a number computed as it runs, or accented by `seac`) and fonts whose licence restricts embedding unless the caller says it has the right. Text is drawn one glyph per character in the order given (no ligatures, kerning, or right-to-left reordering), and justified `text_box` lines in an embedded font are laid out flush left, since PDF word spacing applies only to single-byte codes.
- **Standard 14 `/Widths` in PDF 2.0:** Standard 14 font dictionaries omit `/Widths` (valid in PDF 1.0–1.7; PDF 2.0 requires explicit `/Widths`).
- **XMP replacement:** `Document::claim` writes a fresh XMP packet and refuses catalogs that already have a `/Metadata` stream.

## Stability

`pdfs` is currently in alpha (`=0.1.0-alpha.1`). Pin the exact version in `Cargo.toml` (`pdfs = "=0.1.0-alpha.1"`), as alpha releases may introduce breaking API changes documented in `CHANGELOG.md`. Requires Rust **1.92** or later.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
