//! Safe [`RenderBackend`] adapter over [`pdfium_render`].

use std::collections::HashMap;
use std::env;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use parking_lot::lock_api::{GetThreadId, RawMutex, ReentrantMutex, ReentrantMutexGuard};
use parking_lot::{RawFairMutex, RawThreadId};
use pdf_gfx::{Matrix, PageGeom, PageSize, Rect, Rotation};
use pdfium_render::prelude::{
    PdfBitmap, PdfBitmapFormat, PdfDocument, PdfMatrix, PdfPage, PdfPageIndex,
    PdfPageRenderRotation, PdfRenderConfig, Pdfium as RawPdfium, PdfiumError, PdfiumInternalError,
    PdfiumLibraryBindings, Pixels,
};

use pdf_raster::{
    LimitKind, PixelFormat, Pixmap, RenderMedium, RenderOpts, RenderSummary, ResolvedViewport,
    Viewport,
};
use pdf_structure::read::ByteSource;

use crate::backend::{BackendError, Refusal, RenderBackend, RenderedDoc};

/// Why PDFium refused a document on open: `FPDF_GetLastError`'s code after a
/// failed load, named ([`Error::DocumentLoad`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LoadFailure {
    /// `FPDF_ERR_FILE`: the file wasn't found or its bytes didn't read.
    File,
    /// `FPDF_ERR_FORMAT`: not a PDF, or one too damaged for PDFium to read.
    Format,
    /// `FPDF_ERR_PASSWORD`: a password is needed, or the one given is wrong.
    Password,
    /// `FPDF_ERR_SECURITY`: a security handler PDFium doesn't support.
    Security,
    /// `FPDF_ERR_PAGE`: a page wasn't found, or its content didn't read.
    Page,
    /// `FPDF_ERR_UNKNOWN`: PDFium named no reason.
    Unknown,
}

impl LoadFailure {
    /// What `pdfium-render` read of `FPDF_GetLastError`, as this.
    const fn of(err: &PdfiumInternalError) -> Self {
        match err {
            PdfiumInternalError::FileError => Self::File,
            PdfiumInternalError::FormatError => Self::Format,
            PdfiumInternalError::PasswordError => Self::Password,
            PdfiumInternalError::SecurityError => Self::Security,
            PdfiumInternalError::PageError => Self::Page,
            PdfiumInternalError::Unknown => Self::Unknown,
        }
    }

    /// The refusal a host sees in [`BackendError::Refused`]; none for a
    /// password, which is [`BackendError::Locked`].
    #[must_use]
    pub const fn refusal(self) -> Option<Refusal> {
        match self {
            Self::Password => None,
            Self::Format => Some(Refusal::Format),
            Self::Security => Some(Refusal::Security),
            Self::File => Some(Refusal::Source),
            Self::Page | Self::Unknown => Some(Refusal::Unknown),
        }
    }
}

impl fmt::Display for LoadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::File => "a file error (FPDF_ERR_FILE)",
            Self::Format => "a format error (FPDF_ERR_FORMAT)",
            Self::Password => "a password required or incorrect (FPDF_ERR_PASSWORD)",
            Self::Security => "an unsupported security scheme (FPDF_ERR_SECURITY)",
            Self::Page => "a page error (FPDF_ERR_PAGE)",
            Self::Unknown => "an unknown error (FPDF_ERR_UNKNOWN)",
        })
    }
}

/// Errors produced by [`PdfiumBackend`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// `libpdfium` could not be located via environment variables or the OS
    /// dynamic library search path.
    #[error(
        "libpdfium not found (set PDF_RASTER_PDFIUM or PDFIUM_LIB_DIR, or install libpdfium on the system library path); searched: {searched}"
    )]
    LibraryNotFound {
        /// Human-readable list of candidate locations checked.
        searched: String,
    },
    /// Binding to `libpdfium` failed.
    #[error("failed to bind to libpdfium ({path}): {reason}")]
    LibraryLoad {
        /// Path or library name attempted.
        path: PathBuf,
        /// Diagnostic from `pdfium-render` / `libloading`.
        reason: String,
    },
    /// PDFium refused a document on open, and why, as its
    /// `FPDF_GetLastError` said. A host matching on [`BackendError`] sees
    /// [`LoadFailure::Password`] as [`BackendError::Locked`] and the rest as
    /// [`BackendError::Refused`], this the engine's error it holds.
    #[error("PDFium refused the document: {reason}")]
    DocumentLoad {
        /// PDFium's reason.
        reason: LoadFailure,
    },
    /// A document's open failed in `pdfium-render` before or apart from
    /// PDFium's own verdict on the file: the adapter's failure, not the
    /// file's.
    #[error("pdfium-render failed to open the document: {detail}")]
    Binding {
        /// Diagnostic from `pdfium-render`.
        detail: String,
    },
    /// Requested page index failed to load.
    #[error("PDFium failed to load page {page_index}: {detail}")]
    PageLoad {
        /// Zero-based page index.
        page_index: usize,
        /// Diagnostic from `pdfium-render`.
        detail: String,
    },
    /// Requested bitmap dimensions were zero, oversized, or rejected by PDFium.
    #[error("invalid or unsupported bitmap dimensions {width}x{height}")]
    InvalidDimensions {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// Password contained an interior NUL byte.
    #[error("password contains an interior NUL byte")]
    InvalidPassword,
    /// The [`ByteSource`] a document was opened from failed a read, or
    /// panicked in one. PDFium is told only that a block didn't read and
    /// goes on with what it has (a page drawn blank, a file called damaged),
    /// so the adapter keeps the first failure and answers with it: an open
    /// is [`BackendError::Refused`] with [`Refusal::Source`], and a page's
    /// geometry or render then, and every one after it on that document,
    /// fails with this.
    #[error("the document's source didn't read: {detail}")]
    Source {
        /// The kind of the source's error.
        kind: io::ErrorKind,
        /// The source's error, as it said it.
        detail: String,
    },
}

/// Whether a render under `opts` was told to stop
/// ([`RenderOpts::stop`]): checked before PDFium is entered, which can't be
/// stopped part-way.
fn check_cancelled(opts: &RenderOpts) -> Result<(), pdf_raster::Error> {
    match &opts.stop {
        Some(stop) if stop.load(Ordering::Relaxed) => Err(pdf_raster::Error::Cancelled),
        _ => Ok(()),
    }
}

/// `open` with no password, then with each of `passwords` in order, until one
/// opens the document or it fails for another reason than its lock.
fn each_password<T>(
    passwords: &[&str],
    mut open: impl FnMut(Option<&str>) -> Result<T, BackendError>,
) -> Result<T, BackendError> {
    match open(None) {
        Err(BackendError::Locked) if !passwords.is_empty() => {}
        opened => return opened,
    }
    for &password in passwords {
        match open(Some(password)) {
            Err(BackendError::Locked) => {}
            opened => return opened,
        }
    }
    Err(BackendError::Locked)
}

static INIT_LOCK: Mutex<()> = Mutex::new(());
static GLOBAL_PDFIUM: OnceLock<&'static RawPdfium> = OnceLock::new();

/// A fair mutex a thread may take again while it holds it.
type Lock = ReentrantMutex<RawFairMutex, RawThreadId, ()>;

/// The one lock over PDFium in the process ([`PdfiumBackend::lock`]): fair,
/// so threads take it in the order they asked, and re-entrant, so a thread
/// that holds it takes it again. It keeps the holding thread and its count
/// itself and has no thread-local of the adapter's with a destructor, so it
/// can be taken and given up while a thread's locals are being destroyed.
static PDFIUM_LOCK: Lock = ReentrantMutex::from_raw(RawFairMutex::INIT, RawThreadId::INIT, ());

/// The process-wide PDFium lock, held: [`PdfiumBackend::lock`] gives it, and
/// dropping it gives the lock up.
///
/// It's held by a thread, so it's neither `Send` nor `Sync`; a thread that
/// holds one may take more (each of the adapter's own calls does), and the
/// lock is free again once the thread has dropped them all, in whatever
/// order.
#[must_use = "the lock is given up when this is dropped"]
pub struct PdfiumLock {
    _held: ReentrantMutexGuard<'static, RawFairMutex, RawThreadId, ()>,
    /// Held by the thread that took it: neither `Send` nor `Sync`.
    _thread: PhantomData<*const ()>,
}

impl fmt::Debug for PdfiumLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PdfiumLock").finish()
    }
}

impl PdfiumLock {
    /// The lock, taken: at once where this thread holds it already, else
    /// after every thread that asked before.
    fn take() -> Self {
        Self {
            _held: PDFIUM_LOCK.lock(),
            _thread: PhantomData,
        }
    }
}

