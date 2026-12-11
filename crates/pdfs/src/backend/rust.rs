//! Pure-Rust [`RenderBackend`] implementation over [`crate::Pdf`].

use std::fmt;
use std::sync::Arc;

use pdf_crypt::Password;
use pdf_objects::Why;
use pdf_raster::FontFallback;
use pdf_semantics::{Error as Semantics, pages};
use pdf_structure::Encryption;
use pdf_structure::read::{self, ByteSource};

use super::{BackendError, Refusal, RenderBackend, RenderedDoc};
use crate::error::Error;
use crate::open::Options;

/// Pure-Rust [`RenderBackend`] powered by `pdfs` and `pdf-raster`.
///
/// Opens a [`Pdf`](crate::Pdf) over the source it's given (a `Pdf` is itself a
/// [`RenderedDoc`]), unlocks password-protected files via `pdf-crypt`, walks
/// and caches the page tree upfront during [`open`](RenderBackend::open), and
/// shares parsed font programs across pages. The returned [`RenderedDoc`] is
/// `Send + Sync` (`#![forbid(unsafe_code)]`) so caller threads can rasterize
/// pages or tiles in parallel.
///
/// The source is the reader's own ([`ByteSource`]), read as
/// [`from_bytes`](crate::from_bytes) reads it: bytes in memory in place, and
/// any other source (a file, [`Segments`](pdf_structure::read::Segments)) by
/// position, an object at a time, with no copy of the whole. What a source
/// says of itself beside its bytes (its first window, whether its file
/// changed) reaches the reader as it's said.
///
/// What an open fails with says whose trouble it is:
/// [`BackendError::Locked`] where no password opened the file;
/// [`BackendError::Refused`] where the file can't be drawn whatever the
/// password, with [`Refusal::Security`] for an encryption the reader doesn't
/// open, [`Refusal::Source`] for bytes that didn't read, and
/// [`Refusal::Format`] for a file with no catalog or no page tree; and
/// [`BackendError::Backend`] for the rest, a cap the reader reads under
/// among them. The error a refusal holds is the [`Error`](crate::Error),
/// and converting the [`BackendError`] to an `Error` (by `?`, say) gives it
/// back as it was; an unsupported encryption's is pdf-structure's
/// [`Unsupported`](pdf_structure::source::Unsupported). A [`Pdf`](crate::Pdf)
/// opened without a backend answers the same of an encryption when a page
/// is asked of it as a [`RenderedDoc`].
///
/// An `/Encrypt` entry that isn't a dictionary is refused for its security
/// too, as the reader reads it; PDFium reads such a file as one that isn't
/// encrypted, and draws it.
///
/// ```
/// use std::sync::Arc;
/// use pdfs::prelude::*;
///
/// let mut doc = Document::new();
/// let page = doc.add_page(Rect::new(0.0, 0.0, 72.0, 72.0));
/// page.fill_color(Color::rgb8([20, 120, 220]));
/// page.rect(0.0, 0.0, 72.0, 72.0);
/// page.paint(Paint::Fill);
/// let bytes: Vec<u8> = doc.to_bytes().unwrap();
///
/// let backend: &dyn RenderBackend = &RustBackend::new();
/// let rendered = backend.open(Arc::new(bytes), &[]).unwrap();
/// let (pixmap, _) = rendered.render_page(0, &RenderOpts::dpi(72.0)).unwrap();
/// assert_eq!(pixmap.pixel_rgba8(36, 36), Some([20, 120, 220, 255]));
/// assert!(pixmap.to_png().unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
/// ```
#[derive(Clone)]
pub struct RustBackend {
    options: Options<'static>,
    fallback: Option<Arc<dyn FontFallback>>,
}

impl Default for RustBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for RustBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RustBackend")
            .field("options", &self.options)
            .field("has_fallback", &self.fallback.is_some())
            .finish()
    }
}

impl RustBackend {
    /// Creates a [`RustBackend`] with viewer-compatible [`Options::DEFAULT`]
    /// and built-in fallback glyphs.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            options: Options::DEFAULT,
            fallback: None,
        }
    }

    /// Configures reader [`Options`] (bounds, rules, Flate backend).
    #[must_use]
    pub const fn with_options(mut self, options: Options<'static>) -> Self {
        self.options = options;
        self
    }

    /// Attaches a shared [`FontFallback`] provider for unembedded fonts.
    #[must_use]
    pub fn with_font_fallback(mut self, fallback: Arc<dyn FontFallback>) -> Self {
        self.fallback = Some(fallback);
        self
    }
}

