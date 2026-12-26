//! Standalone file-level inspection functions over [`pdf_structure::Reading`].
//!
//! [`Pdf`](crate::Pdf) methods delegate to these functions using its configured
//! rules, each with a budget of its bounds of its own. Call them directly when
//! you manage your own [`Reading`]
//! (version resolution, `/Info` metadata, XMP claims, and linearization checks).

use pdf_linearize::check::{self, Verdict};
use pdf_objects::access;
use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::version::Version;
use pdf_objects::{Triage, Unreadable};
use pdf_semantics::action::{self, OpenAction};
use pdf_semantics::dest::DestTable;
use pdf_semantics::files::{self, FileSpec};
use pdf_semantics::info::{self, Info};
use pdf_semantics::labels::{self, PageLabels};
use pdf_semantics::ocg::{self, OcProperties};
use pdf_semantics::outlines::{self, OutlineItem};
use pdf_semantics::pages::Pages;
use pdf_semantics::script::{self, DocumentScript};
use pdf_semantics::viewer::{self, CatalogView};
use pdf_semantics::xmp::{self, Claims, Metadata};
use pdf_semantics::{Fault, catalog};
use pdf_structure::read::{ByteSource, Reading};

use crate::error::Error;
use crate::phases::phase;

/// The version of the file `reading` reads: the later, by number, of its
/// header's and its catalog's `/Version`, a name, which a file updated to a
/// later version than its header says has (ISO 32000-2, 7.7.2); the header's
/// where the catalog has none that reads as one, or there's no catalog, or
/// it's damaged; none where neither says one. So `/1.10` is later than
/// `1.9`. The `/Version` is read by the reading's rules
/// ([`Reading::rules`]): by PDFium's where it's written, as
/// `FPDF_GetFileVersion` reads it (`GetNameFor`, `as of chromium/8152`); by
/// ISO 32000-2's through its chain of references (7.3.10).
///
/// ```
/// use pdfs::pdf_objects::version::Version;
/// use pdfs::pdf_structure::read::{Options, Reading};
///
/// // A 1.9 file updated to 1.10, which its catalog says.
/// let file = b"%PDF-1.9\n1 0 obj\n<< /Type /Catalog /Version /1.10 >>\nendobj\n\
///     xref\n0 2\n0000000000 65535 f \n0000000009 00000 n \n\
///     trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n60\n%%EOF\n";
/// let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
/// assert!(reading.faults().is_empty());
/// assert_eq!(pdfs::file::version(&reading), Ok(Some(Version::new(1, 10))));
/// ```
///
/// # Errors
///
/// The [`Unreadable`] of a catalog, or of its `/Version`'s object, that
/// doesn't read for the reader's own reason, past a cap it reads under,
/// behind a password, or whose bytes the source didn't give: never read as
/// no `/Version`.
pub fn version<S: ByteSource>(reading: &Reading<S>) -> Result<Option<Version>, Unreadable> {
    let header = reading.header_version();
    let root = match catalog(reading, reading.trailer().dict()).map_err(Unreadable::triage) {
        Ok(root) => root,
        Err(Triage::Damaged(_)) => None,
        Err(Triage::Limit(unreadable) | Triage::Propagate(unreadable)) => return Err(unreadable),
    };
    let rules = reading.rules();
    let named = match root {
        Some(root) => access::name_for_with(reading, root, None, b"Version", rules, &mut ())?,
        None => None,
    };
    Ok(header.max(named.and_then(Version::parse)))
}

/// What the file `reading` reads says of itself: its trailer's `/Info`, the
/// document information dictionary (ISO 32000-2, 14.3.3), read typed, its
/// text strings decoded by `rules` (pdf-semantics' [`info::read`]); none
/// where the trailer has none, or it isn't a dictionary. What departs from
/// the clause is told to `sink`.
///
/// ```
/// use pdfs::pdf_objects::dict;
/// use pdfs::prelude::*;
///
/// // A file of one page whose trailer names an author.
/// let mut doc = Document::new();
/// doc.add_page(Rect::LETTER);
/// let info = doc.structure_mut().add(dict! { "Author" => Object::text("Ada") });
/// doc.structure_mut().trailer_mut().dict_mut().set("Info", info);
/// let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
///
/// // Over the reading, its text decoded by ISO's rules, every fault told.
/// let mut faults = Vec::new();
/// let info = pdfs::file::info(pdf.reading(), Rules::Iso, &mut faults).unwrap().unwrap();
/// assert_eq!(info.author.as_deref(), Some("Ada"));
/// assert!(faults.is_empty());
/// ```
///
/// # Errors
///
/// As [`info::read`] fails: the [`Unreadable`] of an object on the way that
/// doesn't read for the reader's own reason, and one of
/// [`Why::Locked`](pdf_objects::Why::Locked) for a string a file no password
/// opened holds as ciphertext.
pub fn info<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    sink: &mut K,
) -> Result<Option<Info>, Unreadable> {
    phase!(DEBUG, "info");
    match reading.trailer().dict().get(b"Info") {
        Some(dict) => info::read(reading, dict, rules, sink),
        None => Ok(None),
    }
}

