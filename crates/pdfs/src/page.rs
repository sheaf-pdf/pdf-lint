//! Standalone page-reading functions over [`Resolve`] and [`Streams`].
//!
//! [`Page`](crate::Page) methods delegate to these functions using its parent
//! [`Pdf`](crate::Pdf)'s options, each with a budget of its bounds of its own.
//! Call them directly when working with a custom
//! [`pdf_structure::Reading`], [`pdf_structure::WithReading`], or
//! [`pdf_objects::WithStreams`].

use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;

use pdf_content_streams::{Concat, Join, Operations, ResCx};
use pdf_fonts::{Font, Fonts, Shown};
use pdf_objects::fault::Sink;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::object::Value;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, Resolve, Streams, Triage, Unreadable};
use pdf_semantics::pages::{self, Inheritable};

use crate::error::Error;
use crate::phases::phase;

/// A page's content: its streams decoded and joined as PDFium joins them, and
/// what reading it needs of the resources it's drawn with
/// ([`content`](fn@content)). Its `Debug` gives the joined bytes' length, how
/// many streams there are and how many were joined as none, not the bytes,
/// which are content.
#[derive(Clone)]
pub struct Content {
    concat: Concat<'static>,
    res: ResCx,
    bounds: Bounds,
}

impl Content {
    /// The streams joined, each placed in them (pdf-content-streams'
    /// [`Concat`]).
    #[must_use]
    pub const fn concat(&self) -> &Concat<'static> {
        &self.concat
    }

    /// The streams' bytes, joined, a space between each.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.concat.bytes()
    }

    /// What reading it needs of the page's resources: how many components
    /// each color space it names has, which sizes an inline image drawn in
    /// one.
    #[must_use]
    pub const fn res(&self) -> &ResCx {
        &self.res
    }

    /// Its operations, in order, given a fresh budget of the bounds it was
    /// joined under, at offsets into the joined bytes
    /// ([`Concat::operations`]).
    pub fn operations(&self) -> Operations<'_, '_> {
        self.concat.operations(&self.res, self.bounds.budget())
    }

    /// The streams joined, taken.
    #[must_use]
    pub fn into_concat(self) -> Concat<'static> {
        self.concat
    }
}

impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Content")
            .field("bytes", &self.concat.bytes().len())
            .field("streams", &self.concat.stream_count())
            .field("undecoded", &self.concat.undecoded().len())
            .finish_non_exhaustive()
    }
}

/// `page`'s content, as `objects` give its streams' data: its `/Contents`,
/// a stream or an array of them (ISO 32000-2, 7.7.3.3), joined within
/// `bounds`' `stream_bytes` as PDFium joins them (pdf-content-streams'
/// [`Join::push_contents`]), and the color spaces its resources name, its
/// own `/Resources` or what it inherits, sized within a fresh budget of
/// `bounds` ([`ResCx::read`]). What it gives back is the caller's to hold:
/// the joined bytes, at most `stream_bytes`, are charged to no budget of
/// the caller's, the fresh one let go once they're joined. A place where
/// the tree has no page, or a page with no `/Contents`, has none: no
/// stream. A stream whose data doesn't decode for the file's own reason,
/// damaged or through a filter the reader doesn't take, is joined as one of
/// no data, its place kept, and said ([`Concat::undecoded`]), where PDFium
/// reads its data as written: the one way this joins them otherwise than
/// PDFium.
///
/// Over any reader of a file's objects and streams' data, such as
/// pdf-objects' `WithStreams` of a map and a function:
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdfs::pdf_objects::limits::Bounds;
/// use pdfs::pdf_objects::{Object, ObjectId, Unreadable, WithStreams, Why, dict};
/// use pdfs::pdf_semantics::pages;
/// use pdfs::pdf_tokenizer::Rules;
///
/// let objects = BTreeMap::from([
///     (ObjectId::new(2, 0), Object::from(dict! { "Type" => Object::name("Pages"), "Kids" => vec![Object::reference(3)], "Count" => 1 })),
///     (ObjectId::new(3, 0), Object::from(dict! {
///         "Type" => Object::name("Page"), "Parent" => Object::reference(2),
///         "Contents" => vec![Object::reference(4), Object::reference(5)],
///     })),
///     (ObjectId::new(4, 0), Object::stream(dict! {})),
///     (ObjectId::new(5, 0), Object::stream(dict! {})),
/// ]);
/// let file = WithStreams::new(&objects, |id: ObjectId, _: usize| match id.number {
///     4 => Ok(b"0 0 m".to_vec()),
///     5 => Ok(b"9 9 l S".to_vec()),
///     _ => Err(Unreadable::new(id, Why::Damaged, "no stream")),
/// });
/// let catalog = dict! { "Pages" => Object::reference(2) };
/// let table = pages::pages(file, &catalog, Rules::Pdfium, &mut ()).unwrap();
/// let content = pdfs::page::content(file, table.get(0).unwrap(), &Bounds::DEFAULT).unwrap();
/// assert_eq!(content.bytes(), b"0 0 m 9 9 l S");
/// ```
///
/// # Errors
///
/// [`Error::Content`] where its streams joined are past `bounds`' `stream_bytes`, or
/// a stream's data, or `/Contents` or an element of it, doesn't read for the
/// reader's own reason, past a cap, behind a password or not given by the
/// source ([`Why::Bounds`](pdf_objects::Why::Bounds),
/// [`Why::Capped`](pdf_objects::Why::Capped),
/// [`Why::Locked`](pdf_objects::Why::Locked),
/// [`Why::Source`](pdf_objects::Why::Source), as the reader says it), its
/// `Why` kept (pdf-content-streams' [`Pushed`](pdf_content_streams::Pushed));
/// never for the file's own damage. [`Error::Unreadable`] where an object of
/// its resources doesn't read for the reader's own reason.
pub fn content<'o, O>(objects: O, page: &pages::Page<'o>, bounds: &Bounds) -> Result<Content, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    let (concat, res) = joined(objects, page, &mut bounds.budget())?;
    Ok(Content {
        concat,
        res,
        bounds: *bounds,
    })
}