fn try_init_global(
    bind: impl FnOnce() -> Result<Box<dyn PdfiumLibraryBindings>, Error>,
) -> Result<&'static RawPdfium, Error> {
    if let Some(&p) = GLOBAL_PDFIUM.get() {
        return Ok(p);
    }
    let _guard = INIT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&p) = GLOBAL_PDFIUM.get() {
        return Ok(p);
    }
    let bindings = bind()?;
    let leaked: &'static RawPdfium = Box::leak(Box::new(RawPdfium::new(bindings)));
    let _ = GLOBAL_PDFIUM.set(leaked);
    Ok(*GLOBAL_PDFIUM.get().expect("just initialized"))
}

#[cfg(not(target_arch = "wasm32"))]
fn bind_from_env_or_system() -> Result<Box<dyn PdfiumLibraryBindings>, Error> {
    if let Some(explicit) = env::var_os("PDF_RASTER_PDFIUM")
        && !explicit.is_empty()
    {
        let p = PathBuf::from(explicit);
        if !p.is_file() {
            return Err(Error::LibraryLoad {
                path: p,
                reason: "PDF_RASTER_PDFIUM does not point to an existing file".to_string(),
            });
        }
        return RawPdfium::bind_to_library(&p).map_err(|e| map_bind_err(p, e));
    }

    if let Some(dir) = env::var_os("PDFIUM_LIB_DIR")
        && !dir.is_empty()
    {
        let candidate = RawPdfium::pdfium_platform_library_name_at_path(&PathBuf::from(dir));
        if !candidate.is_file() {
            return Err(Error::LibraryLoad {
                path: candidate,
                reason: "PDFIUM_LIB_DIR does not contain a libpdfium binary".to_string(),
            });
        }
        return RawPdfium::bind_to_library(&candidate).map_err(|e| map_bind_err(candidate, e));
    }

    let sys_name = RawPdfium::pdfium_platform_library_name();
    match RawPdfium::bind_to_system_library() {
        Ok(b) => Ok(b),
        Err(PdfiumError::LoadLibraryError(_)) => Err(Error::LibraryNotFound {
            searched: format!("system dynamic loader ({})", sys_name.to_string_lossy()),
        }),
        Err(other) => Err(map_bind_err(PathBuf::from(sys_name), other)),
    }
}

#[cfg(target_arch = "wasm32")]
fn bind_from_env_or_system() -> Result<Box<dyn PdfiumLibraryBindings>, Error> {
    RawPdfium::bind_to_system_library().map_err(|e| Error::LibraryLoad {
        path: PathBuf::from("wasm"),
        reason: e.to_string(),
    })
}

fn map_bind_err(path: PathBuf, err: PdfiumError) -> Error {
    Error::LibraryLoad {
        path,
        reason: err.to_string(),
    }
}

/// A failed load, as the adapter's error says it.
fn map_doc_err(err: PdfiumError) -> Error {
    match err {
        PdfiumError::CStringConversionError(_) => Error::InvalidPassword,
        PdfiumError::PdfiumLibraryInternalError(internal) => Error::DocumentLoad {
            reason: LoadFailure::of(&internal),
        },
        other => Error::Binding {
            detail: other.to_string(),
        },
    }
}

/// A failed load, as a host matches on it: a password asked for, the file
/// refused and why, or the adapter's own failure.
fn open_err(err: Error) -> BackendError {
    match err {
        Error::DocumentLoad { reason } => match reason.refusal() {
            None => BackendError::Locked,
            Some(refusal) => BackendError::refused(refusal, err),
        },
        other => BackendError::custom(other),
    }
}

/// The first read a document's source failed, kept where the document sees
/// it: PDFium's block callback has no way to say why a block didn't read.
#[derive(Default)]
struct Unread(Mutex<Option<Error>>);

impl Unread {
    /// The failure kept, if a read failed.
    fn get(&self) -> Option<Error> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Keeps `err` as the failure, where none is kept yet.
    fn keep(&self, err: &io::Error) {
        let mut kept = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        kept.get_or_insert_with(|| Error::Source {
            kind: err.kind(),
            detail: err.to_string(),
        });
    }
}

/// A [`ByteSource`] as PDFium reads a file: by `Read` and `Seek`, each of
/// its block requests one read, filled whole (PDFium takes any count but
/// zero for the whole block read). A read that fails, or panics (it runs
/// inside PDFium's callback, which a panic can't unwind out of), is kept in
/// `unread` and told to PDFium as a block that didn't read.
struct SourceReader {
    source: Arc<dyn ByteSource>,
    /// The source's length, asked once before PDFium is entered.
    len: usize,
    pos: u64,
    unread: Arc<Unread>,
}

impl SourceReader {
    fn new(source: Arc<dyn ByteSource>, unread: Arc<Unread>) -> Self {
        let len = source.len();
        Self {
            source,
            len,
            pos: 0,
            unread,
        }
    }

    /// Bytes `start..start + buf.len()` of the source, all of them.
    fn fill(&self, start: usize, buf: &mut [u8]) -> io::Result<()> {
        let range = start..start + buf.len();
        let read = catch_unwind(AssertUnwindSafe(|| {
            let read = self.source.read_at(range)?;
            if read.len() != buf.len() {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the source gave fewer bytes than it was asked for",
                ));
            }
            buf.copy_from_slice(&read);
            Ok(())
        }));
        read.unwrap_or_else(|_| Err(io::Error::other("the source's read panicked")))
    }
}

impl Read for SourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Ok(start) = usize::try_from(self.pos) else {
            return Ok(0);
        };
        if start >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min(self.len - start);
        self.fill(start, &mut buf[..n])
            .inspect_err(|err| self.unread.keep(err))?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SourceReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::End(by) => (self.len as u64).checked_add_signed(by),
            SeekFrom::Current(by) => self.pos.checked_add_signed(by),
        };
        self.pos = pos.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "a seek to before the start")
        })?;
        Ok(self.pos)
    }
}

