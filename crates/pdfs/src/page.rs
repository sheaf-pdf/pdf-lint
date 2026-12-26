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

use pdf_content_streams::{Concat, Join, Operations, Pushed, ResCx};
use pdf_fonts::{Font, Fonts, Shown};
use pdf_objects::access;
use pdf_objects::fault::Sink;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, Resolve, Streams, Unreadable};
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
/// a stream or an array of them (ISO 32000-2, 7.7.3.3), read by `rules`, as
/// a render by the same rules reads it, and joined within `bounds`'
/// `stream_bytes` and its memory as PDFium joins them (pdf-content-streams'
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
/// PDFium. An element of `/Contents`, or `/Contents` itself, whose object is
/// in an object stream through a filter the reader doesn't take is joined
/// so too, as PDFium finds no object there.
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
/// let page = table.get(0).unwrap();
/// let content = pdfs::page::content(file, page, Rules::Pdfium, &Bounds::DEFAULT).unwrap();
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
/// `Why` kept (pdf-content-streams' [`Pushed`]);
/// never for the file's own damage. [`Error::Budget`] where they're past
/// `bounds`' memory, where that's no more than its `stream_bytes`.
/// [`Error::Unreadable`] where an object of its resources doesn't read for the
/// reader's own reason.
pub fn content<'o, O>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    bounds: &Bounds,
) -> Result<Content, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    let (concat, res) = joined(objects, page, rules, &mut bounds.budget())?;
    Ok(Content {
        concat,
        res,
        bounds: *bounds,
    })
}

/// `page`'s content joined, as [`content`](fn@content) joins it, within
/// `budget`'s `stream_bytes` and what's left of its memory, and the color
/// spaces its resources name sized within `budget`.
fn joined<'o, O>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<(Concat<'static>, ResCx), Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    phase!(DEBUG, "content");
    let concat = streams(objects, page, rules, budget)?;
    let resources = page.attribute(Inheritable::Resources);
    let res = ResCx::read(
        objects,
        resources.map(|resources| resources.written),
        budget,
    )?;
    Ok((concat, res))
}

/// `page`'s `/Contents` joined, within `budget`'s `stream_bytes` and what's
/// left of its memory: its streams as `rules` read `/Contents` and each element
/// of it (pdf-content-streams' [`contents`](fn@pdf_content_streams::contents)),
/// as a render by the same rules draws them. The join charges nothing of the
/// content: whoever holds it charges it; what a stream's decode that failed
/// wrote it charges to the work.
fn streams<'o, O>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<Concat<'static>, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    let mut join = Join::for_budget(budget);
    if let Some(contents) = page.dict.and_then(|dict| dict.get(b"Contents")) {
        join.push_contents(objects, contents, rules, budget)
            .map_err(|pushed| past(budget, pushed))?;
    }
    Ok(join.finish())
}