/// `page`'s content joined, as [`content`](fn@content) joins it, within
/// `budget`'s `stream_bytes`, and the color spaces its resources name sized
/// within `budget`.
fn joined<'o, O>(
    objects: O,
    page: &pages::Page<'o>,
    budget: &mut Budget,
) -> Result<(Concat<'static>, ResCx), Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    phase!(DEBUG, "content");
    let mut join = join(budget);
    if let Some(contents) = page.dict.and_then(|dict| dict.get(b"Contents")) {
        join.push_contents(objects, contents)?;
    }
    let resources = page.attribute(Inheritable::Resources);
    let res = ResCx::read(
        objects,
        resources.map(|resources| resources.written),
        budget,
    )?;
    Ok((join.finish(), res))
}

/// No streams joined yet, within what `budget` gives one stream, its
/// [`stream_bytes`](Budget::stream_bytes), as a page's content is joined
/// within the [`Bounds`] the budget is of.
fn join(budget: &Budget) -> Join {
    Join::new(&Bounds::DEFAULT.with_stream_bytes(budget.stream_bytes()))
}

/// A font a page's resources name ([`fonts`](fn@fonts)): its name in their
/// `/Font`, and the font as pdf-fonts reads it, none where what's there is no
/// font dictionary, or why it wasn't read. Its `Debug` gives the name's length,
/// not the name, and the font's object.
#[derive(Clone)]
#[non_exhaustive]
pub struct NamedFont {
    /// Its name in the resources' `/Font`.
    pub name: Vec<u8>,
    /// The font, read once a file and kept ([`Fonts::get`]); none where the
    /// name's value is no font dictionary; or why it wasn't read: past what's
    /// left of the budget, or an object or a stream of it that doesn't read for
    /// the reader's own reason.
    pub font: Result<Option<Arc<Font>>, pdf_fonts::Error>,
}

impl fmt::Debug for NamedFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let font = self.font.as_ref().map(|font| font.as_ref().map(|f| f.id()));
        f.debug_struct("NamedFont")
            .field("name", &self.name.len())
            .field("font", &font)
            .finish()
    }
}