/// Thin [`RenderBackend`] adapter over [`pdfium_render::prelude::Pdfium`].
///
/// Can be constructed directly from an existing [`pdfium_render::prelude::Pdfium`]
/// or `Arc<Pdfium>` (sharing the exact caller-provided handle and registering it
/// for reuse across the process), or bound dynamically via
/// [`PdfiumBackend::bind_to_library`], [`PdfiumBackend::bind_to_system_library`],
/// and [`PdfiumBackend::from_env`].
///
/// # Locking
///
/// PDFium keeps state for the whole process, so two threads inside it at
/// once corrupt each other, whichever documents they use; `pdfium-render`'s
/// `thread_safe` feature locks one library call at a time, which leaves a
/// sequence of calls (a load and the error read after it, a page loaded,
/// drawn and closed) open to another thread between them. So the adapter
/// holds one process-wide lock, [`PdfiumBackend::lock`], across each of its
/// operations whole: an open, a page's geometry, a page's render, and a
/// document's drop. A [`RenderedDoc`] it opens is `Send + Sync` and safe to
/// use from any thread; renders through PDFium run one at a time.
///
/// A host that calls PDFium itself through [`PdfiumBackend::pdfium`], or on
/// a document the adapter opened through [`PdfiumDoc::document`] (text, a
/// flatten, a save), holds the same lock around those calls:
///
/// ```no_run
/// # use pdfs::pdfium::PdfiumBackend;
/// # fn main() -> Result<(), pdfs::pdfium::Error> {
/// let backend = PdfiumBackend::from_env()?;
/// {
///     let _pdfium = backend.lock();
///     // Calls on `backend.pdfium()` and what it returns, and drops of
///     // what they return, go here.
/// }
/// # Ok(())
/// # }
/// ```
///
/// The lock is fair (threads take it in the order they asked, so a long walk
/// that gives it up between pages lets a waiting render in) and a thread may
/// take it again while it holds it, so the adapter's calls can be made under
/// it, and from a thread-local's destructor as its thread ends. A host that
/// made its `Pdfium` itself and gave it to [`PdfiumBackend::new`] has one
/// library and one lock as long as every call it makes on that `Pdfium` is
/// under this lock.
///
/// A render holds the lock for PDFium's own work (a page's load, the draw,
/// the page's close), not while it makes the pixel buffer or finishes it, so
/// that much of each render runs beside the others.
///
/// # What It Draws By
///
/// A page is drawn as PDFium draws it, under what [`RenderOpts`] says of the
/// draw (its viewport, medium, background, format, `draw`, anti-aliasing,
/// `stop`, and a pixmap's caps), as [`RenderedDoc::render_page`] lists. Three
/// fields are PDFium's own to decide, and the adapter reads none of them and
/// refuses none, so one set for the pure-Rust engine draws here too:
///
/// - `rules`: PDFium reads a file by its own rules, never ISO 32000-2's, so
///   [`RenderOpts::default`]'s [`Rules::Iso`](pdf_objects::Rules::Iso) draws
///   as [`Rules::Pdfium`](pdf_objects::Rules::Pdfium) does. The pure-Rust
///   engine reads `opts.rules` no more than this one: a document there is
///   drawn by the rules it was opened by
///   ([`Options::rules`](crate::Options::rules)).
/// - `appearances`: which appearance of an annotation or a widget is drawn,
///   the one written or one made, is PDFium's: its rendering flags draw
///   annotations or not (`FPDF_ANNOT`) and a form's widgets or not
///   (`FPDF_FFLDraw`), with no switch for drawing the written ones alone
///   ([`Appearances::WrittenOnly`](pdf_raster::Appearances::WrittenOnly)).
/// - `hint_fonts`: glyphs are hinted as PDFium's own font rendering hints
///   them; its rendering flags have no switch for it.
///
/// A host that must have one of these one way draws on the engine that
/// reads it, the pure-Rust one.
///
/// # Sources
///
/// The [`ByteSource`] an open was given is read inside PDFium's calls, under
/// the lock, for as long as the document lives, through PDFium's custom file
/// access: PDFium asks for the blocks it needs as it needs them, and nothing
/// copies the whole, whether the source holds its bytes in memory or reads
/// them by position. Its `read_at` must not call PDFium or wait on a thread
/// that does. What a source says beside its bytes (its first window, whether
/// its file changed) PDFium doesn't ask. PDFium takes a block that didn't
/// read as a damaged file or as nothing to draw, so the adapter keeps the
/// first read a source fails and answers with it instead of with what PDFium
/// made of the gap: the open is [`BackendError::Refused`] with
/// [`Refusal::Source`], and a page's geometry or render during which a read
/// failed, and every one after it on that document, fails with
/// [`Error::Source`]. A `read_at` that panics is caught and counted as a
/// read that failed (a panic can't unwind through PDFium), unless panics
/// abort.
///
/// # Page Geometry Notes
///
/// PDFium's C API resolves inherited `/MediaBox` and `/CropBox` entries via
/// `FPDF_GetPageBoundingBox` (`crop_box`), whereas `FPDFPage_GetMediaBox` reads
/// the leaf `/Page` dictionary alone and PDFium ignores `/UserUnit`:
/// [`RenderedDoc::page_geom`] therefore populates `crop_box` from the effective
/// bounding box, falls back to `crop_box` for `media_box` when `/MediaBox` is
/// inherited from an ancestor `/Pages` node, and sets `user_unit = 1.0`.
///
/// # Placing a Page Drawn Without Widgets
///
/// PDFium draws a page with its form's widgets (`draw.forms`) at a size, an
/// origin and a turn (`FPDF_RenderPageBitmap`, then `FPDF_FFLDraw`), and
/// without them by a matrix (`FPDF_RenderPageBitmapWithMatrix`). Under
/// [`Viewport::Page`], [`Viewport::Dpi`] and [`Viewport::Tile`], the adapter
/// builds that matrix from the page's width and height as PDFium gives them
/// (`FPDF_GetPageWidthF`, `FPDF_GetPageHeightF`, read with the page's
/// geometry and kept beside it), in `f32`, in closed form, so a page drawn
/// without widgets is placed where a draw with them places it: the same
/// scale, turn and origin, to the last bit of the numbers PDFium is handed,
/// not a matrix through [`PageGeom`] that agrees with them but in its last
/// bits. That is where the page lands, not what is drawn: PDFium's two entry
/// points may draw the same content otherwise. [`Viewport::Custom`] has no
/// draw with widgets to agree with, and is drawn by its own matrix after
/// PDFium's display space's inverse.
///
/// One page is placed otherwise: one PDFium gives a width or a height under
/// a point. That side is scaled as a point is, so the scale stays finite
/// and a page of no width or height still draws; a page half a point wide
/// covers half the pixels across, where a draw with widgets stretches it
/// over them all. A size that is not finite places the page nowhere, and the
/// draw is refused ([`pdf_raster::Error::InvalidViewport`]).
#[derive(Clone, Copy)]
pub struct PdfiumBackend {
    pdfium: &'static RawPdfium,
}

impl fmt::Debug for PdfiumBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PdfiumBackend").finish()
    }
}

impl PdfiumBackend {
    /// Wraps an owned [`pdfium_render::prelude::Pdfium`] instance, keeping it
    /// live for the life of the process (never dropping any custom font provider
    /// attached to it) and registering it as the process-wide handle if none was
    /// registered yet.
    #[must_use]
    pub fn new(pdfium: RawPdfium) -> Self {
        let leaked: &'static RawPdfium = Box::leak(Box::new(pdfium));
        let _ = GLOBAL_PDFIUM.set(leaked);
        Self { pdfium: leaked }
    }

    /// Wraps a shared `Arc<pdfium_render::prelude::Pdfium>` instance so callers
    /// that already hold a `Pdfium` in `Arc` use that exact instance.
    #[must_use]
    pub fn from_arc(pdfium: Arc<RawPdfium>) -> Self {
        if let Some(&existing) = GLOBAL_PDFIUM.get()
            && std::ptr::eq(existing, pdfium.as_ref())
        {
            return Self { pdfium: existing };
        }
        let leaked_arc: &'static Arc<RawPdfium> = Box::leak(Box::new(pdfium));
        let leaked: &'static RawPdfium = leaked_arc;
        let _ = GLOBAL_PDFIUM.set(leaked);
        Self { pdfium: leaked }
    }

    /// Wraps an already-`'static` [`pdfium_render::prelude::Pdfium`] reference
    /// and registers it for process-wide reuse.
    #[must_use]
    pub fn from_static(pdfium: &'static RawPdfium) -> Self {
        let _ = GLOBAL_PDFIUM.set(pdfium);
        Self { pdfium }
    }

    /// Binds dynamically to `libpdfium` at `path` (or reuses the active
    /// `PdfiumBackend` handle if already initialized in this process).
    ///
    /// # Errors
    ///
    /// Returns [`Error::LibraryLoad`] if `path` cannot be loaded.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn bind_to_library(path: impl AsRef<Path>) -> Result<Self, Error> {
        let p = path.as_ref().to_path_buf();
        let raw =
            try_init_global(|| RawPdfium::bind_to_library(&p).map_err(|e| map_bind_err(p, e)))?;
        Ok(Self { pdfium: raw })
    }

    /// Binds dynamically to the OS system `libpdfium` library (or reuses the
    /// active handle if already initialized in this process).
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if `libpdfium` cannot be loaded from the system path.
    pub fn bind_to_system_library() -> Result<Self, Error> {
        let raw = try_init_global(|| {
            RawPdfium::bind_to_system_library()
                .map_err(|e| map_bind_err(PathBuf::from("libpdfium"), e))
        })?;
        Ok(Self { pdfium: raw })
    }

    /// Locates and binds to `libpdfium` from `$PDF_RASTER_PDFIUM`,
    /// `$PDFIUM_LIB_DIR`, or the OS dynamic library search path.
    ///
    /// # Errors
    ///
    /// Returns [`Error::LibraryNotFound`] or [`Error::LibraryLoad`] on failure.
    pub fn from_env() -> Result<Self, Error> {
        let raw = try_init_global(bind_from_env_or_system)?;
        Ok(Self { pdfium: raw })
    }

    /// Underlying [`pdfium_render::prelude::Pdfium`] handle, for a host's
    /// own PDFium calls: each made, and each object they return used and
    /// dropped, under [`PdfiumBackend::lock`].
    #[must_use]
    pub const fn pdfium(&self) -> &'static RawPdfium {
        self.pdfium
    }

    /// Takes the process-wide PDFium lock, waiting behind every thread that
    /// asked before, and holds it until the returned [`PdfiumLock`] is
    /// dropped: what every operation of the adapter holds, and what a host
    /// holds around its own calls on [`PdfiumBackend::pdfium`]. There's one
    /// lock whichever `PdfiumBackend` is asked. A thread that holds it
    /// already takes it again at once.
    pub fn lock(&self) -> PdfiumLock {
        PdfiumLock::take()
    }

    /// Opens `source` as [`RenderBackend::open`] does, and gives the
    /// document as the adapter's own type: a [`RenderedDoc`] still, and
    /// [`PdfiumDoc::document`] for a host's own calls on the same PDFium
    /// document (its text, its form), so a host that draws a document and
    /// asks PDFium about it opens it once.
    ///
    /// # Errors
    ///
    /// As [`RenderBackend::open`]: [`BackendError::Locked`] where no
    /// password opens it, [`BackendError::Refused`] for a file PDFium refuses
    /// (or a source that failed a read), and [`BackendError::Backend`] for the
    /// adapter's own failure.
    pub fn open_doc(
        &self,
        source: Arc<dyn ByteSource>,
        passwords: &[&str],
    ) -> Result<PdfiumDoc, BackendError> {
        each_password(passwords, |password| {
            let unread = Arc::<Unread>::default();
            let reader = SourceReader::new(Arc::clone(&source), Arc::clone(&unread));
            self.load(reader, unread, password)
        })
    }

    /// The document `reader` gives, loaded under the lock; `unread` is where
    /// `reader` keeps a read its source failed.
    fn load<R: Read + Seek + Send + 'static>(
        &self,
        reader: R,
        unread: Arc<Unread>,
        password: Option<&str>,
    ) -> Result<PdfiumDoc, BackendError> {
        if password.is_some_and(|pw| pw.contains('\0')) {
            return Err(BackendError::custom(Error::InvalidPassword));
        }
        // Held from the load to the page count, so `FPDF_GetLastError` reads
        // this load's code and no other thread's; taken before `doc` is
        // made, so a `doc` dropped on the way out is dropped under it.
        let _pdfium = self.lock();
        let loaded = self.pdfium.load_pdf_from_reader(reader, password);
        // A read the source failed is the source's trouble, whatever PDFium
        // made of the bytes it didn't get: a format error, or a document.
        if let Some(err) = unread.get() {
            return Err(BackendError::refused(Refusal::Source, err));
        }
        let doc = loaded.map_err(|err| open_err(map_doc_err(err)))?;
        let page_count = usize::try_from(doc.pages().len()).unwrap_or(0);
        let doc = PdfiumDoc {
            doc: Some(doc),
            page_count,
            pages_read: Mutex::new(HashMap::new()),
            unread,
        };
        match doc.unread.get() {
            Some(err) => Err(BackendError::refused(Refusal::Source, err)),
            None => Ok(doc),
        }
    }
}

