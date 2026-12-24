//! Standalone document-building helpers over [`pdf_structure::Document`].
//!
//! [`Document`](crate::Document) delegates to these functions when deduplicating
//! resources, assembling page dictionaries, creating Standard 14 font resources,
//! and writing XMP conformance claims. What content draws with is written by
//! pdf-content-streams' resource writer, and an annotation added or a page
//! flattened by the crates that make them (pdf-forms'
//! [`register`](pdf_forms::default_resources::register), then pdf-annots'
//! [`BuiltAnnot::apply`](pdf_annots::BuiltAnnot::apply) and
//! [`FlattenPlan::apply`](pdf_annots::FlattenPlan::apply)), each through a
//! store of the document (pdf-objects' [`ObjectStore`]) that deflates each
//! new stream it's given, as these functions write what they make.

use std::collections::HashMap;

use pdf_annots::DefaultAppearance;
use pdf_content_streams::{
    Balance, Concat, ContentWriter, ErrorKind, Join, Res, ResCx, Reserved, ResourceNeeds,
};
use pdf_filters::Prediction;
use pdf_fonts::{Fonts, GlyphlessFont, Std14};
use pdf_forms::default_resources;
use pdf_gfx::{
    InvisibleTextOpts, PageGeom, PlacedLine, PlacedWord, Rect, Rotation, STATES, StripOpts,
    StrippedStreams,
};
use pdf_objects::access;
use pdf_objects::limits::Budget;
use pdf_objects::object::{Data, Stream};
use pdf_objects::store::{self, ObjectStore};
use pdf_objects::{
    DecodedStream, Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, dict,
};
use pdf_semantics::files::NewEmbeddedFile;
use pdf_semantics::info::{self, Info};
use pdf_semantics::labels::{self, LabelRange};
use pdf_semantics::outlines::{self, OutlineNode};
use pdf_semantics::pages::{self, Inheritable, PdfBox};
use pdf_semantics::viewer::{self, CatalogView};
use pdf_semantics::xmp::{self, Claims, Metadata};
use pdf_structure::Document;
use pdf_structure::write::{self, Deflate};

use crate::error::Error;
use crate::page::past;

/// The resource a standard 14 font is, to draw text in it
/// ([`ContentWriter::font`]): its dictionary, pdf-fonts'
/// [`Std14::dict`], the twelve Latin ones in WinAnsiEncoding and Symbol and
/// ZapfDingbats in their own. The text shown in it is put in its codes by
/// [`Std14::codes`], which refuses a character its encoding has no code
/// for, so nothing is written as another character.
///
/// ```
/// use pdfs::pdf_fonts::Std14;
///
/// let helvetica = pdfs::standard_font(Std14::Helvetica);
/// assert_eq!(helvetica, pdfs::standard_font(Std14::Helvetica));
/// assert_ne!(helvetica, pdfs::standard_font(Std14::TimesRoman));
/// assert_eq!(Std14::Helvetica.codes("Größe"), Ok(b"Gr\xF6\xDFe".to_vec()));
/// ```
#[must_use]
pub fn standard_font(font: Std14) -> Res {
    Res::dict(font.dict()).expect("a dictionary of names holds no stream")
}

/// The canonical BMP glyphless Type 0 `/Identity-H` font resource
/// ([`GlyphlessFont::new`]), ready for drawing invisible searchable text in
/// [`ContentWriter::font`].
///
/// Repeated calls return a cached clone pointing to the same underlying font
/// objects, so content-addressed resource deduplication writes the font once
/// per document across any number of pages. For text containing
/// supplementary-plane characters (`U+10000..=U+10FFFF`), build a tailored font
/// with [`GlyphlessFont::for_texts`].
///
/// ```
/// let a = pdfs::glyphless_font();
/// let b = pdfs::glyphless_font();
/// assert_eq!(a, b);
/// ```
#[must_use]
pub fn glyphless_font() -> Res {
    GlyphlessFont::new().res()
}

/// `res`'s object in `doc`, written the first time `written` is asked for
/// it, so that a resource many pages draw with is one object a file: one
/// already written ([`ResBody::Written`](pdf_content_streams::ResBody::Written))
/// is that object; one of objects
/// ([`ResBody::Objects`](pdf_content_streams::ResBody::Objects)) is added, a
/// number for each of its objects ([`Document::new_id`]) taken first, then
/// each object put at its own, each reference `(i, 0)` among them made the
/// `i`th's number and one past them `null`, as a reference to no object
/// reads (ISO 32000-2, 7.3.10), and each stream's data in memory that names
/// no filter deflated by `deflate`: pdf-content-streams'
/// [`Res::object_in`], with each stream deflated as it's put. `written` is
/// for one document only.
///
/// ```
/// use std::collections::HashMap;
///
/// use pdfs::pdf_content_streams::Res;
/// use pdfs::pdf_objects::{Object, ObjectId, dict, version::Version};
/// use pdfs::pdf_structure::{Document, write::Deflate};
///
/// let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => Object::reference(1) });
/// let mut written = HashMap::new();
/// // A font and its widths, which it reaches as object 1 of the two.
/// let font = Res::of(vec![
///     Object::from(dict! { "Type" => Object::name("Font"), "Widths" => Object::reference(1) }),
///     Object::from(vec![Object::from(500)]),
/// ])
/// .unwrap();
/// let id = pdfs::build::resource(&mut doc, &mut written, &font, Deflate::DEFAULT).unwrap();
/// // Asked again, it's the same object: written once.
/// let again = pdfs::build::resource(&mut doc, &mut written, &font, Deflate::DEFAULT).unwrap();
/// assert_eq!(id, again);
/// let widths = doc.get_dict(id).unwrap().get(b"Widths").unwrap();
/// assert_eq!(widths.as_reference(), Some(ObjectId::new(id.number + 1, 0)));
/// ```
///
/// # Errors
///
/// [`write::Error::Unencodable`] where a stream's data doesn't deflate: the
/// first that doesn't. The objects put before it are left in `doc`, named
/// by nothing, it and those after it aren't put, and `written` keeps none of
/// what the call wrote, so that the resource is written whole when it's
/// asked for again.
pub fn resource(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    res: &Res,
    deflate: Deflate,
) -> Result<ObjectId, write::Error> {
    let mut store = Deflating::new(doc, deflate);
    let id = res.object_in(&mut store, written);
    store.finish(written)?;
    Ok(id)
}

/// `needs`, what content draws with ([`ContentWriter::finish`]), each
/// written into `doc` once through `written` ([`resource`]) and bound under
/// its name in its category in `resources`, a `/Resources` value about to be
/// written: pdf-content-streams' [`ResourceNeeds::bind`], each stream
/// deflated as it's put. A dictionary is bound into where it is; one given by
/// reference, and each category a need goes in given so, is copied in first,
/// the dictionary the reference names read through `doc`, so that a
/// dictionary other pages share is never changed; anything else is a
/// dictionary of its own, as is a reference to an object the file damaged.
/// With no needs, `resources` is left as it is.
///
/// ```
/// use std::collections::HashMap;
///
/// use pdfs::pdf_content_streams::{ContentWriter, Reserved};
/// use pdfs::pdf_fonts::Std14;
/// use pdfs::pdf_objects::{Object, ObjectId, dict, version::Version};
/// use pdfs::pdf_structure::{Document, write::Deflate};
///
/// let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => Object::reference(1) });
/// // A font dictionary two pages share by reference.
/// doc.insert(5, dict! { "F1" => Object::reference(6) });
/// let mut written = HashMap::new();
/// let mut page = ContentWriter::new();
/// page.font(pdfs::standard_font(Std14::Helvetica), 12.0);
/// let (_, needs) = page.finish(&Reserved::default());
///
/// let mut resources = Object::from(dict! { "Font" => Object::reference(5) });
/// pdfs::build::bind(&mut doc, &mut written, &needs, &mut resources, Deflate::DEFAULT).unwrap();
/// let fonts = resources.as_dict().unwrap().get(b"Font").unwrap().as_dict().unwrap();
/// assert_eq!(fonts.len(), 2);
/// // The shared one is as it was, and the font is written once.
/// assert_eq!(doc.get_dict(ObjectId::new(5, 0)).unwrap().len(), 1);
/// assert_eq!(written.len(), 1);
/// ```
///
/// # Errors
///
/// [`Error::Unreadable`], with nothing changed, where `resources`, or a
/// category a need goes in, is a reference whose chain reaches an object
/// that doesn't read for the caller's reason ([`Unreadable::triage`]): past
/// a limit or a cap, behind a password, through a filter not taken, or whose
/// source didn't give its bytes, which is never read as none. [`Error::Write`] where a
/// stream's data doesn't deflate, as [`resource`] fails: `resources` is left
/// as it was.
pub fn bind(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    needs: &ResourceNeeds,
    resources: &mut Object,
    deflate: Deflate,
) -> Result<(), Error> {
    if needs.0.is_empty() {
        return Ok(());
    }
    let mut store = Deflating::new(doc, deflate);
    let mut bound = resources.clone();
    needs.bind(&mut store, &mut bound, written)?;
    store.finish(written)?;
    *resources = bound;
    Ok(())
}