/// The fonts `page`'s resources name, its own `/Resources` or what it
/// inherits, each by its name in their `/Font`, in the order it's written:
/// each read through `fonts` ([`Fonts::get`]), once a file and kept, within
/// `budget`, which a font kept is charged too. A font that isn't read says
/// why, and the rest are read. The dictionaries are reached as PDFium reaches
/// them, each its own or a stream's, through two references at most.
///
/// ```
/// use pdfs::pdf_fonts::Fonts;
/// use pdfs::pdf_semantics::pages;
/// use pdfs::prelude::*;
///
/// // A page that shows a string in Times.
/// let mut doc = Document::new();
/// let page = doc.add_page(Rect::LETTER);
/// page.begin_text();
/// page.font(standard_font(Std14::TimesRoman), 12.0);
/// page.show(&Std14::TimesRoman.codes("Hi").unwrap());
/// page.end_text();
/// let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
///
/// // Over the reading, as any caller with a reading of its own calls it, within
/// // a budget of the bounds it reads under.
/// let reading = pdf.reading();
/// let catalog = pdf.catalog().unwrap();
/// let table = pages::pages(reading, catalog, Rules::Pdfium, &mut ()).unwrap();
/// let fonts = Fonts::default();
/// let mut budget = reading.bounds().budget();
/// let named = pdfs::page::fonts(reading, &fonts, table.get(0).unwrap(), &mut budget).unwrap();
/// assert_eq!(named.len(), 1);
/// assert!(named[0].font.as_ref().is_ok_and(Option::is_some));
/// ```
///
/// # Errors
///
/// [`Error::Unreadable`] where the resources, or their `/Font`, don't read for
/// the reader's own reason: past a cap, behind a password, or not given by the
/// source. One that's damaged isn't there: the page names no font.
pub fn fonts<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    budget: &mut Budget,
) -> Result<Vec<NamedFont>, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    phase!(DEBUG, "fonts");
    let resources = page.attribute(Inheritable::Resources);
    let resources = match resources {
        Some(resources) => dictionary(objects, resources.written)?,
        None => None,
    };
    let named = match resources.and_then(|resources| resources.get(b"Font")) {
        Some(named) => dictionary(objects, named)?,
        None => None,
    };
    let read = |(name, font): (&[u8], &'o Object)| NamedFont {
        name: name.to_vec(),
        font: fonts.get(objects, font, budget),
    };
    Ok(named.map_or_else(Vec::new, |named| named.iter().map(read).collect()))
}

/// The strings `page`'s content shows, in order, each in its font, the forms it
/// draws followed, as PDFium reads them for its text, with no layout
/// (pdf-fonts' [`shown`](fn@pdf_fonts::shown)): its content joined as
/// [`content`](fn@content) joins it, within `budget`'s `stream_bytes`, handed
/// to it with the page's resources, sized within `budget`, and its fonts read
/// through `fonts` within `budget`, what its fonts, its forms' content and the
/// strings kept spend charged to it. What isn't read is in
/// the answer ([`Shown::unread`]), never guessed: a stream of the page's or a
/// form's whose data doesn't decode among it, which PDFium reads as written
/// ([`Unread::Undecoded`](pdf_fonts::Unread::Undecoded)).
///
/// ```
/// use pdfs::pdf_fonts::Fonts;
/// use pdfs::pdf_semantics::pages;
/// use pdfs::pdf_tokenizer::Rules;
///
/// let file = b"%PDF-1.7\n\
///     1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
///     2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
///     3 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 \
///     << /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>\nendobj\n\
///     4 0 obj\n<< /Length 35 >>\nstream\nBT /F1 12 Tf [(Hel) -20 (lo)] TJ ET\nendstream\nendobj\n\
///     trailer\n<< /Size 5 /Root 1 0 R >>\n%%EOF\n";
/// let pdf = pdfs::from_bytes(&file[..]).unwrap();
///
/// // Over the reading, as any caller with a reading of its own calls it.
/// let reading = pdf.reading();
/// let catalog = pdf.catalog().unwrap();
/// let table = pages::pages(reading, catalog, Rules::Pdfium, &mut ()).unwrap();
/// let fonts = Fonts::default();
/// let mut budget = reading.bounds().budget();
/// let shown = pdfs::page::text(reading, &fonts, table.get(0).unwrap(), &mut budget).unwrap();
/// assert_eq!(shown.text(), "Hello");
/// assert_eq!(shown.strings.len(), 2);
/// assert!(shown.is_whole());
/// ```
///
/// # Errors
///
/// As [`content`](fn@content) fails: [`Error::Content`] where its streams are
/// past `budget`'s `stream_bytes` or one doesn't read for the reader's own
/// reason (past a cap, behind a password or not given), its
/// [`Why`](pdf_objects::Why) kept, and [`Error::Unreadable`] where its
/// resources don't read for it.
pub fn text<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    budget: &mut Budget,
) -> Result<Shown, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    phase!(DEBUG, "text");
    let (concat, res) = joined(objects, page, budget)?;
    let resources = page.attribute(Inheritable::Resources);
    Ok(pdf_fonts::shown(
        objects,
        fonts,
        resources.map(|resources| resources.written),
        &concat,
        &res,
        budget,
    ))
}