/// What a join within what's left of `budget` refused with: past what's left of
/// its memory, where that's no more than its `stream_bytes`, the budget's own
/// [`Error::Budget`] ([`Budget::past_memory`]), which [`Error::budget`] finds,
/// as it is where a failed decode's work ran the budget out; past its
/// `stream_bytes`, or a stream that doesn't read, as the join says
/// ([`Error::Content`]).
pub(crate) fn past(budget: &Budget, pushed: Pushed<Unreadable>) -> Error {
    match (pushed, budget.past_memory()) {
        (Pushed::TooLarge(_), Some(exhausted)) | (Pushed::Budget(exhausted), _) => {
            Error::Budget(exhausted)
        }
        (pushed, _) => Error::Content(pushed),
    }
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
/// them, each its own or a stream's, through two references at most, by any
/// file's rules: the fonts are pdf-fonts' cache's, which reads them as
/// PDFium does to draw them, and the page's content is drawn and its text
/// read through them so.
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
    // The resources and their `/Font` as PDFium reaches each (`GetDict` and
    // `GetDictFor`: through two references, a stream's dictionary among them),
    // quietly: the page names no font where one isn't there.
    let resources = page.attribute(Inheritable::Resources);
    let resources = match resources {
        Some(resources) => dictionary(objects, resources.written)?,
        None => None,
    };
    let named = match resources {
        Some(resources) => {
            let font =
                access::dict_for_with(objects, resources, None, b"Font", Rules::Pdfium, &mut ());
            font?.map(|(named, _)| named)
        }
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
/// (pdf-fonts' [`shown`](fn@pdf_fonts::shown)): its content read by `rules`
/// and joined as [`content`](fn@content) joins it, within `budget`'s
/// `stream_bytes` and what's left of its memory, handed to it with the page's
/// resources, sized within `budget`, and its fonts read through `fonts` within
/// `budget`, what its fonts, its forms' content, the walk's steps and the
/// strings kept spend charged to it. The joined content is charged to
/// `budget`'s memory while it's read, and given back as the call returns, as
/// what the walk holds is; the fonts and the strings kept stay charged. What
/// isn't read is in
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
/// let page = table.get(0).unwrap();
/// let shown = pdfs::page::text(reading, &fonts, page, Rules::Pdfium, &mut budget).unwrap();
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
/// [`Why`](pdf_objects::Why) kept, [`Error::Budget`] where they're past what's
/// left of its memory, where that's no more than its `stream_bytes`, and
/// [`Error::Unreadable`] where its resources don't read for it.
pub fn text<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<Shown, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    phase!(DEBUG, "text");
    let concat = {
        phase!(DEBUG, "content");
        streams(objects, page, rules, budget)?
    };
    // The joined content is held while what it shows is read, and given back
    // after, failing or not.
    let held = concat.bytes().len();
    budget.charge_memory(held)?;
    let shown = shown_of(objects, fonts, page, &concat, budget);
    budget.release_memory(held);
    shown
}

/// What `concat`, `page`'s content, shows ([`text`](fn@text)), the color spaces
/// its resources name sized within `budget`.
fn shown_of<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    concat: &Concat<'_>,
    budget: &mut Budget,
) -> Result<Shown, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    let res = ResCx::read(objects, resources, budget)?;
    Ok(pdf_fonts::shown(
        objects, fonts, resources, concat, &res, budget,
    ))
}

/// Computes `page`'s 2D geometry ([`pdf_gfx::PageGeom`]): normalized
/// `/MediaBox` and visible `/CropBox`, `/Rotate` quarter-turn, `/UserUnit`,
/// optional `/BleedBox`, `/TrimBox`, and `/ArtBox` (read through `objects` by
/// `rules`, [`PageGeom::with_page_boxes`](pdf_gfx::PageGeom::with_page_boxes)),
/// and closed-form transforms between PageSpace and ViewSpace.
#[must_use]
pub fn geom<'o, O: Resolve<'o> + Copy>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
) -> pdf_gfx::PageGeom {
    let base = pdf_gfx::PageGeom::from_page(page);
    match page.dict {
        Some(dict) => base.with_page_boxes(objects, dict, rules),
        None => base,
    }
}

/// Reads `page`'s `/Annots` array under `rules`, within `budget`, without
/// collecting non-fatal faults. One annotation that doesn't read fails it:
/// [`annots_each`](fn@annots_each) gives the others.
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

/// [`annots_with`](fn@annots_with), but reading on past an annotation that
/// doesn't read, which is a [`pdf_annots::UnreadAnnot`] in its place
/// ([`pdf_annots::page_annots_each`]): a page with one whose action chain is
/// past a cap, say, gives the others.
///
/// # Errors
///
/// [`Error::Annots`] for what's no annotation's own: `/Annots` itself doesn't
/// read, an object doesn't for a password or the byte source, or `budget` runs
/// out.
pub fn annots_each<'o, O, K>(
    objects: O,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<Vec<Result<pdf_annots::Annot<'o>, pdf_annots::UnreadAnnot>>, Error>