/// A document [`PdfiumBackend`] opened: a [`RenderedDoc`], and the PDFium
/// document under it ([`PdfiumDoc::document`]) for a host's own calls.
///
/// [`PdfiumBackend::open_doc`] gives one; [`RenderBackend::open`] gives the
/// same, boxed. It's `Send + Sync`, and every call of the adapter's on it
/// takes [`PdfiumBackend::lock`] itself. Dropped, it closes the PDFium
/// document under the lock, from whichever thread drops it. Its pages are
/// drawn by PDFium's own rules, appearances and hinting, whatever
/// [`RenderOpts`] says of them ([`PdfiumBackend`]'s "What It Draws By").
pub struct PdfiumDoc {
    /// The document, there until the drop, which closes it under the lock.
    doc: Option<PdfDocument<'static>>,
    page_count: usize,
    /// What's been read of each page, kept from its first read.
    pages_read: Mutex<HashMap<usize, PageRead>>,
    /// A read the document's source failed, once one has.
    unread: Arc<Unread>,
}

/// What the adapter reads of a page once and keeps: its geometry, and its
/// size as PDFium gives it (`FPDF_GetPageWidthF`, `FPDF_GetPageHeightF`: its
/// visible box turned by its `/Rotate`, in points), which places a draw
/// without widgets ([`placed`]).
#[derive(Debug, Clone, Copy, PartialEq)]
struct PageRead {
    geom: PageGeom,
    pdfium_size: PageSize,
}

impl fmt::Debug for PdfiumDoc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PdfiumDoc")
            .field("page_count", &self.page_count)
            .finish_non_exhaustive()
    }
}

impl PdfiumDoc {
    /// The PDFium document, for a host's own calls on it through
    /// [`pdfium_render`]: its pages' text, its form, a save. Each call, and
    /// each use and drop of what it returns (a page, its text), is made
    /// under [`PdfiumBackend::lock`], as every call on
    /// [`PdfiumBackend::pdfium`] is:
    ///
    /// ```no_run
    /// # use std::sync::Arc;
    /// # use pdfs::RenderedDoc;
    /// # use pdfs::pdfium::PdfiumBackend;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let bytes: Vec<u8> = Vec::new();
    /// let backend = PdfiumBackend::from_env()?;
    /// let doc = backend.open_doc(Arc::new(bytes), &[])?;
    /// let text = {
    ///     let _pdfium = backend.lock();
    ///     let page = doc.document().pages().get(0)?;
    ///     page.text()?.all()
    /// };
    /// // The same document draws through the trait, which takes the lock itself.
    /// let geom = doc.page_geom(0)?;
    /// # let _ = (text, geom);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The document reads its source as PDFium asks for blocks, during these
    /// calls too. A read the source fails during one is told to PDFium only
    /// as a block that didn't read, so the call answers with what PDFium
    /// made of the gap (no page, or a page without its content); the
    /// failure is kept, and the adapter's next geometry or render on this
    /// document, and every one after, fails with [`Error::Source`].
    ///
    /// The adapter doesn't follow a change made to the document through
    /// this. It keeps the page count from the open, and each page's
    /// geometry and size from the first [`RenderedDoc::page_geom`] or render
    /// of it, and goes on answering with them, sizing a draw by them and
    /// placing a draw without widgets by them ([`PdfiumBackend`]'s note on
    /// placing a page). A host that changes a page's boxes or its `/Rotate`,
    /// or which pages there are, after that gets the old count and
    /// geometry, and draws sized and placed for the page as it was. A
    /// change that leaves those as they were (a page's content, a flatten
    /// that keeps the box the page shows) is drawn as PDFium then has it.
    #[must_use]
    pub fn document(&self) -> &PdfDocument<'static> {
        self.doc()
    }
}

impl Drop for PdfiumDoc {
    fn drop(&mut self) {
        let _pdfium = PdfiumLock::take();
        self.doc = None;
    }
}

/// A loaded page, closed under the lock wherever it's dropped: so a render
/// can read a page's geometry, give the lock up while it makes its buffer,
/// and draw the page it loaded. Every other call on the page is made under
/// the lock by whoever holds this.
struct LoadedPage<'a>(Option<PdfPage<'a>>);

impl<'a> LoadedPage<'a> {
    fn get(&self) -> &PdfPage<'a> {
        self.0.as_ref().expect("the page is held until drop")
    }
}

impl Drop for LoadedPage<'_> {
    fn drop(&mut self) {
        let _pdfium = PdfiumLock::take();
        self.0 = None;
    }
}

impl PdfiumDoc {
    fn doc(&self) -> &PdfDocument<'static> {
        self.doc.as_ref().expect("the document is held until drop")
    }

    /// `result`, unless the document's source has failed a read: what PDFium
    /// made without the bytes (a page it couldn't load, a box it defaulted,
    /// a page drawn blank) isn't the document's, so the failure is the
    /// answer, then and for every call after.
    fn unless_unread<T>(&self, result: Result<T, BackendError>) -> Result<T, BackendError> {
        match self.unread.get() {
            Some(err) => Err(BackendError::custom(err)),
            None => result,
        }
    }

    /// Page `page_index`, loaded. The caller holds the lock.
    fn page(&self, page_index: usize) -> Result<LoadedPage<'_>, BackendError> {
        let out_of_bounds = || BackendError::PageOutOfBounds {
            page_index,
            page_count: self.page_count,
        };
        if page_index >= self.page_count {
            return Err(out_of_bounds());
        }
        let idx = PdfPageIndex::try_from(page_index).map_err(|_| out_of_bounds())?;
        let page = self.doc().pages().get(idx).map_err(|e| {
            BackendError::custom(Error::PageLoad {
                page_index,
                detail: e.to_string(),
            })
        });
        self.unless_unread(page).map(|page| LoadedPage(Some(page)))
    }

    /// What was read of a page before, if it was.
    fn known(&self, page_index: usize) -> Option<PageRead> {
        let pages_read = self
            .pages_read
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pages_read.get(&page_index).copied()
    }

    /// What's read of `page` (its geometry and PDFium's size of it), read
    /// and kept. The caller holds the lock.
    fn read_page(&self, page_index: usize, page: &PdfPage<'_>) -> Result<PageRead, BackendError> {
        if let Some(read) = self.known(page_index) {
            return Ok(read);
        }
        let read = self.unless_unread(Ok(read_pdf_page(page)))?;
        let mut pages_read = self
            .pages_read
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pages_read.insert(page_index, read);
        Ok(read)
    }

    /// What `draw` makes of page `page_index`, under the lock from the
    /// page's load (unless `loaded` is it already) to its close, the lock
    /// given up before this returns.
    fn drawn<T>(
        &self,
        page_index: usize,
        loaded: Option<LoadedPage<'_>>,
        opts: &RenderOpts,
        draw: impl FnOnce(&PdfPage<'_>) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        let _pdfium = PdfiumLock::take();
        // A render that waited its turn may have been cancelled meanwhile.
        check_cancelled(opts).map_err(BackendError::Raster)?;
        let page = match loaded {
            Some(page) => page,
            None => self.page(page_index)?,
        };
        let drawn = draw(page.get());
        drop(page);
        self.unless_unread(drawn)
    }
}

