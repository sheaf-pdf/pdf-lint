//! Read, inspect, edit, and write PDF files through one dependency.
//!
//! `pdfs` provides a high-level, viewer-compatible API on top of a modular
//! family of PDF crates, and re-exports every crate in the family at matching
//! versions ([`structure`], [`objects`], [`fonts`], [`gfx`], [`annots`], [`forms`], etc.)
//! so you can drop down to lower-level APIs whenever needed. Each is there
//! under its own crate name too ([`pdf_structure`], [`pdf_objects`], etc.),
//! and both paths name the same items.
//!
//! # Overview
//!
//! - **Open files lazily** via [`open`] (positional disk reads on Unix/Windows)
//!   or [`from_bytes`] (in-memory buffers or custom [`pdf_structure::ByteSource`]s),
//!   configured with [`Options`]. Objects are parsed on demand and cached
//!   safely across threads on [`Pdf`].
//! - **Inspect and render pages, geometry, annotations, images, and graphics**
//!   with [`Pdf::pages`], [`Page::geom`], [`Page::annots`], [`Page::content`],
//!   [`Page::images`], [`Page::interpret`], [`Page::encode`],
//!   `Page::decode_image` / `Page::decode_image_raw` (`images` feature), and
//!   `Page::render` / `Page::render_pixmap` (`raster` feature): 2D page
//!   transforms, annotations/links/destinations, placed paths, glyph
//!   origins/quads, images, shadings, clips, marked content,
//!   position-independent content re-encoding, and pure-Rust 2D page and tile
//!   rasterization.
//! - **Extract text and fonts** with [`Page::text`] and [`Page::fonts`] in
//!   content-stream order, or use `Page::text_page` and `Page::search`
//!   (`text-layout` feature) for spatial reading order, `unicode-bidi` RTL
//!   reordering, selection quads, and search.
//! - **Read document metadata and catalog structures** including version,
//!   [`Pdf::encryption`], `/Info` dictionary, XMP metadata and conformance
//!   claims, bookmarks ([`Pdf::outlines`]), page labels ([`Pdf::page_labels`]),
//!   embedded/associated files ([`Pdf::embedded_files`],
//!   [`Pdf::associated_files`]), optional content ([`Pdf::optional_content`]),
//!   viewer preferences ([`Pdf::catalog_view`]), the document's own scripts,
//!   found and never run ([`Pdf::document_scripts`]), the interactive form's
//!   field tree ([`Pdf::form`]) and its XFA copy (`Pdf::xfa`, `xfa` feature),
//!   and linearization validity ([`Pdf::linearized`]).
//! - **Find a file's signatures** with `Pdf::signatures`, and with
//!   `Pdf::check_signatures` what each covers, whether the bytes it covers are
//!   as they were signed, and what it permits, read from the revision it signed
//!   (`signatures` feature); `Pdf::signature_permits` says the last alone, with
//!   nothing hashed. Whether one is valid, or whose it is, isn't answered.
//! - **Create, edit, encrypt, and linearize** documents via [`Document::new`]
//!   or [`Pdf::edit`]: draw pages with [`standard_font`] and [`pdf_gfx::Canvas`]
//!   (including multiline `Canvas::text_box` under `text-layout`), draw Unicode
//!   text in a TrueType or CFF-outline OpenType font embedded with
//!   `Document::embed_font` (`embed` feature) and subset to the glyphs drawn at
//!   each save, author `/Info`, XMP metadata/claims, bookmarks, page labels,
//!   attachments, and viewer preferences, encrypt with AES-256, and save whole,
//!   linearized, or as an incremental update. A [`Document`] is a pdf-objects
//!   [`ObjectStore`](pdf_objects::store::ObjectStore) too, so a plan of
//!   pdf-annots' or pdf-forms' is written into it by the crate that made it.
//! - **Use standalone trait functions** in [`page`](mod@page),
//!   [`file`](mod@file), and [`build`](mod@build) over your own
//!   [`pdf_structure::Reading`] or [`pdf_structure::Document`]. Import common
//!   types in one line with [`prelude`].
//!
//! What a file's reading decodes is bounded by [`Options::bounds`], the only
//! limits a caller sets: each call that spends what a file may make as large
//! as it likes is given a budget of them of its own, and how deep a tree or
//! content nests is each crate's constant. Errors unify into [`Error`].
//! Untrusted files never cause panics. Methods ending in
//! `_with` report recoverable spec departures to a
//! [`fault::Sink`](pdf_objects::fault::Sink) (and [`Pdf::linearized_with`] a
//! linearization's findings to pdf-linearize's
//! [`check::Sink`](pdf_linearize::check::Sink)), while plain methods skip
//! fault collection at zero cost.
//!
//! # Crates
//!
//! Every `pdf-*` crate of the family is re-exported at the root under two
//! names, its own and the one without `pdf_` (and [`ccitt`] under its own name
//! and its compatibility alias [`pdf_ccitt`]); both name the same crate, so an
//! item reached through either path is the same item.
//!
//! | Short name | `pdf_*` name | What it holds |
//! |---|---|---|
//! | [`tokenizer`] | [`pdf_tokenizer`] | The lossless, zero-copy `no_std` lexer, under ISO 32000-2's rules and PDFium's. |
//! | [`objects`] | [`pdf_objects`] | Object values with byte spans, the object parser and writer, text string codecs. |
//! | [`filters`] | [`pdf_filters`] | The standard stream filter decoders and the Flate encoder. |
//! | [`crypt`] | [`pdf_crypt`] | The standard security handler: decrypting and password-encrypting files. |
//! | [`ccitt`] | [`pdf_ccitt`] | The `no_std` CCITT fax codec: a Group 4 (ITU-T T.6) and Group 3 (ITU-T T.4) encoder and decoder of packed 1-bit rows, the decoder reading strictly or as PDFium does, and the `/CCITTFaxDecode` parameters in `ccitt::pdf`. |
//! | [`structure`] | [`pdf_structure`] | File structure: lazy positional reading, in-memory documents, full and incremental writers. |
//! | [`color`] | [`pdf_color`] | Color space parsing, §7.10 functions, CIE/ICC evaluation, and resource lookup. |
//! | `images` | `pdf_images` | *(with `images`)* Image XObject and inline image decoding, mask compositing, pixel scrubbing, Flate/JPEG re-encoding, and Group 4 encoding of 1-bit samples. |
//! | [`content_streams`] | [`pdf_content_streams`] | Content stream lexing, typed operators, graphics-state checks, splicing, and writing. |
//! | [`semantics`] | [`pdf_semantics`] | Dates, name and number trees, page trees, destinations, actions, `/Info`, and XMP claims. |
//! | [`fonts`] | [`pdf_fonts`] | Font dictionaries, encodings, CMaps, font programs, Standard 14 metrics, text extraction, TrueType and CFF-outline OpenType embedding. |
//! | [`gfx`] | [`pdf_gfx`] | 2D geometry, the graphics and text state interpreter, the content re-encoder, the canvas, `/DA` strings. |
//! | [`annots`] | [`pdf_annots`] | Annotations, appearance synthesis, builders, reply threads, and page flattening. |
//! | [`forms`] | [`pdf_forms`] | Interactive forms: the field tree, inherited field values, widgets, button groups' rules, and text, button, and choice fields' appearances. |
//! | `signatures` | `pdf_signatures` | *(with `signatures`)* Digital signatures: what each one's dictionary says, what its `/ByteRange` covers, whether those bytes are as they were signed, and what it permits after it; not whether it's valid. |
//! | `raster` | `pdf_raster` | *(with `raster`)* Pure-Rust 2D PDF page, tile, Form XObject, annotation, and form rasterizer (`Page::render`, `RenderedDoc`, `RustBackend`). |
//! | [`linearize`] | [`pdf_linearize`] | The linearized ("Fast Web View") layout engine, hint tables, and validator. |
//!
//! # Features
//!
//! - **`images`** and **`raster`** *(enabled by default; `raster` implies `images`)*:
//!   enable `pdfs::images` (`Page::decode_image`) and `pdfs::raster`
//!   (`Page::render`, `RenderedDoc` on [`Pdf`], `RustBackend`).
//! - **`programs`**, **`text-layout`**, **`clock`**, and **`icc`** *(enabled by default)*:
//!   parse embedded font programs via `skrifa` and `cff-font`, assemble
//!   `TextPage` spatial reading order / search / multiline `Canvas` layout,
//!   enable `Date::now` / `Date::from_unix` in `pdf-semantics`, and evaluate
//!   `ICCBased` / `/OutputIntents` profiles via `moxcms`.
//! - **`embed`** *(enabled by default)*: embed a TrueType or CFF-outline
//!   OpenType program in a document, subset to the glyphs its pages draw, and
//!   draw Unicode text in it (`Document::embed_font`, `EmbeddedFont`), through
//!   pdf-fonts' `embed`; with pdf-gfx's (`ProgramFont`, which an
//!   `EmbeddedFont` lays text out through) and pdf-forms'
//!   (`appearance::text_with_fallback`), each with `text-layout`, which none of
//!   them turns on. Programs with CFF2 or bitmap-only outlines are refused,
//!   text is drawn a character at a time without shaping, and justified text
//!   in an embedded font is laid out flush left.
//! - **`image-ends`**, **`predefined-cmaps`**, **`simd`**, and **`pdfium`**: decode
//!   inline DCT/CCITTFax images to find their end, bundle Adobe predefined CJK
//!   CMaps, enable runtime CPU SIMD in `pdf-content-streams`, `pdf-images`, and
//!   `pdf-raster`, and enable the `pdfium` module's `PdfiumBackend` (a thin
//!   `RenderBackend` adapter over `pdfium-render` `=0.9.6`).
//! - **`xfa`** *(off by default)*: read an interactive form's XFA copy, its
//!   packets, its template's fields and their data, and whether its values are
//!   the form's own (`Pdf::xfa`, `pdfs::forms::xfa`). It only reads.
//! - **`signatures`** *(off by default)*: find a file's signatures and check
//!   what each covers against the file's bytes (`Pdf::signatures`,
//!   `Pdf::check_signatures`, `Pdf::signature_permits`, `Pdf::usage_rights`,
//!   `pdfs::signatures`). It brings in RustCrypto's digests, CMS and RSA
//!   crates, some of them release candidates.
//! - **`tracing`**: emit `debug`-level `tracing` spans (numeric counts and
//!   lengths only, never file content).
//! - **`insecure-test-writer`**: deterministic seeded encryption keys and IVs
//!   for tests and fuzzing only (never enable in production).
//!
//! # Quickstart
//!
//! ```
//! use pdfs::prelude::*;
//!
//! // Create a one-page PDF in memory so this example runs standalone.
//! let mut doc = Document::new();
//! let page = doc.add_page(Rect::LETTER);
//! page.begin_text();
//! page.font(standard_font(Std14::Helvetica), 24.0);
//! page.text_move(72.0, 700.0);
//! page.show(&Std14::Helvetica.codes("Hello, world").unwrap());
//! page.end_text();
//! let file = doc.to_bytes().unwrap();
//!
//! // Open the PDF and extract text from each page.
//! let pdf = pdfs::from_bytes(file).unwrap();
//! let pages = pdf.pages().unwrap();
//! assert_eq!(pages.len(), 1);
//! for page in &pages {
//!     assert_eq!(page.geom().media_box, Rect::LETTER);
//!     let shown = page.text().unwrap();
//!     assert_eq!(shown.text(), "Hello, world");
//!     assert!(shown.is_whole());
//! }
//! ```