/// A page's dictionary for content `writer` has written, to add to `doc`:
/// `/Type /Page`, `/MediaBox` `media_box`, `/Contents` its content as a
/// stream object of its own, deflated by `deflate` (`/Filter
/// /FlateDecode`), and `/Resources` of its own, what the content draws with
/// bound in it ([`bind`]), each resource written once through `written`.
/// The content's names are the writer's own, as no resources come before
/// them ([`Reserved::default`]); the writer is kept, so the same content can
/// be written again. Its `/Parent` is the caller's to set, as is any other
/// attribute: one a page tree's node gives every page under it is given by
/// this page's own value. Its box is written as the content writer writes a
/// number, one that isn't finite as 0.
///
/// ```
/// use std::collections::HashMap;
///
/// use pdfs::Rect;
/// use pdfs::pdf_content_streams::{ContentWriter, Paint};
/// use pdfs::pdf_objects::{Object, dict, version::Version};
/// use pdfs::pdf_structure::{Document, write::Deflate};
///
/// let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => Object::reference(1) });
/// let mut content = ContentWriter::new();
/// content.rect(72.0, 72.0, 100.0, 50.0);
/// content.paint(Paint::Fill);
/// let mut written = HashMap::new();
/// let page = pdfs::build::page(&mut doc, &mut written, Rect::LETTER, &content, Deflate::DEFAULT).unwrap();
/// assert_eq!(page.get(b"Type").and_then(Object::as_name), Some(&b"Page"[..]));
/// let media_box = page.get(b"MediaBox").unwrap().as_array().unwrap();
/// assert_eq!(media_box[2].as_integer(), Some(612));
/// // Its content is a stream of its own, deflated.
/// let (_, contents) = doc.dereference(page.get(b"Contents").unwrap()).unwrap();
/// let filter = contents.as_stream().unwrap().dict.get(b"Filter");
/// assert_eq!(filter.and_then(Object::as_name), Some(&b"FlateDecode"[..]));
/// ```
///
/// # Errors
///
/// [`write::Error::Unencodable`] where its content or a resource's stream
/// doesn't deflate: the first that doesn't, as [`resource`] fails, what was
/// put before it left in `doc`, named by nothing.
pub fn page(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    media_box: impl Into<PdfBox>,
    writer: &ContentWriter,
    deflate: Deflate,
) -> Result<Dict, write::Error> {
    let media_box = media_box.into();
    let (content, needs) = writer.named(&Reserved::default());
    let mut store = Deflating::new(doc, deflate);
    let contents = store.add(Object::from(Stream::new(Dict::new(), content)));
    let resources = needs.bound(&mut store, written);
    store.finish(written)?;
    Ok(dict! {
        "Type" => Object::name("Page"), "MediaBox" => rect(media_box), "Resources" => resources,
        "Contents" => contents,
    })
}

/// What `claims` says, as an XMP packet ([`xmp::write`]) in a metadata
/// stream (`/Type /Metadata /Subtype /XML`, ISO 32000-2, 14.3.2), unfiltered,
/// as a PDF/A part wants it, added to `doc` and named by its catalog's
/// `/Metadata`: its number. The packet holds the claims alone, so a catalog
/// that names a `/Metadata` already, whose packet would be replaced by it
/// and the rest of what it says lost, is refused; a caller that means to
/// replace it calls [`set_metadata`]. pdf-semantics' [`xmp::claim`] writes
/// it, into `doc` as it's given, so the stream isn't deflated.
///
/// ```
/// use pdfs::pdf_objects::{Object, ObjectId, dict, version::Version};
/// use pdfs::pdf_semantics::xmp::Claims;
/// use pdfs::pdf_structure::Document;
///
/// let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => Object::reference(1) });
/// doc.insert(1, dict! { "Type" => Object::name("Catalog") });
/// let mut claims = Claims::default();
/// claims.pdfa_part = Some("2".into());
/// claims.pdfa_conformance = Some("B".into());
/// let id = pdfs::build::claim(&mut doc, &claims).unwrap();
/// let catalog = doc.get_dict(ObjectId::new(1, 0)).unwrap();
/// assert_eq!(catalog.get(b"Metadata").and_then(Object::as_reference), Some(id));
/// // Claimed again, the catalog names a packet already: refused.
/// assert!(matches!(pdfs::build::claim(&mut doc, &claims), Err(pdfs::Error::HasMetadata)));
/// ```
///
/// # Errors
///
/// Refused with nothing changed: [`Error::NoCatalog`] where its trailer's
/// `/Root` names no dictionary; [`Error::HasMetadata`] where the catalog
/// names a `/Metadata`; [`Error::Semantics`], pdf-semantics'
/// [`XmpWrite`](pdf_semantics::Error::XmpWrite), where a claim wouldn't read
/// back as it's given, and its
/// [`Unreadable`](pdf_semantics::Error::Unreadable) where the catalog, or
/// an object on the chain of references from `/Root`, doesn't read for the
/// caller's reason.
pub fn claim(doc: &mut Document, claims: &Claims) -> Result<ObjectId, Error> {
    let catalog = catalog_at(doc)?.ok_or(Error::NoCatalog)?;
    xmp::claim(doc, catalog, claims).map_err(semantics_error)
}

/// Writes `info` as an indirect `/Info` dictionary in `doc` and sets `doc`'s
/// trailer `/Info` reference to it, returning the allocated [`ObjectId`].
pub fn set_info(doc: &mut Document, info: &Info) -> ObjectId {
    let id = doc.add(info::write(info));
    doc.trailer_mut().dict_mut().set("Info", id);
    id
}

/// Writes `meta` as an unfiltered `/Type /Metadata /Subtype /XML` XMP packet
/// stream in `doc` and sets its catalog's `/Metadata` reference to it:
/// pdf-semantics' [`xmp::set_metadata`], into `doc` as it's given, so the
/// stream isn't deflated.
///
/// Unlike [`claim`] (which writes conformance claims alone and refuses when
/// `/Metadata` is already set), [`set_metadata`] writes the complete [`Metadata`]
/// record and replaces any existing catalog `/Metadata` pointer.
///
/// # Errors
///
/// With nothing changed: [`Error::NoCatalog`] if `/Root` names no catalog,
/// or [`Error::Semantics`] (pdf-semantics'
/// [`XmpWrite`](pdf_semantics::Error::XmpWrite)) if a metadata value cannot
/// be represented identically in XML 1.0, and its
/// [`Unreadable`](pdf_semantics::Error::Unreadable) where the catalog, or an
/// object on the chain of references from `/Root`, doesn't read for the
/// caller's reason.
pub fn set_metadata(doc: &mut Document, meta: &Metadata) -> Result<ObjectId, Error> {
    let catalog = catalog_at(doc)?.ok_or(Error::NoCatalog)?;
    xmp::set_metadata(doc, catalog, meta).map_err(semantics_error)
}

/// Writes `items` into `doc` as a doubly-linked `/Outlines` hierarchy and sets
/// its catalog's `/Outlines` reference to the new root: pdf-semantics'
/// [`outlines::set`].
///
/// # Errors
///
/// With nothing changed: [`Error::NoCatalog`] if `/Root` names no catalog,
/// or [`Error::Semantics`] (pdf-semantics'
/// [`OutlinesWrite`](pdf_semantics::Error::OutlinesWrite)) if `items` nest
/// past pdf-semantics' `OUTLINE_DEPTH` or contain an invalid RGB color, and
/// its [`Unreadable`](pdf_semantics::Error::Unreadable) where the catalog,
/// or an object on the chain of references from `/Root`, doesn't read for
/// the caller's reason.
pub fn set_outlines(doc: &mut Document, items: &[OutlineNode]) -> Result<ObjectId, Error> {
    let catalog = catalog_at(doc)?.ok_or(Error::NoCatalog)?;
    outlines::set(doc, catalog, items).map_err(semantics_error)
}

/// Writes `ranges` as `doc`'s catalog `/PageLabels` number tree:
/// pdf-semantics' [`labels::set`].
///
/// # Errors
///
/// With nothing changed: [`Error::NoCatalog`] if `/Root` names no catalog,
/// or [`Error::Semantics`] (pdf-semantics'
/// [`LabelsWrite`](pdf_semantics::Error::LabelsWrite)) if any range is
/// invalid or duplicated, and its
/// [`Unreadable`](pdf_semantics::Error::Unreadable) where the catalog, or an
/// object on the chain of references from `/Root`, doesn't read for the
/// caller's reason.
pub fn set_page_labels(doc: &mut Document, ranges: &[LabelRange]) -> Result<(), Error> {
    let catalog = catalog_at(doc)?.ok_or(Error::NoCatalog)?;
    labels::set(doc, catalog, ranges).map_err(semantics_error)
}

/// Applies `view` (`/PageLayout`, `/PageMode`, `/Lang`, and `/ViewerPreferences`)
/// onto `doc`'s catalog dictionary: pdf-semantics' [`viewer::set`].
///
/// # Errors
///
/// With nothing changed: [`Error::NoCatalog`] if `/Root` names no catalog,
/// and [`Error::Semantics`], pdf-semantics'
/// [`Unreadable`](pdf_semantics::Error::Unreadable), where the catalog, or
/// an object on the chain of references from `/Root`, doesn't read for the
/// caller's reason.
pub fn set_catalog_view(doc: &mut Document, view: &CatalogView) -> Result<(), Error> {
    let catalog = catalog_at(doc)?.ok_or(Error::NoCatalog)?;
    viewer::set(doc, catalog, view).map_err(semantics_error)
}