/// What the file `reading` reads claims to conform to: its catalog's
/// metadata stream's packet, read within `budget` (pdf-semantics'
/// [`xmp::read_from`]); none where the catalog has no metadata stream.
/// What departs from XMP is told to `sink`. A packet that isn't UTF-8 is
/// told and has nothing read, so with `()` as the sink it reads as one that
/// claims nothing.
///
/// ```
/// use pdfs::prelude::*;
///
/// let mut claims = Claims::default();
/// claims.pdfvt_version = Some("PDF/VT-2".into());
/// let mut doc = Document::new();
/// doc.add_page(Rect::LETTER);
/// doc.claim(&claims).unwrap();
/// let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
///
/// let mut budget = pdf.reading().bounds().budget();
/// let read = pdfs::file::claims(pdf.reading(), &mut budget, &mut ()).unwrap();
/// assert_eq!(read, Some(claims));
/// ```
///
/// # Errors
///
/// [`Error::NoCatalog`] where there's no catalog, [`Error::Unreadable`]
/// where it doesn't read, and [`Error::Semantics`], pdf-semantics'
/// [`Xmp`](pdf_semantics::Error::Xmp), where the packet isn't read
/// whole, or at all: past `budget`'s `stream_bytes` or its memory left, or
/// its stream doesn't read for the reader's own reason, among the rest.
pub fn claims<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Option<Claims>, Error> {
    phase!(DEBUG, "claims");
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(xmp::read_from(reading, root, budget, sink)?)
}

/// Whether the file `reading` reads is linearized and its linearization
/// holds (pdf-linearize's [`check`](pdf_linearize::family::check())), its
/// facts' reads and the check within `budget`: a whole read only where the
/// file says it's linearized. What's wrong with it is told to `sink`, and what the
/// reader didn't read, for a cap, a password or filters it doesn't take, is
/// said as not judged ([`Verdict::judged_whole`]), never as the file's.
///
/// ```
/// use pdfs::prelude::*;
///
/// // A file of two pages, laid out for reading over a network.
/// let mut doc = Document::new();
/// doc.add_page(Rect::LETTER);
/// doc.add_page(Rect::new(0.0, 0.0, 595.0, 842.0));
/// let mut file = Vec::new();
/// let options = doc.linearize_options();
/// doc.save_linearized_to(&mut file, &options).unwrap();
/// let pdf = pdfs::from_bytes(file).unwrap();
///
/// // Over the reading, every finding told: none.
/// let mut findings = Vec::new();
/// let mut budget = pdf.bounds().budget();
/// let verdict = pdfs::file::linearized(pdf.reading(), &mut budget, &mut findings).unwrap();
/// assert!(verdict.linearized && verdict.holds && verdict.judged_whole);
/// assert!(findings.is_empty());
/// ```
///
/// # Errors
///
/// Only where the source doesn't give its bytes
/// ([`family::Error::Read`](pdf_linearize::family::Error::Read)).
pub fn linearized<S: ByteSource, K: check::Sink + ?Sized>(
    reading: &Reading<S>,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Verdict, pdf_linearize::family::Error> {
    phase!(DEBUG, "linearized", bytes = reading.size());
    pdf_linearize::family::check(reading, budget, sink)
}

/// Builds a [`DestTable`] from `reading`'s catalog (`/Names/Dests` and `/Dests`)
/// and `pages` under `rules`, its name tree's walk spending `budget`'s work.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] if `/Names/Dests` is past pdf-semantics' depth or
/// `budget`'s work, or an object of it doesn't read for such a reason.
pub fn dests<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    pages: &Pages<'_>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<DestTable, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(DestTable::read(
        reading,
        Some(root),
        pages,
        rules,
        budget,
        sink,
    )?)
}