#[cfg(feature = "raster")]
pub use backend::{BackendError, Refusal, RenderBackend, RenderedDoc, RustBackend};
pub use build::{AddedInvisibleText, ReplaceSummary, StripSummary, glyphless_font, standard_font};
pub use document::Document;
#[cfg(feature = "embed")]
pub use embed::EmbeddedFont;
pub use error::Error;
#[cfg(any(unix, windows))]
pub use open::open;
pub use open::{Options, from_bytes};
pub use page::{Content, NamedFont};
pub use pdf::{Page, Pages, PagesIter, Pdf};
pub use pdf_gfx::Rect;
#[cfg(feature = "pdfium")]
pub use pdfium::PdfiumBackend;
#[cfg(feature = "signatures")]
pub use signed::{SignatureCheck, SignaturePermits};

#[cfg(feature = "raster")]
mod backend;
pub mod build;
mod document;
#[cfg(feature = "embed")]
mod embed;
mod error;
pub mod file;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(test)]
mod hygiene;
mod open;
pub mod page;
mod pdf;
#[cfg(feature = "pdfium")]
pub mod pdfium;
mod phases;
pub mod prelude;
#[cfg(feature = "signatures")]
mod signed;

/// Lossless, zero-copy `no_std` PDF lexer supporting ISO 32000-2 and PDFium rules.
pub use pdf_tokenizer;
/// [`pdf_tokenizer`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_tokenizer as tokenizer;

