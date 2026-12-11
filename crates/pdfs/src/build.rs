//! Standalone document-building helpers over [`pdf_structure::Document`].
//!
//! [`Document`](crate::Document) delegates to these functions when deduplicating
//! resources, assembling page dictionaries, creating Standard 14 font resources,
//! and writing XMP conformance claims.

use std::collections::HashMap;

use pdf_annots::DefaultAppearance;
use pdf_content_streams::{ContentWriter, Res, Reserved, ResourceNeeds};
use pdf_filters::Prediction;
use pdf_fonts::Std14;
use pdf_objects::limits::Budget;
use pdf_objects::object::{Data, Stream};
use pdf_objects::store::ObjectStore;
use pdf_objects::{Dict, Object, ObjectId, Unreadable, dict, text};
use pdf_semantics::files::{NewEmbeddedFile, write_embedded};
use pdf_semantics::info::{self, Info};
use pdf_semantics::labels::{self, LabelRange};
use pdf_semantics::outlines::{self, OutlineNode};
use pdf_semantics::pages::{self, Inheritable, PdfBox};
use pdf_semantics::tree::{names, write_names};
use pdf_semantics::viewer::{self, CatalogView};
use pdf_semantics::xmp::{self, Claims, Metadata};
use pdf_structure::Document;
use pdf_structure::write::{self, Deflate};

use crate::error::Error;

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
/// a cap the reading reads under, behind a password, or whose bytes the
/// source didn't give, which is never read as none. [`Error::Write`] where a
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
/// replace it sets `/Metadata` itself.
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
/// back as it's given.
pub fn claim(doc: &mut Document, claims: &Claims) -> Result<ObjectId, Error> {
    let catalog = doc.catalog().ok_or(Error::NoCatalog)?;
    if catalog.has(b"Metadata") {
        return Err(Error::HasMetadata);
    }
    let packet = xmp::write(claims)?;
    let metadata = Stream::new(
        dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") },
        packet.into_bytes(),
    );
    let id = doc.add(Object::from(metadata));
    if let Some(catalog) = doc.catalog_mut() {
        catalog.set("Metadata", id);
    }
    Ok(id)
}

/// Writes `info` as an indirect `/Info` dictionary in `doc` and sets `doc`'s
/// trailer `/Info` reference to it, returning the allocated [`ObjectId`].
pub fn set_info(doc: &mut Document, info: &Info) -> ObjectId {
    let id = doc.add(info::write(info));
    doc.trailer_mut().dict_mut().set("Info", id);
    id
}

/// Writes `meta` as an unfiltered `/Type /Metadata /Subtype /XML` XMP packet
/// stream in `doc` and sets its catalog's `/Metadata` reference to it.
///
/// Unlike [`claim`] (which writes conformance claims alone and refuses when
/// `/Metadata` is already set), [`set_metadata`] writes the complete [`Metadata`]
/// record and replaces any existing catalog `/Metadata` pointer.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, or [`Error::Semantics`]
/// (pdf-semantics' [`XmpWrite`](pdf_semantics::Error::XmpWrite)) if a metadata
/// value cannot be represented identically in XML 1.0.
pub fn set_metadata(doc: &mut Document, meta: &Metadata) -> Result<ObjectId, Error> {
    if doc.catalog().is_none() {
        return Err(Error::NoCatalog);
    }
    let packet = xmp::write_metadata(meta)?;
    let stream = Stream::new(
        dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") },
        packet.into_bytes(),
    );
    let id = doc.add(Object::from(stream));
    if let Some(catalog) = doc.catalog_mut() {
        catalog.set("Metadata", id);
    }
    Ok(id)
}

/// Writes `items` into `doc` as a doubly-linked `/Outlines` hierarchy and sets
/// its catalog's `/Outlines` reference to the new root.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, or [`Error::Semantics`]
/// (pdf-semantics' [`OutlinesWrite`](pdf_semantics::Error::OutlinesWrite))
/// if `items` nest past pdf-semantics' `OUTLINE_DEPTH` or contain an invalid
/// RGB color.
pub fn set_outlines(doc: &mut Document, items: &[OutlineNode]) -> Result<ObjectId, Error> {
    if doc.catalog().is_none() {
        return Err(Error::NoCatalog);
    }
    let written = outlines::write(items, || doc.new_id())?;
    for (id, node) in written.nodes {
        doc.set(id, node);
    }
    if let Some(catalog) = doc.catalog_mut() {
        catalog.set("Outlines", written.root);
    }
    Ok(written.root)
}