/// Embeds `data` into `doc` according to `spec` (deflating the `/EmbeddedFile`
/// stream with `deflate`), registers its `/Filespec` in `doc`'s catalog
/// `/Names /EmbeddedFiles` name tree (preserving any existing entries), and—when
/// `spec.relationship.is_some()`—appends the `/Filespec` reference to the
/// catalog's `/AF` array. Returns the `/Filespec` [`ObjectId`]. The name
/// tree's walk spends `budget`'s work, a unit a node. pdf-semantics'
/// [`NewEmbeddedFile::apply`] writes it, through a store over `doc` that
/// deflates the stream it puts.
///
/// What's read of `doc` is read by the read triage
/// ([`Unreadable::triage`]), all of it before anything's put: an object the
/// file damaged is none, and is written over, as is a loop of references,
/// and a chain of references is followed 32 deep (pdf-objects'
/// [`HOPS`](pdf_objects::limits::HOPS)), a longer one an error.
///
/// # Errors
///
/// With nothing changed: [`Error::NoCatalog`] if `/Root` names no catalog;
/// [`Error::Unreadable`] where the catalog, or an object on the chain of
/// references from `/Root`, doesn't read for the caller's reason; and
/// [`Error::Semantics`] where pdf-semantics' write fails: its
/// [`Unreadable`](pdf_semantics::Error::Unreadable) where the catalog's
/// `/Names`, a node of its embedded files' tree, or its `/AF` where `spec`
/// has a relationship, doesn't read for the caller's reason, its
/// [`Budget`](pdf_semantics::Error::Budget) where the tree's walk runs out
/// of `budget`, and its [`TreeWrite`](pdf_semantics::Error::TreeWrite) where
/// the tree isn't written again. [`Error::Write`] if deflating `data` fails,
/// with the stream's and the file specification's numbers taken and nothing
/// at them.
pub fn add_embedded_file(
    doc: &mut Document,
    spec: &NewEmbeddedFile,
    data: Vec<u8>,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ObjectId, Error> {
    let catalog = catalog_at(doc)?.ok_or(Error::NoCatalog)?;
    let mut store = Deflating::new(doc, deflate);
    let filespec = spec.apply(&mut store, catalog, data, budget);
    let filespec = filespec.map_err(semantics_error)?;
    store.finish(&mut HashMap::new())?;
    Ok(filespec)
}

/// Writes `built` into `doc` on the page whose dictionary `page_id` is, or
/// names through a chain of references ([`Document::get_dict`]), and gives
/// the annotation's number: pdf-annots'
/// [`BuiltAnnot::apply`](pdf_annots::BuiltAnnot::apply) on that dictionary's
/// object, each new stream deflated by `deflate`. Its `/RO` overlay and its
/// `/AP /N` appearance are written as Form XObjects of their own, then the
/// annotation, then the page, its `/Annots` the array it had with the
/// annotation after it (an `/Annots` given by reference copied into the
/// page, so an array other pages share is never changed).
///
/// A redaction's `/RO` overlay is also bound as `/AP /R` beside `/N`, so a
/// viewer shows what applying the mark leaves while the pointer is over it.
///
/// The font an annotation was built in
/// ([`BuiltAnnot::da_font`](pdf_annots::BuiltAnnot::da_font), from
/// `free_text_with_font` and `redact_with_font`) is put in the form's
/// default resources (`/AcroForm /DR /Font`) first, by pdf-forms'
/// [`default_resources::register`], under the name its `/DA` gives, as a
/// `/DA` font is found there (ISO 32000-2, 12.7.4.3); where that name is
/// another font's, under the first free one pdf-forms'
/// [`font_name`](pdf_forms::default_resources::font_name) gives, and `/DA`
/// is written again to name it: the name its last `Tf` reads alone
/// replaced, every other byte of the string as it was. `/DA` is read, and
/// read again to rename it, within `budget`, as content is: one it runs out
/// in names no font, so registers nothing. The font's object is the number a
/// resource already written names ([`Res::written`]), as an embedded font's
/// is; a resource of objects is written first, as [`resource`] writes one,
/// here for each annotation. The form, its default resources and their
/// fonts are extended where they are, directly or in the object a reference
/// names, and made where there are none: a document with no form gains one
/// with an empty `/Fields` and no other entry but `/DR`. A `/DA` that names
/// no font registers nothing.
///
/// What's read of `doc` is read by the read triage
/// ([`Unreadable::triage`]): an object the file damaged is none, and is
/// written over, as is a loop of references, and a chain of references is
/// followed 32 deep (pdf-objects' [`HOPS`](pdf_objects::limits::HOPS)), a
/// longer one an error. The font's
/// registering and the annotation's writing each read all they read before
/// they write, so either that fails has changed nothing; they're two calls,
/// not one transaction, so where the annotation isn't written, a font
/// registered for it stays.
///
/// # Errors
///
/// With nothing changed: [`Error::NoPageTree`] if `page_id` is not a
/// dictionary in `doc`, and [`Error::NoCatalog`] if there's a font to
/// register and the trailer's `/Root` names no catalog; [`Error::Unreadable`]
/// where the page, or that catalog, doesn't read for the caller's reason, at
/// `page_id` or on the chain of references from it (or from `/Root`).
/// [`Error::Forms`]
/// and [`Error::Annots`], pdf-forms' and pdf-annots' `Unreadable`, where the
/// form, its default resources or their fonts, or the page's `/Annots`, is a
/// reference whose chain reaches an object that doesn't read for the
/// caller's reason: past a limit or a cap (a chain longer than
/// [`HOPS`](pdf_objects::limits::HOPS) among them), behind a password,
/// through a filter not taken, or whose source didn't give its bytes, which
/// is never read as none.
/// [`Error::Write`] if deflating a stream fails: the first that doesn't,
/// what was put before it left in `doc`, named by nothing.
pub fn add_annot(
    doc: &mut Document,
    page_id: ObjectId,
    built: pdf_annots::BuiltAnnot,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ObjectId, Error> {
    annotate(doc, &mut HashMap::new(), page_id, built, deflate, budget)
}

/// [`add_annot`], what the annotation draws with written once through
/// `written`, as a page's resources are.
pub(crate) fn annotate(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    page_id: ObjectId,
    mut built: pdf_annots::BuiltAnnot,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ObjectId, Error> {
    let (page, _) = dict_at(doc, page_id)?.ok_or(Error::NoPageTree)?;
    let catalog = match built.da_font {
        None => None,
        Some(_) => match catalog_at(doc) {
            Ok(Some(catalog)) => Some(catalog),
            // A document with no catalog, or one that doesn't read for the
            // caller's reason, is refused where `/DA` names a font to
            // register, as `register` refuses an object that holds none;
            // else there's nothing to register.
            Ok(None) if names_a_font(&built, budget) => return Err(Error::NoCatalog),
            Err(unreadable) if names_a_font(&built, budget) => return Err(unreadable.into()),
            Ok(None) | Err(_) => {
                built.da_font = None;
                None
            }
        },
    };
    let mut store = Deflating::new(doc, deflate);
    let registered = match catalog {
        Some(catalog) => {
            default_resources::register(&mut store, catalog, &mut built, written, budget)
                .map_err(forms_error)
        }
        None => Ok(()),
    };
    let added = registered.and_then(|()| {
        let added = built.apply(&mut store, page, written);
        added.map_err(annots_error)
    });
    store.finish(written)?;
    added
}

/// Whether the `/DA` of `built` names a font, read within `budget`, as
/// pdf-forms' `register` reads it before anything else.
fn names_a_font(built: &pdf_annots::BuiltAnnot, budget: &mut Budget) -> bool {
    let da = built.dict.get(b"DA").and_then(Object::as_bytes);
    let da = da.and_then(|da| DefaultAppearance::parse(da, budget));
    da.is_some_and(|da| da.font_name.is_some())
}

/// Flattens eligible annotations on `page_id` in `doc` according to `opts`,
/// isolating any existing `/Contents` streams between streams of `q`s and of
/// `Q`s, each existing one left as it is (so copy-on-write and incremental
/// updates remain intact), binding new `/Resources/XObject` entries,
/// and updating `/Annots`. Its annotations and their appearances are read by
/// the document's rules ([`Document::rules`]) within `budget`, and the
/// resources it inherits are what the page tree's walk by those rules gives
/// the page up its `/Parent`s (pdf-semantics' [`pages::inherited`]): a
/// `/Resources` that names nothing, or that's null by ISO's rules, is passed
/// over for the next one up.
///
/// The plan pdf-annots makes of the page whose dictionary `page_id` is, or
/// names through a chain of references ([`Document::get_dict`]), is written
/// by pdf-annots' [`FlattenPlan::apply`](pdf_annots::FlattenPlan::apply) on
/// that dictionary's object, each new stream deflated by `deflate`. What it
/// reads of `doc` it reads by the read triage ([`Unreadable::triage`]): an
/// object the file damaged is none, as is a loop of references, and a chain
/// of references is followed 32 deep (pdf-objects'
/// [`HOPS`](pdf_objects::limits::HOPS)), a longer one an error;
/// `/Resources` is read only where the plan binds a form, and
/// `/Contents` only where it draws an overlay.
///
/// There the page's content is joined and its `q`s and `Q`s counted
/// (pdf-content-streams' [`Balance`]), within `budget`, so the overlay is
/// isolated from what it leaves set whatever it saves and restores. A stream
/// the file broke counts as one of no data, as a render goes without it, and
/// content that stops lexing counts as far as it's read. `doc` alone decodes
/// only the streams it holds as bytes, and `streams` those whose data is
/// still in the file `doc` was read from: its reading, which
/// [`Document::flatten_page`](crate::Document::flatten_page) gives for a
/// document edited from a file, or none for a document read from none.
///
/// `/Redact` marks stay on the page, undrawn, unless `opts` sets
/// [`include_redactions`](pdf_annots::FlattenOpts::include_redactions):
/// flattening never removes the content under a mark, so drawing one would
/// only make the page look redacted.
///
/// An annotation that doesn't read, or whose appearance doesn't, stays on the
/// page with its pop-up, and the plan lists it
/// ([`unread`](pdf_annots::FlattenPlan::unread)): a caller that means to
/// leave nothing interactive on the page looks there.
///
/// In a tagged document (its catalog has a `/StructTreeRoot`), ask for what's
/// drawn to be marked as artifacts
/// ([`with_artifact`](pdf_annots::FlattenOpts::with_artifact)): nothing here
/// looks for one, nor changes the structure tree.
///
/// # Errors
///
/// With nothing changed: [`Error::NoPageTree`] if `page_id` is not a
/// dictionary in `doc`, [`Error::Unreadable`] where it doesn't read for the
/// caller's reason, at `page_id` or on the chain of references from it,
/// [`Error::Semantics`] where its `/Parent`s fail the
/// walk ([`pages::Error`]: a chain deeper than pdf-semantics'
/// [`PAGE_DEPTH`](pdf_semantics::PAGE_DEPTH), one that loops by PDFium's
/// rules, or an object on it that doesn't read for the caller's reason),
/// and [`Error::Annots`] if `plan_flatten` fails, past `budget` among it, or
/// where the page's `/Resources` or its `/XObject` is a
/// reference whose chain reaches an object that doesn't read for the
/// caller's reason, or that's longer than
/// [`HOPS`](pdf_objects::limits::HOPS) (pdf-annots' `Unreadable`), which is
/// never read as none.
/// And where the plan draws an overlay, [`Error::Content`] if the page's
/// `/Contents`, or a stream of it, doesn't read for the caller's reason (a
/// stream whose data `doc` doesn't hold, with no `streams` given,
/// [`Why::Detached`](pdf_objects::Why::Detached), among them), or its streams
/// joined are past `budget`'s `stream_bytes`; [`Error::Budget`] if they're
/// past what's left of its memory, where that's no more;
/// [`Error::Unreadable`] if the resources its inline images' color spaces are
/// sized by don't read; and [`Error::Gfx`], as an interpretation of the page
/// gives it, if finding where an inline image ends is past `budget`'s work.
/// [`Error::Write`] if deflating the overlay content stream fails, what was
/// put before it left in `doc`, named by nothing.
pub fn flatten_page(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    page_id: ObjectId,
    opts: pdf_annots::FlattenOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<pdf_annots::FlattenPlan, Error> {
    let rules = doc.rules();
    let (page, plan, content) = {
        let (page, page_dict) = dict_at(doc, page_id)?.ok_or(Error::NoPageTree)?;
        let page_dict = &page_dict;
        let res = pages::inherited(&*doc, page_dict, Inheritable::Resources, rules)?;
        let res = res.map(|res| res.written);
        let plan =
            pdf_annots::plan_flatten(&*doc, page_dict, Some(page_id), res, rules, opts, budget)?;
        let content = match page_dict.get(b"Contents") {
            Some(contents) if !plan.overlay_content.is_empty() => {
                let view = DocView {
                    doc: &*doc,
                    streams,
                };
                balance_of(view, contents, res, rules, budget)?
            }
            _ => Balance::default(),
        };
        (page, plan, content)
    };
    if !plan.changed() {
        return Ok(plan);
    }
    let mut store = Deflating::new(doc, deflate);
    let applied = plan.apply(&mut store, page, rules, content);
    store.finish(&mut HashMap::new())?;
    applied.map_err(annots_error)?;
    Ok(plan)
}

/// How the `q`s and `Q`s of `contents`, a page's `/Contents`, balance, its
/// streams joined as `rules` read them, `resources` the page's: the join
/// held, and charged to `budget`, only while it's read.
fn balance_of(
    view: DocView<'_, '_>,
    contents: &Object,
    resources: Option<&Object>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<Balance, Error> {
    let mut join = Join::for_budget(budget);
    (join.push_contents(view, contents, rules, budget)).map_err(|pushed| past(budget, pushed))?;
    let concat = join.finish();
    let held = concat.bytes().len();
    budget.charge_memory(held)?;
    let counted = counted(view, &concat, resources, budget);
    budget.release_memory(held);
    counted
}

/// How the `q`s and `Q`s of `concat` balance, as far as it lexes: where the
/// budget stops it, larger bounds would read on, so that's an error.
fn counted(
    view: DocView<'_, '_>,
    concat: &Concat<'_>,
    resources: Option<&Object>,
    budget: &mut Budget,
) -> Result<Balance, Error> {
    let res = ResCx::read(view, resources, budget)?;
    let mut operations = concat.operations(&res, budget.take());
    let mut balance = Balance::default();
    let mut stopped = None;
    for op in &mut operations {
        match op {
            Ok(op) => balance.take(&op),
            Err(error) => stopped = Some(error),
        }
    }
    *budget = operations.into_budget();
    match stopped {
        Some(error) if error.kind == ErrorKind::ImageEnds => {
            Err(Error::Gfx(pdf_gfx::Error::Content { form: None, error }))
        }
        _ => Ok(balance),
    }
}

/// Summary returned by [`add_invisible_text`], [`add_invisible_text_lines`],
/// and [`Document::add_invisible_text`](crate::Document::add_invisible_text).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AddedInvisibleText {
    /// Number of non-empty words emitted onto the page.
    pub placed_words: usize,
    /// Number of `BT ... ET` text lines emitted onto the page.
    pub placed_lines: usize,
}

impl AddedInvisibleText {
    /// Returns `true` if at least one word was added to the page.
    #[must_use]
    pub const fn changed(self) -> bool {
        self.placed_words > 0
    }
}

/// Summary returned by [`strip_invisible_text`] and
/// [`Document::strip_invisible_text`](crate::Document::strip_invisible_text).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StripSummary {
    /// Whether the page content or any drawn Form XObject changed.
    pub changed: bool,
    /// Number of text-showing operations removed by operator rewriting.
    pub removed_runs: usize,
    /// Number of marked-content ranges removed.
    pub removed_marks: usize,
    /// Number of Form XObject streams modified.
    pub forms_modified: usize,
}

/// Summary returned by [`replace_invisible_text`] and
/// [`Document::replace_invisible_text`](crate::Document::replace_invisible_text).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReplaceSummary {
    /// Summary of what was removed before adding the new layer.
    pub stripped: StripSummary,
    /// Number of non-empty words added in the new layer.
    pub placed_words: usize,
    /// Number of `BT ... ET` text lines added in the new layer.
    pub placed_lines: usize,
}

/// Appends an invisible `3 Tr` text layer for flat `words` (grouped into lines
/// in the page's visible reading frame) onto `page_id` in `doc`.
///
/// The page's `/Contents` streams stay as they are (preserving copy-on-write
/// and incremental updates), with as many `q`s before them and `Q`s after as
/// put the layer in the page's own space, whatever they leave set or
/// unbalanced ([`Balance::isolation`]). So they're read once, within
/// `budget`: from `doc`, and from `streams` where `doc` holds a stream only by
/// its place in the file it was read from (as [`flatten_page`] takes them).
/// The [`GlyphlessFont`] (and optional `BDC` property list) is bound into the
/// page's own `/Resources`.
///
/// # Errors
///
/// With nothing changed: [`Error::NoPageTree`] if `page_id` does not resolve
/// to a page dictionary, [`Error::Semantics`] if walking `/Parent` inheritance
/// fails, [`Error::Unreadable`] if the page, `/Resources` or `/Contents`
/// cannot be read for a caller-level reason, or [`Error::Write`] if stream
/// deflation fails. And where the page has content, [`Error::Content`],
/// [`Error::Budget`] and [`Error::Gfx`] as [`flatten_page`] has them of it: a
/// stream whose data `doc` doesn't hold, with no `streams` given, among them.
pub fn add_invisible_text(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    page_id: ObjectId,
    words: &[PlacedWord],
    opts: &InvisibleTextOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<AddedInvisibleText, Error> {
    let written = &mut HashMap::new();
    add_invisible_text_in(doc, streams, written, page_id, words, opts, deflate, budget)
}

/// Appends an invisible `3 Tr` text layer for pre-grouped `lines` onto
/// `page_id` in `doc` (see [`add_invisible_text`]).
///
/// # Errors
///
/// Same error conditions as [`add_invisible_text`].
pub fn add_invisible_text_lines(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    page_id: ObjectId,
    lines: &[PlacedLine],
    opts: &InvisibleTextOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<AddedInvisibleText, Error> {
    let written = &mut HashMap::new();
    add_invisible_text_lines_in(doc, streams, written, page_id, lines, opts, deflate, budget)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_invisible_text_in(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    written: &mut HashMap<Res, ObjectId>,
    page_id: ObjectId,
    words: &[PlacedWord],
    opts: &InvisibleTextOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<AddedInvisibleText, Error> {
    let rules = doc.rules();
    let lines = {
        let (_, page_dict) = dict_at(doc, page_id)?.ok_or(Error::NoPageTree)?;
        let page_dict = &page_dict;
        let geom = page_geom_of(doc, page_dict, rules)?;
        pdf_gfx::group_words_into_lines(words, &geom, opts.space)
    };
    add_invisible_text_lines_in(
        doc, streams, written, page_id, &lines, opts, deflate, budget,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_invisible_text_lines_in(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    written: &mut HashMap<Res, ObjectId>,
    page_id: ObjectId,
    lines: &[PlacedLine],
    opts: &InvisibleTextOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<AddedInvisibleText, Error> {
    let rules = doc.rules();
    let (page, mut page_obj, mut resources, existing_contents, isolation, layer) = {
        let (page, page_dict) = dict_at(doc, page_id)?.ok_or(Error::NoPageTree)?;
        let page_dict = &page_dict;
        let geom = page_geom_of(doc, page_dict, rules)?;
        let inherited_res = pages::inherited(&*doc, page_dict, Inheritable::Resources, rules)?;
        let res_written = inherited_res.map(|found| found.written);
        let reserved = Reserved::read(&*doc, res_written);
        let layer = pdf_gfx::emit_invisible_text_lines(lines, &geom, opts, &reserved);
        if layer.is_empty() {
            return Ok(AddedInvisibleText::default());
        }
        let resources = Object::from(store::copied(&*doc, res_written)?.into_dict());
        let existing_contents = contents_as_written(&*doc, page_dict.get(b"Contents"))?;
        let page_obj = doc.lookup(page)?.cloned().ok_or(Error::NoPageTree)?;
        let content = match page_dict.get(b"Contents") {
            Some(contents) if !existing_contents.is_empty() => {
                let view = DocView {
                    doc: &*doc,
                    streams,
                };
                balance_of(view, contents, res_written, rules, budget)?
            }
            _ => Balance::default(),
        };
        let isolation = content.isolation(STATES);
        (
            page,
            page_obj,
            resources,
            existing_contents,
            isolation,
            layer,
        )
    };

    let summary = AddedInvisibleText {
        placed_words: layer.placed_words,
        placed_lines: layer.placed_lines,
    };

    let mut store = Deflating::new(doc, deflate);
    layer.needs.bind(&mut store, &mut resources, written)?;
    let contents = {
        let mut add_stream =
            |data: Vec<u8>| store.add(Object::from(Stream::new(Dict::new(), data)));
        if existing_contents.is_empty() {
            Object::from(add_stream(layer.content))
        } else {
            let push = add_stream(b"q\n".repeat(isolation.saves));
            let mut pop = b"\n".to_vec();
            pop.extend(b"Q\n".repeat(isolation.restores));
            pop.extend_from_slice(&layer.content);
            let pop = add_stream(pop);
            let mut array = Vec::with_capacity(existing_contents.len() + 2);
            array.push(Object::from(push));
            array.extend(existing_contents);
            array.push(Object::from(pop));
            Object::from(array)
        }
    };
    if let Some(dict) = page_obj.as_dict_mut() {
        dict.set("Resources", resources);
        dict.set("Contents", contents);
    }
    store.put(page, page_obj);
    store.finish(written)?;
    Ok(summary)
}

/// View over `doc` that decodes streams held in memory (`Data::Bytes`) from
/// `doc` and delegates untouched lazy streams (`Data::At`) to an optional
/// backing [`Streams`] reader (such as the [`Reading`](pdf_structure::Reading)
/// borrowed by an edited [`Document`](crate::Document)).
#[derive(Clone, Copy)]
struct DocView<'d, 's> {
    doc: &'d Document,
    streams: Option<&'s dyn Streams>,
}

impl<'d> Resolve<'d> for DocView<'d, '_> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'d Object>, Unreadable> {
        self.doc.resolve(id)
    }
}

impl Streams for DocView<'_, '_> {
    fn decoded(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<std::borrow::Cow<'_, [u8]>, Unreadable> {
        if let Some(backing) = self.streams
            && let Ok(Some(obj)) = self.doc.resolve(id)
            && let Some(stream) = obj.as_stream()
            && matches!(stream.data, Data::At(_))
        {
            return backing.decoded(id, limit);
        }
        self.doc.decoded(id, limit)
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        if let Some(backing) = self.streams
            && let Ok(Some(obj)) = self.doc.resolve(id)
            && let Some(stream) = obj.as_stream()
            && matches!(stream.data, Data::At(_))
        {
            return backing.decoded_standard(id, limit);
        }
        self.doc.decoded_standard(id, limit)
    }
}

/// Strips matching invisible text or marked-content layers from `page_id` in
/// `doc` according to `opts` ([`pdf_gfx::strip_invisible_text`]).
///
/// When stripping a marked-content tag succeeds via surgical splicing, any
/// untouched streams in the page's `/Contents` array keep their original
/// indirect references unchanged.
///
/// The content is read from `doc`, and from `streams` where `doc` holds a
/// stream only by its place in the file it was read from, as [`flatten_page`]
/// takes them.
///
/// # Errors
///
/// With nothing changed: [`Error::NoPageTree`] if `page_id` does not resolve
/// to a page dictionary, [`Error::Semantics`] if walking `/Parent` fails,
/// [`Error::Content`] if joining `/Contents` exceeds `budget`'s `stream_bytes`
/// or fails to decode for a caller reason, [`Error::Budget`] if it exceeds
/// what's left of `budget`'s memory, where that's no more, [`Error::Gfx`] if
/// stripping fails or exhausts `budget`, or the content has a stream whose data
/// doesn't decode, or an element whose object a filter hides
/// ([`pdf_gfx::Error::PageStream`]), [`Error::Unreadable`] for caller-level read
/// failures, the page's own among them, or [`Error::Write`] if stream deflation
/// fails.
pub fn strip_invisible_text(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    page_id: ObjectId,
    opts: &StripOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<StripSummary, Error> {
    let rules = doc.rules();
    let (page, mut page_obj, existing_contents, stripped, orig_forms) = {
        let view = DocView {
            doc: &*doc,
            streams,
        };
        let (page, page_dict) = dict_at(doc, page_id)?.ok_or(Error::NoPageTree)?;
        let page_dict = &page_dict;
        let mut join = Join::for_budget(budget);
        if let Some(contents) = page_dict.get(b"Contents") {
            (join.push_contents(view, contents, rules, budget))
                .map_err(|pushed| past(budget, pushed))?;
        }
        let concat = join.finish();
        let inherited_res = pages::inherited(view, page_dict, Inheritable::Resources, rules)?;
        let res_written = inherited_res.map(|found| found.written);
        let fonts = Fonts::for_text();
        let stripped =
            pdf_gfx::strip_invisible_text(view, &concat, res_written, &fonts, opts, budget)?;
        if !stripped.changed() {
            return Ok(StripSummary::default());
        }
        let existing_contents = if matches!(stripped.page, Some(StrippedStreams::PerStream(_))) {
            contents_as_written(&*doc, page_dict.get(b"Contents"))?
        } else {
            Vec::new()
        };
        let page_obj = doc.lookup(page)?.cloned().ok_or(Error::NoPageTree)?;
        let mut orig_forms = Vec::with_capacity(stripped.forms.len());
        for (form_id, bytes) in &stripped.forms {
            let stream = doc.lookup(*form_id)?.and_then(Object::as_stream).cloned();
            if let Some(stream) = stream {
                orig_forms.push((*form_id, stream, bytes.clone()));
            }
        }
        (page, page_obj, existing_contents, stripped, orig_forms)
    };

    let summary = StripSummary {
        changed: true,
        removed_runs: stripped.removed_runs,
        removed_marks: stripped.removed_marks,
        forms_modified: orig_forms.len(),
    };

    // Prepare rewritten Form XObject streams before mutating `doc`.
    let mut ready_forms = Vec::with_capacity(orig_forms.len());
    for (form_id, mut stream, bytes) in orig_forms {
        stream.dict.remove(b"Filter");
        stream.dict.remove(b"DecodeParms");
        stream.set_bytes(bytes);
        deflated(&mut stream, deflate)?;
        ready_forms.push((form_id, Object::from(stream)));
    }

    let mut store = Deflating::new(doc, deflate);
    if let Some(page_changes) = stripped.page {
        let new_contents = match page_changes {
            StrippedStreams::PerStream(slots) if slots.len() == existing_contents.len() => {
                let mut kept_objs = Vec::with_capacity(slots.len());
                for (orig, change) in existing_contents.into_iter().zip(slots) {
                    match change {
                        None => kept_objs.push(orig),
                        Some(bytes) if bytes.trim_ascii().is_empty() => {}
                        Some(bytes) => {
                            let id = store.add(Object::from(Stream::new(Dict::new(), bytes)));
                            kept_objs.push(Object::from(id));
                        }
                    }
                }
                match kept_objs.len() {
                    0 => None,
                    1 => Some(kept_objs.pop().expect("len == 1")),
                    _ => Some(Object::from(kept_objs)),
                }
            }
            StrippedStreams::PerStream(slots) => {
                let mut combined = Vec::new();
                for bytes in slots.into_iter().flatten() {
                    if !bytes.trim_ascii().is_empty() {
                        if !combined.is_empty() {
                            combined.push(b'\n');
                        }
                        combined.extend_from_slice(&bytes);
                    }
                }
                if combined.is_empty() {
                    None
                } else {
                    Some(Object::from(
                        store.add(Object::from(Stream::new(Dict::new(), combined))),
                    ))
                }
            }
            StrippedStreams::Combined(bytes) => {
                if bytes.is_empty() {
                    None
                } else {
                    Some(Object::from(
                        store.add(Object::from(Stream::new(Dict::new(), bytes))),
                    ))
                }
            }
        };
        if let Some(dict) = page_obj.as_dict_mut() {
            match new_contents {
                Some(val) => dict.set("Contents", val),
                None => {
                    dict.remove(b"Contents");
                }
            }
        }
        store.put(page, page_obj);
    }
    for (form_id, form_obj) in ready_forms {
        store.put(form_id, form_obj);
    }
    store.finish(&mut HashMap::new())?;
    Ok(summary)
}

/// Strips matching invisible text from `page_id` according to `strip_opts` and
/// then appends a fresh invisible text layer for `lines` according to
/// `emit_opts`.
///
/// # Errors
///
/// As [`strip_invisible_text`] or [`add_invisible_text_lines`] fails.
#[allow(clippy::too_many_arguments)]
pub fn replace_invisible_text(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    page_id: ObjectId,
    lines: &[PlacedLine],
    strip_opts: &StripOpts,
    emit_opts: &InvisibleTextOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ReplaceSummary, Error> {
    replace_invisible_text_in(
        doc,
        streams,
        &mut HashMap::new(),
        page_id,
        lines,
        strip_opts,
        emit_opts,
        deflate,
        budget,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn replace_invisible_text_in(
    doc: &mut Document,
    streams: Option<&dyn Streams>,
    written: &mut HashMap<Res, ObjectId>,
    page_id: ObjectId,
    lines: &[PlacedLine],
    strip_opts: &StripOpts,
    emit_opts: &InvisibleTextOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ReplaceSummary, Error> {
    let stripped = strip_invisible_text(doc, streams, page_id, strip_opts, deflate, budget)?;
    let added = add_invisible_text_lines_in(
        doc, streams, written, page_id, lines, emit_opts, deflate, budget,
    )?;
    Ok(ReplaceSummary {
        stripped,
        placed_words: added.placed_words,
        placed_lines: added.placed_lines,
    })
}

/// Reads effective [`PageGeom`] (`/MediaBox`, `/CropBox`, `/Rotate`,
/// `/UserUnit`) of `page_dict` in `doc`, following page-tree inheritance under
/// `rules`.
fn page_geom_of(doc: &Document, page_dict: &Dict, rules: Rules) -> Result<PageGeom, Error> {
    let rect_of = |attr: Option<pages::Attribute<'_>>| -> Result<Option<Rect>, Error> {
        let Some(attr) = attr else {
            return Ok(None);
        };
        let Some(items) = attr.value.as_array() else {
            return Ok(None);
        };
        if items.len() < 4 {
            return Ok(None);
        }
        let mut nums = [0.0f32; 4];
        for (slot, item) in nums.iter_mut().zip(&items[..4]) {
            let v = access::f32_of_with(doc, item, None, rules, &mut ())?;
            let Some(v) = v else {
                return Ok(None);
            };
            *slot = v;
        }
        let rect = Rect::new(nums[0], nums[1], nums[2], nums[3]);
        Ok(rect.is_finite().then_some(rect))
    };
    let media_attr = pages::inherited(doc, page_dict, Inheritable::MediaBox, rules)?;
    let crop_attr = pages::inherited(doc, page_dict, Inheritable::CropBox, rules)?;
    let rotate_attr = pages::inherited(doc, page_dict, Inheritable::Rotate, rules)?;

    let media = rect_of(media_attr)?.unwrap_or(Rect::LETTER);
    let crop = rect_of(crop_attr)?;
    let rotation = rotate_attr
        .and_then(|a| a.value.as_integer())
        .map_or(Rotation::R0, Rotation::from_degrees);
    let mut geom = PageGeom::new(media, crop, rotation);
    let unit = access::f32_for_with(doc, page_dict, None, b"UserUnit", 1.0, rules, &mut ())?;
    if unit > 0.0 && unit.is_finite() {
        geom.user_unit = unit;
    }
    Ok(geom)
}

/// A page's `/Contents` as written (preserving indirect stream references
/// without decompressing untouched streams).
fn contents_as_written(
    doc: &Document,
    contents: Option<&Object>,
) -> Result<Vec<Object>, Unreadable> {
    let Some(contents) = contents else {
        return Ok(Vec::new());
    };
    let Some(reached) = access::follow(doc, contents)? else {
        return Ok(Vec::new());
    };
    Ok(match reached.object.as_array() {
        Some(elements) => elements.to_vec(),
        None if reached.object.as_stream().is_some() => vec![contents.clone()],
        None => Vec::new(),
    })
}

/// The number of the object whose dictionary object `id` is, or names
/// through a chain of references, and a copy of the dictionary: the object
/// an apply of pdf-annots' or pdf-forms' takes. It's read as a reference to
/// `id` is (pdf-objects' [`store::copied`]): by the read triage
/// ([`Unreadable::triage`]), through 32 references at most (pdf-objects'
/// [`HOPS`](pdf_objects::limits::HOPS)); none where it reaches no
/// dictionary, a loop of references or an object the file damaged.
///
/// # Errors
///
/// [`Unreadable`] where the chain reaches an object that doesn't read for
/// the caller's reason, or runs past [`HOPS`](pdf_objects::limits::HOPS),
/// which is never read as none.
fn dict_at(doc: &Document, id: ObjectId) -> Result<Option<(ObjectId, Dict)>, Unreadable> {
    let copied = store::copied(doc, Some(&Object::from(id)))?;
    if copied.dict().is_none() {
        return Ok(None);
    }
    Ok(Some((copied.at.unwrap_or(id), copied.into_dict())))
}

/// The number of the object whose dictionary is `doc`'s catalog, the one
/// its trailer's `/Root` names, as [`dict_at`] reads it.
///
/// # Errors
///
/// [`Unreadable`] where the catalog doesn't read for the caller's reason.
pub(crate) fn catalog_at(doc: &Document) -> Result<Option<ObjectId>, Unreadable> {
    let Some(root) = doc
        .trailer()
        .dict()
        .get(b"Root")
        .and_then(Object::as_reference)
    else {
        return Ok(None);
    };
    Ok(dict_at(doc, root)?.map(|(at, _)| at))
}

/// pdf-annots' error as this crate says it: a page that holds no
/// dictionary is [`Error::NoPageTree`], anything else [`Error::Annots`].
fn annots_error(error: pdf_annots::Error) -> Error {
    match error {
        pdf_annots::Error::NoPage(_) => Error::NoPageTree,
        error => Error::Annots(error),
    }
}

/// pdf-forms' error as this crate says it: a catalog that holds no
/// dictionary is [`Error::NoCatalog`], anything else [`Error::Forms`].
fn forms_error(error: pdf_forms::Error) -> Error {
    match error {
        pdf_forms::Error::NoCatalog(_) => Error::NoCatalog,
        error => Error::Forms(error),
    }
}

/// pdf-semantics' error as this crate says it: a catalog that holds no
/// dictionary is [`Error::NoCatalog`], claims that would replace a packet
/// [`Error::HasMetadata`], a page tree a page can't be added to
/// [`Error::NoPageTree`], and anything else [`Error::Semantics`].
pub(crate) fn semantics_error(error: pdf_semantics::Error) -> Error {
    match error {
        pdf_semantics::Error::NoCatalog(_) => Error::NoCatalog,
        pdf_semantics::Error::HasMetadata => Error::HasMetadata,
        pdf_semantics::Error::NoPageTree => Error::NoPageTree,
        error => Error::Semantics(error),
    }
}

/// A document as an object store whose new streams are deflated as they're
/// put: a stream put at a number it reserved, without a `/Filter`, its data
/// in memory, is deflated by `deflate` ([`deflated`]), as this crate's
/// writers deflate what they write. An object put back at a number it
/// didn't reserve, a page or a catalog a writer changed, is put as given,
/// as an edit in place leaves it, a stream's data and all. A put can't
/// fail, so the first deflate that does is held, that object and every one
/// put after it aren't put, and [`Deflating::finish`] gives it when the call
/// ends; what was put before it is left in.
struct Deflating<'d> {
    doc: &'d mut Document,
    deflate: Deflate,
    /// How a stream is deflated: [`deflated`], but in this module's tests.
    deflated: fn(&mut Stream, Deflate) -> Result<(), write::Error>,
    /// Every number reserved: those whose streams are deflated, and for
    /// [`Deflating::finish`] to take out of a cache where a deflate fails.
    reserved: Vec<ObjectId>,
    /// The first deflate that failed.
    failed: Option<write::Error>,
}

impl<'d> Deflating<'d> {
    /// `doc`, its new streams deflated by `deflate` as they're put.
    fn new(doc: &'d mut Document, deflate: Deflate) -> Deflating<'d> {
        Deflating {
            doc,
            deflate,
            deflated,
            reserved: Vec::new(),
            failed: None,
        }
    }

    /// The first deflate that failed, if one did: then each resource
    /// `written` names at a number reserved here is taken out of it, as it
    /// may not all be in the document, so that it's written whole when it's
    /// asked for again.
    fn finish(self, written: &mut HashMap<Res, ObjectId>) -> Result<(), write::Error> {
        let Some(failed) = self.failed else {
            return Ok(());
        };
        written.retain(|_, id| !self.reserved.contains(id));
        Err(failed)
    }
}

impl ObjectStore for Deflating<'_> {
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable> {
        self.doc.lookup(id)
    }

    fn reserve(&mut self) -> ObjectId {
        let id = self.doc.new_id();
        self.reserved.push(id);
        id
    }

    fn put(&mut self, id: ObjectId, mut object: Object) {
        if self.failed.is_some() {
            return;
        }
        if self.reserved.contains(&id)
            && let Some(stream) = object.as_stream_mut()
            && let Err(failed) = (self.deflated)(stream, self.deflate)
        {
            self.failed = Some(failed);
            return;
        }
        self.doc.set(id, object);
    }
}

/// `stream`'s data deflated by `deflate`, and `/Filter /FlateDecode`, where
/// it's held in memory and names no filter; else it's left as it is.
pub(crate) fn deflated(stream: &mut Stream, deflate: Deflate) -> Result<(), write::Error> {
    if stream.dict.has(b"Filter") {
        return Ok(());
    }
    let Data::Bytes(data) = &stream.data else {
        return Ok(());
    };
    let mut out = Vec::new();
    deflate.encode(data, Prediction::None, &mut out)?;
    stream.dict.set("Filter", Object::name("FlateDecode"));
    stream.set_bytes(out);
    Ok(())
}

/// `rect` as written: each number an integer where it's whole and within 32
/// bits, as a reader reads it either way, else a real; and one that isn't
/// finite, which no file can hold, 0, as pdf-content-streams' writer writes
/// one.
pub(crate) fn rect(rect: PdfBox) -> Object {
    let number = |x: f64| {
        let x = if x.is_finite() { x } else { 0.0 };
        let whole = x.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&x);
        match whole {
            true => Object::from(x as i64),
            false => Object::from(x),
        }
    };
    Object::from(rect.0.map(number).to_vec())
}

#[cfg(test)]
mod tests {
    use pdf_content_streams::Res;
    use pdf_objects::store::ObjectStore;
    use pdf_objects::version::Version;
    use pdf_objects::{Data, Object, ObjectId, Span, dict};
    use pdf_structure::Document;

    use super::*;

    fn stream(data: &[u8]) -> Object {
        Object::from(Stream::new(Dict::new(), data.to_vec()))
    }

    /// A deflate that refuses data that says so, as one whose predictor's
    /// parameters aren't ones it takes is refused.
    fn refusing(stream: &mut Stream, deflate: Deflate) -> Result<(), write::Error> {
        match &stream.data {
            Data::Bytes(data) if data.as_slice() == b"refused" => Err(write::Error::Unencodable(
                pdf_filters::Unencodable::Parameters,
            )),
            _ => deflated(stream, deflate),
        }
    }

    /// The deflating store deflates a stream put at a number it reserved
    /// without a `/Filter`, its data in memory, and puts every other object
    /// as given: a stream that names a filter, one whose data is where a
    /// reader found it, a dictionary, and a stream put back at a number it
    /// didn't reserve, as an edit in place leaves it. It reads and numbers as
    /// its document does.
    #[test]
    fn a_stream_put_is_deflated_where_it_names_no_filter_and_its_data_is_held() {
        let mut doc = Document::new(Version::new(1, 7), dict! {});
        doc.insert(3, 3);
        doc.insert(2, stream(b"0 g"));
        let filtered = Object::from(Stream::new(
            dict! { "Filter" => Object::name("ASCIIHexDecode") },
            b"41>".to_vec(),
        ));
        let mut placed = Stream::new(Dict::new(), Vec::new());
        placed.data = Data::At(Span::new(None, 10, 20));
        let placed = Object::from(placed);
        let mut store = Deflating::new(&mut doc, Deflate::DEFAULT);
        assert_eq!(
            store.lookup(ObjectId::new(3, 0)),
            Ok(Some(&Object::from(3)))
        );
        let plain = store.add(stream(b"q 1 0 0 1 0 0 cm Q"));
        let ids = [
            store.add(filtered.clone()),
            store.add(placed.clone()),
            store.add(Object::from(dict! { "A" => 1 })),
        ];
        let mut changed = Stream::new(dict! { "Type" => Object::name("Page") }, b"1 g".to_vec());
        changed.dict.set("Changed", true);
        let changed = Object::from(changed);
        store.put(ObjectId::new(2, 0), changed.clone());
        assert_eq!(plain, ObjectId::new(4, 0));
        store.finish(&mut HashMap::new()).unwrap();
        assert_eq!(doc.lookup(ObjectId::new(2, 0)), Ok(Some(&changed)));
        let deflated = doc.get_dict(plain).unwrap().get(b"Filter");
        assert_eq!(
            deflated.and_then(Object::as_name),
            Some(&b"FlateDecode"[..])
        );
        assert_eq!(
            &*doc.decoded(plain, usize::MAX).unwrap(),
            b"q 1 0 0 1 0 0 cm Q"
        );
        assert_eq!(doc.lookup(ids[0]), Ok(Some(&filtered)));
        assert_eq!(doc.lookup(ids[1]), Ok(Some(&placed)));
        assert_eq!(
            doc.lookup(ids[2]),
            Ok(Some(&Object::from(dict! { "A" => 1 })))
        );
    }

    /// The first deflate that fails is held and given when the call ends:
    /// what was put before it is left in, it and what's put after it
    /// aren't, and the cache keeps no resource written at a number reserved
    /// in the call, so that it's written whole when it's asked for again;
    /// one written before the call stays.
    #[test]
    fn the_first_deflate_that_fails_is_given_and_what_was_put_before_it_left_in() {
        let mut doc = Document::new(Version::new(1, 7), dict! {});
        let mut written = HashMap::new();
        let before = Res::dict(dict! { "Type" => Object::name("ExtGState") }).unwrap();
        let earlier = resource(&mut doc, &mut written, &before, Deflate::DEFAULT).unwrap();
        let res = Res::of(vec![
            Object::from(dict! { "Next" => Object::reference(1) }),
            stream(b"refused"),
            stream(b"after"),
        ])
        .unwrap();
        let mut store = Deflating {
            deflated: refusing,
            ..Deflating::new(&mut doc, Deflate::DEFAULT)
        };
        let first = res.object_in(&mut store, &mut written);
        let after = store.add(stream(b"put after"));
        assert_eq!(written.get(&res), Some(&first));
        let failed = store.finish(&mut written).unwrap_err();
        assert!(matches!(failed, write::Error::Unencodable(_)), "{failed:?}");
        assert_eq!(written.len(), 1);
        assert_eq!(written.get(&before), Some(&earlier));
        let put: Vec<ObjectId> = doc.objects().map(|(id, _)| id).collect();
        assert_eq!(put, [earlier, first]);
        assert!(doc.lookup(after).unwrap().is_none());
        // Asked again, it's written whole at new numbers.
        let again = resource(&mut doc, &mut written, &res, Deflate::DEFAULT).unwrap();
        assert!(again.number > after.number);
        assert_eq!(doc.objects().count(), 5);
    }

    /// One page in a document as this crate makes one, its pages placed:
    /// pdf-structure's document, and the number of the page's dictionary.
    fn one_page() -> (Document, ObjectId) {
        let mut doc = crate::Document::new();
        doc.add_page(crate::Rect::LETTER);
        let page = doc.page_ids().unwrap()[0].unwrap();
        (doc.structure().clone(), page)
    }

    /// The object `doc`'s catalog is: the end of `/Root`'s chain of
    /// references, as [`Document::catalog_mut`] changes it.
    #[cfg(feature = "text-layout")]
    fn catalog(doc: &Document) -> ObjectId {
        let root = doc.trailer().dict().get(b"Root").unwrap();
        doc.dereference(root).unwrap().0.unwrap()
    }

    /// That `ours` and `theirs` are the same document: each object, then the
    /// whole, so a difference names the first object it's in.
    fn same(ours: &Document, theirs: &Document, label: &str) {
        let ids = |doc: &Document| doc.objects().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(ours), ids(theirs), "{label}");
        for ((id, a), (_, b)) in ours.objects().zip(theirs.objects()) {
            assert_eq!(a, b, "{label}: {id}");
        }
        assert!(ours == theirs, "{label}");
    }

    /// The numbers of the objects `doc` holds.
    fn held(doc: &Document) -> Vec<ObjectId> {
        doc.objects().map(|(id, _)| id).collect()
    }

    /// Each stream `doc` holds at a number `before` doesn't, deflated as the
    /// deflating store deflates a stream it puts at a number it reserved.
    fn deflate_new(doc: &mut Document, before: &[ObjectId]) {
        for id in held(doc) {
            if before.contains(&id) {
                continue;
            }
            if let Some(stream) = doc.get_mut(id).and_then(Object::as_stream_mut) {
                deflated(stream, Deflate::DEFAULT).unwrap();
            }
        }
    }

    /// `doc` with each of `built` added twice, once by [`annotate`] onto the
    /// page `given` names, and once by pdf-forms' `register` and pdf-annots'
    /// `BuiltAnnot::apply` into the document itself, onto `page`, the object
    /// that holds the page's dictionary, each new stream then deflated: the
    /// same objects at the same numbers, the same numbers given, and the same
    /// cache.
    #[cfg(feature = "text-layout")]
    fn added_both_ways(
        doc: &Document,
        given: ObjectId,
        page: ObjectId,
        built: &[&dyn Fn() -> pdf_annots::BuiltAnnot],
    ) {
        let (mut ours, mut theirs) = (doc.clone(), doc.clone());
        let (mut ours_written, mut theirs_written) = (HashMap::new(), HashMap::new());
        for _ in 0..2 {
            for built in built {
                let budget = &mut Budget::default();
                let a = annotate(
                    &mut ours,
                    &mut ours_written,
                    given,
                    built(),
                    Deflate::DEFAULT,
                    budget,
                );
                let before = held(&theirs);
                let mut annot = built();
                let budget = &mut Budget::default();
                if annot.da_font.is_some() {
                    let catalog = catalog(&theirs);
                    let written = &mut theirs_written;
                    default_resources::register(&mut theirs, catalog, &mut annot, written, budget)
                        .unwrap();
                }
                let b = annot.apply(&mut theirs, page, &mut theirs_written).unwrap();
                deflate_new(&mut theirs, &before);
                assert_eq!(a.unwrap(), b);
            }
        }
        assert_eq!(ours_written, theirs_written);
        same(&ours, &theirs, &format!("added to {given}"));
    }

    /// [`add_annot`] writes what pdf-forms' `register` and pdf-annots'
    /// `BuiltAnnot::apply` write, each new stream deflated, onto the object
    /// that holds the page's dictionary, given by its own number or by one
    /// that holds a reference to it: for a note, a free text in Helvetica,
    /// one in a font of two objects, a redaction in Times, and a link, each
    /// added twice, onto a page whose `/Annots` is none, an array, or an
    /// array by reference, in a document with no form, or whose form, its
    /// default resources and their fonts are held in their entries or by
    /// reference.
    #[cfg(feature = "text-layout")]
    #[test]
    fn add_annot_writes_what_the_applies_write_each_new_stream_deflated() {
        use pdf_annots::{
            AnnotColor, BuiltAnnot, PaintStyle, QuadPoints, Quadding, RedactMark, TextIcon,
        };
        use pdf_content_streams::Color;

        use crate::Rect;

        let rect = Rect::new(72.0, 500.0, 372.0, 560.0);
        let style = PaintStyle::default();
        let da = DefaultAppearance::new("Helv", 12.0, Some(Color::Gray(0.0)));
        let of_objects = || {
            Res::of(vec![
                Object::from(dict! {
                    "Type" => Object::name("Font"),
                    "Subtype" => Object::name("Type1"),
                    "BaseFont" => Object::name("Helvetica"),
                    "Encoding" => Object::reference(1),
                }),
                Object::from(dict! { "Type" => Object::name("Encoding") }),
            ])
            .unwrap()
        };
        let regions = [QuadPoints::from_rect(Rect::new(72.0, 700.0, 272.0, 720.0))];
        let mark = RedactMark::new()
            .with_quads(&regions)
            .with_interior_color(AnnotColor::Gray(0.0))
            .with_overlay_text("Ag");
        let times = Res::dict(Std14::TimesRoman.dict()).unwrap();
        let note = || BuiltAnnot::text_note(rect, "note", TextIcon::Note, AnnotColor::Gray(0.0));
        let free = || BuiltAnnot::free_text(rect, "text", &da, Quadding::Left, &style);
        let helv = || {
            let font = of_objects();
            BuiltAnnot::free_text_with_font(
                rect,
                "Helv",
                &da,
                Quadding::Left,
                &style,
                font,
                &Std14::Helvetica,
            )
            .unwrap()
        };
        let redaction = || {
            BuiltAnnot::redact_with_font(
                mark.bounds().unwrap(),
                &mark,
                times.clone(),
                &Std14::TimesRoman,
            )
            .unwrap()
        };
        let link = || BuiltAnnot::link_uri(rect, "https://example.com/");
        let built: [&dyn Fn() -> BuiltAnnot; 5] = [&note, &free, &helv, &redaction, &link];

        for held in 0..5 {
            let (mut doc, page) = one_page();
            let helvetica = doc.add(Std14::Helvetica.dict());
            let zapf = doc.add(Std14::ZapfDingbats.dict());
            let mut form = dict! {
                "Fields" => Vec::<Object>::new(),
                "DA" => Object::text("/Helv 0 Tf 0 g"),
            };
            match held {
                1 | 3 => form.set("DR", dict! { "Font" => dict! { "Helv" => helvetica } }),
                2 => {
                    let fonts = dict! { "Helv" => helvetica, "Helv1" => zapf };
                    form.set("DR", doc.add(dict! { "Font" => fonts }));
                }
                _ => {
                    let fonts = dict! {
                        "Helv" => helvetica, "Helv1" => Object::null(), "Helv2" => zapf,
                    };
                    let fonts = doc.add(fonts);
                    form.set("DR", doc.add(dict! { "Font" => fonts }));
                }
            }
            if held > 0 {
                let form = match held {
                    3 | 4 => Object::from(doc.add(form)),
                    _ => Object::from(form),
                };
                doc.catalog_mut().unwrap().set("AcroForm", form);
            }
            // The page's annotations: none, an array, or an array another
            // page might share, by reference.
            let annot = doc.add(dict! { "Subtype" => Object::name("Text") });
            match held {
                1 => doc
                    .get_dict_mut(page)
                    .unwrap()
                    .set("Annots", vec![Object::from(annot)]),
                2 => {
                    let shared = doc.add(vec![Object::from(annot)]);
                    doc.get_dict_mut(page).unwrap().set("Annots", shared);
                }
                _ => {}
            }
            let alias = doc.add(Object::from(page));
            for given in [page, alias] {
                added_both_ways(&doc, given, page, &built);
            }
        }
    }

    /// [`flatten_page`] writes what pdf-annots' `FlattenPlan::apply` writes
    /// of the plan it gives, each new stream deflated, onto the object that
    /// holds the page's dictionary, given by its own number or by one that
    /// holds a reference to it: for a page whose content is none, a stream,
    /// an array, or an array by reference, whose resources are its own, by
    /// reference, or inherited, whose annotations are by reference, and one
    /// whose dictionary is a stream's, its data kept as it was, under each of
    /// the options the tests flatten by.
    #[test]
    fn flatten_page_writes_what_the_flattening_apply_writes_each_new_stream_deflated() {
        use pdf_annots::{
            AnnotColor, BuiltAnnot, FlattenOpts, FlattenTarget, PaintStyle, QuadPoints, Quadding,
            RedactMark, ShapeKind,
        };
        use pdf_content_streams::Color;

        use crate::Rect;

        let rect = Rect::new(72.0, 500.0, 372.0, 560.0);
        let style = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
        let da = DefaultAppearance::new("Helv", 12.0, Some(Color::Gray(0.0)));
        let regions = [QuadPoints::from_rect(Rect::new(72.0, 700.0, 272.0, 720.0))];
        let mark = RedactMark::new().with_quads(&regions);
        let opts = [
            FlattenOpts::default(),
            FlattenOpts::default().with_redactions(true),
            FlattenOpts::for_target(FlattenTarget::Print),
        ];
        for shape in 0..6 {
            let (mut doc, page) = one_page();
            let mut written = HashMap::new();
            for built in [
                BuiltAnnot::shape(ShapeKind::Square, rect, &style),
                BuiltAnnot::free_text(rect, "text", &da, Quadding::Left, &style),
                BuiltAnnot::redact_mark(mark.bounds().unwrap(), &mark),
                BuiltAnnot::link_uri(rect, "https://example.com/"),
            ] {
                let budget = &mut Budget::default();
                annotate(
                    &mut doc,
                    &mut written,
                    page,
                    built,
                    Deflate::DEFAULT,
                    budget,
                )
                .unwrap();
            }
            let content = doc.add(Stream::new(Dict::new(), b"0 g 0 0 10 10 re f".to_vec()));
            let more = doc.add(Stream::new(Dict::new(), b"1 g".to_vec()));
            let page_dict = doc.get_dict_mut(page).unwrap();
            let resources = page_dict.remove(b"Resources");
            let annots = page_dict.remove(b"Annots").unwrap();
            match shape {
                // No content; its resources its own; its annotations by
                // reference.
                0 => {
                    page_dict.remove(b"Contents");
                    page_dict.set(
                        "Resources",
                        dict! { "XObject" => dict! { "Fm0" => content } },
                    );
                    let annots = doc.add(annots);
                    doc.get_dict_mut(page).unwrap().set("Annots", annots);
                }
                // A stream by reference; its resources by reference.
                1 => {
                    page_dict.set("Contents", content);
                    page_dict.set("Annots", annots);
                    let resources = doc.add(resources.unwrap_or_else(|| Object::from(Dict::new())));
                    doc.get_dict_mut(page).unwrap().set("Resources", resources);
                }
                // An array; its resources inherited from its parent.
                2 => {
                    page_dict.set("Contents", vec![Object::from(content), Object::from(more)]);
                    page_dict.set("Annots", annots);
                    let parent = page_dict
                        .get(b"Parent")
                        .and_then(Object::as_reference)
                        .unwrap();
                    let resources = dict! { "XObject" => dict! { "Fm0" => content } };
                    doc.get_dict_mut(parent)
                        .unwrap()
                        .set("Resources", resources);
                }
                // An array by reference, and a direct stream in it.
                3 => {
                    page_dict.set("Annots", annots);
                    let direct = Object::from(Stream::new(Dict::new(), b"0 G".to_vec()));
                    let array = doc.add(vec![Object::from(content), direct]);
                    doc.get_dict_mut(page).unwrap().set("Contents", array);
                }
                // The page's own, as this crate made it; and the same, its
                // dictionary a stream's, whose data no flattening deflates.
                _ => {
                    page_dict.set("Annots", annots);
                    if let Some(resources) = resources {
                        page_dict.set("Resources", resources);
                    }
                    if shape == 5 {
                        let dict = page_dict.clone();
                        doc.set(page, Stream::new(dict, b"% a page's own data".to_vec()));
                    }
                }
            }
            let alias = doc.add(Object::from(page));
            for (opts, given) in opts
                .into_iter()
                .flat_map(|opts| [(opts, page), (opts, alias)])
            {
                let label = format!("{shape} {opts:?} {given}");
                let (mut ours, mut theirs) = (doc.clone(), doc.clone());
                let budget = &mut Budget::default();
                let plan =
                    flatten_page(&mut ours, None, given, opts, Deflate::DEFAULT, budget).unwrap();
                let rules = theirs.rules();
                let made = {
                    let page_dict = theirs.get_dict(page).unwrap();
                    let res = pages::inherited(&theirs, page_dict, Inheritable::Resources, rules);
                    let res = res.unwrap().map(|res| res.written);
                    let budget = &mut Budget::default();
                    pdf_annots::plan_flatten(
                        &theirs,
                        page_dict,
                        Some(given),
                        res,
                        rules,
                        opts,
                        budget,
                    )
                    .unwrap()
                };
                assert_eq!(made, plan, "{label}");
                assert!(plan.changed(), "{label}");
                let before = held(&theirs);
                // Every shape's content balances.
                let content = Balance::default();
                made.apply(&mut theirs, page, rules, content).unwrap();
                deflate_new(&mut theirs, &before);
                same(&ours, &theirs, &label);
                if shape == 5 {
                    let page = ours.lookup(page).unwrap().unwrap().as_stream().unwrap();
                    assert_eq!(page.data, Data::Bytes(b"% a page's own data".to_vec()));
                }
            }
        }
    }
}