/// Computes `page`'s 2D geometry ([`pdf_gfx::PageGeom`]): normalized
/// `/MediaBox` and visible `/CropBox`, `/Rotate` quarter-turn, `/UserUnit`,
/// optional `/BleedBox`, `/TrimBox`, and `/ArtBox` (resolving indirect array
/// references via `objects`), and closed-form transforms between PageSpace and
/// ViewSpace.
#[must_use]
pub fn geom<'o, O: Resolve<'o>>(objects: O, page: &pages::Page<'o>) -> pdf_gfx::PageGeom {
    let base = pdf_gfx::PageGeom::from_page(page);
    match page.dict {
        Some(dict) => base.with_page_boxes(objects, dict),
        None => base,
    }
}

/// Reads `page`'s `/Annots` array under `rules`, within `budget`, without
/// collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Annots`] if an annotation or action chain exceeds a cap or the
/// budget, or hits a locked/unreadable object.
pub fn annots<'o, O: Resolve<'o>>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<Vec<pdf_annots::Annot<'o>>, Error> {
    annots_with(objects, page, rules, budget, &mut ())
}

/// [`annots`](fn@annots), reporting recoverable ISO 32000-2 departures to
/// `sink` ([`pdf_annots::Fault`]).
///
/// # Errors
///
/// As [`annots`](fn@annots) fails.
pub fn annots_with<'o, O, K>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Vec<pdf_annots::Annot<'o>>, Error>
where
    O: Resolve<'o>,
    K: Sink<pdf_annots::Fault> + ?Sized,
{
    let Some(dict) = page.dict else {
        return Ok(Vec::new());
    };
    Ok(pdf_annots::page_annots_with(
        objects, dict, page.id, rules, budget, sink,
    )?)
}

/// Plans flattening of `page`'s annotations according to `opts`
/// ([`pdf_annots::plan_flatten`]), its `/Annots` and each appearance's
/// `/BBox` and `/Matrix` read under `rules`, within `budget`.
///
/// `/Redact` marks stay on the page, undrawn, unless `opts` sets
/// [`include_redactions`](pdf_annots::FlattenOpts::include_redactions):
/// flattening never removes the content under a mark, so drawing one would
/// only make the page look redacted.
///
/// # Errors
///
/// [`Error::Annots`] if `/Annots` or an appearance Form XObject fails to read.
pub fn plan_flatten<'o, O: Resolve<'o> + Copy>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    opts: pdf_annots::FlattenOpts,
    budget: &mut Budget,
) -> Result<pdf_annots::FlattenPlan, Error> {
    let Some(dict) = page.dict else {
        return Ok(pdf_annots::FlattenPlan::default());
    };
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_annots::plan_flatten(
        objects, dict, page.id, resources, rules, opts, budget,
    )?)
}

/// Interprets `page`'s content stream and drawn Form XObjects (`Do`) within
/// `budget`, its fonts' reading among it, streaming typed
/// [`pdf_gfx::Event`]s to `visit` without collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, or [`Error::Gfx`] if interpretation hits a cap
/// or the budget, overflows `f32`, fails to lex, or encounters an unreadable
/// indirect object/stream.
pub fn interpret<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    opts: pdf_gfx::Opts,
    budget: &mut Budget,
    visit: impl FnMut(pdf_gfx::Event<'_>) -> ControlFlow<()>,
) -> Result<pdf_gfx::Summary, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    interpret_with(objects, fonts, page, opts, budget, &mut (), visit)
}

/// [`interpret`](fn@interpret), reporting recoverable ISO 32000-2 departures
/// to `sink` ([`pdf_gfx::Fault`]).
///
/// # Errors
///
/// As [`interpret`](fn@interpret) fails.
pub fn interpret_with<'o, O, K>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    opts: pdf_gfx::Opts,
    budget: &mut Budget,
    sink: &mut K,
    visit: impl FnMut(pdf_gfx::Event<'_>) -> ControlFlow<()>,
) -> Result<pdf_gfx::Summary, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "interpret");
    let mut join = join(budget);
    if let Some(contents) = page.dict.and_then(|dict| dict.get(b"Contents")) {
        join.push_contents(objects, contents)?;
    }
    let concat = join.finish();
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_gfx::interpret_with(
        objects, &concat, resources, fonts, opts, budget, sink, visit,
    )?)
}

/// Re-encodes `page`'s content stream and every Form XObject drawn on it into
/// position-independent `Tm` + `Td` operations ([`pdf_gfx::EncodedPage`]), without
/// collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, or [`Error::Gfx`] if `page` has undecoded
/// streams, capped inline images, unwritable constructs, or interpretation
/// fails, the budget run out among it.
pub fn encode<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    budget: &mut Budget,
) -> Result<pdf_gfx::EncodedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    encode_with(objects, fonts, page, budget, &mut ())
}