impl RenderedDoc for PdfiumDoc {
    fn page_count(&self) -> usize {
        self.page_count
    }

    fn page_geom(&self, page_index: usize) -> Result<PageGeom, BackendError> {
        if page_index >= self.page_count {
            return Err(BackendError::PageOutOfBounds {
                page_index,
                page_count: self.page_count,
            });
        }
        if let Some(read) = self.known(page_index) {
            return Ok(read.geom);
        }
        let _pdfium = PdfiumLock::take();
        let page = self.page(page_index)?;
        self.read_page(page_index, page.get()).map(|read| read.geom)
    }

    fn render_page(
        &self,
        page_index: usize,
        opts: &RenderOpts,
    ) -> Result<(Pixmap, RenderSummary), BackendError> {
        check_cancelled(opts).map_err(BackendError::Raster)?;
        if matches!(opts.viewport, Viewport::Custom { .. }) && opts.draw.forms {
            return Err(BackendError::Unsupported(
                "PDFium cannot render interactive form widgets under Viewport::Custom",
            ));
        }

        if page_index >= self.page_count {
            return Err(BackendError::PageOutOfBounds {
                page_index,
                page_count: self.page_count,
            });
        }

        // The lock is held for PDFium's own work alone (the page's load, its
        // geometry and size where they aren't known yet, the draw, the page's
        // close), not while the pixel buffer is made and filled before the
        // draw or finished after it: renders on other threads wait for no
        // more.
        let mut loaded = None;
        let read = match self.known(page_index) {
            Some(read) => read,
            None => {
                let _pdfium = PdfiumLock::take();
                let page = self.page(page_index)?;
                let read = self.read_page(page_index, page.get())?;
                loaded = Some(page);
                read
            }
        };
        // PDFium always ignores `/UserUnit`, so resolve `Viewport::Dpi` under
        // PDFium's unscaled user-unit policy (`Rules::Pdfium`).
        let resolved = opts
            .viewport
            .resolve_with_rules(
                &read.geom,
                pdf_objects::pdf_tokenizer::Rules::Pdfium,
                &opts.limits,
            )
            .map_err(BackendError::Raster)?;

        let w_px = Pixels::try_from(resolved.width)
            .map_err(|_| BackendError::Raster(pdf_raster::Error::Limit(LimitKind::Dimensions)))?;
        let h_px = Pixels::try_from(resolved.height)
            .map_err(|_| BackendError::Raster(pdf_raster::Error::Limit(LimitKind::Dimensions)))?;

        let background = opts.background.unwrap_or([0, 0, 0, 0]);
        let want_bgra = opts.format == PixelFormat::Bgra8;

        let mut cfg = PdfRenderConfig::new()
            .set_format(PdfBitmapFormat::BGRA)
            .set_reverse_byte_order(!want_bgra)
            .render_annotations(opts.draw.annots)
            .use_print_quality(opts.medium == RenderMedium::Print)
            .set_path_smoothing(opts.anti_alias.paths)
            .set_text_smoothing(opts.anti_alias.text)
            .set_image_smoothing(opts.anti_alias.images);

        cfg = configure_viewport_render(cfg, opts, &read, &resolved, w_px, h_px)?;

        let pixmap = self.render_into_pixmap(
            page_index,
            loaded,
            opts,
            cfg,
            (resolved.width, resolved.height),
            (w_px, h_px),
            background,
        )?;
        Ok((pixmap, RenderSummary::unreported()))
    }
}

fn configure_viewport_render(
    mut cfg: PdfRenderConfig,
    opts: &RenderOpts,
    read: &PageRead,
    resolved: &ResolvedViewport,
    w_px: Pixels,
    h_px: Pixels,
) -> Result<PdfRenderConfig, BackendError> {
    match opts.viewport {
        Viewport::Page { rotation, .. } | Viewport::Dpi { rotation, .. } if opts.draw.forms => {
            Ok(cfg
                .set_fixed_size(w_px, h_px)
                .rotate(to_pdfium_rotation(rotation), false)
                .render_form_data(true))
        }
        Viewport::Tile {
            page_width,
            page_height,
            x,
            y,
            rotation,
            ..
        } if opts.draw.forms => {
            let pw = Pixels::try_from(page_width).map_err(|_| {
                BackendError::Raster(pdf_raster::Error::Limit(LimitKind::Dimensions))
            })?;
            let ph = Pixels::try_from(page_height).map_err(|_| {
                BackendError::Raster(pdf_raster::Error::Limit(LimitKind::Dimensions))
            })?;
            let ox = Pixels::try_from(x)
                .ok()
                .and_then(Pixels::checked_neg)
                .ok_or_else(|| {
                    BackendError::Raster(pdf_raster::Error::InvalidViewport(
                        "tile offset overflows Pixels",
                    ))
                })?;
            let oy = Pixels::try_from(y)
                .ok()
                .and_then(Pixels::checked_neg)
                .ok_or_else(|| {
                    BackendError::Raster(pdf_raster::Error::InvalidViewport(
                        "tile offset overflows Pixels",
                    ))
                })?;
            Ok(cfg
                .set_fixed_size(pw, ph)
                .set_origin(ox, oy)
                .rotate(to_pdfium_rotation(rotation), false)
                .render_form_data(true))
        }
        _ => {
            let m = matrix_without_widgets(&opts.viewport, read, resolved)?;
            cfg = cfg
                .set_fixed_size(w_px, h_px)
                .render_form_data(false)
                .reset_matrix(PdfMatrix::new(m.a, m.b, m.c, m.d, m.e, m.f))
                .map_err(BackendError::custom)?;
            Ok(cfg)
        }
    }
}

/// The matrix PDFium draws a page by without widgets
/// (`FPDF_RenderPageBitmapWithMatrix`, which applies it to the page's display
/// space: the page as shown, its `/Rotate` applied, a pixel a point, `y`
/// down), `resolved` being `viewport`'s for the page `read` is of.
///
/// Under [`Viewport::Page`], [`Viewport::Dpi`] and [`Viewport::Tile`], it's
/// [`placed`] from PDFium's own size of the page, at the size, origin and
/// turn a draw with widgets is given (`configure_viewport_render`), so the
/// page lands where that draw puts it. Under any other viewport, it's the
/// viewport's `page_to_device` after the display space's inverse.
fn matrix_without_widgets(
    viewport: &Viewport,
    read: &PageRead,
    resolved: &ResolvedViewport,
) -> Result<Matrix, BackendError> {
    let m = match *viewport {
        Viewport::Page { rotation, .. } | Viewport::Dpi { rotation, .. } => placed(
            read.pdfium_size,
            (resolved.width, resolved.height),
            (0, 0),
            rotation,
        ),
        Viewport::Tile {
            page_width,
            page_height,
            x,
            y,
            rotation,
            ..
        } => placed(
            read.pdfium_size,
            (page_width, page_height),
            (x, y),
            rotation,
        ),
        _ => {
            let Some(view0_to_page) = read.geom.to_view().inverse() else {
                return Err(BackendError::Raster(pdf_raster::Error::InvalidViewport(
                    "singular unrotated view transform",
                )));
            };
            return Ok(view0_to_page.then(resolved.page_to_device));
        }
    };
    if !m.is_finite() || m.determinant() == 0.0 {
        return Err(BackendError::Raster(pdf_raster::Error::InvalidViewport(
            "singular placement of the page",
        )));
    }
    Ok(m)
}