where
    O: Resolve<'o>,
    K: Sink<pdf_annots::Fault> + ?Sized,
{
    let Some(dict) = page.dict else {
        return Ok(Vec::new());
    };
    Ok(pdf_annots::page_annots_each(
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
/// An annotation that doesn't read, or whose appearance doesn't, stays on the
/// page with its pop-up, and the plan lists it
/// ([`unread`](pdf_annots::FlattenPlan::unread)): a caller that means to
/// leave nothing interactive on the page looks there.
///
/// To write the plan ([`apply`](pdf_annots::FlattenPlan::apply),
/// [`combine_with_page`](pdf_annots::FlattenPlan::combine_with_page)) takes the
/// count of the page's `q`s and `Q`s too, as its content stands then:
/// pdf-content-streams' [`Balance`](pdf_content_streams::Balance), each
/// operation of its [`content`](fn@content) taken in turn.
/// `Balance::default()` is for content known to balance: given for any other,
/// what the page leaves set reaches what's flattened.
///
/// # Errors
///
/// [`Error::Annots`] as [`pdf_annots::plan_flatten`] fails: the page's
/// `/Annots` doesn't read, an object of an annotation doesn't for a password or
/// the byte source, or `budget` runs out.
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

/// Interprets `page`'s content stream, its `/Contents` read by `rules` as
/// [`content`](fn@content) reads it, and drawn Form XObjects (`Do`) within
/// `budget`, its fonts' reading among it, streaming typed
/// [`pdf_gfx::Event`]s to `visit` without collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, [`Error::Budget`] if under what's left of its
/// memory, where that's no more, or [`Error::Gfx`] if interpretation hits a cap
/// or the budget, overflows `f32`, fails to lex, or encounters an unreadable
/// indirect object/stream.
pub fn interpret<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
    opts: pdf_gfx::Opts,
    budget: &mut Budget,
    visit: impl FnMut(pdf_gfx::Event<'_>) -> ControlFlow<()>,
) -> Result<pdf_gfx::Summary, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    interpret_with(objects, fonts, page, rules, opts, budget, &mut (), visit)
}

/// [`interpret`](fn@interpret), reporting recoverable ISO 32000-2 departures
/// to `sink` ([`pdf_gfx::Fault`]).
///
/// # Errors
///
/// As [`interpret`](fn@interpret) fails.
#[allow(clippy::too_many_arguments)]
pub fn interpret_with<'o, O, K>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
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
    let concat = streams(objects, page, rules, budget)?;
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_gfx::interpret_with(
        objects, &concat, resources, fonts, opts, budget, sink, visit,
    )?)
}

/// Re-encodes `page`'s content stream, its `/Contents` read by `rules` as
/// [`content`](fn@content) reads it, and every Form XObject drawn on it into
/// position-independent `Tm` + `Td` operations ([`pdf_gfx::EncodedPage`]),
/// without collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, [`Error::Budget`] if under what's left of its
/// memory, where that's no more, or [`Error::Gfx`] if `page` has undecoded
/// streams, capped inline images, unwritable constructs, or interpretation
/// fails, the budget run out among it.
pub fn encode<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<pdf_gfx::EncodedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    encode_with(objects, fonts, page, rules, budget, &mut ())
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
    rules: Rules,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_gfx::EncodedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "encode");
    let concat = streams(objects, page, rules, budget)?;
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_gfx::encode_with(
        objects, &concat, resources, fonts, budget, sink,
    )?)
}

/// Extracts reading-order text, lines, selection geometry, and search metadata
/// (`pdf_gfx::TextPage`) from `page`, its `/Contents` read by `rules` as
/// [`content`](fn@content) reads it, without collecting non-fatal faults, within
/// `budget`, each glyph kept and what laying them out holds charged to its
/// memory. Where `opts` doesn't say how the page is turned, its `/Rotate` does.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, [`Error::Budget`] if under what's left of its
/// memory, where that's no more, or [`Error::Gfx`] if interpretation fails
/// or what's kept is past the budget's memory.
#[cfg(feature = "text-layout")]
pub fn text_page<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
    opts: pdf_gfx::TextPageOpts,
    budget: &mut Budget,
) -> Result<pdf_gfx::TextPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    text_page_with(objects, fonts, page, rules, opts, budget, &mut ())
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
    rules: Rules,
    opts: pdf_gfx::TextPageOpts,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_gfx::TextPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "text_page");
    let turned = || pdf_gfx::PageGeom::from_page(page).rotation;
    let opts = opts.with_rotation(Some(opts.rotation.unwrap_or_else(turned)));
    let concat = streams(objects, page, rules, budget)?;
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    Ok(pdf_gfx::TextPage::extract_with(
        objects, &concat, resources, fonts, opts, budget, sink,
    )?)
}