/// [`encode`](fn@encode), reporting recoverable ISO 32000-2 departures to
/// `sink` ([`pdf_gfx::Fault`]).
///
/// # Errors
///
/// As [`encode`](fn@encode) fails.
pub fn encode_with<'o, O, K>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_gfx::EncodedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "encode");
    let mut join = join(budget);
    if let Some(contents) = page.dict.and_then(|dict| dict.get(b"Contents")) {
        join.push_contents(objects, contents)?;
    }
    let concat = join.finish();
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_gfx::encode_with(
        objects, &concat, resources, fonts, budget, sink,
    )?)
}

/// Extracts reading-order text, lines, selection geometry, and search metadata
/// (`pdf_gfx::TextPage`) from `page` without collecting non-fatal faults, within
/// `budget`, each glyph kept and what laying them out holds charged to its
/// memory.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, or [`Error::Gfx`] if interpretation fails
/// or what's kept is past the budget's memory.
#[cfg(feature = "text-layout")]
pub fn text_page<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    opts: pdf_gfx::TextPageOpts,
    budget: &mut Budget,
) -> Result<pdf_gfx::TextPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    text_page_with(objects, fonts, page, opts, budget, &mut ())
}

/// [`text_page`](fn@text_page), reporting recoverable ISO 32000-2 departures to
/// `sink` ([`pdf_gfx::Fault`]).
///
/// # Errors
///
/// As [`text_page`](fn@text_page) fails.
#[cfg(feature = "text-layout")]
pub fn text_page_with<'o, O, K>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    opts: pdf_gfx::TextPageOpts,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_gfx::TextPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "text_page");
    let mut join = join(budget);
    if let Some(contents) = page.dict.and_then(|dict| dict.get(b"Contents")) {
        join.push_contents(objects, contents)?;
    }
    let concat = join.finish();
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_gfx::TextPage::extract_with(
        objects, &concat, resources, fonts, opts, budget, sink,
    )?)
}

/// Lists every Image XObject and inline image drawn on `page` (including inside
/// Form XObjects) in drawing order, without decoding pixel samples or collecting
/// non-fatal faults, each image listed charged to `budget`'s memory as it's
/// kept.
///
/// # Errors
///
/// As [`interpret`](fn@interpret) fails, and [`Error::Budget`] where the
/// list is past the budget's memory.
pub fn images<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    budget: &mut Budget,
) -> Result<Vec<pdf_gfx::ImageDrawn>, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    images_with(objects, fonts, page, budget, &mut ())
}

/// [`images`](fn@images), reporting recoverable ISO 32000-2 departures to
/// `sink` ([`pdf_gfx::Fault`]).
///
/// # Errors
///
/// As [`images`](fn@images) fails.
pub fn images_with<'o, O, K>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Vec<pdf_gfx::ImageDrawn>, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "images");
    let mut drawn = Vec::new();
    let mut ran_out = None;
    let opts = pdf_gfx::Opts {
        forms: pdf_gfx::Forms::Descend,
        wants: pdf_gfx::Wants::NONE,
    };
    interpret_with(objects, fonts, page, opts, budget, sink, |event| {
        if let pdf_gfx::Kind::Image(img) = event.kind {
            // Each image drawn is charged to the call's memory as it's kept,
            // so that forms drawing one many times can't make the list longer
            // than the budget allows.
            if let Err(exhausted) = event.budget.charge_bytes(size_of::<pdf_gfx::ImageDrawn>()) {
                ran_out = Some(exhausted);
                return ControlFlow::Break(());
            }
            drawn.push(img);
        }
        ControlFlow::Continue(())
    })?;
    match ran_out {
        Some(exhausted) => Err(Error::Budget(exhausted)),
        None => Ok(drawn),
    }
}

#[cfg(feature = "images")]
fn load_output_intent_bytes<'o, O>(
    objects: O,
    catalog: Option<&'o Dict>,
    rules: Rules,
    budget: &Budget,
) -> Result<Option<Vec<u8>>, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    if rules != Rules::Iso {
        return Ok(None);
    }
    let Some(cat) = catalog else {
        return Ok(None);
    };
    let Some(oi_raw) = cat.get(b"OutputIntents") else {
        return Ok(None);
    };
    let Some(arr) = present(objects, oi_raw)?.and_then(Object::as_array) else {
        return Ok(None);
    };
    for item in arr.iter().take(pdf_color::OUTPUT_INTENTS) {
        let Some(d) = present(objects, item)?.and_then(Object::as_dict) else {
            continue;
        };
        let Some(prof_id) = d.get(b"DestOutputProfile").and_then(Object::as_reference) else {
            continue;
        };
        // A profile the file broke, or through a filter the reader doesn't
        // take, is gone without, as one past `stream_bytes` is, refused
        // alone; unsaid, as the loader has no sink. Any other reason is the
        // call's error.
        match objects.decoded(prof_id, budget.stream_bytes()) {
            Ok(bytes) => return Ok(Some(bytes.into_owned())),
            Err(e) if e.goes_without() || e.why == pdf_objects::Why::Limit => continue,
            Err(e) => return Err(Error::Unreadable(e)),
        }
    }
    Ok(None)
}

