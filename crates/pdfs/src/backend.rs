//! Document-level rendering traits ([`RenderBackend`], [`RenderedDoc`]) for
//! swappable multi-engine execution: the pure-Rust engine ([`Pdf`](crate::Pdf),
//! [`RustBackend`]) and, with the `pdfium` feature, `PdfiumBackend`.

use std::sync::Arc;

use pdf_gfx::PageGeom;
use pdf_raster::{Pixmap, RenderOpts, RenderSummary};
use pdf_structure::read::ByteSource;

mod rust;

pub use rust::RustBackend;

/// Why an engine refused a document it was given to open, as
/// [`BackendError::Refused`] says it: the file's own trouble, apart from a
/// password it lacks ([`BackendError::Locked`]) and from an engine's or an
/// adapter's own failure ([`BackendError::Backend`]).
///
/// A host acts on the difference: it asks for a password on `Locked`, and on
/// a refusal says the file can't be drawn by this engine, which no password
/// changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refusal {
    /// The bytes aren't a PDF the engine can read: no header, cross-reference
    /// or trailer it can follow, or no catalog or page tree under them.
    /// PDFium's `FPDF_ERR_FORMAT`.
    Format,
    /// The document is encrypted by a security handler, or with an encryption
    /// dictionary, the engine doesn't open, whatever the password. PDFium's
    /// `FPDF_ERR_SECURITY`.
    Security,
    /// The source didn't give the bytes asked of it: a read of a
    /// [`ByteSource`] that failed, or PDFium's `FPDF_ERR_FILE`.
    Source,
    /// The engine refused the document and named no reason this enum has.
    /// PDFium's `FPDF_ERR_UNKNOWN` and `FPDF_ERR_PAGE`.
    Unknown,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refusal::Format => "it isn't a PDF the engine can read",
            Refusal::Security => "its encryption isn't one the engine opens",
            Refusal::Source => "its bytes didn't read",
            Refusal::Unknown => "the engine gave no reason",
        })
    }
}

/// Error returned when opening a document or rendering a page through a
/// [`RenderBackend`] / [`RenderedDoc`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BackendError {
    /// Underlying rasterization, viewport, cancellation, or resource-limit
    /// failure.
    #[error(transparent)]
    Raster(#[from] pdf_raster::Error),
    /// Document is encrypted and none of the supplied passwords opened it.
    #[error("PDF document is encrypted and locked")]
    Locked,
    /// The engine refused the document for a reason of the file's own that
    /// no password changes, on open (or, from a [`Pdf`](crate::Pdf) opened
    /// without a backend, when a page is first asked of it): `reason` names
    /// it, and `error` is the engine's own error, for a downcast. From the
    /// pure-Rust engine that is [`Error`](crate::Error), or pdf-structure's
    /// [`Unsupported`](pdf_structure::source::Unsupported) where the reason
    /// is [`Refusal::Security`]; from PDFium, `pdfs::pdfium::Error`.
    ///
    /// The message is whole, the engine's words after the reason, each of
    /// its sources' with them ([`chain`](pdf_objects::chain)), so the
    /// engine's error isn't this error's `source()` too.
    #[error("the document was refused: {reason}: {}", refused_words(.error))]
    Refused {
        /// Why, in the terms every engine shares.
        reason: Refusal,
        /// The engine's own error.
        error: Box<dyn std::error::Error + Send + Sync>,
    },
    /// Requested zero-based `page_index` is out of range (`>= page_count`).
    #[error("page index {page_index} out of bounds (page count: {page_count})")]
    PageOutOfBounds {
        /// Requested zero-based page index.
        page_index: usize,
        /// Total number of pages in the document.
        page_count: usize,
    },
    /// Requested option combination cannot be honored by this backend (for
    /// example, `Viewport::Custom` with `draw.forms == true` on PDFium).
    #[error("unsupported render option for backend: {0}")]
    Unsupported(&'static str),
    /// An error of the engine's or its adapter's own that isn't one of the
    /// above: a page that doesn't load, a library call that failed, a cap the
    /// engine reads under.
    #[error(transparent)]
    Backend(Box<dyn std::error::Error + Send + Sync>),
}

/// What [`BackendError::Refused`] says of the engine's error: its words, and
/// each of its sources'.
// thiserror lends the field as it's held, a box.
#[allow(clippy::borrowed_box)]
fn refused_words(error: &Box<dyn std::error::Error + Send + Sync>) -> pdf_objects::Chain<'_> {
    pdf_objects::chain(&**error)
}