/// Lists every Image XObject and inline image drawn on `page` (including inside
/// Form XObjects), its `/Contents` read by `rules` as [`content`](fn@content)
/// reads it, in drawing order, without decoding pixel samples or collecting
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
    rules: Rules,
    budget: &mut Budget,
) -> Result<Vec<pdf_gfx::ImageDrawn>, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    images_with(objects, fonts, page, rules, budget, &mut ())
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
    rules: Rules,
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
    interpret_with(objects, fonts, page, rules, opts, budget, sink, |event| {
        if let pdf_gfx::Kind::Image(img) = event.kind {
            // Each image drawn is charged to the call's memory as it's kept,
            // so that forms drawing one many times can't make the list longer
            // than the budget allows.
            if let Err(exhausted) = event.budget.charge_memory(size_of::<pdf_gfx::ImageDrawn>()) {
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

/// Inspects `page` for visible vs. invisible text runs (`3 Tr`, `7 Tr`, and
/// known glyphless fonts), enclosing marked-content tags, and exact 2D image
/// coverage of the page's visible box (`pdf_gfx::detect_invisible_text`),
/// without collecting non-fatal faults.
///
/// # Errors
///
/// [`Error::Content`] if `page`'s `/Contents` fails to join under
/// `budget`'s `stream_bytes`, [`Error::Budget`] if under what's left of its
/// memory, where that's no more, or [`Error::Gfx`] if interpretation fails or
/// exhausts `budget`.
pub fn detect_invisible_text<'o, O>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
    forms: pdf_gfx::Forms,
    budget: &mut Budget,
) -> Result<pdf_gfx::InvisibleTextReport, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    detect_invisible_text_with(objects, fonts, page, rules, forms, budget, &mut ())
}

/// [`detect_invisible_text`](fn@detect_invisible_text), reporting recoverable
/// ISO 32000-2 departures to `sink` ([`pdf_gfx::Fault`]).
///
/// # Errors
///
/// As [`detect_invisible_text`](fn@detect_invisible_text) fails.
pub fn detect_invisible_text_with<'o, O, K>(
    objects: O,
    fonts: &Fonts,
    page: &pages::Page<'o>,
    rules: Rules,
    forms: pdf_gfx::Forms,
    budget: &mut Budget,
    sink: &mut K,
) -> Result<pdf_gfx::InvisibleTextReport, Error>
where
    O: Resolve<'o> + Streams + Copy,
    K: Sink<pdf_gfx::Fault> + ?Sized,
{
    phase!(DEBUG, "detect_invisible_text");
    let concat = streams(objects, page, rules, budget)?;
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    let page_box = geom(objects, page, rules).visible_box();
    Ok(pdf_gfx::detect_invisible_text_with(
        objects, &concat, resources, fonts, page_box, forms, budget, sink,
    )?)
}

/// Decodes any indirect Image XObject stream `image_id` into straight `sRGB`
/// `RGBA8` ([`pdf_images::RgbaImage`], `images` feature), using `page`'s
/// `/Resources` for `/Default*` color spaces and `catalog` for `/OutputIntents`
/// (under [`Rules::Iso`]), without collecting non-fatal faults.
///
/// The output intent's profile is the one a render draws through
/// ([`pdf_color::output_intent`]), charged to `budget`'s memory while the
/// image is decoded with it, and given back then.
///
/// # Errors
///
/// [`Error::Unreadable`] if `page`'s `/Resources` or `catalog`'s
/// `/OutputIntents` don't read for the reader's own reason, past the
/// reading's bounds or a cap, behind a password, or whose bytes the source
/// didn't give (a damaged one is none, and a profile through a filter the
/// reader doesn't take, or past what `budget` allows one stream, gone
/// without, unsaid, as pdf-raster goes without one), or [`Error::Images`] if
/// `image_id` is missing, malformed, past `budget`, which it's decoded
/// within, or fails to decode.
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
    // A profile gone without on the way to the one taken is unsaid: the sink
    // is pdf-images', which has no fault for it.
    let intent = match catalog {
        Some(catalog) => pdf_color::output_intent(&objects, catalog, rules, budget)?,
        None => pdf_color::OutputIntent::default(),
    };
    let profile = intent.profile.as_ref().map(|(_, data)| &data[..]);
    let decoded = decode_with_intent(objects, resources, profile, image_id, rules, budget, sink);
    // The profile is let go with the call.
    budget.release_memory(profile.map_or(0, <[u8]>::len));
    decoded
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
        fn resolve(&self, id: pdf_objects::ObjectId) -> Result<Option<&'b Object>, Unreadable> {
            self.0.resolve(id)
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
    let read = access::dict_of_with(objects, value, None, Rules::Pdfium, &mut ())?;
    Ok(read.map(|(dict, _)| dict))
}