/// Reads the document catalog's `/OpenAction` entry (ISO 32000-2, 7.7.2, Table
/// 29), if present.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] if `/OpenAction` exceeds pdf-semantics'
/// `ACTION_CHAIN` or `budget`, or an object of it doesn't read for such a
/// reason.
pub fn open_action<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Option<OpenAction>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(action::open_action(reading, root, rules, budget, sink)?)
}

/// Reads standard Dublin Core, XMP Basic, Adobe PDF, and conformance metadata
/// from `reading`'s catalog `/Metadata` stream, within `budget`.
///
/// # Errors
///
/// Same error conditions as [`claims`].
pub fn metadata<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Option<Metadata>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(xmp::read_metadata_from(reading, root, budget, sink)?)
}

/// Reads the document outline (`/Outlines`) hierarchy from `reading`'s catalog,
/// each item spending a unit of `budget`'s work.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, or [`Error::Semantics`]
/// (pdf-semantics' [`Outlines`](pdf_semantics::Error::Outlines)) on
/// unreadable/locked objects or excessive `/A` chains.
pub fn outlines<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Option<Vec<OutlineItem>>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(outlines::read(reading, root, rules, budget, sink)?)
}

/// Reads the document's `/PageLabels` numbering table from `reading`'s catalog,
/// its number tree's walk spending `budget`'s work, and its ranges the memory.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] (pdf-semantics' [`Labels`](pdf_semantics::Error::Labels))
/// past `budget`, or for an object of the tree that doesn't read for such a reason.
pub fn page_labels<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Option<PageLabels>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(labels::read(reading, root, rules, budget, sink)?)
}

/// Reads all attachments from `reading`'s catalog `/Names /EmbeddedFiles` name
/// tree, its walk spending `budget`'s work, and its files the memory.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] (pdf-semantics' [`Files`](pdf_semantics::Error::Files))
/// past `budget`, or for an object of the tree that doesn't read for such a reason.
pub fn embedded_files<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Vec<FileSpec>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(files::embedded_files(reading, root, rules, budget, sink)?)
}

/// Finds the document's own scripts, which a viewer runs as it opens the file,
/// in `reading`'s catalog's `/Names /JavaScript` name tree (ISO 32000-2,
/// 12.6.4.17), its walk spending `budget`'s work
/// ([`script::document`]). None is decoded, run or parsed.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] (pdf-semantics' [`Script`](pdf_semantics::Error::Script))
/// past `budget`, or for an object of the tree that doesn't read for such a
/// reason.
pub fn document_scripts<'r, S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &'r Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Vec<DocumentScript<'r>>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(script::document(reading, root, rules, budget, sink)?)
}

/// Reads catalog-level `/AF` Associated Files from `reading`'s catalog, spending
/// `budget`.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] (pdf-semantics' [`Files`](pdf_semantics::Error::Files))
/// past `budget`, or for an object of a file that doesn't read for such a reason.
pub fn associated_files<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Vec<FileSpec>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(files::associated_files(
        reading, root, None, rules, budget, sink,
    )?)
}

/// Reads `reading`'s catalog `/OCProperties` optional content configuration,
/// spending `budget`.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Unreadable`] if
/// the catalog doesn't read for the reader's own reason, or
/// [`Error::Semantics`] (pdf-semantics' [`OptionalContent`](pdf_semantics::Error::OptionalContent))
/// past `budget`, or for an object of it that doesn't read for such a reason.
pub fn optional_content<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Option<OcProperties>, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(ocg::read(reading, root, rules, budget, sink)?)
}

/// Reads catalog display properties (`/PageLayout`, `/PageMode`, `/Lang`, and
/// `/ViewerPreferences`) from `reading`'s catalog.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, or [`Error::Unreadable`]
/// on locked/unreadable objects.
pub fn catalog_view<S: ByteSource, K: Sink<Fault> + ?Sized>(
    reading: &Reading<S>,
    rules: Rules,
    sink: &mut K,
) -> Result<CatalogView, Error> {
    let root = catalog(reading, reading.trailer().dict())?.ok_or(Error::NoCatalog)?;
    Ok(viewer::read(reading, root, rules, sink)?)
}