/// The matrix that places a page PDFium gives as `pdfium_size` (its width
/// and height as shown, `/Rotate` applied) as PDFium places it drawing with
/// widgets: scaled to `full` pixels once turned a further `rotation`, the
/// pixel at `origin` of that at the bitmap's corner.
///
/// It's applied to the page's display space, so it's a scale, a turn and a
/// shift alone, in closed form and in `f32`: PDFium places an edge to a
/// fraction of a pixel, and a matrix through [`PageGeom`] (an inverse and two
/// products) differs from this one in its last bits even where the boxes
/// agree.
///
/// A side under a point is scaled as a point: no size, then, divides by
/// nothing, and a page that narrow covers its share of `full` and no more,
/// which is the one place this differs from the draw with widgets (that
/// stretches the page over `full` whatever its size).
fn placed(
    pdfium_size: PageSize,
    full: (u32, u32),
    origin: (u32, u32),
    rotation: Rotation,
) -> Matrix {
    let (w, h) = (pdfium_size.width, pdfium_size.height);
    let (turned_w, turned_h) = if rotation.is_quarter() {
        (h, w)
    } else {
        (w, h)
    };
    let sx = full.0 as f32 / turned_w.max(1.0);
    let sy = full.1 as f32 / turned_h.max(1.0);
    let (ox, oy) = (origin.0 as f32, origin.1 as f32);
    // x' = a x + c y + e, y' = b x + d y + f.
    let [a, b, c, d, e, f] = match rotation {
        Rotation::R0 => [sx, 0.0, 0.0, sy, -ox, -oy],
        Rotation::R90 => [0.0, sy, -sx, 0.0, sx * h - ox, -oy],
        Rotation::R180 => [-sx, 0.0, 0.0, -sy, sx * w - ox, sy * h - oy],
        Rotation::R270 => [0.0, -sy, sx, 0.0, -ox, sy * w - oy],
    };
    Matrix::new(a, b, c, d, e, f)
}

/// `buf`'s color channels multiplied by its alpha, in place.
fn premultiply(buf: &mut [u8]) {
    for px in buf.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
        px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
        px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
    }
}

impl PdfiumDoc {
    /// Page `page_index` drawn under `cfg` over `background`, as a pixmap of
    /// `opts.format`. PDFium draws straight into the pixmap's own buffer,
    /// made and filled before the lock is taken and finished after it's
    /// given up.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn render_into_pixmap(
        &self,
        page_index: usize,
        loaded: Option<LoadedPage<'_>>,
        opts: &RenderOpts,
        cfg: PdfRenderConfig,
        (width, height): (u32, u32),
        (w_px, h_px): (Pixels, Pixels),
        [br, bg, bb, ba]: [u8; 4],
    ) -> Result<Pixmap, BackendError> {
        let pixel_count = (width as usize) * (height as usize);
        let fill = if opts.format == PixelFormat::Bgra8 {
            [bb, bg, br, ba]
        } else {
            [br, bg, bb, ba]
        };
        // Pre-fill a single tightly packed pixel buffer directly in Rust so overhang
        // tiles are cleared cleanly and `Rgba8` / `Bgra8` require zero extra copies!
        let byte_len = pixel_count * 4;
        let mut buf = if fill == [0, 0, 0, 0] {
            vec![0_u8; byte_len]
        } else if fill == [255, 255, 255, 255] {
            vec![255_u8; byte_len]
        } else {
            let mut v = vec![0_u8; byte_len];
            for px in v.as_chunks_mut::<4>().0 {
                *px = fill;
            }
            v
        };
        let cfg = cfg.clear_before_rendering(false);
        self.drawn(page_index, loaded, opts, |page| {
            let mut bitmap =
                PdfBitmap::from_bytes(w_px, h_px, PdfBitmapFormat::BGRA, buf.as_mut_slice())
                    .map_err(BackendError::custom)?;
            page.render_into_bitmap_with_config(&mut bitmap, &cfg)
                .map_err(BackendError::custom)
        })?;
        if opts.format == PixelFormat::Rgba8Premul {
            premultiply(&mut buf);
        }
        Pixmap::from_bytes(width, height, opts.format, buf, &opts.limits)
            .map_err(BackendError::Raster)
    }

    /// Page `page_index` drawn under `cfg` over `background`, as a pixmap of
    /// `opts.format`. PDFium draws into a bitmap of its own, copied out
    /// under the lock and finished after it's given up.
    #[cfg(target_arch = "wasm32")]
    #[allow(clippy::too_many_arguments)]
    fn render_into_pixmap(
        &self,
        page_index: usize,
        loaded: Option<LoadedPage<'_>>,
        opts: &RenderOpts,
        cfg: PdfRenderConfig,
        (width, height): (u32, u32),
        (w_px, h_px): (Pixels, Pixels),
        [br, bg, bb, ba]: [u8; 4],
    ) -> Result<Pixmap, BackendError> {
        let cfg = cfg
            .set_reverse_byte_order(true)
            .clear_before_rendering(true)
            .set_clear_color(pdfium_render::prelude::PdfColor::new(br, bg, bb, ba));
        let mut buf = self.drawn(page_index, loaded, opts, |page| {
            let mut bitmap = PdfBitmap::empty(w_px, h_px, PdfBitmapFormat::BGRA)
                .map_err(BackendError::custom)?;
            page.render_into_bitmap_with_config(&mut bitmap, &cfg)
                .map_err(BackendError::custom)?;
            Ok(bitmap.as_rgba_bytes())
        })?;
        match opts.format {
            PixelFormat::Rgba8 => {}
            PixelFormat::Bgra8 => {
                for px in buf.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
            }
            PixelFormat::Rgba8Premul => premultiply(&mut buf),
        }
        Pixmap::from_bytes(width, height, opts.format, buf, &opts.limits)
            .map_err(BackendError::Raster)
    }
}

impl RenderBackend for PdfiumBackend {
    fn name(&self) -> &'static str {
        "pdfium"
    }

    /// Opens `source` where it is, through PDFium's custom file access, and
    /// tries each password on it there: no try copies the whole. The
    /// document is a [`PdfiumDoc`], boxed ([`PdfiumBackend::open_doc`]).
    fn open(
        &self,
        source: Arc<dyn ByteSource>,
        passwords: &[&str],
    ) -> Result<Box<dyn RenderedDoc>, BackendError> {
        self.open_doc(source, passwords)
            .map(|doc| Box::new(doc) as Box<dyn RenderedDoc>)
    }
}

fn to_pdfium_rotation(rot: Rotation) -> PdfPageRenderRotation {
    match rot {
        Rotation::R0 => PdfPageRenderRotation::None,
        Rotation::R90 => PdfPageRenderRotation::Degrees90,
        Rotation::R180 => PdfPageRenderRotation::Degrees180,
        Rotation::R270 => PdfPageRenderRotation::Degrees270,
    }
}

fn from_pdfium_rotation(rot: PdfPageRenderRotation) -> Rotation {
    match rot {
        PdfPageRenderRotation::None => Rotation::R0,
        PdfPageRenderRotation::Degrees90 => Rotation::R90,
        PdfPageRenderRotation::Degrees180 => Rotation::R180,
        PdfPageRenderRotation::Degrees270 => Rotation::R270,
    }
}