/// `value`, or the object its reference names: none where that isn't there,
/// or is damaged ([`Triage::Damaged`]), as pdf-raster reads a catalog's
/// output intents; any other reason it doesn't read is the `Err`.
#[cfg(feature = "images")]
fn present<'o, O: Resolve<'o>>(
    objects: O,
    value: &'o Object,
) -> Result<Option<&'o Object>, Unreadable> {
    let Some(id) = value.as_reference() else {
        return Ok(Some(value));
    };
    match objects.try_resolve(id).map_err(Unreadable::triage) {
        Ok(object) => Ok(object),
        Err(Triage::Damaged(_)) => Ok(None),
        Err(Triage::Limit(unreadable) | Triage::Propagate(unreadable)) => Err(unreadable),
    }
}

/// Decodes any indirect Image XObject stream `image_id` into straight `sRGB`
/// `RGBA8` ([`pdf_images::RgbaImage`], `images` feature), using `page`'s
/// `/Resources` for `/Default*` color spaces and `catalog` for `/OutputIntents`
/// (under [`Rules::Iso`]), without collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Unreadable`] if `page`'s `/Resources` or `catalog`'s
/// `/OutputIntents` don't read for the reader's own reason, past the
/// reading's bounds or a cap, behind a password, or whose bytes the source
/// didn't give (a damaged one is none, and a profile through a filter the
/// reader doesn't take, or past `stream_bytes`, gone without, as pdf-raster
/// reads one), or [`Error::Images`] if `image_id` is missing, malformed, past
/// `budget`, which it's decoded within, or fails to decode.
#[cfg(feature = "images")]
pub fn decode_image<'o, O>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &pages::Page<'o>,
    image_id: pdf_objects::ObjectId,
    rules: Rules,
    budget: &mut Budget,
) -> Result<pdf_images::RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_image_with(objects, catalog, page, image_id, rules, budget, &mut ())
}

/// [`decode_image`](fn@decode_image), reporting recoverable ISO 32000-2
/// departures to `sink` ([`pdf_images::Fault`], `images` feature).
///
/// # Errors
///
/// As [`decode_image`](fn@decode_image) fails.
#[cfg(feature = "images")]
pub fn decode_image_with<'o, O, K>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &pages::Page<'o>,
    image_id: pdf_objects::ObjectId,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_images::RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_images::Fault> + ?Sized,
{
    phase!(DEBUG, "decode_image");
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    let intent_bytes = load_output_intent_bytes(objects, catalog, rules, budget)?;
    decode_with_intent(
        objects,
        resources,
        intent_bytes.as_deref(),
        image_id,
        rules,
        budget,
        sink,
    )
}

#[cfg(feature = "images")]
fn decode_with_intent<'o: 'b, 'b, O, K>(
    objects: O,
    resources: Option<&'b Object>,
    intent_icc: Option<&'b [u8]>,
    image_id: pdf_objects::ObjectId,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_images::RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_images::Fault> + ?Sized,
{
    #[derive(Clone, Copy)]
    struct Shorten<'o, 'b, O>(O, std::marker::PhantomData<(&'o (), &'b ())>);

    impl<'o: 'b, 'b, O: Resolve<'o>> Resolve<'b> for Shorten<'o, 'b, O> {
        fn try_resolve(&self, id: pdf_objects::ObjectId) -> Result<Option<&'b Object>, Unreadable> {
            self.0.try_resolve(id)
        }
    }

    impl<O: Streams> Streams for Shorten<'_, '_, O> {
        fn decoded(
            &self,
            id: pdf_objects::ObjectId,
            limit: usize,
        ) -> Result<std::borrow::Cow<'_, [u8]>, Unreadable> {
            self.0.decoded(id, limit)
        }

        fn decoded_standard(
            &self,
            id: pdf_objects::ObjectId,
            limit: usize,
        ) -> Result<pdf_objects::streams::DecodedStream<'_>, Unreadable> {
            self.0.decoded_standard(id, limit)
        }
    }

    let shortened = Shorten(objects, std::marker::PhantomData);
    let mut dec_opts = pdf_images::DecodeOptions::from_resources(shortened, rules, resources)?;
    dec_opts.color.output_intent_profile = intent_icc;
    Ok(pdf_images::decode_xobject_with(
        shortened, image_id, resources, &dec_opts, budget, sink,
    )?)
}