impl RenderBackend for RustBackend {
    fn name(&self) -> &'static str {
        "pdf-raster"
    }

    fn open(
        &self,
        source: Arc<dyn ByteSource>,
        passwords: &[&str],
    ) -> Result<Box<dyn RenderedDoc>, BackendError> {
        let pws: Vec<Password<'_>> = passwords.iter().copied().map(Password).collect();
        let mut opts = self.options;
        if !pws.is_empty() {
            opts.passwords = &pws;
        }
        if let Some(ref fb) = self.fallback {
            opts.font_fallback = Some(fb);
        }
        let pdf = opts.from_bytes(source).map_err(open_err)?;
        match pdf.encryption() {
            Encryption::Locked => return Err(BackendError::Locked),
            Encryption::Unsupported(unsupported) => {
                return Err(BackendError::refused(
                    Refusal::Security,
                    unsupported.clone(),
                ));
            }
            _ => {}
        }
        pdf.prime_pages().map_err(open_err)?;
        Ok(Box::new(pdf))
    }
}

/// A failed open, as a host matches on it: the file locked, the file refused
/// and why, or the reader's own failure (a cap among them).
fn open_err(err: Error) -> BackendError {
    // A cap or a limit is the reader's, not the file's refusal. The reason is
    // matched, not triaged (`Unreadable::triage`): a host is told a source
    // that didn't give its bytes apart from a locked file, which triage puts
    // together, as it does a filter the reader doesn't take, which is the
    // reader's own.
    let why = |why: Why| match why {
        Why::Source => Some(Refusal::Source),
        Why::Damaged => Some(Refusal::Format),
        _ => None,
    };
    let refusal = match &err {
        Error::Unreadable(u) | Error::Semantics(Semantics::Pages(pages::Error::Unreadable(u)))
            if u.why == Why::Locked =>
        {
            return BackendError::Locked;
        }
        Error::Io(_) | Error::Read(read::Error::Io(_)) => Some(Refusal::Source),
        Error::Unreadable(u) | Error::Semantics(Semantics::Pages(pages::Error::Unreadable(u))) => {
            why(u.why)
        }
        Error::NoCatalog
        | Error::Semantics(Semantics::Pages(
            pages::Error::NoPages | pages::Error::Cycle | pages::Error::ParentLoop,
        )) => Some(Refusal::Format),
        _ => None,
    };
    match refusal {
        Some(reason) => BackendError::refused(reason, err),
        None => BackendError::custom(err),
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::io;
    use std::ops::Range;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pdf_fixtures::fixture::{Body, Xref, file};
    use pdf_objects::{Object, Rules, Stream, dict};
    use pdf_raster::RenderOpts;
    use pdf_structure::read::Segments;

    use super::*;
    use crate::prelude::{Color, Document, Paint, Password, Protection, Rect};

    /// A two-page file, a blue page and a red one, with a stream no page
    /// draws of `padding` bytes that don't compress.
    fn two_pages(padding: usize) -> Vec<u8> {
        let mut doc = Document::new();
        let page = doc.add_page(Rect::new(0.0, 0.0, 72.0, 72.0));
        page.fill_color(Color::rgb8([20, 120, 220]));
        page.rect(0.0, 0.0, 72.0, 72.0);
        page.paint(Paint::Fill);
        let page = doc.add_page(Rect::new(0.0, 0.0, 36.0, 36.0));
        page.fill_color(Color::rgb8([220, 40, 20]));
        page.rect(0.0, 0.0, 36.0, 36.0);
        page.paint(Paint::Fill);
        let mut seed = 0x9E37_79B9_u32;
        let noise: Vec<u8> = (0..padding)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let unused = Stream::new(dict! { "Type" => Object::name("Unused") }, noise);
        doc.structure_mut().add(Object::from(unused));
        doc.to_bytes().unwrap()
    }

    fn split(bytes: &[u8], at: &[usize]) -> Segments {
        let mut parts = Vec::new();
        let mut from = 0;
        for &to in at {
            parts.push(Arc::from(&bytes[from..to]));
            from = to;
        }
        parts.push(Arc::from(&bytes[from..]));
        Segments::new(parts)
    }

    /// A source that counts what's read of it, and can fail every read.
    struct Counted {
        parts: Segments,
        longest: AtomicUsize,
        fail: bool,
        /// How many bytes it says a read at an offset reads first.
        window: usize,
        /// How many times it was asked that.
        asked_window: AtomicUsize,
    }

    impl Counted {
        fn new(parts: Segments, fail: bool) -> Self {
            Self {
                parts,
                longest: AtomicUsize::new(0),
                fail,
                window: 4096,
                asked_window: AtomicUsize::new(0),
            }
        }
    }

    impl ByteSource for Counted {
        fn len(&self) -> usize {
            self.parts.len()
        }

        fn first_window(&self) -> usize {
            self.asked_window.fetch_add(1, Ordering::SeqCst);
            self.window
        }

        fn read_at(&self, range: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
            if self.fail {
                return Err(io::Error::other("the disk went away"));
            }
            self.longest.fetch_max(range.len(), Ordering::SeqCst);
            self.parts.read_at(range)
        }
    }

    #[test]
    fn a_source_in_parts_opens_and_draws_as_its_bytes_joined() {
        let bytes = two_pages(64);
        let backend = RustBackend::new();
        let whole = backend.open(Arc::new(bytes.clone()), &[]).unwrap();
        let opts = RenderOpts::dpi(72.0);
        // Split inside the header, inside an object and inside the trailer.
        let cuts = [
            [3, 9],
            [bytes.len() / 2, bytes.len() / 2 + 1],
            [0, bytes.len() - 7],
        ];
        for at in cuts {
            let doc = backend.open(Arc::new(split(&bytes, &at)), &[]).unwrap();
            assert_eq!(doc.page_count(), 2);
            for page in 0..2 {
                assert_eq!(doc.page_geom(page).unwrap(), whole.page_geom(page).unwrap());
                let (drawn, _) = doc.render_page(page, &opts).unwrap();
                assert_eq!(
                    drawn,
                    whole.render_page(page, &opts).unwrap().0,
                    "{at:?}/{page}"
                );
            }
            let first = doc.render_page(0, &opts).unwrap().0;
            assert_eq!(first.pixel_rgba8(36, 36), Some([20, 120, 220, 255]));
        }
        // One buffer alone is bytes in memory, read in place.
        let one = backend.open(Arc::new(split(&bytes, &[])), &[]).unwrap();
        assert_eq!(
            one.render_page(1, &opts).unwrap(),
            whole.render_page(1, &opts).unwrap()
        );
    }

    #[test]
    fn a_source_read_by_position_is_never_read_whole() {
        // A stream no page draws is most of the file.
        let bytes = two_pages(1 << 20);
        let source = Arc::new(Counted::new(split(&bytes, &[bytes.len() / 3]), false));
        let doc = RustBackend::new().open(source.clone(), &[]).unwrap();
        let (drawn, _) = doc.render_page(0, &RenderOpts::dpi(72.0)).unwrap();
        assert_eq!(drawn.pixel_rgba8(36, 36), Some([20, 120, 220, 255]));
        let longest = source.longest.load(Ordering::SeqCst);
        assert!(longest < bytes.len() / 8, "{longest} of {}", bytes.len());
    }

    #[test]
    fn what_a_source_says_of_its_first_window_reaches_the_reader() {
        let bytes = two_pages(1 << 16);
        let longest = |window: usize| {
            let mut source = Counted::new(split(&bytes, &[bytes.len() / 3]), false);
            source.window = window;
            let source = Arc::new(source);
            let doc = RustBackend::new().open(source.clone(), &[]).unwrap();
            assert_eq!(doc.page_count(), 2);
            assert!(source.asked_window.load(Ordering::SeqCst) > 0);
            source.longest.load(Ordering::SeqCst)
        };
        // The source's own window is the reader's: nothing between the two
        // drops it for the default.
        let (small, large) = (longest(64), longest(1 << 15));
        assert!(small < 4096, "{small}");
        assert!(large >= 1 << 15, "{large}");
    }

    #[test]
    fn bytes_in_memory_and_a_source_by_position_take_passwords_alike() {
        let mut doc = Document::new();
        doc.add_page(Rect::new(0.0, 0.0, 40.0, 40.0));
        let pw = Password("correct-pass").prepared().unwrap();
        doc.encrypt(&Protection::new(&pw)).unwrap();
        let bytes = doc.to_bytes().unwrap();
        let backend = RustBackend::new();
        let whole = || -> Arc<dyn ByteSource> { Arc::new(bytes.clone()) };
        let in_two = || -> Arc<dyn ByteSource> { Arc::new(split(&bytes, &[bytes.len() / 2])) };
        for source in [&whole as &dyn Fn() -> Arc<dyn ByteSource>, &in_two] {
            assert!(matches!(
                backend.open(source(), &[]),
                Err(BackendError::Locked)
            ));
            assert!(matches!(
                backend.open(source(), &["wrong"]),
                Err(BackendError::Locked)
            ));
            let opened = backend.open(source(), &["correct-pass"]).unwrap();
            assert_eq!(opened.page_count(), 1);
            let opened = backend.open(source(), &["wrong", "correct-pass"]).unwrap();
            assert_eq!(opened.page_count(), 1);
        }
    }

    #[test]
    fn a_refused_file_says_why_apart_from_a_locked_one() {
        let backend = RustBackend::new();
        let refusal = |bytes: &[u8]| {
            let err = backend.open(Arc::new(bytes.to_vec()), &[]).err().unwrap();
            let BackendError::Refused { reason, error } = &err else {
                panic!("not refused: {err}");
            };
            // The message is whole: the reason, then the reader's words, each
            // of its sources' with them.
            let words = pdf_objects::chain(&**error);
            assert_eq!(
                err.to_string(),
                format!("the document was refused: {reason}: {words}")
            );
            assert!(std::error::Error::source(&err).is_none());
            (*reason, words.to_string())
        };

        // Not a PDF, and a PDF with a catalog and no pages: its format.
        assert_eq!(refusal(b"not a pdf at all").0, Refusal::Format);
        let no_pages = file(
            "1.7",
            &[(
                1,
                Body::Object(Object::from(dict! { "Type" => Object::name("Catalog") })),
            )],
            dict! { "Root" => Object::reference(1) },
            Xref::Table,
        );
        let (reason, words) = refusal(&no_pages);
        assert_eq!(
            (reason, words.as_str()),
            (Refusal::Format, "the file has no pages")
        );

        // Another security handler's: its security, whatever the password.
        let other_handler = file(
            "1.7",
            &[
                (
                    1,
                    Body::Object(Object::from(dict! { "Type" => Object::name("Catalog") })),
                ),
                (
                    2,
                    Body::Object(Object::from(dict! {
                        "Filter" => Object::name("Vendor.Handler"),
                        "V" => 1,
                    })),
                ),
            ],
            dict! { "Root" => Object::reference(1), "Encrypt" => Object::reference(2) },
            Xref::Table,
        );
        assert_eq!(refusal(&other_handler).0, Refusal::Security);
        let with_password = backend
            .open(Arc::new(other_handler.clone()), &["any"])
            .err()
            .unwrap();
        assert_eq!(with_password.refusal(), Some(Refusal::Security));
        let BackendError::Refused { error, .. } = &with_password else {
            unreachable!()
        };
        assert!(
            error
                .downcast_ref::<pdf_structure::source::Unsupported>()
                .is_some()
        );
        // A `Pdf` opened without the backend says the same when a page is
        // asked of it, where a locked one says locked.
        let direct = Options::DEFAULT
            .from_bytes(other_handler.as_slice())
            .unwrap();
        let direct: &dyn RenderedDoc = &direct;
        assert_eq!(direct.page_count(), 0);
        for err in [
            direct.page_geom(0).err().unwrap(),
            direct.render_page(0, &RenderOpts::dpi(72.0)).err().unwrap(),
        ] {
            assert_eq!(err.refusal(), Some(Refusal::Security), "{err}");
            assert_eq!(err.to_string(), with_password.to_string());
        }

        // A source that doesn't read: its source, the reader's error kept.
        let bytes = two_pages(64);
        let failing = Arc::new(Counted::new(split(&bytes, &[bytes.len() / 2]), true));
        let err = backend.open(failing, &[]).err().unwrap();
        assert_eq!(err.refusal(), Some(Refusal::Source));
        let BackendError::Refused { error, .. } = &err else {
            unreachable!()
        };
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::Read(read::Error::Io(_)))
        ));
        assert!(err.to_string().ends_with("the disk went away"), "{err}");
    }

    #[test]
    fn a_refusal_converts_back_to_the_readers_error() {
        let backend = RustBackend::new();
        let from = |bytes: &[u8]| {
            let err = backend.open(Arc::new(bytes.to_vec()), &[]).err().unwrap();
            Error::from(err)
        };
        // The reader's own error, as `?` into `pdfs::Error` gave it before
        // refusals were named.
        let no_catalog = from(b"%PDF-1.7\nnot a valid pdf");
        assert!(matches!(no_catalog, Error::NoCatalog), "{no_catalog:?}");
        let no_pages = file(
            "1.7",
            &[(
                1,
                Body::Object(Object::from(dict! { "Type" => Object::name("Catalog") })),
            )],
            dict! { "Root" => Object::reference(1) },
            Xref::Table,
        );
        let no_pages = from(&no_pages);
        assert!(
            matches!(
                no_pages,
                Error::Semantics(Semantics::Pages(pages::Error::NoPages))
            ),
            "{no_pages:?}"
        );
        assert_eq!(no_pages.to_string(), "the file has no pages");

        // A refusal whose error isn't the reader's stays a backend's error,
        // its message whole.
        let other = BackendError::refused(Refusal::Source, io::Error::other("the disk went away"));
        let other = Error::from(other);
        assert!(matches!(
            &other,
            Error::Backend(BackendError::Refused {
                reason: Refusal::Source,
                ..
            })
        ));
        assert_eq!(
            other.to_string(),
            "the document was refused: its bytes didn't read: the disk went away"
        );
    }

    #[test]
    fn a_source_behind_any_pointer_opens_as_itself() {
        let bytes = two_pages(64);
        let backend: &dyn RenderBackend = &RustBackend::new();
        let opts = RenderOpts::dpi(72.0);
        let whole = backend.open(Arc::new(bytes.clone()), &[]).unwrap();
        // A shared slice, a boxed source and one chosen as the program runs
        // are sources already; none is copied or wrapped to be opened.
        let shared: Arc<[u8]> = Arc::from(bytes.as_slice());
        let boxed: Box<dyn ByteSource> = Box::new(split(&bytes, &[bytes.len() / 2]));
        let chosen: Arc<dyn ByteSource> = Arc::new(bytes.clone());
        let sources: [Arc<dyn ByteSource>; 3] = [Arc::new(shared), Arc::new(boxed), chosen];
        for source in sources {
            let doc = backend.open(source, &[]).unwrap();
            assert_eq!(doc.page_count(), 2);
            for page in 0..2 {
                assert_eq!(
                    doc.render_page(page, &opts).unwrap(),
                    whole.render_page(page, &opts).unwrap()
                );
            }
        }
    }

    /// A page is drawn by the rules its file was opened by, whatever the
    /// draw's options say: printed, a group that's off but on for print
    /// (`/Usage /Print /PrintState /ON`) is on by PDFium's rules, which
    /// apply `/Usage` directly, and off by ISO 32000-2's, which apply it
    /// only through the configuration's `/AS` (8.11.4.4), here none.
    #[test]
    fn a_page_is_drawn_by_the_rules_its_file_was_opened_by() {
        let content = b"/OC /L1 BDC 0 0 1 rg 0 0 72 72 re f EMC".to_vec();
        let bytes = file(
            "1.7",
            &[
                (
                    1,
                    Body::Object(Object::from(dict! {
                        "Type" => Object::name("Catalog"),
                        "Pages" => Object::reference(2),
                        "OCProperties" => dict! {
                            "OCGs" => vec![Object::reference(5)],
                            "D" => dict! { "OFF" => vec![Object::reference(5)] },
                        },
                    })),
                ),
                (
                    2,
                    Body::Object(Object::from(dict! {
                        "Type" => Object::name("Pages"),
                        "Kids" => vec![Object::reference(3)],
                        "Count" => 1,
                    })),
                ),
                (
                    3,
                    Body::Object(Object::from(dict! {
                        "Type" => Object::name("Page"),
                        "Parent" => Object::reference(2),
                        "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(72), Object::from(72)],
                        "Resources" => dict! {
                            "Properties" => dict! { "L1" => Object::reference(5) },
                        },
                        "Contents" => Object::reference(4),
                    })),
                ),
                (4, Body::Stream(dict! {}, content)),
                (
                    5,
                    Body::Object(Object::from(dict! {
                        "Type" => Object::name("OCG"),
                        "Name" => Object::text("Print only"),
                        "Usage" => dict! {
                            "Print" => dict! { "PrintState" => Object::name("ON") },
                        },
                    })),
                ),
            ],
            dict! { "Root" => Object::reference(1) },
            Xref::Table,
        );
        let mut printed = RenderOpts::dpi(72.0);
        printed.medium = pdf_raster::RenderMedium::Print;
        let blue = Some([0, 0, 255, 255]);
        let white = Some([255, 255, 255, 255]);
        let mut iso = Options::DEFAULT;
        iso.rules = Rules::Iso;
        for (backend, drawn) in [
            (RustBackend::new(), blue),
            (RustBackend::new().with_options(iso), white),
        ] {
            let doc = backend.open(Arc::new(bytes.clone()), &[]).unwrap();
            for rules in [Rules::Iso, Rules::Pdfium] {
                printed.rules = rules;
                let (pixmap, _) = doc.render_page(0, &printed).unwrap();
                assert_eq!(pixmap.pixel_rgba8(36, 36), drawn, "{rules:?}");
            }
            // The defaults, `Rules::Iso`'s, draw the screen's: the group off.
            let (pixmap, _) = doc.render_page(0, &RenderOpts::default()).unwrap();
            assert_eq!(pixmap.pixel_rgba8(0, 0), white);
        }
    }
}