/// Owned PDF object values with byte spans, object parser/writer, and text string codecs.
pub use pdf_objects;
/// [`pdf_objects`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_objects as objects;

/// Standard PDF stream filter decoders and Flate encoder (`miniz_oxide` and `zlib-rs`).
pub use pdf_filters;
/// [`pdf_filters`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_filters as filters;

/// Standard PDF security handler for decrypting and password-encrypting files.
pub use pdf_crypt;
/// [`pdf_crypt`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_crypt as crypt;

/// `no_std` CCITT fax codec (ITU-T T.4 Group 3 and T.6 Group 4): encoder and decoder of packed 1-bit rows, with PDF `/CCITTFaxDecode` and PDFium parameters in `ccitt::pdf`.
pub use ccitt;
/// [`ccitt`] under its compatibility alias: the same crate, so either path
/// names the same items.
pub use ccitt as pdf_ccitt;

/// PDF file structure: lazy positional reading, in-memory documents, and full/incremental writers.
pub use pdf_structure;
/// [`pdf_structure`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_structure as structure;

/// PDF color space parsing, §7.10 functions, CIE/ICC evaluation, and resource lookup.
pub use pdf_color;
/// [`pdf_color`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_color as color;

/// PDF Image XObject and inline image decoding, mask compositing, pixel scrubbing, Flate/JPEG re-encoding, and Group 4 encoding of 1-bit samples (`images` feature).
#[cfg(feature = "images")]
pub use pdf_images;
/// [`pdf_images`] under its shorter name (`images` feature): the same crate, so
/// either path names the same items.
#[cfg(feature = "images")]
pub use pdf_images as images;

/// PDF content stream lexing, typed operators, graphics-state checks, splicing, and writing.
pub use pdf_content_streams;
/// [`pdf_content_streams`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_content_streams as content_streams;

/// Common PDF structures: dates, name/number trees, page trees, destinations, actions, `/Info`, and XMP claims.
pub use pdf_semantics;
/// [`pdf_semantics`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_semantics as semantics;

/// PDF font dictionaries, encodings, CMaps, embedded font programs, Standard 14 metrics, text extraction, and TrueType and CFF-outline OpenType font embedding.
pub use pdf_fonts;
/// [`pdf_fonts`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_fonts as fonts;

/// PDF 2D geometry, bounded graphics and text state interpreter, content re-encoder, and vector/text canvas.
pub use pdf_gfx;
/// [`pdf_gfx`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_gfx as gfx;

/// PDF annotations, appearance synthesis, builders, reply threads, and zero-I/O page flattening.
pub use pdf_annots;
/// [`pdf_annots`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_annots as annots;

/// PDF interactive forms: the field tree, inherited field values, widgets,
/// button groups' rules, and text, button, and choice fields' appearances.
pub use pdf_forms;
/// [`pdf_forms`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_forms as forms;

/// Digital signatures: which a file has, what each one's dictionary says, what its `/ByteRange` covers, whether those bytes are as they were signed, and what it permits after it (`signatures` feature). Nothing here says one is valid.
#[cfg(feature = "signatures")]
pub use pdf_signatures;
/// [`pdf_signatures`] under its shorter name (`signatures` feature): the same
/// crate, so either path names the same items.
#[cfg(feature = "signatures")]
pub use pdf_signatures as signatures;

/// Pure-Rust 2D PDF page, tile, Form XObject, annotation, and interactive form rasterizer (`raster` feature).
#[cfg(feature = "raster")]
pub use pdf_raster;
/// [`pdf_raster`] under its shorter name (`raster` feature): the same crate, so
/// either path names the same items.
#[cfg(feature = "raster")]
pub use pdf_raster as raster;

/// Linearized ("Fast Web View") PDF layout engine, hint tables, and validator.
pub use pdf_linearize;
/// [`pdf_linearize`] under its shorter name: the same crate, so either path names
/// the same items.
pub use pdf_linearize as linearize;

#[cfg(test)]
mod tests {
    /// Each crate of the family is at the root under two names (its `pdf_*`
    /// name and its shorter name without `pdf_`, with `ccitt` also aliased as
    /// `pdf_ccitt`), and an item named through either is the same item: a
    /// value of one path's type is taken where the other's is asked.
    #[test]
    fn each_crate_is_under_its_short_name_and_its_own() {
        fn same<T>(_: fn(T) -> T, _: fn(T) -> T) {}
        fn id<T>(value: T) -> T {
            value
        }
        same(
            id::<crate::tokenizer::Rules>,
            id::<crate::pdf_tokenizer::Rules>,
        );
        same(
            id::<crate::objects::ObjectId>,
            id::<crate::pdf_objects::ObjectId>,
        );
        same(
            id::<crate::filters::Backend>,
            id::<crate::pdf_filters::Backend>,
        );
        same(
            id::<crate::crypt::Permissions>,
            id::<crate::pdf_crypt::Permissions>,
        );
        same(
            id::<crate::ccitt::Polarity>,
            id::<crate::pdf_ccitt::Polarity>,
        );
        same(
            id::<crate::structure::Document>,
            id::<crate::pdf_structure::Document>,
        );
        same(id::<crate::color::Family>, id::<crate::pdf_color::Family>);
        #[cfg(feature = "signatures")]
        same(
            id::<crate::signatures::Permits>,
            id::<crate::pdf_signatures::Permits>,
        );
        #[cfg(feature = "images")]
        same(
            id::<crate::images::RgbaImage>,
            id::<crate::pdf_images::RgbaImage>,
        );
        same(
            id::<crate::content_streams::ContentWriter>,
            id::<crate::pdf_content_streams::ContentWriter>,
        );
        same(
            id::<crate::semantics::date::Date>,
            id::<crate::pdf_semantics::date::Date>,
        );
        same(id::<crate::fonts::Std14>, id::<crate::pdf_fonts::Std14>);
        same(id::<crate::gfx::Canvas>, id::<crate::pdf_gfx::Canvas>);
        same(
            id::<crate::annots::BuiltAnnot>,
            id::<crate::pdf_annots::BuiltAnnot>,
        );
        same(id::<crate::forms::Cap>, id::<crate::pdf_forms::Cap>);
        #[cfg(feature = "raster")]
        same(id::<crate::raster::Pixmap>, id::<crate::pdf_raster::Pixmap>);
        same(
            id::<crate::linearize::family::Options<'static>>,
            id::<crate::pdf_linearize::family::Options<'static>>,
        );
    }