/// Decodes any indirect Image XObject stream `image_id` into native unpacked
/// samples ([`pdf_images::RawImage`], `images` feature) before color conversion
/// or mask compositing, without collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Unreadable`] if `page`'s `/Resources` cannot be read, or
/// [`Error::Images`] if `image_id` is missing, malformed, past `budget`,
/// which it's decoded within, or fails to decode.
#[cfg(feature = "images")]
pub fn decode_image_raw<'o, O>(
    objects: O,
    page: &pages::Page<'o>,
    image_id: pdf_objects::ObjectId,
    rules: Rules,
    budget: &mut Budget,
) -> Result<pdf_images::RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_image_raw_with(objects, page, image_id, rules, budget, &mut ())
}

/// [`decode_image_raw`](fn@decode_image_raw), reporting recoverable ISO 32000-2
/// departures to `sink` ([`pdf_images::Fault`], `images` feature).
///
/// # Errors
///
/// As [`decode_image_raw`](fn@decode_image_raw) fails.
#[cfg(feature = "images")]
pub fn decode_image_raw_with<'o, O, K>(
    objects: O,
    page: &pages::Page<'o>,
    image_id: pdf_objects::ObjectId,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_images::RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_images::Fault> + ?Sized,
{
    phase!(DEBUG, "decode_image");
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    let dec_opts = pdf_images::DecodeOptions::from_resources(objects, rules, resources)?;
    Ok(pdf_images::decode_xobject_raw_with(
        objects, image_id, resources, &dec_opts, budget, sink,
    )?)
}

/// Rasterizes `page` into a [`pdf_raster::Pixmap`] (`raster` feature) under
/// `opts` without collecting non-fatal faults.
///
/// **Policy & budget:** `rules` always overrides `opts.rules`, and the render
/// spends `budget`, from [`Page::render`](crate::Page::render) a budget of the
/// file's bounds of its own. It
/// draws at most [`pdf_raster::MAX_PIXELS`] (7680 × 4320) and, in this
/// pure-Rust engine, 65,535 pixels a side. Use [`pdf_raster::Pixmap::to_png`]
/// to encode the resulting bitmap as PNG.
///
/// # Errors
///
/// [`Error::Raster`] on invalid viewports, an area past
/// [`pdf_raster::MAX_PIXELS`], cooperative cancellation, the budget run out,
/// or unreadable objects/streams.
#[cfg(feature = "raster")]
#[allow(clippy::too_many_arguments)]
pub fn render<'o, O>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &pages::Page<'o>,
    cache: &pdf_raster::RenderCache,
    fallback: Option<&dyn pdf_raster::FontFallback>,
    opts: &pdf_raster::RenderOpts,
    rules: Rules,
    budget: &mut Budget,
) -> Result<(pdf_raster::Pixmap, pdf_raster::RenderSummary), Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    render_with(
        objects,
        catalog,
        page,
        cache,
        fallback,
        opts,
        rules,
        budget,
        &mut (),
    )
}

/// [`render`](fn@render), reporting recoverable ISO 32000-2 departures to
/// `sink` ([`pdf_raster::Fault`], `raster` feature).
///
/// As with [`render`](fn@render), `rules` overrides `opts.rules` and the render
/// spends `budget`.
///
/// # Errors
///
/// As [`render`](fn@render) fails.
#[cfg(feature = "raster")]
#[allow(clippy::too_many_arguments)]
pub fn render_with<'o, O, K>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &pages::Page<'o>,
    cache: &pdf_raster::RenderCache,
    fallback: Option<&dyn pdf_raster::FontFallback>,
    opts: &pdf_raster::RenderOpts,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<(pdf_raster::Pixmap, pdf_raster::RenderSummary), Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_raster::Fault> + ?Sized,
{
    phase!(DEBUG, "render");
    let mut effective = opts.clone();
    effective.rules = rules;
    Ok(pdf_raster::render_page_with(
        objects, catalog, page, cache, fallback, &effective, budget, sink,
    )?)
}