/// What the adapter keeps of `page`: its geometry, and its width and height
/// as PDFium gives them, read once together.
fn read_pdf_page(page: &PdfPage<'_>) -> PageRead {
    let rotation = page.rotation().map_or(Rotation::R0, from_pdfium_rotation);
    let pdfium_w = page.width().value;
    let pdfium_h = page.height().value;

    // `FPDF_GetPageBoundingBox` (`boundaries().bounding()`) resolves inherited
    // `/MediaBox` and `/CropBox` entries up the `/Pages` tree, whereas
    // `FPDFPage_GetMediaBox` (`boundaries().media()`) inspects the leaf `/Page`
    // dictionary alone.
    let effective_box = page
        .boundaries()
        .bounding()
        .ok()
        .map(|b| {
            Rect::new(
                b.bounds.left().value,
                b.bounds.bottom().value,
                b.bounds.right().value,
                b.bounds.top().value,
            )
        })
        .unwrap_or_else(|| {
            let (unrot_w, unrot_h) = match rotation {
                Rotation::R90 | Rotation::R270 => (pdfium_h, pdfium_w),
                Rotation::R0 | Rotation::R180 => (pdfium_w, pdfium_h),
            };
            Rect::new(0.0, 0.0, unrot_w, unrot_h)
        });

    let media_box = page.boundaries().media().ok().map_or(effective_box, |b| {
        Rect::new(
            b.bounds.left().value,
            b.bounds.bottom().value,
            b.bounds.right().value,
            b.bounds.top().value,
        )
    });

    PageRead {
        geom: PageGeom::new(media_box, Some(effective_box), rotation),
        pdfium_size: PageSize {
            width: pdfium_w,
            height: pdfium_h,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;
    use pdf_structure::read::Segments;

    fn internal(err: PdfiumInternalError) -> BackendError {
        open_err(map_doc_err(PdfiumError::PdfiumLibraryInternalError(err)))
    }

    #[test]
    fn a_failed_load_says_whose_trouble_it_is() {
        // A password: asked for, not a refusal.
        assert!(matches!(
            internal(PdfiumInternalError::PasswordError),
            BackendError::Locked
        ));
        assert_eq!(LoadFailure::Password.refusal(), None);

        // The file's own trouble: refused, named, PDFium's code kept.
        for (code, refusal, failure) in [
            (
                PdfiumInternalError::FormatError,
                Refusal::Format,
                LoadFailure::Format,
            ),
            (
                PdfiumInternalError::SecurityError,
                Refusal::Security,
                LoadFailure::Security,
            ),
            (
                PdfiumInternalError::FileError,
                Refusal::Source,
                LoadFailure::File,
            ),
            (
                PdfiumInternalError::PageError,
                Refusal::Unknown,
                LoadFailure::Page,
            ),
            (
                PdfiumInternalError::Unknown,
                Refusal::Unknown,
                LoadFailure::Unknown,
            ),
        ] {
            let err = internal(code);
            assert_eq!(err.refusal(), Some(refusal));
            let BackendError::Refused { error, .. } = &err else {
                panic!("{err}");
            };
            assert_eq!(
                error.downcast_ref::<Error>(),
                Some(&Error::DocumentLoad { reason: failure })
            );
        }
        // The message is whole: the shared reason, then PDFium's own words.
        assert_eq!(
            internal(PdfiumInternalError::FormatError).to_string(),
            "the document was refused: it isn't a PDF the engine can read: \
             PDFium refused the document: a format error (FPDF_ERR_FORMAT)"
        );
        assert_eq!(
            Error::DocumentLoad {
                reason: LoadFailure::Security
            }
            .to_string(),
            "PDFium refused the document: an unsupported security scheme (FPDF_ERR_SECURITY)"
        );

        // The adapter's own: neither.
        let own = open_err(map_doc_err(PdfiumError::NoPagesInDocument));
        let BackendError::Backend(boxed) = &own else {
            panic!("{own}");
        };
        assert!(matches!(
            boxed.downcast_ref::<Error>(),
            Some(Error::Binding { .. })
        ));
    }

    #[test]
    fn a_source_reads_as_a_file_by_read_and_seek() {
        let whole: Vec<u8> = (0..200).collect();
        let parts = Segments::new(vec![
            Arc::from(&whole[..50]),
            Arc::from(&whole[50..51]),
            Arc::from(&whole[51..]),
        ]);
        let mut reader = SourceReader::new(Arc::new(parts), Arc::default());
        // A block across every part is filled whole by one read.
        let mut block = [0_u8; 120];
        assert_eq!(reader.seek(SeekFrom::Start(40)).unwrap(), 40);
        assert_eq!(reader.read(&mut block).unwrap(), 120);
        assert_eq!(block[..], whole[40..160]);
        // The last block is as long as the bytes left; then none.
        assert_eq!(reader.read(&mut block).unwrap(), 40);
        assert_eq!(block[..40], whole[160..]);
        assert_eq!(reader.read(&mut block).unwrap(), 0);
        // From the end, as PDFium looks for the trailer; and past it.
        assert_eq!(reader.seek(SeekFrom::End(-8)).unwrap(), 192);
        assert_eq!(reader.seek(SeekFrom::Current(-2)).unwrap(), 190);
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, whole[190..]);
        assert_eq!(reader.seek(SeekFrom::End(10)).unwrap(), 210);
        assert_eq!(reader.read(&mut block).unwrap(), 0);
        assert!(reader.seek(SeekFrom::End(-201)).is_err());
    }

    #[test]
    fn a_read_the_source_fails_is_kept_and_the_first_stays() {
        /// Fails each read with its number, and panics in the third.
        struct Failing(AtomicUsize);
        impl ByteSource for Failing {
            fn len(&self) -> usize {
                64
            }
            fn read_at(&self, _: std::ops::Range<usize>) -> io::Result<std::borrow::Cow<'_, [u8]>> {
                match self.0.fetch_add(1, Ordering::SeqCst) {
                    2 => panic!("the source's own trouble"),
                    n => Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("gone at read {n}"),
                    )),
                }
            }
        }
        let unread = Arc::<Unread>::default();
        let source = Arc::new(Failing(AtomicUsize::new(0)));
        let mut reader = SourceReader::new(source, Arc::clone(&unread));
        assert_eq!(unread.get(), None);
        let err = reader.read(&mut [0; 8]).unwrap_err();
        assert_eq!(err.to_string(), "gone at read 0");
        let kept = Error::Source {
            kind: io::ErrorKind::TimedOut,
            detail: "gone at read 0".to_owned(),
        };
        assert_eq!(unread.get(), Some(kept.clone()));
        assert_eq!(
            kept.to_string(),
            "the document's source didn't read: gone at read 0"
        );
        // A later failure doesn't take the first one's place, and a panic
        // in a read is a read that failed, not an unwind into PDFium.
        assert!(reader.read(&mut [0; 8]).is_err());
        let panicked = reader.read(&mut [0; 8]).unwrap_err();
        assert_eq!(panicked.to_string(), "the source's read panicked");
        assert_eq!(unread.get(), Some(kept));

        // A source that gives fewer bytes than asked has failed the read.
        struct Short;
        impl ByteSource for Short {
            fn len(&self) -> usize {
                64
            }
            fn read_at(&self, _: std::ops::Range<usize>) -> io::Result<std::borrow::Cow<'_, [u8]>> {
                Ok(std::borrow::Cow::Borrowed(&[1, 2, 3]))
            }
        }
        let unread = Arc::<Unread>::default();
        let mut reader = SourceReader::new(Arc::new(Short), Arc::clone(&unread));
        let mut block = [0_u8; 8];
        assert_eq!(
            reader.read(&mut block).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(block, [0; 8]);
        assert!(matches!(
            unread.get(),
            Some(Error::Source {
                kind: io::ErrorKind::UnexpectedEof,
                ..
            })
        ));
    }

    #[test]
    fn passwords_are_tried_in_order_after_none() {
        // What each open was given, for a document `password` opens.
        let tried = |password: Option<&str>, passwords: &[&str]| {
            let mut tried = Vec::new();
            let opened = each_password(passwords, |given| {
                tried.push(given.map(str::to_owned));
                if given == password {
                    Ok(())
                } else {
                    Err(BackendError::Locked)
                }
            });
            (tried, opened.is_ok())
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            tried(Some("two"), &["one", "two", "three"]),
            (vec![None, some("one"), some("two")], true)
        );
        // No password is tried first, and alone where it opens the document.
        assert_eq!(tried(None, &["one"]), (vec![None], true));
        // None opens it: locked, each tried once; with none given, one open.
        assert_eq!(
            tried(Some("x"), &["a", "b"]),
            (vec![None, some("a"), some("b")], false)
        );
        assert_eq!(tried(Some("x"), &[]), (vec![None], false));
        // A failure that isn't the lock ends the tries.
        let mut opens = 0;
        let refused = each_password::<()>(&["a", "b"], |_| {
            opens += 1;
            Err(BackendError::Unsupported("that"))
        });
        assert!(matches!(refused, Err(BackendError::Unsupported("that"))));
        assert_eq!(opens, 1);
    }

    #[test]
    fn a_draw_without_widgets_is_placed_from_pdfiums_own_size_of_the_page() {
        use pdf_objects::pdf_tokenizer::Rules;
        use pdf_raster::Limits;

        // A page whose crop box, 100 by 80, is offset in its media box, and
        // which `/Rotate 90` shows 80 wide and 100 high, as PDFium gives it.
        let geom = PageGeom::new(
            Rect::new(0.0, 0.0, 200.0, 200.0),
            Some(Rect::new(20.0, 10.0, 120.0, 90.0)),
            Rotation::R90,
        );
        let read = PageRead {
            geom,
            pdfium_size: PageSize {
                width: 80.0,
                height: 100.0,
            },
        };
        let matrix = |read: &PageRead, viewport: Viewport| {
            let resolved = viewport
                .resolve_with_rules(&read.geom, Rules::Pdfium, &Limits::DEFAULT)
                .unwrap();
            matrix_without_widgets(&viewport, read, &resolved)
        };
        let tile = |page_width, page_height, x, y, rotation| Viewport::Tile {
            page_width,
            page_height,
            x,
            y,
            w: 64,
            h: 32,
            rotation,
        };

        // Tiles of it turned each way: the page scaled to the tile's page,
        // turned on its display space, the tile's corner at the origin.
        // A quarter turn shows it 100 by 80, here 250 by 200: 2.5 a point.
        assert_eq!(
            matrix(&read, tile(250, 200, 30, 40, Rotation::R90)).unwrap(),
            Matrix::new(0.0, 2.5, -2.5, 0.0, 220.0, -40.0)
        );
        assert_eq!(
            matrix(&read, tile(250, 200, 30, 40, Rotation::R270)).unwrap(),
            Matrix::new(0.0, -2.5, 2.5, 0.0, -30.0, 160.0)
        );
        assert_eq!(
            matrix(&read, tile(160, 200, 16, 8, Rotation::R0)).unwrap(),
            Matrix::new(2.0, 0.0, 0.0, 2.0, -16.0, -8.0)
        );
        assert_eq!(
            matrix(&read, tile(160, 200, 16, 8, Rotation::R180)).unwrap(),
            Matrix::new(-2.0, 0.0, 0.0, -2.0, 144.0, 192.0)
        );

        // A whole page, by width or by resolution, at the size it resolves
        // to (160 by 200) from the corner.
        let page = Viewport::Page {
            width: 160,
            rotation: Rotation::R0,
        };
        assert_eq!(
            matrix(&read, page).unwrap(),
            Matrix::new(2.0, 0.0, 0.0, 2.0, 0.0, 0.0)
        );
        let dpi = Viewport::Dpi {
            dpi: 144.0,
            rotation: Rotation::R180,
        };
        assert_eq!(
            matrix(&read, dpi).unwrap(),
            Matrix::new(-2.0, 0.0, 0.0, -2.0, 160.0, 200.0)
        );

        // In `f32`, a scale is one division and a shift one product less the
        // origin, each rounded once: a Letter page 1000 wide, turned a
        // quarter (so 773 high), is 1000 / 792 and 773 / 612 a point, and its
        // far edge lands at 1000 exactly.
        let letter = PageRead {
            geom: PageGeom::new(Rect::LETTER, None, Rotation::R0),
            pdfium_size: PageSize {
                width: 612.0,
                height: 792.0,
            },
        };
        let turned = Viewport::Page {
            width: 1000,
            rotation: Rotation::R90,
        };
        let m = matrix(&letter, turned).unwrap();
        assert_eq!(
            [m.b.to_bits(), m.c.to_bits(), m.e.to_bits()],
            [0x3fa1_ac57, 0xbfa1_9dbd, 0x447a_0000],
            "{m:?}"
        );
        assert_eq!(
            m,
            Matrix::new(0.0, 1.263_071_9, -1.262_626_3, 0.0, 1000.0, 0.0)
        );

        // It's PDFium's size of the page that places it, not the geometry's:
        // told the page is half as big, a tile of the same size is twice
        // the scale.
        let halved = PageRead {
            pdfium_size: PageSize {
                width: 40.0,
                height: 50.0,
            },
            ..read
        };
        assert_eq!(
            matrix(&halved, tile(160, 200, 16, 8, Rotation::R0)).unwrap(),
            Matrix::new(4.0, 0.0, 0.0, 4.0, -16.0, -8.0)
        );
        // A side under a point is scaled as a point: a page half a point
        // wide covers half of the 160 pixels across (a draw with widgets
        // stretches it over them all), and one of no width draws at the
        // same scale, not at none.
        for width in [0.5, 0.0] {
            let narrow = PageRead {
                pdfium_size: PageSize {
                    width,
                    height: 100.0,
                },
                ..read
            };
            assert_eq!(
                matrix(&narrow, tile(160, 200, 16, 8, Rotation::R0)).unwrap(),
                Matrix::new(160.0, 0.0, 0.0, 2.0, -16.0, -8.0),
                "{width} wide"
            );
            // Turned a quarter, the narrow side is the one down the bitmap.
            assert_eq!(
                matrix(&narrow, tile(200, 160, 16, 8, Rotation::R90)).unwrap(),
                Matrix::new(0.0, 160.0, -2.0, 0.0, 184.0, -8.0),
                "{width} wide, turned"
            );
        }
        // A size that places the page nowhere is refused, not drawn by
        // another matrix.
        let endless = PageRead {
            pdfium_size: PageSize {
                width: f32::INFINITY,
                height: 100.0,
            },
            ..read
        };
        assert!(matches!(
            matrix(&endless, tile(160, 200, 16, 8, Rotation::R0)),
            Err(BackendError::Raster(pdf_raster::Error::InvalidViewport(_)))
        ));

        // `Viewport::Custom` keeps its own matrix, after the display space's
        // inverse.
        let page_to_device = Matrix::new(1.5, 0.0, 0.0, -1.5, -30.0, 135.0);
        let custom = Viewport::Custom {
            width: 150,
            height: 120,
            page_to_device,
        };
        assert_eq!(
            matrix(&read, custom).unwrap(),
            geom.to_view().inverse().unwrap().then(page_to_device)
        );
    }

    #[test]
    fn a_render_told_to_stop_is_cancelled_before_pdfium_is_entered() {
        use std::sync::atomic::AtomicBool;
        let stop = Arc::new(AtomicBool::new(false));
        let opts = RenderOpts::dpi(72.0).with_stop(Arc::clone(&stop));
        assert!(check_cancelled(&opts).is_ok());
        assert!(check_cancelled(&RenderOpts::dpi(72.0)).is_ok());
        stop.store(true, Ordering::SeqCst);
        assert!(matches!(
            check_cancelled(&opts),
            Err(pdf_raster::Error::Cancelled)
        ));
    }

    #[test]
    fn the_adapter_and_its_errors_are_shared_across_threads() {
        fn check<T: Send + Sync>() {}
        check::<PdfiumBackend>();
        check::<Error>();
        check::<LoadFailure>();
        check::<PdfiumDoc>();
    }

    #[test]
    fn the_lock_is_neither_send_nor_sync() {
        // Each of these has one implementation for every type and one more
        // for a type that is `Send` (or `Sync`): naming the method without
        // saying which is ambiguous, so doesn't compile, for a type that is.
        trait NotSend<A> {
            fn held_by_its_thread() {}
        }
        impl<T: ?Sized> NotSend<()> for T {}
        impl<T: ?Sized + Send> NotSend<u8> for T {}
        trait NotSync<A> {
            fn held_by_its_thread() {}
        }
        impl<T: ?Sized> NotSync<()> for T {}
        impl<T: ?Sized + Sync> NotSync<u8> for T {}
        <PdfiumLock as NotSend<_>>::held_by_its_thread();
        <PdfiumLock as NotSync<_>>::held_by_its_thread();
    }

    #[test]
    fn the_lock_is_taken_and_given_up_as_a_threads_locals_are_destroyed() {
        /// What a host's per-thread cache of documents does as its thread
        /// ends: takes the lock in a thread-local's destructor.
        struct TakesOnDrop(Arc<AtomicUsize>);
        impl Drop for TakesOnDrop {
            fn drop(&mut self) {
                let outer = PdfiumLock::take();
                let inner = PdfiumLock::take();
                drop(outer);
                drop(inner);
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        thread_local! {
            static EARLY: std::cell::RefCell<Option<TakesOnDrop>> =
                const { std::cell::RefCell::new(None) };
            static LATE: std::cell::RefCell<Option<TakesOnDrop>> =
                const { std::cell::RefCell::new(None) };
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let worker = {
            let dropped = Arc::clone(&dropped);
            thread::spawn(move || {
                // One local registered before this thread first takes the
                // lock and one after, so one is destroyed on each side of
                // whatever the lock keeps for the thread.
                EARLY.with(|slot| *slot.borrow_mut() = Some(TakesOnDrop(Arc::clone(&dropped))));
                drop(PdfiumLock::take());
                LATE.with(|slot| *slot.borrow_mut() = Some(TakesOnDrop(dropped)));
            })
        };
        worker.join().expect("the thread ended without a panic");
        assert_eq!(dropped.load(Ordering::SeqCst), 2);
        // And the lock is free after it.
        drop(PdfiumLock::take());
    }

    #[test]
    fn the_lock_is_one_threads_at_a_time_and_a_thread_takes_it_again() {
        // A thread that holds it takes it again, and it's free only once
        // every hold is dropped, in whatever order.
        let outer = PdfiumLock::take();
        let inner = PdfiumLock::take();
        drop(outer);

        let inside = Arc::new(AtomicBool::new(false));
        let (asked, was_asked) = mpsc::channel();
        let waiter = {
            let inside = Arc::clone(&inside);
            thread::spawn(move || {
                asked.send(()).unwrap();
                let _lock = PdfiumLock::take();
                inside.store(true, Ordering::SeqCst);
            })
        };
        was_asked.recv().unwrap();
        thread::sleep(Duration::from_millis(50));
        assert!(!inside.load(Ordering::SeqCst), "taken while it was held");
        drop(inner);
        waiter.join().unwrap();
        assert!(inside.load(Ordering::SeqCst));

        // Many threads, each holding it twice over: never two inside.
        let within = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let within = Arc::clone(&within);
                thread::spawn(move || {
                    for _ in 0..200 {
                        let _a = PdfiumLock::take();
                        let _b = PdfiumLock::take();
                        assert_eq!(within.fetch_add(1, Ordering::SeqCst), 0);
                        thread::yield_now();
                        within.fetch_sub(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
    }
}