impl BackendError {
    /// Wraps an arbitrary `Send + Sync + 'static` backend error.
    #[must_use]
    pub fn custom(err: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Backend(Box::new(err))
    }

    /// A document refused on open for `reason`, `err` the engine's own error.
    #[must_use]
    pub fn refused(reason: Refusal, err: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Refused {
            reason,
            error: Box::new(err),
        }
    }

    /// Why the document was refused, where this is [`BackendError::Refused`].
    #[must_use]
    pub const fn refusal(&self) -> Option<Refusal> {
        match self {
            Self::Refused { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}

/// An opened PDF document handle bound to a [`RenderBackend`], safe to share
/// and query concurrently across threads (`Send + Sync`).
pub trait RenderedDoc: Send + Sync {
    /// Number of pages in the document.
    fn page_count(&self) -> usize;

    /// Returns the 2D geometry (`MediaBox`, `CropBox`, `Rotation`, and where
    /// available `UserUnit` and auxiliary boxes) of zero-based `page_index`.
    ///
    /// Note that external engines such as `PdfiumBackend` populate `media_box`,
    /// `crop_box`, `rotation`, and `user_unit`, leaving `bleed_box`, `trim_box`,
    /// and `art_box` as `None`.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError::PageOutOfBounds`] if `page_index >= self.page_count()`,
    /// or [`BackendError`] if page metadata cannot be read.
    fn page_geom(&self, page_index: usize) -> Result<PageGeom, BackendError>;

    /// Rasterizes zero-based `page_index` under `opts`.
    ///
    /// # Per-Engine Option Support
    ///
    /// - **Pure-Rust ([`Pdf`](crate::Pdf) / [`RustBackend`]):** Honors every field
    ///   of [`RenderOpts`] (`viewport`, `medium`, `background`, `format`, `draw`,
    ///   `appearances`, `anti_alias`, `hint_fonts`, `stop`) but `rules`,
    ///   spending a budget of the bounds the `Pdf` was opened with, its own
    ///   for the call, and drawing no more than 65,535 pixels a side
    ///   ([`LimitKind::Dimensions`](pdf_raster::LimitKind::Dimensions) past
    ///   it), and returns a populated [`RenderSummary`] with `reported == true`. A
    ///   page is drawn by the rules its document was opened by
    ///   ([`Options::rules`](crate::Options::rules), [`Pdf::rules`](crate::Pdf::rules)),
    ///   whatever `opts.rules` says: the rules a file is read by are chosen
    ///   when it's opened, for every read of it, not for one draw.
    /// - **`PdfiumBackend` (`pdfium` feature):** Honors `viewport`, `medium`
    ///   (`FPDF_PRINTING`), `background`, `format`, `draw`, `anti_alias`, `stop`
    ///   (checked before entering FFI), drawing a side past 65,535 pixels;
    ///   returns [`BackendError::Unsupported`] for `Viewport::Custom`
    ///   when `draw.forms == true` (PDFium's matrix path cannot render
    ///   form-fill widgets), and returns [`RenderSummary::unreported`]
    ///   (`reported == false`). It reads, and refuses, none of three fields,
    ///   each of which PDFium decides for itself: `rules`, as PDFium reads a
    ///   file by its own rules alone, whatever the field says (so
    ///   [`RenderOpts::default`]'s `Rules::Iso` draws as `Rules::Pdfium` would
    ///   name); `appearances`, as which appearance it draws of an annotation or
    ///   a widget, written or made, is PDFium's, its rendering flags having no
    ///   switch for it; and `hint_fonts`, as PDFium's glyphs are hinted as its
    ///   own font rendering hints them, its rendering flags having no switch
    ///   for that either. What PDFium spends reading and drawing is its own,
    ///   bounded by none of the `Pdf`'s bounds.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] on invalid viewports, cooperative cancellation
    /// (`BackendError::Raster(Error::Cancelled)`), unsupported backend options,
    /// out-of-bounds `page_index`, a viewport whose area is past
    /// [`pdf_raster::MAX_PIXELS`] (7680 × 4320, refused by every engine before
    /// anything is allocated), the budget run out, or unreadable content.
    fn render_page(
        &self,
        page_index: usize,
        opts: &RenderOpts,
    ) -> Result<(Pixmap, RenderSummary), BackendError>;
}

/// Swappable PDF rendering engine ([`RustBackend`], `PdfiumBackend`, or a
/// host's own).
///
/// An engine opens a document from a [`ByteSource`], the reader's own trait
/// for a file's bytes, so one source serves the reader and every engine:
/// bytes in memory (`Vec<u8>`, `Arc<[u8]>`), a file read by position
/// ([`FileBytes`](pdf_structure::FileBytes)), several shared buffers one
/// after another ([`Segments`](pdf_structure::read::Segments)), or a host's
/// own.
///
/// ```
/// use std::sync::Arc;
/// use pdfs::prelude::*;
///
/// let mut doc = Document::new();
/// doc.add_page(Rect::new(0.0, 0.0, 72.0, 72.0));
/// let bytes: Vec<u8> = doc.to_bytes().unwrap();
///
/// let backend: &dyn RenderBackend = &RustBackend::new();
/// // Bytes in memory are a source as they are...
/// let whole = backend.open(Arc::new(bytes.clone()), &[]).unwrap();
/// // ...and so are shared buffers read one after another, with no copy.
/// let (head, tail) = bytes.split_at(bytes.len() / 2);
/// let segments = Segments::new(vec![Arc::from(head), Arc::from(tail)]);
/// let in_two = backend.open(Arc::new(segments), &[]).unwrap();
/// assert_eq!((whole.page_count(), in_two.page_count()), (1, 1));
/// ```
pub trait RenderBackend: Send + Sync {
    /// Stable human-readable backend identifier (e.g. `"pdf-raster"` or
    /// `"pdfium"`).
    fn name(&self) -> &'static str;

    /// Opens the document `source` holds, trying no password first and then
    /// each of `passwords` in order until one unlocks it. A document that
    /// isn't encrypted, or opens with the empty password, takes `&[]`.
    ///
    /// The engine reads `source` where it is and copies no whole file: bytes
    /// in memory ([`ByteSource::whole`]) are read in place, and any other
    /// source by position, as much as the engine asks for. The document
    /// keeps `source` while it lives and reads from it as it needs, on
    /// whatever thread uses the document, so a source's bytes must not
    /// change while a document holds it, and its
    /// [`read_at`](ByteSource::read_at) doesn't call back into the engine.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError::Locked`] if the document is encrypted and
    /// neither the empty password nor any of `passwords` unlocks it;
    /// [`BackendError::Refused`] if the engine refuses the document for a
    /// reason of the file's own (its format, its security handler, a
    /// [`Refusal::Source`] where `source` doesn't give its bytes); or
    /// another [`BackendError`] where the engine itself failed.
    fn open(
        &self,
        source: Arc<dyn ByteSource>,
        passwords: &[&str],
    ) -> Result<Box<dyn RenderedDoc>, BackendError>;
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn a_refusals_message_is_whole_and_its_error_is_there_to_downcast() {
        let err = BackendError::refused(Refusal::Source, io::Error::other("the disk went away"));
        assert_eq!(err.refusal(), Some(Refusal::Source));
        assert_eq!(
            err.to_string(),
            "the document was refused: its bytes didn't read: the disk went away"
        );
        // The engine's words are in the message, so not a `source()` too.
        assert!(std::error::Error::source(&err).is_none());
        let BackendError::Refused { error, .. } = &err else {
            unreachable!()
        };
        assert!(error.downcast_ref::<io::Error>().is_some());
        assert_eq!(BackendError::Locked.refusal(), None);
        assert_eq!(BackendError::Unsupported("that").refusal(), None);
    }

    #[test]
    fn the_traits_are_object_safe_and_shared_across_threads() {
        fn check<T: Send + Sync + ?Sized>() {}
        check::<BackendError>();
        check::<Refusal>();
        check::<dyn RenderedDoc>();
        check::<dyn RenderBackend>();
        check::<Arc<dyn ByteSource>>();
    }
}