/// The dictionary `value` is, as PDFium reaches one (`GetDict`): its own, or a
/// stream's, through two references at most; none for anything else, or past
/// that, or for a reference to nothing or to an object that's damaged.
fn dictionary<'o, O: Resolve<'o>>(
    objects: O,
    value: &'o Object,
) -> Result<Option<&'o Dict>, Unreadable> {
    let mut value = value;
    for _ in 0..2 {
        let Value::Ref(id) = *value.value() else {
            break;
        };
        value = match objects.try_resolve(id).map_err(Unreadable::triage) {
            Ok(Some(object)) => object,
            Ok(None) | Err(Triage::Damaged(_)) => return Ok(None),
            Err(Triage::Limit(unreadable) | Triage::Propagate(unreadable)) => {
                return Err(unreadable);
            }
        };
    }
    Ok(match value.value() {
        Value::Dict(dict) => Some(dict),
        Value::Stream(stream) => Some(&stream.dict),
        _ => None,
    })
}

#[cfg(all(test, feature = "images"))]
mod tests {
    use std::borrow::Cow;
    use std::collections::BTreeMap;

    use pdf_objects::{ObjectId, Stream, Why, dict};

    use super::*;

    /// Objects held in memory, all but one read as they are: `object`, which
    /// doesn't read for `why`, or `data`, whose stream's data doesn't.
    #[derive(Clone, Copy)]
    struct Failing<'s> {
        objects: &'s BTreeMap<ObjectId, Object>,
        object: Option<(ObjectId, Why)>,
        data: Option<(ObjectId, Why)>,
    }

    impl<'s> Resolve<'s> for Failing<'s> {
        fn try_resolve(&self, id: ObjectId) -> Result<Option<&'s Object>, Unreadable> {
            match self.object {
                Some((bad, why)) if bad == id => Err(Unreadable::new(id, why, "probe")),
                _ => Ok(self.objects.get(&id)),
            }
        }
    }

    impl Streams for Failing<'_> {
        fn decoded(&self, id: ObjectId, _: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
            match self.data {
                Some((bad, why)) if bad == id => Err(Unreadable::new(id, why, "probe")),
                _ => Ok(Cow::Borrowed(
                    (self.objects.get(&id).and_then(Object::as_stream))
                        .and_then(|stream| stream.data.bytes())
                        .unwrap_or_default(),
                )),
            }
        }
    }

    const EVERY_WHY: [Why; 8] = [
        Why::Damaged,
        Why::Limit,
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Filter,
        Why::Detached,
    ];

    /// A catalog's output intents read as pdf-raster reads them: an array or
    /// an entry of it that's damaged is none, and a profile the file broke,
    /// through a filter the reader doesn't take, or past `stream_bytes` gone
    /// without, the next one taken; any other reason is the call's error.
    #[test]
    fn output_intents_are_read_as_the_render_reads_them() {
        let id = |number| ObjectId::new(number, 0);
        let intent = |profile: u32| {
            Object::from(dict! {
                "S" => Object::name("GTS_PDFA1"),
                "DestOutputProfile" => Object::reference(profile),
            })
        };
        let profile = |byte: u8| Object::from(Stream::new(dict! { "N" => 3 }, vec![byte]));
        let objects: BTreeMap<ObjectId, Object> = [
            (id(2), Object::from(vec![Object::reference(3), intent(5)])),
            (id(3), intent(4)),
            (id(4), profile(1)),
            (id(5), profile(2)),
        ]
        .into_iter()
        .collect();
        let catalog = dict! { "OutputIntents" => Object::reference(2) };
        let load = |object, data| {
            let failing = Failing {
                objects: &objects,
                object,
                data,
            };
            load_output_intent_bytes(failing, Some(&catalog), Rules::Iso, &Budget::default())
        };
        assert_eq!(load(None, None).unwrap(), Some(vec![1]));
        for why in EVERY_WHY {
            let said = |result: Result<Option<Vec<u8>>, Error>, at: u32| match result {
                Err(Error::Unreadable(unreadable)) => {
                    assert_eq!((unreadable.id, unreadable.why), (id(at), why));
                    None
                }
                Ok(read) => Some(read),
                Err(other) => panic!("{why:?}: {other:?}"),
            };
            // The array, and its first entry.
            let damaged = why == Why::Damaged;
            assert_eq!(
                said(load(Some((id(2), why)), None), 2),
                damaged.then_some(None)
            );
            let next = damaged.then_some(Some(vec![2]));
            assert_eq!(said(load(Some((id(3), why)), None), 3), next);
            // The first entry's profile.
            let gone = matches!(why, Why::Damaged | Why::Filter | Why::Limit);
            let next = gone.then_some(Some(vec![2]));
            assert_eq!(said(load(None, Some((id(4), why))), 4), next);
        }
    }
}