    /// The codec under both of its names is the crate pdf-images codes its
    /// Group 4 images with, so the refusal a caller names through
    /// `pdfs::ccitt` is the one pdf-images' `EncodeError::Fax` wraps.
    #[cfg(feature = "images")]
    #[test]
    fn the_codec_is_the_one_pdf_images_wraps() {
        fn same<T>(_: fn(T) -> T, _: fn(T) -> T) {}
        fn id<T>(value: T) -> T {
            value
        }
        same(
            id::<crate::ccitt::Unencodable>,
            id::<crate::images::ccitt::Unencodable>,
        );
        same(
            id::<crate::ccitt::Unencodable>,
            id::<crate::images::pdf_ccitt::Unencodable>,
        );
        same(
            id::<crate::pdf_ccitt::Unencodable>,
            id::<crate::pdf_images::ccitt::Unencodable>,
        );
        same(
            id::<crate::pdf_ccitt::Unencodable>,
            id::<crate::pdf_images::pdf_ccitt::Unencodable>,
        );
        let refused = crate::ccitt::Unencodable::Columns;
        assert_eq!(
            crate::images::EncodeError::from(refused),
            crate::images::EncodeError::Fax(refused)
        );
    }

    /// What the crate gives a caller is sent to and shared by any thread: a
    /// file being read and what's read of it, a page's content and text, a
    /// document being written, and their options, caps and errors.
    #[test]
    fn what_it_gives_is_sent_and_shared() {
        fn shared<T: Send + Sync>() {}
        shared::<crate::Pdf>();
        shared::<crate::Pdf<&[u8]>>();
        shared::<crate::Pdf<std::sync::Arc<[u8]>>>();
        #[cfg(any(unix, windows))]
        shared::<crate::Pdf<pdf_structure::read::FileBytes>>();
        shared::<crate::Pages<'_, Vec<u8>>>();
        shared::<crate::Page<'_, Vec<u8>>>();
        shared::<crate::PagesIter<'_, Vec<u8>>>();
        shared::<crate::Content>();
        shared::<crate::NamedFont>();
        shared::<pdf_fonts::Shown>();
        shared::<pdf_fonts::GlyphlessFont>();
        shared::<crate::Rect>();
        shared::<pdf_gfx::PageGeom>();
        shared::<pdf_gfx::ImageDrawn>();
        shared::<pdf_gfx::Summary>();
        shared::<pdf_gfx::EncodedPage>();
        shared::<pdf_gfx::Canvas>();
        shared::<pdf_gfx::CoordSpace>();
        shared::<pdf_gfx::TextOrder>();
        shared::<pdf_gfx::MarkedLayer>();
        shared::<pdf_gfx::PlacedWord>();
        shared::<pdf_gfx::PlacedLine>();
        shared::<pdf_gfx::InvisibleTextOpts>();
        shared::<pdf_gfx::InvisibleTextLayer>();
        shared::<pdf_gfx::InvisibleTextReport>();
        shared::<pdf_gfx::StripTarget>();
        shared::<pdf_gfx::StripOpts>();
        shared::<pdf_gfx::StrippedStreams>();
        shared::<pdf_gfx::StrippedPage>();
        shared::<crate::AddedInvisibleText>();
        shared::<crate::StripSummary>();
        shared::<crate::ReplaceSummary>();
        shared::<pdf_gfx::Error>();
        shared::<pdf_annots::Annot<'static>>();
        shared::<pdf_annots::BuiltAnnot>();
        shared::<pdf_annots::FlattenPlan>();
        shared::<pdf_annots::Cap>();
        shared::<pdf_annots::Error>();
        shared::<pdf_forms::Form<'static>>();
        shared::<pdf_forms::Field<'static>>();
        shared::<pdf_forms::Cap>();
        shared::<pdf_forms::Error>();
        #[cfg(feature = "signatures")]
        {
            shared::<pdf_signatures::Signatures<'static>>();
            shared::<pdf_signatures::Error>();
            shared::<crate::SignatureCheck>();
            shared::<crate::SignaturePermits>();
        }
        #[cfg(feature = "text-layout")]
        {
            shared::<pdf_forms::appearance::FieldFont>();
            shared::<pdf_forms::appearance::Appearance>();
            shared::<pdf_forms::appearance::Unmade>();
            shared::<pdf_gfx::TextPage>();
            shared::<pdf_gfx::TextMatch>();
            shared::<pdf_gfx::LaidOutText>();
        }
        shared::<crate::Document<'_>>();
        #[cfg(feature = "embed")]
        shared::<crate::EmbeddedFont>();
        #[cfg(all(feature = "embed", feature = "text-layout"))]
        {
            shared::<pdf_forms::appearance::Fallback<'static>>();
            shared::<pdf_forms::appearance::MadeWithFallback>();
            shared::<pdf_forms::appearance::PushWithFallback>();
            shared::<pdf_gfx::WithFallback<'static, pdf_fonts::Std14, crate::EmbeddedFont>>();
        }
        #[cfg(feature = "xfa")]
        shared::<pdf_forms::xfa::Xfa<'static>>();
        shared::<crate::Options<'_>>();
        shared::<crate::Error>();
        #[cfg(feature = "images")]
        {
            shared::<pdf_images::RawImage>();
            shared::<pdf_images::RgbaImage>();
            shared::<pdf_images::Error>();
        }
        #[cfg(feature = "raster")]
        {
            shared::<crate::RustBackend>();
            shared::<pdf_raster::Pixmap>();
            shared::<pdf_raster::RenderOpts>();
            shared::<pdf_raster::RenderSummary>();
            shared::<pdf_raster::Renderer<'_>>();
            shared::<pdf_raster::RenderCache>();
            shared::<pdf_raster::Error>();
        }
    }