/// Writes `ranges` as `doc`'s catalog `/PageLabels` number tree.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, or [`Error::Semantics`]
/// (pdf-semantics' [`LabelsWrite`](pdf_semantics::Error::LabelsWrite))
/// if any range is invalid or duplicated.
pub fn set_page_labels(doc: &mut Document, ranges: &[LabelRange]) -> Result<(), Error> {
    if doc.catalog().is_none() {
        return Err(Error::NoCatalog);
    }
    let tree = labels::write(ranges)?;
    if let Some(catalog) = doc.catalog_mut() {
        catalog.set("PageLabels", tree);
    }
    Ok(())
}

/// Applies `view` (`/PageLayout`, `/PageMode`, `/Lang`, and `/ViewerPreferences`)
/// onto `doc`'s catalog dictionary.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog.
pub fn set_catalog_view(doc: &mut Document, view: &CatalogView) -> Result<(), Error> {
    let catalog = doc.catalog_mut().ok_or(Error::NoCatalog)?;
    viewer::apply_catalog(catalog, view);
    Ok(())
}

/// Embeds `data` into `doc` according to `spec` (deflating the `/EmbeddedFile`
/// stream with `deflate`), registers its `/Filespec` in `doc`'s catalog
/// `/Names /EmbeddedFiles` name tree (preserving any existing entries), and—when
/// `spec.relationship.is_some()`—appends the `/Filespec` reference to the
/// catalog's `/AF` array. Returns the `/Filespec` [`ObjectId`]. The name
/// tree's walk spends `budget`'s work, a unit a node.
///
/// # Errors
///
/// [`Error::NoCatalog`] if `/Root` names no catalog, [`Error::Write`] if
/// deflating `data` fails, or [`Error::Unreadable`] / [`Error::Semantics`]
/// (pdf-semantics' [`TreeWrite`](pdf_semantics::Error::TreeWrite)) if
/// reading or rewriting `/Names /EmbeddedFiles` fails.
pub fn add_embedded_file(
    doc: &mut Document,
    spec: &NewEmbeddedFile,
    data: Vec<u8>,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ObjectId, Error> {
    let mut existing_entries: Vec<(Vec<u8>, Object)> = Vec::new();
    let (mut names_dict, mut existing_af) = {
        let catalog = doc.catalog().ok_or(Error::NoCatalog)?;
        let names_d = owned(doc, catalog.get(b"Names"));
        if let Some(ef_root) = names_d.get(b"EmbeddedFiles") {
            // The walk holds the budget while it reads, and gives back
            // what's left, however it ends.
            let mut walk = names(&*doc, ef_root, budget.take(), ());
            let read = walk.by_ref().try_for_each(|item| {
                let (k, v) = item?;
                existing_entries.push((k.to_vec(), v.clone()));
                Ok::<(), Error>(())
            });
            *budget = walk.into_budget();
            read?;
        }
        let af_vec = catalog
            .get(b"AF")
            .and_then(|v| doc.dereference(v))
            .and_then(|(_, o)| o.as_array())
            .map(<[Object]>::to_vec)
            .unwrap_or_default();
        (names_d, af_vec)
    };

    let mut actual_spec = spec.clone();
    actual_spec.size = data.len();
    let stream_id = doc.new_id();
    let written = write_embedded(&actual_spec, stream_id);
    let mut ef_stream = Stream::new(written.stream_dict, data);
    deflated(&mut ef_stream, deflate)?;
    doc.set(stream_id, Object::from(ef_stream));
    let filespec_id = doc.add(written.filespec_dict);

    let new_key = text::encode(&actual_spec.name);
    existing_entries.retain(|(k, _)| *k != new_key);
    existing_entries.push((new_key, Object::from(filespec_id)));
    let ef_tree = write_names(existing_entries)?;
    names_dict.set("EmbeddedFiles", ef_tree);

    if actual_spec.relationship.is_some() {
        existing_af.push(Object::from(filespec_id));
    }

    if let Some(catalog) = doc.catalog_mut() {
        catalog.set("Names", names_dict);
        if actual_spec.relationship.is_some() {
            catalog.set("AF", existing_af);
        }
    }
    Ok(filespec_id)
}

/// Writes `built` (and any synthesized `/AP /N` and `/RO` Form XObject streams,
/// deflated by `deflate`) into `doc`, appends its `ObjectId` to `page_id`'s
/// `/Annots` array (copying an indirect `/Annots` array into `page_id` so shared
/// arrays are never mutated behind other pages' backs), and returns the new
/// annotation `ObjectId`.
///
/// A redaction's `/RO` overlay is also bound as `/AP /R` beside `/N`, so a
/// viewer shows what applying the mark leaves while the pointer is over it.
///
/// The font an annotation was built in
/// ([`BuiltAnnot::da_font`](pdf_annots::BuiltAnnot::da_font), from
/// `free_text_with_font` and `redact_with_font`) is put in the form's
/// default resources (`/AcroForm /DR /Font`) under the name its `/DA` gives,
/// as a `/DA` font is found there (ISO 32000-2, 12.7.4.3); where that name is
/// another font's, under the first free one pdf-forms'
/// [`font_name`](pdf_forms::default_resources::font_name) gives, and `/DA`
/// is written again to name it: the name its last `Tf` reads alone
/// replaced, every other byte of the string as it was. `/DA` is read, and
/// read again to rename it, within `budget`, as content is: one it runs out
/// in names no font, so registers nothing. The font's
/// object is the number a resource already written names
/// ([`Res::written`]), as an embedded font's is; a resource of objects is
/// written first, as [`resource`] writes one, here for each annotation. The
/// form, its default resources and their fonts are extended where they are,
/// directly or in the object a reference names, and made where there are
/// none: a document with no form gains one with an empty `/Fields` and no
/// other entry but `/DR`. A `/DA` that names no font registers nothing.
///
/// # Errors
///
/// [`Error::Write`] if deflating an appearance stream or a resource's
/// stream fails; [`Error::NoPageTree`] if `page_id` is not a dictionary in
/// `doc`; and [`Error::NoCatalog`], with nothing changed, if there's a font
/// to register and the trailer's `/Root` names no catalog.
pub fn add_annot(
    doc: &mut Document,
    page_id: ObjectId,
    built: pdf_annots::BuiltAnnot,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ObjectId, Error> {
    add_annot_in(doc, &mut HashMap::new(), page_id, built, deflate, budget)
}

/// [`add_annot`], a resource of objects the font is written once through
/// `written`, as a page's resources are.
pub(crate) fn add_annot_in(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    page_id: ObjectId,
    mut built: pdf_annots::BuiltAnnot,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<ObjectId, Error> {
    if doc.get_dict(page_id).is_none() {
        return Err(Error::NoPageTree);
    }
    if let Some(font) = built.da_font.take() {
        register(doc, written, &mut built.dict, &font, deflate, budget)?;
    }
    let mut ro_id = None;
    if let Some(ro) = built.redact_overlay.take() {
        let id = annot_stream(doc, written, &ro, deflate)?;
        pdf_annots::AnnotMut::new(&mut built.dict).set_redact_overlay(id);
        ro_id = Some(id);
    }
    if let Some(ap) = built.normal_ap.take() {
        let ap_id = annot_stream(doc, written, &ap, deflate)?;
        let mut m = pdf_annots::AnnotMut::new(&mut built.dict);
        m.set_normal_appearance(ap_id);
        if let Some(ro_id) = ro_id {
            m.set_rollover_appearance(ro_id);
        }
    }
    let annot_id = doc.add(Object::from(built.dict));
    let existing_annots = doc
        .get_dict(page_id)
        .and_then(|p| p.get(b"Annots"))
        .and_then(|v| doc.dereference(v))
        .and_then(|(_, o)| o.as_array())
        .map(<[Object]>::to_vec);
    if let Some(page_mut) = doc.get_dict_mut(page_id) {
        let mut items = existing_annots.unwrap_or_default();
        items.push(Object::from(annot_id));
        page_mut.set("Annots", items);
    }
    Ok(annot_id)
}

fn annot_stream(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    ap: &pdf_annots::SynthesizedAp,
    deflate: Deflate,
) -> Result<ObjectId, Error> {
    let mut s = ap.to_stream();
    if !ap.needs.0.is_empty() {
        let mut res = Object::from(Dict::new());
        bind(doc, written, &ap.needs, &mut res, deflate)?;
        s.dict.set("Resources", res);
    }
    deflated(&mut s, deflate)?;
    Ok(doc.add(Object::from(s)))
}

/// `font` put in `doc`'s form's default resources under the name the
/// annotation `dict`'s `/DA` gives it, or the first free one after it, and
/// `/DA` written again where that moved ([`add_annot`]), each read within
/// `budget`. Nothing where `/DA` names no font.
fn register(
    doc: &mut Document,
    written: &mut HashMap<Res, ObjectId>,
    dict: &mut Dict,
    font: &Res,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<(), Error> {
    let da = dict.get(b"DA").and_then(Object::as_bytes);
    let da = da.and_then(|da| DefaultAppearance::parse(da, budget));
    let Some(mut da) = da else {
        return Ok(());
    };
    let Some(wanted) = da.font_name.take() else {
        return Ok(());
    };
    if doc.catalog().is_none() {
        return Err(Error::NoCatalog);
    }
    let id = resource(doc, written, font, deflate)?;

    // Each of the form, its default resources and their fonts: in the object
    // a reference names, changed there; else in its entry, put back.
    let catalog = doc.catalog().ok_or(Error::NoCatalog)?;
    let (form_at, form) = held(doc, catalog.get(b"AcroForm"));
    let mut form = form.unwrap_or_else(|| dict! { "Fields" => Vec::<Object>::new() });
    let (resources_at, resources) = held(doc, form.get(b"DR"));
    let mut resources = resources.unwrap_or_default();
    let (fonts_at, fonts) = held(doc, resources.get(b"Font"));
    let mut fonts = fonts.unwrap_or_default();
    let name = pdf_forms::default_resources::font_name(Some(&fonts), &wanted, id).into_owned();
    if fonts.get(&name).and_then(Object::as_reference) != Some(id) {
        // The innermost held in an object of its own is changed there, which
        // nothing above it needs to know; each held in its entry is put in
        // the one above it.
        fonts.set(name.clone(), id);
        if let Some(at) = fonts_at {
            if let Some(held) = doc.get_dict_mut(at) {
                held.set(name.clone(), id);
            }
        } else if let Some(at) = resources_at {
            if let Some(held) = doc.get_dict_mut(at) {
                held.set("Font", fonts);
            }
        } else {
            resources.set("Font", fonts);
            if let Some(at) = form_at {
                if let Some(held) = doc.get_dict_mut(at) {
                    held.set("DR", resources);
                }
            } else if let Some(catalog) = doc.catalog_mut() {
                form.set("DR", resources);
                catalog.set("AcroForm", form);
            }
        }
    }
    if name != wanted {
        let written = (dict.get(b"DA").and_then(Object::as_bytes))
            .and_then(|written| renamed(written, &name, budget));
        match written {
            Some(written) => dict.set("DA", Object::bytes(written)),
            // What was read of it, written anew: for a name that can't be
            // written alone (one with a NUL byte), as a string that gave a
            // font's name has a `Tf` to rename.
            None => {
                da.font_name = Some(name);
                pdf_annots::AnnotMut::new(dict).set_default_appearance(&da);
            }
        }
    }
    Ok(())
}

/// The default appearance string `da` with the font it names made `name`:
/// the name operand of its last `Tf` that has one, which is the font read
/// from it, replaced, and every other byte as it was, the operators a
/// reader of default appearances doesn't model and the numbers as written
/// among them, read within `budget`. `None` where `da` doesn't read as
/// content, within `budget` or at all, no `Tf` names a font, or `name` can't
/// be written as a name.
fn renamed(da: &[u8], name: &[u8], budget: &mut Budget) -> Option<Vec<u8>> {
    use pdf_content_streams::{Operator, ResCx, operations};

    let mut at = None;
    // The reading holds the budget while it reads, and gives back what's
    // left, however it ends.
    let none = ResCx::none();
    let mut steps = operations(da, &none, budget.take());
    let read = steps.by_ref().try_for_each(|step| {
        let step = step.ok()?;
        if step.operator() == Operator::Font
            && let Some(font) = step.arg(1).filter(|font| font.name().is_some())
        {
            at = Some(font.range());
        }
        Some(())
    });
    *budget = steps.into_budget();
    read?;
    let at = at?;
    let mut out = Vec::with_capacity(da.len() + name.len());
    out.extend_from_slice(da.get(..at.start)?);
    pdf_objects::serialize::name(&mut out, name).ok()?;
    out.extend_from_slice(da.get(at.end..)?);
    Some(out)
}

/// The dictionary `value` is, a copy, and the object it's in where a chain
/// of references from `value` names one; for anything but a dictionary, or
/// for none, neither.
fn held(doc: &Document, value: Option<&Object>) -> (Option<ObjectId>, Option<Dict>) {
    match value.and_then(|value| doc.dereference(value)) {
        Some((at, object)) => match object.as_dict() {
            Some(dict) => (at, Some(dict.clone())),
            None => (None, None),
        },
        None => (None, None),
    }
}

/// Flattens eligible annotations on `page_id` in `doc` according to `opts`,
/// isolating any existing `/Contents` streams inside `q ... Q`
/// without decompressing untouched base streams (so copy-on-write and
/// incremental updates remain intact), binding new `/Resources/XObject` entries,
/// and updating `/Annots`. Its annotations and their appearances are read by
/// the document's rules ([`Document::rules`]) within `budget`, and the
/// resources it inherits are what the page tree's walk by those rules gives
/// the page up its `/Parent`s (pdf-semantics' [`pages::inherited`]): a
/// `/Resources` that names nothing, or that's null by ISO's rules, is passed
/// over for the next one up.
///
/// `/Redact` marks stay on the page, undrawn, unless `opts` sets
/// [`include_redactions`](pdf_annots::FlattenOpts::include_redactions):
/// flattening never removes the content under a mark, so drawing one would
/// only make the page look redacted.
///
/// # Errors
///
/// [`Error::NoPageTree`] if `page_id` is not a dictionary in `doc`,
/// [`Error::Semantics`] where its `/Parent`s fail the walk ([`pages::Error`]:
/// a chain deeper than pdf-semantics' [`PAGE_DEPTH`](pdf_semantics::PAGE_DEPTH),
/// one that loops by PDFium's rules, or an object on it that doesn't read
/// for the caller's reason), [`Error::Annots`] if `plan_flatten` fails, past
/// `budget` among it, or [`Error::Write`] if deflating the overlay content
/// stream fails.
pub fn flatten_page(
    doc: &mut Document,
    page_id: ObjectId,
    opts: pdf_annots::FlattenOpts,
    deflate: Deflate,
    budget: &mut Budget,
) -> Result<pdf_annots::FlattenPlan, Error> {
    let rules = doc.rules();
    let plan = {
        let page_dict = doc.get_dict(page_id).ok_or(Error::NoPageTree)?;
        let res = pages::inherited(&*doc, page_dict, Inheritable::Resources, rules)?;
        let res = res.map(|res| res.written);
        pdf_annots::plan_flatten(&*doc, page_dict, Some(page_id), res, rules, opts, budget)?
    };
    if !plan.changed() {
        return Ok(plan);
    }

    let mut page_res = {
        let page_dict = doc.get_dict(page_id).ok_or(Error::NoPageTree)?;
        let res = pages::inherited(&*doc, page_dict, Inheritable::Resources, rules)?;
        owned(doc, res.map(|res| res.written))
    };
    if !plan.xobject_bindings.is_empty() {
        let mut xo = owned(doc, page_res.get(b"XObject"));
        for (name, form_id) in &plan.xobject_bindings {
            xo.set(name, *form_id);
        }
        page_res.set("XObject", xo);
    }

    // Collect existing `/Contents` stream references without decoding them.
    let existing_refs: Vec<Object> = {
        let page_dict = doc.get_dict(page_id).ok_or(Error::NoPageTree)?;
        match page_dict.get(b"Contents") {
            None => Vec::new(),
            Some(raw) => match doc.dereference(raw) {
                Some((_, obj)) => match obj.as_array() {
                    Some(arr) => arr.to_vec(),
                    None if obj.as_stream().is_some() => vec![raw.clone()],
                    None => Vec::new(),
                },
                None => Vec::new(),
            },
        }
    };

    let new_contents: Option<Object> = if plan.overlay_content.is_empty() {
        None
    } else if existing_refs.is_empty() {
        let mut s = Stream::new(Dict::new(), plan.overlay_content.clone());
        deflated(&mut s, deflate)?;
        Some(Object::from(doc.add(Object::from(s))))
    } else {
        let mut push_q = Stream::new(Dict::new(), b"q\n".to_vec());
        deflated(&mut push_q, deflate)?;
        let q_id = doc.add(Object::from(push_q));

        let mut pop_and_overlay = Vec::with_capacity(plan.overlay_content.len() + 3);
        pop_and_overlay.extend_from_slice(b"\nQ\n");
        pop_and_overlay.extend_from_slice(&plan.overlay_content);
        let mut overlay_s = Stream::new(Dict::new(), pop_and_overlay);
        deflated(&mut overlay_s, deflate)?;
        let ov_id = doc.add(Object::from(overlay_s));

        let mut seq = Vec::with_capacity(existing_refs.len() + 2);
        seq.push(Object::from(q_id));
        seq.extend(existing_refs);
        seq.push(Object::from(ov_id));
        Some(Object::from(seq))
    };

    if let Some(page_mut) = doc.get_dict_mut(page_id) {
        if !plan.xobject_bindings.is_empty() {
            page_mut.set("Resources", page_res);
        }
        if let Some(c) = new_contents {
            page_mut.set("Contents", c);
        }
        if plan.kept_annots.is_empty() {
            page_mut.remove(b"Annots");
        } else {
            page_mut.set("Annots", plan.kept_annots.clone());
        }
    }
    Ok(plan)
}

/// A document as an object store whose streams are deflated as they're put:
/// a stream put without a `/Filter`, its data in memory, is deflated by
/// `deflate` ([`deflated`]), as this crate's writers deflate what they write.
/// A put can't fail, so the first deflate that does is held, that object and
/// every one put after it aren't put, and [`Deflating::finish`] gives it
/// when the call ends; what was put before it is left in.
struct Deflating<'d> {
    doc: &'d mut Document,
    deflate: Deflate,
    /// How a stream is deflated: [`deflated`], but in this module's tests.
    deflated: fn(&mut Stream, Deflate) -> Result<(), write::Error>,
    /// Every number reserved, for [`Deflating::finish`] to take out of a
    /// cache where a deflate fails.
    reserved: Vec<ObjectId>,
    /// The first deflate that failed.
    failed: Option<write::Error>,
}

impl<'d> Deflating<'d> {
    /// `doc`, its streams deflated by `deflate` as they're put.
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
        if let Some(stream) = object.as_stream_mut()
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

/// The dictionary `value` is, a copy of it to change: its own, or the one a
/// chain of references from it names in `doc`; a new one for anything
/// else, or for none.
fn owned(doc: &Document, value: Option<&Object>) -> Dict {
    let named = value.and_then(|value| doc.dereference(value));
    (named.and_then(|(_, object)| object.as_dict()))
        .cloned()
        .unwrap_or_default()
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
    use pdf_objects::{Data, Object, ObjectId, Span, Streams as _, dict};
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

    /// The deflating store deflates a stream put without a `/Filter`, its
    /// data in memory, and puts every other object as given: a stream that
    /// names a filter, one whose data is where a reader found it, a
    /// dictionary. It reads and numbers as its document does.
    #[test]
    fn a_stream_put_is_deflated_where_it_names_no_filter_and_its_data_is_held() {
        let mut doc = Document::new(Version::new(1, 7), dict! {});
        doc.insert(3, 3);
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
        assert_eq!(plain, ObjectId::new(4, 0));
        store.finish(&mut HashMap::new()).unwrap();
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

    /// `doc` with each of `built` added to `page` twice, once by
    /// [`add_annot_in`] and once by pdf-forms' `register` and pdf-annots'
    /// `BuiltAnnot::apply`, through the deflating store: the same objects at
    /// the same numbers, the same numbers given, and the same cache.
    #[cfg(feature = "text-layout")]
    fn added_both_ways(
        doc: &Document,
        page: ObjectId,
        built: &[&dyn Fn() -> pdf_annots::BuiltAnnot],
    ) {
        let (mut ours, mut theirs) = (doc.clone(), doc.clone());
        let (mut ours_written, mut theirs_written) = (HashMap::new(), HashMap::new());
        for _ in 0..2 {
            for built in built {
                let budget = &mut Budget::default();
                let a = add_annot_in(
                    &mut ours,
                    &mut ours_written,
                    page,
                    built(),
                    Deflate::DEFAULT,
                    budget,
                );
                let mut store = Deflating::new(&mut theirs, Deflate::DEFAULT);
                let mut annot = built();
                let budget = &mut Budget::default();
                if annot.da_font.is_some() {
                    let catalog = catalog(store.doc);
                    let written = &mut theirs_written;
                    pdf_forms::default_resources::register(
                        &mut store, catalog, &mut annot, written, budget,
                    )
                    .unwrap();
                }
                let b = annot.apply(&mut store, page, &mut theirs_written).unwrap();
                store.finish(&mut theirs_written).unwrap();
                assert_eq!(a.unwrap(), b);
            }
        }
        assert_eq!(ours_written, theirs_written);
        same(&ours, &theirs, "added");
    }

    /// pdf-forms' `register` and pdf-annots' `BuiltAnnot::apply`, through the
    /// deflating store, write what [`add_annot_in`] writes: for a note, a
    /// free text in Helvetica, one in a font of two objects, a redaction in
    /// Times, and a link, each added twice, onto a page whose `/Annots` is
    /// none, an array, or an array by reference, in a document with no form,
    /// or whose form, its default resources and their fonts are held in their
    /// entries or by reference.
    #[cfg(feature = "text-layout")]
    #[test]
    fn the_annotation_applies_write_what_add_annot_writes() {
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
            added_both_ways(&doc, page, &built);
        }
    }

    /// pdf-annots' `FlattenPlan::apply`, through the deflating store, writes
    /// what [`flatten_page`] writes, the plan made alike: for a page whose
    /// content is none, a stream, an array, or an array by reference, whose
    /// resources are its own, by reference, or inherited, and whose
    /// annotations are by reference, under each of the options the tests
    /// flatten by.
    #[test]
    fn the_flattening_apply_writes_what_flatten_page_writes() {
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
        for shape in 0..5 {
            let (mut doc, page) = one_page();
            let mut written = HashMap::new();
            for built in [
                BuiltAnnot::shape(ShapeKind::Square, rect, &style),
                BuiltAnnot::free_text(rect, "text", &da, Quadding::Left, &style),
                BuiltAnnot::redact_mark(mark.bounds().unwrap(), &mark),
                BuiltAnnot::link_uri(rect, "https://example.com/"),
            ] {
                let budget = &mut Budget::default();
                add_annot_in(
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
                // The page's own, as this crate made it.
                _ => {
                    page_dict.set("Annots", annots);
                    if let Some(resources) = resources {
                        page_dict.set("Resources", resources);
                    }
                }
            }
            for opts in opts {
                let (mut ours, mut theirs) = (doc.clone(), doc.clone());
                let budget = &mut Budget::default();
                let plan = flatten_page(&mut ours, page, opts, Deflate::DEFAULT, budget).unwrap();
                let rules = theirs.rules();
                let made = {
                    let page_dict = theirs.get_dict(page).unwrap();
                    let res = pages::inherited(&theirs, page_dict, Inheritable::Resources, rules);
                    let res = res.unwrap().map(|res| res.written);
                    let budget = &mut Budget::default();
                    pdf_annots::plan_flatten(
                        &theirs,
                        page_dict,
                        Some(page),
                        res,
                        rules,
                        opts,
                        budget,
                    )
                    .unwrap()
                };
                assert_eq!(made, plan);
                assert!(plan.changed(), "{shape} {opts:?}");
                let mut store = Deflating::new(&mut theirs, Deflate::DEFAULT);
                made.apply(&mut store, page, rules).unwrap();
                store.finish(&mut HashMap::new()).unwrap();
                same(&ours, &theirs, &format!("{shape} {opts:?}"));
            }
        }
    }
}