    #[cfg(feature = "raster")]
    #[test]
    fn page_render_decode_image_rendered_doc_and_rust_backend_work_end_to_end() {
        use std::sync::Arc;

        use crate::pdf_images::{JpegColorSpace, encode_jpeg};
        use crate::prelude::*;

        let mut doc = Document::new();
        let img_stream = encode_jpeg(
            &[20, 120, 220, 20, 120, 220, 20, 120, 220, 20, 120, 220],
            2,
            2,
            JpegColorSpace::Rgb,
            95,
        )
        .unwrap();
        let img_id = doc.structure_mut().add(Object::from(img_stream));
        {
            let mut canvas = Canvas::new();
            canvas.fill_color(Color::rgb8([230, 50, 40]));
            canvas.fill_rect(Rect::new(10.0, 10.0, 90.0, 90.0));
            canvas.draw_xobject(
                Res::written(img_id),
                Matrix::new(20.0, 0.0, 0.0, 20.0, 20.0, 20.0),
            );
            *doc.add_page(Rect::new(0.0, 0.0, 100.0, 100.0)) = canvas.into_writer();
        }
        let bytes = doc.to_bytes().unwrap();

        let pdf = crate::from_bytes(&bytes[..]).unwrap();
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap();

        // Discover images drawn on `Page` and decode both RGBA8 and raw samples:
        let drawn_images = page.images().unwrap();
        assert_eq!(drawn_images.len(), 1);
        assert_eq!(drawn_images[0].of, ImageOf::XObject(img_id));
        let decoded = page.decode_image(img_id).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 2));
        let raw_decoded = page.decode_image_raw(img_id).unwrap();
        assert_eq!((raw_decoded.width(), raw_decoded.height()), (2, 2));

        // Direct page rasterization on `Page` (`render` and `render_pixmap` + `to_png`):
        let opts = RenderOpts::page_width(100);
        let (pix, sum) = page.render(&opts).unwrap();
        assert_eq!(page.render_pixmap(&opts).unwrap(), pix);
        assert!(pix.to_png().unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!((pix.width(), pix.height()), (100, 100));
        assert_eq!(pix.pixel_rgba8(85, 85), Some([230, 50, 40, 255]));
        assert_eq!(pix.pixel_rgba8(2, 2), Some([255, 255, 255, 255]));
        assert!(sum.reported && sum.gfx.segments >= 1 && sum.images_drawn == 1);

        // `RustBackend::open` tries multiple candidate passwords in one open:
        let mut enc_doc = Document::new();
        enc_doc.add_page(Rect::new(0.0, 0.0, 40.0, 40.0));
        let pw = Password("correct-pass").prepared().unwrap();
        enc_doc.encrypt(&Protection::new(&pw)).unwrap();
        let enc_bytes: Arc<[u8]> = Arc::from(enc_doc.to_bytes().unwrap());
        let unlocked_doc = RustBackend::new()
            .open(Arc::new(enc_bytes), &["wrong-1", "correct-pass"])
            .unwrap();
        assert_eq!(unlocked_doc.page_count(), 1);

        // `Pdf` directly implements `RenderedDoc`:
        assert_eq!(RenderedDoc::page_count(&pdf), 1);
        assert_eq!(RenderedDoc::page_geom(&pdf, 0).unwrap(), page.geom());
        let (dpix, _) = RenderedDoc::render_page(&pdf, 0, &opts).unwrap();
        assert_eq!(dpix, pix);

        // `RustBackend` (`RenderBackend` trait) + `Page::render` both honor `Options::rules`
        // (`Rules::Iso` vs `Rules::Pdfium` on CMYK cyan `(1, 0, 0, 0)`) and the area a render draws!
        let mut cmyk_doc = Document::new();
        {
            let cp = cmyk_doc.add_page(Rect::new(0.0, 0.0, 40.0, 40.0));
            cp.fill_color(Color::Cmyk([1.0, 0.0, 0.0, 0.0]));
            cp.rect(0.0, 0.0, 40.0, 40.0);
            cp.paint(Paint::Fill);
        }
        let cmyk_bytes = cmyk_doc.to_bytes().unwrap();
        let cmyk_vp = RenderOpts::with_viewport(Viewport::Page {
            width: 40,
            rotation: Rotation::R0,
        });
        let pdfium_page_px = crate::from_bytes(&cmyk_bytes[..])
            .unwrap()
            .pages()
            .unwrap()
            .get(0)
            .unwrap()
            .render(&cmyk_vp)
            .unwrap()
            .0
            .pixel_rgba8(20, 20)
            .unwrap();
        let mut iso_open = Options::DEFAULT;
        iso_open.rules = Rules::Iso;
        let iso_pdf = iso_open.from_bytes(&cmyk_bytes[..]).unwrap();
        let iso_page_px = iso_pdf
            .pages()
            .unwrap()
            .get(0)
            .unwrap()
            .render(&cmyk_vp)
            .unwrap()
            .0
            .pixel_rgba8(20, 20)
            .unwrap();
        let iso_backend_px = RustBackend::new()
            .with_options(iso_open)
            .open(Arc::new(cmyk_bytes), &[])
            .unwrap()
            .render_page(0, &cmyk_vp)
            .unwrap()
            .0
            .pixel_rgba8(20, 20)
            .unwrap();
        assert_eq!(iso_page_px, [0, 255, 255, 255]);
        assert_eq!(iso_backend_px, [0, 255, 255, 255]);
        assert!(pdfium_page_px[1] < 200, "PDFium LUT cyan != [0, 255, 255]");

        let mut iso_open = Options::DEFAULT;
        iso_open.rules = Rules::Iso;
        let iso_pdf = iso_open.from_bytes(&bytes[..]).unwrap();
        let backend = RustBackend::new().with_options(iso_open);
        let rendered_doc = backend.open(Arc::new(bytes.clone()), &[]).unwrap();
        assert_eq!(rendered_doc.page_count(), 1);
        // A tile one pixel past `MAX_PIXELS` is refused on EITHER `Page::render` OR
        // `RustBackend`, before anything is drawn:
        let past_8k = RenderOpts::with_viewport(Viewport::Tile {
            page_width: 7681,
            page_height: 7681,
            x: 0,
            y: 0,
            w: 7681,
            h: 4320,
            rotation: Rotation::R0,
        });
        assert!(matches!(
            iso_pdf
                .pages()
                .unwrap()
                .get(0)
                .unwrap()
                .render(&past_8k)
                .unwrap_err(),
            Error::Raster(crate::pdf_raster::Error::Limit(
                crate::pdf_raster::LimitKind::Pixels
            ))
        ));
        let capped_err = rendered_doc.render_page(0, &past_8k).unwrap_err();
        assert!(matches!(
            Error::from(capped_err),
            Error::Raster(crate::pdf_raster::Error::Limit(
                crate::pdf_raster::LimitKind::Pixels
            ))
        ));

        // A render spends a budget of the bounds its file was opened with, on
        // EITHER `Page::render`, `Pdf` as a `RenderedDoc` OR `RustBackend`,
        // `RenderOpts` holding none: with no work to spend, nothing is drawn,
        // the render refused at the unit its page's first content stream is.
        let mut spent = Options::DEFAULT;
        spent.bounds = crate::pdf_objects::limits::Bounds::DEFAULT.with_work(0);
        let spent_pdf = spent.from_bytes(&bytes[..]).unwrap();
        let spent_doc = RustBackend::new()
            .with_options(spent)
            .open(Arc::new(bytes.clone()), &[])
            .unwrap();
        let refusals = [
            spent_pdf
                .pages()
                .unwrap()
                .get(0)
                .unwrap()
                .render(&opts)
                .unwrap_err(),
            Error::from(RenderedDoc::render_page(&spent_pdf, 0, &opts).unwrap_err()),
            Error::from(spent_doc.render_page(0, &opts).unwrap_err()),
        ];
        for refused in refusals {
            assert!(
                matches!(
                    refused,
                    Error::Raster(crate::pdf_raster::Error::Budget(
                        crate::pdf_objects::limits::BudgetExhausted::Work { limit: 0, .. }
                    ))
                ),
                "{refused:?}"
            );
        }

        // `From<BackendError> for Error` unwraps a boxed `pdfs::Error` directly,
        // from the engine's own failure and from a refusal alike:
        let wrapped = BackendError::custom(Error::NoCatalog);
        assert!(matches!(Error::from(wrapped), Error::NoCatalog));
        let refused = BackendError::refused(Refusal::Format, Error::NoCatalog);
        assert!(matches!(Error::from(refused), Error::NoCatalog));
    }

    #[test]
    fn page_geom_interpret_encode_and_canvas_round_trip() {
        use std::ops::ControlFlow;

        use crate::pdf_gfx::{Kind, Opts};
        use crate::prelude::*;

        let mut doc = Document::new();
        {
            let mut canvas = Canvas::new();
            canvas.fill_color(Color::Gray(0.2));
            canvas.fill_rect(Rect::new(50.0, 60.0, 150.0, 110.0));
            canvas.text_at(
                standard_font(Std14::Helvetica),
                14.0,
                Point::new(72.0, 700.0),
                &Std14::Helvetica.codes("Canvas Hi").unwrap(),
            );
            *doc.add_page(Rect::LETTER) = canvas.into_writer();
        }
        let pdf = crate::from_bytes(doc.to_bytes().unwrap()).unwrap();
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap();

        let geom = page.geom();
        assert_eq!(geom.view_size().width, 612.0);
        assert_eq!(geom.view_size().height, 792.0);
        assert_eq!(geom.rotation, Rotation::R0);

        let mut path_count = 0;
        let mut glyphs = Vec::new();
        let summary = page
            .interpret(Opts::default(), |ev| {
                match ev.kind {
                    Kind::Path(_) => path_count += 1,
                    Kind::Text(show) => {
                        for g in show.glyphs() {
                            glyphs.push((g.text().unwrap().into_owned(), g.origin));
                        }
                    }
                    _ => {}
                }
                ControlFlow::Continue(())
            })
            .unwrap();
        assert_eq!(path_count, 1);
        assert_eq!(summary.glyphs, 9);
        assert_eq!(glyphs[0], ("C".to_string(), Point::new(72.0, 700.0)));

        let encoded = page.encode().unwrap();
        assert!(!encoded.content.is_empty());
        assert!(encoded.forms.is_empty());

        #[cfg(feature = "text-layout")]
        {
            let tp = page.text_page(TextPageOpts::default()).unwrap();
            assert_eq!(tp.text(), "Canvas Hi");
            let hits = page.search("canvas", SearchOpts::default()).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].chars, 0..6);
        }
    }

    #[test]
    fn annotations_destinations_and_incremental_flattening_round_trip() {
        use std::ops::ControlFlow;

        use crate::pdf_gfx::{Kind, Opts};
        use crate::prelude::*;

        let mut doc = Document::new();
        {
            let p1 = doc.add_page(Rect::LETTER);
            p1.begin_text();
            p1.font(standard_font(Std14::Helvetica), 14.0);
            p1.text_move(72.0, 700.0);
            p1.show(&Std14::Helvetica.codes("See page 2").unwrap());
            p1.end_text();
        }
        doc.add_page(Rect::LETTER);

        let ids = doc.page_ids().unwrap();
        let (p1_id, p2_id) = (ids[0].unwrap(), ids[1].unwrap());
        doc.add_annot(
            p1_id,
            BuiltAnnot::link_dest(Rect::new(72.0, 696.0, 160.0, 716.0), &Dest::fit(p2_id)),
        )
        .unwrap();
        doc.add_annot(
            p1_id,
            BuiltAnnot::text_markup(
                TextMarkupKind::Highlight,
                &[QuadPoints::from_rect(Rect::new(72.0, 696.0, 160.0, 716.0))],
                Color::Rgb([1.0, 0.95, 0.2]).into(),
                0.6,
            ),
        )
        .unwrap();

        let base_bytes = doc.to_bytes().unwrap();
        let pdf = crate::from_bytes(&base_bytes[..]).unwrap();
        let pages = pdf.pages().unwrap();
        let dests = pages.dests().unwrap();
        let page0 = pages.get(0).unwrap();
        let annots = page0.annots().unwrap();
        assert_eq!(annots.len(), 2);
        let TypedAnnot::Link(lnk) = annots[0].typed() else {
            panic!("expected Link");
        };
        let resolved = dests
            .resolve(lnk.effective_dest().unwrap(), Rules::Pdfium, &mut ())
            .unwrap();
        assert_eq!(resolved.page_index, 1);

        // Edit and flatten via an incremental update!
        let mut edited = pdf.edit().unwrap();
        let plan = edited.flatten_page(p1_id, FlattenOpts::DEFAULT).unwrap();
        assert_eq!(plan.drawn_count, 1);
        assert_eq!(plan.removed_count, 2);
        let mut update = Vec::new();
        edited.save_update_to(&mut update).unwrap();

        let flattened_pdf = crate::from_bytes([&base_bytes[..], &update[..]].concat()).unwrap();
        let fpages = flattened_pdf.pages().unwrap();
        let fp0 = fpages.get(0).unwrap();
        assert!(fp0.annots().unwrap().is_empty());
        assert_eq!(fp0.text().unwrap().text(), "See page 2");
        let mut paths = 0;
        fp0.interpret(Opts::default(), |ev| {
            if matches!(ev.kind, Kind::Path(_)) {
                paths += 1;
            }
            ControlFlow::Continue(())
        })
        .unwrap();
        assert_eq!(paths, 1);
    }

    #[test]
    fn a_redaction_is_added_with_its_overlay_as_its_rollover_appearance() {
        use crate::pdf_annots::{AppearanceMode, RedactMark};
        use crate::prelude::*;

        let mut doc = Document::new();
        doc.add_page(Rect::LETTER);
        let page_id = doc.page_ids().unwrap()[0].unwrap();
        let quads = [
            QuadPoints::from_rect(Rect::new(72.0, 700.0, 200.0, 716.0)),
            QuadPoints([210.0, 682.0, 290.0, 686.0, 285.0, 706.0, 205.0, 701.0]),
        ];
        let mark = RedactMark::new()
            .with_quads(&quads)
            .with_interior_color(Color::Gray(0.0).into())
            .with_overlay_text("REDACTED");
        let built = BuiltAnnot::redact_quads(&mark).unwrap();
        let (mark_form, overlay_form) = (
            built.normal_ap.clone().unwrap(),
            built.redact_overlay.clone().unwrap(),
        );
        doc.add_annot(page_id, built).unwrap();

        let bytes = doc.to_bytes().unwrap();
        let pdf = crate::from_bytes(&bytes[..]).unwrap();
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap();
        let annots = page.annots().unwrap();
        assert_eq!(annots.len(), 1);
        assert_eq!(annots[0].rect(), Rect::new(72.0, 682.0, 290.0, 716.0));
        let TypedAnnot::Redact(rd) = annots[0].typed() else {
            panic!("expected Redact");
        };
        assert_eq!(rd.quad_points, quads);
        // /AP holds /N and /R, and /R is the /RO overlay.
        let overlay = rd.overlay_form.expect("/RO");
        let aps = annots[0].appearances().expect("/AP");
        let normal = aps
            .stream(AppearanceMode::Normal, false, false)
            .expect("/AP /N");
        assert_eq!(
            aps.stream(AppearanceMode::Rollover, false, false),
            Some(overlay)
        );
        assert_ne!(normal, overlay);
        // Each stream is the one that was built.
        let reading = pdf.reading();
        let decoded = |id| {
            crate::pdf_objects::Streams::decoded(&reading, id, usize::MAX)
                .unwrap()
                .to_vec()
        };
        assert_eq!(decoded(normal), mark_form.content);
        assert_eq!(decoded(overlay), overlay_form.content);

        // Flattening leaves the mark on the page, undrawn, unless asked.
        let mut edited = pdf.edit().unwrap();
        let plan = edited.flatten_page(page_id, FlattenOpts::DEFAULT).unwrap();
        assert_eq!((plan.drawn_count, plan.removed_count), (0, 0));
        let plan = edited
            .flatten_page(page_id, FlattenOpts::DEFAULT.with_redactions(true))
            .unwrap();
        assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
    }

    #[test]
    fn document_structures_outlines_labels_attachments_viewer_and_metadata_round_trip() {
        use crate::pdf_semantics::date::Date;
        use crate::pdf_semantics::info::Dated;
        use crate::pdf_semantics::xmp::check_info_sync;
        use crate::prelude::*;

        let mut doc = Document::new();
        for n in 1..=3 {
            let p = doc.add_page(Rect::LETTER);
            p.begin_text();
            p.font(standard_font(Std14::Helvetica), 14.0);
            p.text_move(72.0, 700.0);
            p.show(&Std14::Helvetica.codes(&format!("Page {n}")).unwrap());
            p.end_text();
        }
        let ids = doc.page_ids().unwrap();
        let (p0, p2) = (ids[0].unwrap(), ids[2].unwrap());

        doc.set_outlines(&[
            OutlineNode::new("Cover").with_dest(Dest::fit(p0)),
            OutlineNode::new("Summary")
                .with_flags(OutlineFlags::BOLD)
                .with_children([OutlineNode::new("Conclusion").with_dest(Dest::fit(p2))]),
        ])
        .unwrap();

        doc.set_page_labels(&[
            LabelRange::new(0, Some(LabelStyle::LowerRoman)),
            LabelRange::new(1, Some(LabelStyle::Decimal)).with_prefix("Sec-"),
        ])
        .unwrap();

        let xml_payload = b"<summary>ok</summary>".to_vec();
        doc.add_embedded_file(
            &NewEmbeddedFile::new("summary.xml", xml_payload.len())
                .with_subtype("application/xml")
                .with_description("Summary XML")
                .with_relationship(AfRelationship::Data),
            xml_payload.clone(),
        )
        .unwrap();

        let mut info = Info::default();
        info.title = Some("Annual Binder".into());
        info.author = Some("Jane Doe".into());
        info.created = Some(Dated::Date(Date::read("D:20261115100000Z").unwrap()));
        doc.set_info(&info);
        let mut meta = Metadata::from_info(&info);
        meta.claims.pdfa_part = Some("3".into());
        meta.claims.pdfa_conformance = Some("B".into());
        doc.set_metadata(&meta).unwrap();

        let mut vp = ViewerPrefs::default();
        vp.display_doc_title = true;
        vp.print_scaling = Some(PrintScaling::None);
        vp.duplex = Some(Duplex::Simplex);
        vp.num_copies = Some(2);
        let mut view = CatalogView::default();
        view.page_mode = Some(PageMode::UseOutlines);
        view.lang = Some("en-US".into());
        view.viewer_prefs = Some(vp);
        doc.set_catalog_view(&view).unwrap();

        let bytes = doc.to_bytes().unwrap();
        let pdf = crate::from_bytes(&bytes[..]).unwrap();

        let outlines = pdf.outlines().unwrap().unwrap();
        assert_eq!(outlines.len(), 2);
        assert_eq!(outlines[0].title, "Cover");
        assert_eq!(outlines[1].children[0].title, "Conclusion");

        let labels = pdf.page_labels().unwrap().unwrap();
        assert_eq!(labels.format(0), "i");
        assert_eq!(labels.format(1), "Sec-1");
        assert_eq!(labels.format(2), "Sec-2");

        let efs = pdf.embedded_files().unwrap();
        assert_eq!(efs.len(), 1);
        assert_eq!(efs[0].name, "summary.xml");
        assert_eq!(
            efs[0]
                .embedded
                .as_ref()
                .unwrap()
                .bytes(pdf.reading(), 1024)
                .unwrap(),
            xml_payload
        );
        assert_eq!(pdf.associated_files().unwrap().len(), 1);

        let read_info = pdf.info().unwrap().unwrap();
        let read_meta = pdf.metadata().unwrap().unwrap();
        assert_eq!(read_info, info);
        assert_eq!(read_meta, meta);
        assert!(check_info_sync(&read_meta, &read_info).is_empty());
        assert_eq!(pdf.catalog_view().unwrap(), view);
    }

    #[test]
    fn invisible_text_add_detect_replace_dedup_and_incremental_update() {
        use crate::prelude::*;

        // Build a 2-page PDF: page 0 has visible text + a filled rect, page 1
        // has a rotated offset MediaBox.
        let mut doc = Document::new();
        {
            let p0 = doc.add_page(Rect::LETTER);
            p0.begin_text();
            p0.font(standard_font(Std14::Helvetica), 12.0);
            p0.text_move(72.0, 740.0);
            p0.show(&Std14::Helvetica.codes("Header").unwrap());
            p0.end_text();
        }
        doc.add_page(Rect::new(10.0, 20.0, 622.0, 812.0));
        let ids = doc.page_ids().unwrap();
        let (p0_id, p1_id) = (ids[0].unwrap(), ids[1].unwrap());
        doc.structure_mut()
            .get_dict_mut(p1_id)
            .unwrap()
            .set("Rotate", 90);

        let emit_opts = InvisibleTextOpts::new()
            .with_space(CoordSpace::View)
            .with_marked_tag("HiddenLayer");

        // Add invisible text to BOTH pages: canonical BMP GlyphlessFont must be
        // written ONCE and shared by both pages!
        let a0 = doc
            .add_invisible_text(
                p0_id,
                &[
                    PlacedWord::new("Invoice", Rect::new(72.0, 120.0, 140.0, 136.0)),
                    PlacedWord::new("#42", Rect::new(148.0, 120.0, 180.0, 136.0)),
                ],
                &emit_opts,
            )
            .unwrap();
        assert_eq!((a0.placed_words, a0.placed_lines), (2, 1));
        assert!(a0.changed());

        let a1 = doc
            .add_invisible_text(
                p1_id,
                &[PlacedWord::new(
                    "Rotated",
                    Rect::new(100.0, 80.0, 180.0, 98.0),
                )],
                &emit_opts,
            )
            .unwrap();
        assert_eq!((a1.placed_words, a1.placed_lines), (1, 1));

        // Verify the two pages point to the exact same GlyphlessFont object!
        let font_id_of = |d: &Document<'_>, pid: ObjectId| -> ObjectId {
            let page = d.structure().get_dict(pid).unwrap();
            let fonts = page
                .get(b"Resources")
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Font")
                .unwrap()
                .as_dict()
                .unwrap();
            fonts
                .iter()
                .find_map(|(_, v)| {
                    let id = v.as_reference()?;
                    let base = d.structure().get_dict(id)?.get(b"BaseFont")?.as_name()?;
                    (base == b"GlyphLessFont").then_some(id)
                })
                .expect("GlyphLessFont bound")
        };
        assert_eq!(font_id_of(&doc, p0_id), font_id_of(&doc, p1_id));

        let base_bytes = doc.to_bytes().unwrap();
        let pdf = crate::from_bytes(&base_bytes[..]).unwrap();
        let pages = pdf.pages().unwrap();

        let rep0 = pages.get(0).unwrap().detect_invisible_text().unwrap();
        assert_eq!(rep0.visible_chars, 6); // "Header"
        assert_eq!(rep0.invisible_chars, 10); // "Invoice" (7) + "#42" (3)
        assert!(rep0.has_marked_tag(b"HiddenLayer"));

        let rep1 = pages.get(1).unwrap().detect_invisible_text().unwrap();
        assert_eq!(rep1.visible_chars, 0);
        assert_eq!(rep1.invisible_chars, 7); // "Rotated"
        assert!(rep1.has_marked_tag(b"HiddenLayer"));

        #[cfg(feature = "text-layout")]
        {
            let hits = pages
                .get(0)
                .unwrap()
                .search("invoice #42", SearchOpts::default())
                .unwrap();
            assert_eq!(hits.len(), 1);
            let tp1 = pages
                .get(1)
                .unwrap()
                .text_page(TextPageOpts::default())
                .unwrap();
            assert_eq!(tp1.text(), "Rotated");
        }

        // Now edit and replace page 0's invisible layer via incremental update!
        let mut edited = pdf.edit().unwrap();
        let replaced = edited
            .replace_invisible_text(
                p0_id,
                &[PlacedLine::new(vec![
                    PlacedWord::new("Updated", Rect::new(72.0, 120.0, 145.0, 136.0)),
                    PlacedWord::new("😀", Rect::new(152.0, 120.0, 170.0, 136.0)),
                ])],
                &StripOpts::marked_tag("HiddenLayer"),
                &emit_opts,
            )
            .unwrap();
        assert!(replaced.stripped.changed);
        assert_eq!(replaced.stripped.removed_marks, 1);
        assert_eq!(replaced.placed_words, 2);

        let mut update = Vec::new();
        edited.save_update_to(&mut update).unwrap();

        let updated_pdf = crate::from_bytes([&base_bytes[..], &update[..]].concat()).unwrap();
        let upages = updated_pdf.pages().unwrap();
        let urep0 = upages.get(0).unwrap().detect_invisible_text().unwrap();
        assert_eq!(urep0.visible_chars, 6); // "Header" intact!
        assert_eq!(urep0.invisible_chars, 8); // "Updated" (7) + "😀" (1)
        assert!(urep0.has_marked_tag(b"HiddenLayer"));

        let shown0 = upages.get(0).unwrap().text().unwrap().text();
        assert!(shown0.contains("Header"));
        assert!(shown0.contains("Updated"));
        assert!(shown0.contains('😀'));
        assert!(!shown0.contains("Invoice"));
    }
}

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
