//! Zero-I/O page annotation flattening (`plan_flatten`, ISO 32000-2 §12.5.5).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use pdf_content_streams::{Balance, Res, ResBody, ResKind, Reserved};
use pdf_gfx::{Canvas, Matrix, STATES};
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Value};

use crate::annot::{Annot, UnreadAnnot, page_annots_each};
use crate::ap::{AppearanceMode, stream_placement_matrix};
use crate::error::Error;
use crate::fault::Fault;
use crate::phases::phase;
use crate::resolve::Reader;
use crate::subtypes::{AnnotSubtype, TypedAnnot};

/// Target medium when flattening annotations onto page content (matching
/// PDFium's `FLAT_NORMALDISPLAY` vs. `FLAT_PRINT`).
///
/// Exhaustive on purpose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FlattenTarget {
    /// Normal on-screen display (`Annot::is_visible_on_screen`).
    #[default]
    Display,
    /// Printed output (`Annot::is_printable`).
    Print,
}

/// Options controlling [`plan_flatten`] and [`plan_flatten_filtered`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FlattenOpts {
    /// Whether to flatten for screen display or print (`Display` by default).
    pub target: FlattenTarget,
    /// When `true` (`true` by default), a stateful `/AP /N` subdictionary
    /// with no `/AS` draws nothing, rather than the only state it has.
    ///
    /// It governs the guess where nothing says the state: under
    /// [`Rules::Iso`]. Under [`Rules::Pdfium`] the state drawn is the one
    /// PDFium shows ([`Appearances::stream`](crate::Appearances::stream)),
    /// whatever this says, so what's flattened is what was seen. PDFium's
    /// own `FPDFPage_Flatten` (as of chromium/8152) draws the first state by
    /// name instead, which can turn a checked box off.
    pub strict_state: bool,
    /// Whether `/Subtype /Widget` form annotations are included (`true` by
    /// default; set `false` to flatten markup/non-form annotations while
    /// keeping interactive form widgets live).
    pub include_widgets: bool,
    /// Whether `/Subtype /Redact` marks are flattened (`false` by default).
    ///
    /// A redaction mark only says what is to be removed (ISO 32000-2
    /// §12.5.6.23): until it is applied, the glyphs, paths and pixels under
    /// it are still in the file. Flattening paints the mark's appearance
    /// over them and takes the mark off the page, which leaves a page that
    /// looks redacted and isn't. So a mark is passed over by default: it is
    /// neither drawn nor removed, it stays in [`FlattenPlan::kept_annots`],
    /// and a `select` closure is never asked about it. Its `/Popup` (the
    /// pop-up it names, or one whose `/Parent` is the mark) is kept with it
    /// in the same way.
    ///
    /// Set `true` only to draw the marks anyway. That is what PDFium's
    /// `FPDFPage_Flatten` does (as of chromium/8152): it draws and removes a
    /// `/Redact` like any other annotation, so the default here departs
    /// from it on purpose. Flattening is never redaction: under either
    /// setting the content beneath a mark is left in the file.
    pub include_redactions: bool,
    /// Whether each appearance is drawn in a marked-content sequence of its
    /// own that says it's an artifact, `/Artifact BMC` to `EMC` (`false` by
    /// default).
    ///
    /// A tagged document tells its real content from its artifacts so (ISO
    /// 32000-2 §14.8.2.2.2), and what's flattened is in no structure element,
    /// so a caller sets this where the document's catalog has a
    /// `/StructTreeRoot`: a page's flattening is given the page, not the
    /// catalog. The structure tree is the caller's to change too: what in it
    /// refers to the annotations taken off ([`FlattenPlan::removed_ids`]) is
    /// left as it is.
    pub artifact: bool,
}

impl FlattenOpts {
    /// Default flattening options (`Display`, `strict_state: true`,
    /// `include_widgets: true`, `include_redactions: false`, `artifact:
    /// false`).
    pub const DEFAULT: Self = Self {
        target: FlattenTarget::Display,
        strict_state: true,
        include_widgets: true,
        include_redactions: false,
        artifact: false,
    };

    /// Creates flattening options for `target`.
    #[must_use]
    pub const fn for_target(target: FlattenTarget) -> Self {
        Self {
            target,
            ..Self::DEFAULT
        }
    }

    /// Sets `strict_state`.
    #[must_use]
    pub const fn with_strict_state(mut self, strict_state: bool) -> Self {
        self.strict_state = strict_state;
        self
    }

    /// Sets `include_widgets`.
    #[must_use]
    pub const fn with_widgets(mut self, include_widgets: bool) -> Self {
        self.include_widgets = include_widgets;
        self
    }

    /// Sets `include_redactions`: `true` draws `/Redact` marks onto the page
    /// and removes them like any other annotation, which hides what they
    /// cover without removing it (see [`Self::include_redactions`]).
    #[must_use]
    pub const fn with_redactions(mut self, include_redactions: bool) -> Self {
        self.include_redactions = include_redactions;
        self
    }

    /// Sets `artifact`: `true` marks each appearance drawn as an artifact, for
    /// a page of a tagged document (see [`Self::artifact`]).
    #[must_use]
    pub const fn with_artifact(mut self, artifact: bool) -> Self {
        self.artifact = artifact;
        self
    }
}

impl Default for FlattenOpts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The `q`s before a page's content and the `Q`s after it that isolate it, a
/// line each, `content` its count ([`Balance::isolation`]), within the
/// states pdf-gfx keeps of a stream ([`STATES`]).
pub(crate) fn isolating(content: Balance) -> (Vec<u8>, Vec<u8>) {
    let isolation = content.isolation(STATES);
    (
        b"q\n".repeat(isolation.saves),
        b"Q\n".repeat(isolation.restores),
    )
}

/// The overlay that draws each of `draws`, a form under a matrix, in order
/// (`q`, `cm`, `Do`, `Q`), each marked as an artifact where `artifact`, and
/// each form's name in it, clear of `reserved`.
pub(crate) fn overlay(
    draws: &[(ObjectId, Matrix)],
    artifact: bool,
    reserved: &Reserved,
) -> (Vec<u8>, Vec<(Vec<u8>, ObjectId)>) {
    let mut canvas = Canvas::new();
    for &(form, matrix) in draws {
        let draw = |canvas: &mut Canvas| canvas.draw_xobject(Res::written(form), matrix);
        match artifact {
            true => canvas.with_tagged("Artifact", draw),
            false => draw(&mut canvas),
        }
    }
    let (content, needs) = canvas.finish(reserved);
    let mut bindings = Vec::with_capacity(needs.0.len());
    for need in needs.0 {
        if need.kind == ResKind::XObject
            && let ResBody::Written(id) = need.res.body()
        {
            bindings.push((need.name, *id));
        }
    }
    (content, bindings)
}

/// An element of `/Annots` a plan takes out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Taken {
    /// Where in `/Annots` it was.
    slot: usize,
    /// The element, as it was written.
    element: Object,
    /// Where it's taken out of `/Annots` as it stands.
    when: When,
}

#[cfg(test)]
impl Taken {
    /// `element`, listed at `slot`, taken out wherever it's listed still.
    pub(crate) const fn always(slot: usize, element: Object) -> Self {
        Self {
            slot,
            element,
            when: When::Always,
        }
    }
}

/// Where an element a plan takes out is taken out of `/Annots` as it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    /// Wherever it's listed: an annotation flattened, or a value that's
    /// neither a dictionary nor a reference.
    Always,
    /// Where it still names no annotation: a reference that named none when
    /// the plan was made, at whose number one may have been written since.
    NamesNone,
    /// Where it's listed as it was, and so is the reference `of` at `first`,
    /// which the plan keeps: a second mention of the one annotation, which
    /// ISO's rules read once.
    Repeats { first: usize, of: ObjectId },
}

/// The dictionary `element` of `/Annots` names, read as
/// [`page_annots`](crate::page_annots) reads it, and its object, none for one
/// that's the element itself; none where that's no dictionary.
fn dict_named<'o, R: Resolve<'o>>(
    objects: R,
    element: &'o Object,
    rules: Rules,
) -> Result<Option<(&'o Dict, Option<ObjectId>)>, Error> {
    let mut reader = Reader {
        objects,
        rules,
        budget: &mut Budget::default(),
        sink: &mut (),
    };
    let (entry, _) = reader.element(element, None, Fault::AnnotNotDict)?;
    Ok(entry.and_then(|(object, id)| match object.value() {
        Value::Dict(dict) => Some((dict, id)),
        _ => None,
    }))
}

/// What `element` of `/Annots` names, as [`dict_named`] reads it: none where
/// that's no dictionary, else the dictionary's object, none for one that's
/// the element itself.
fn named<'o, R: Resolve<'o>>(
    objects: R,
    element: &'o Object,
    rules: Rules,
) -> Result<Option<Option<ObjectId>>, Error> {
    Ok(dict_named(objects, element, rules)?.map(|(_, id)| id))
}

/// Annotations a flattening leaves on the page, with their pop-ups: the ones
/// their `/Popup`s name, and the ones whose `/Parent` is one of them.
#[derive(Default)]
struct WithPopups {
    owners: HashSet<ObjectId>,
    popups: HashSet<ObjectId>,
}

impl WithPopups {
    /// The annotation of object `id`, `dict` its dictionary, where it reads.
    fn add(&mut self, id: Option<ObjectId>, dict: Option<&Dict>) {
        self.owners.extend(id);
        let popup = dict.and_then(|dict| dict.get(b"Popup")?.as_reference());
        self.popups.extend(popup);
    }

    /// Whether `annot` is the pop-up of one of them.
    fn have(&self, annot: &Annot<'_>) -> bool {
        let TypedAnnot::Popup(popup) = annot.typed() else {
            return false;
        };
        annot.id().is_some_and(|id| self.popups.contains(&id))
            || popup.parent.is_some_and(|id| self.owners.contains(&id))
    }
}

/// What a flattening makes of an annotation.
enum Fate {
    /// It's left on the page.
    Stays,
    /// It's taken off the page, and nothing drawn for it.
    Goes,
    /// It's taken off the page, and this form drawn under this matrix.
    Drawn(ObjectId, Matrix),
}

/// What `annot`, to be flattened by `opts`, comes to: what's drawn for it, if
/// anything.
fn drawn<'o, R: Resolve<'o> + Copy>(
    objects: R,
    annot: &Annot<'o>,
    rules: Rules,
    opts: FlattenOpts,
) -> Result<Fate, Error> {
    // `/Popup` UI windows never flatten visually onto page content.
    if *annot.subtype() == AnnotSubtype::Popup {
        return Ok(Fate::Goes);
    }
    let visible = match opts.target {
        FlattenTarget::Display => annot.is_visible_on_screen(),
        FlattenTarget::Print => annot.is_printable(),
    };
    if !visible || !annot.has_valid_rect() {
        return Ok(Fate::Goes);
    }
    let form = (annot.appearances())
        .and_then(|ap| ap.stream(AppearanceMode::Normal, opts.strict_state, false));
    let Some(form) = form else {
        return Ok(Fate::Goes);
    };
    let placed = stream_placement_matrix(objects, form, annot.rect(), rules)?;
    Ok(placed.map_or(Fate::Goes, |(_, _, matrix)| Fate::Drawn(form, matrix)))
}

/// Result of planning annotation flattening for a single page.
///
/// Its `Debug` implementation reports byte lengths and counts rather than raw
/// content bytes or resource names.
#[derive(Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct FlattenPlan {
    /// Content-stream bytes placing every flattened annotation's `/AP /N` Form
    /// XObject in `/Annots` order (`q <matrix> cm /<Name> Do Q` per drawn
    /// appearance, between `/Artifact BMC` and `EMC` with
    /// [`FlattenOpts::artifact`]).
    ///
    /// Drawn after an existing page stream, it's isolated from that stream's
    /// graphics state by as many `q`s before the stream and `Q`s after it as
    /// the stream's own leave needed, as [`Self::combine_with_page`] and
    /// [`Self::apply`] write them ([`Balance::isolation`], given pdf-gfx's
    /// [`STATES`]).
    pub overlay_content: Vec<u8>,
    /// Collision-free `(xobject_name, form_stream_id)` bindings to add to the
    /// page's `/Resources/XObject` dictionary.
    pub xobject_bindings: Vec<(Vec<u8>, ObjectId)>,
    /// `/Annots` array elements kept on the page as the plan read it (empty
    /// when every annotation was selected for flattening).
    ///
    /// It's what the plan says of the page, not what [`Self::apply`] writes:
    /// that takes the others out of `/Annots` as it stands then, so changing
    /// this changes nothing written.
    pub kept_annots: Vec<Object>,
    /// Indirect `ObjectId`s of annotations removed from `/Annots` (useful for
    /// pruning structure-tree `/OBJR` or `/AcroForm/Fields` entries).
    pub removed_ids: Vec<ObjectId>,
    /// Number of annotations whose `/AP /N` stream was drawn into
    /// `overlay_content`.
    pub drawn_count: usize,
    /// Number of `/Annots` slots removed from the page.
    pub removed_count: usize,
    /// The annotations that don't read, or whose appearance doesn't, in
    /// `/Annots` order: each is left on the page, undrawn, in
    /// [`Self::kept_annots`], with its pop-up, and the others are flattened.
    ///
    /// A caller that flattens a page so that nothing interactive is left on
    /// it looks here: the page has these still.
    pub unread: Vec<UnreadAnnot>,
    /// The elements of `/Annots` that aren't kept, in order.
    pub(crate) taken: Vec<Taken>,
    /// Each form `overlay_content` draws, and the matrix it's placed by, in
    /// order.
    pub(crate) draws: Vec<(ObjectId, Matrix)>,
    /// Whether each is marked as an artifact, in an overlay made again too.
    pub(crate) artifact: bool,
}

impl fmt::Debug for FlattenPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlattenPlan")
            .field("overlay_len", &self.overlay_content.len())
            .field("xobject_bindings", &self.xobject_bindings.len())
            .field("kept_annots", &self.kept_annots.len())
            .field("removed_ids", &self.removed_ids)
            .field("drawn_count", &self.drawn_count)
            .field("removed_count", &self.removed_count)
            .field("unread", &self.unread.len())
            .finish_non_exhaustive()
    }
}

impl FlattenPlan {
    /// Returns `true` if any annotation was drawn or removed from `/Annots`.
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.drawn_count > 0 || self.removed_count > 0
    }

    /// Combines `existing_page_content` with `self.overlay_content`, isolating
    /// `existing_page_content` between as many `q`s and `Q`s as its own leave
    /// needed, `balance` their count (pdf-content-streams'
    /// [`balance`](fn@pdf_content_streams::balance)), so neither a CTM or
    /// color it leaves set, a `q` it leaves open, nor a `Q` that restores a
    /// state it didn't save can distort flattened annotations. Content that
    /// balances, [`Balance::default`], is wrapped in one of each.
    ///
    /// At most half as many `q`s are written as the content's own leave of
    /// the [`STATES`] pdf-gfx reads of a stream, 128 where it saves none, and
    /// one at least, so a page pdf-gfx reads is read still: what a page sets
    /// after more `Q`s than that restore nothing isn't kept from the overlay.
    #[must_use]
    pub fn combine_with_page(&self, existing_page_content: &[u8], balance: Balance) -> Vec<u8> {
        if self.overlay_content.is_empty() {
            return existing_page_content.to_vec();
        }
        if existing_page_content.is_empty() {
            return self.overlay_content.clone();
        }
        let (mut out, close) = isolating(balance);
        out.reserve(existing_page_content.len() + 1 + close.len() + self.overlay_content.len());
        out.extend_from_slice(existing_page_content);
        if !existing_page_content.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend_from_slice(&close);
        out.extend_from_slice(&self.overlay_content);
        out
    }

    /// `listed`, a page's `/Annots` as it stands, less what the plan takes
    /// out: each element where it was if it's there still, else the first
    /// like it, a reference by its number and any other by its value, which
    /// for one read from a file is where it was read too.
    pub(crate) fn remaining<'o, R: Resolve<'o> + Copy>(
        &self,
        objects: R,
        listed: &'o [Object],
        rules: Rules,
    ) -> Result<Vec<Object>, Error> {
        let lists = |slot: usize, element: &Object| {
            listed.get(slot).is_some_and(|there| {
                match (there.as_reference(), element.as_reference()) {
                    (Some(there), Some(id)) => there == id,
                    _ => there == element,
                }
            })
        };
        let mut stays = vec![true; listed.len()];
        let mut moved = Vec::new();
        for taken in &self.taken {
            if !lists(taken.slot, &taken.element) {
                moved.push(taken);
                continue;
            }
            stays[taken.slot] = match taken.when {
                When::Always => false,
                When::NamesNone => named(objects, &listed[taken.slot], rules)?.is_some(),
                When::Repeats { first, of } => {
                    listed.get(first).and_then(Object::as_reference) != Some(of)
                }
            };
        }
        if !moved.is_empty() {
            // Where each reference not taken yet is, and each other element.
            let mut references: HashMap<ObjectId, VecDeque<usize>> = HashMap::new();
            let mut others = Vec::new();
            for (slot, element) in listed.iter().enumerate().filter(|&(slot, _)| stays[slot]) {
                match element.as_reference() {
                    Some(id) => references.entry(id).or_default().push_back(slot),
                    None => others.push(slot),
                }
            }
            // What's moved is most often moved alike, so each is looked for
            // from where the last was found.
            let mut from = 0;
            for taken in moved {
                let slot = match (taken.element.as_reference(), taken.when) {
                    (_, When::Repeats { .. }) => None,
                    (Some(id), _) => references.get_mut(&id).and_then(VecDeque::pop_front),
                    (None, _) => {
                        let mut places = (from..others.len()).chain(0..from);
                        let place = places.find(|&place| {
                            stays[others[place]] && listed[others[place]] == taken.element
                        });
                        place.map(|place| {
                            from = place + 1;
                            others[place]
                        })
                    }
                };
                let Some(slot) = slot else {
                    continue;
                };
                stays[slot] = taken.when == When::NamesNone
                    && named(objects, &listed[slot], rules)?.is_some();
            }
        }
        let remaining = listed.iter().zip(stays).filter(|(_, stays)| *stays);
        Ok(remaining.map(|(element, _)| element.clone()).collect())
    }
}

/// Plans flattening of all eligible annotations on `page_dict` according to
/// `opts`, the page's `/Annots` and each appearance's `/BBox` and `/Matrix`
/// read as `rules` reads them ([`page_annots_each`], [`stream_placement_matrix`]).
///
/// `/Redact` marks are kept on the page, undrawn, unless
/// [`FlattenOpts::include_redactions`] is set: painting a mark over content
/// that is still in the file would only make the page look redacted.
/// Flattening never removes the content under a mark.
///
/// An annotation that doesn't read, or whose appearance doesn't, is kept on
/// the page with its pop-up, and listed in [`FlattenPlan::unread`]: the rest
/// of the page is flattened without it.
///
/// # Errors
///
/// What's no annotation's own, as [`page_annots_each`] has it: an object that
/// doesn't read for a password or the byte source, or a page's `/Annots` that
/// doesn't read ([`Error::Unreadable`]), or `budget` run out
/// ([`Error::Budget`]).
pub fn plan_flatten<'o, R: Resolve<'o> + Copy>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    page_resources: Option<&'o Object>,
    rules: Rules,
    opts: FlattenOpts,
    budget: &mut Budget,
) -> Result<FlattenPlan, Error> {
    plan_flatten_filtered(
        objects,
        page_dict,
        page_id,
        page_resources,
        rules,
        opts,
        |_| true,
        budget,
    )
}

/// Like [`plan_flatten`], flattening only annotations for which `select`
/// returns `true` (keeping unselected annotations in `FlattenPlan::kept_annots`).
///
/// `select` is not asked about a widget that [`FlattenOpts::include_widgets`]
/// leaves out, nor about a `/Redact` mark or its pop-up unless
/// [`FlattenOpts::include_redactions`] is set, nor about an annotation that
/// doesn't read or its pop-up: those are kept whatever it would answer. So are
/// one whose appearance doesn't read, and its pop-up, which it may have been
/// asked about by then.
///
/// # Errors
///
/// Same error conditions as [`plan_flatten`].
#[expect(clippy::too_many_arguments)]
pub fn plan_flatten_filtered<'o, R, F>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    page_resources: Option<&'o Object>,
    rules: Rules,
    opts: FlattenOpts,
    mut select: F,
    budget: &mut Budget,
) -> Result<FlattenPlan, Error>
where
    R: Resolve<'o> + Copy,
    F: FnMut(&Annot<'o>) -> bool,
{
    let read = page_annots_each(objects, page_dict, page_id, rules, budget, &mut ())?;
    phase!(DEBUG, "plan_flatten", annots = read.len());
    if read.is_empty() {
        return Ok(FlattenPlan::default());
    }
    let mut annots = Vec::with_capacity(read.len());
    let mut unread = Vec::new();
    for read in read {
        match read {
            Ok(annot) => annots.push(annot),
            Err(one) => unread.push(one),
        }
    }

    // The array `page_annots_each` read, read as it was, so each annotation's
    // index is a slot of it.
    let mut reader = Reader {
        objects,
        rules,
        budget: &mut *budget,
        sink: &mut (),
    };
    let raw_items: Option<&[Object]> = reader
        .array_as(page_dict, page_id, "Annots", Fault::AnnotsNotArray)?
        .map(|(items, ..)| items);

    // What's left on the page whatever `select` would answer, and its
    // pop-ups, so its `/Popup` still names an annotation of the page: the
    // annotations that don't read, and the redaction marks passed over.
    let mut kept = WithPopups::default();
    for one in &unread {
        let element = raw_items.and_then(|items| items.get(one.index));
        let dict = element.and_then(|element| dict_named(objects, element, rules).ok()?);
        kept.add(one.id, dict.map(|(dict, _)| dict));
    }
    if !opts.include_redactions {
        for annot in &annots {
            if *annot.subtype() == AnnotSubtype::Redact {
                kept.add(annot.id(), Some(annot.dict()));
            }
        }
    }

    let mut fates = Vec::with_capacity(annots.len());
    for annot in &annots {
        let passed_over = match annot.subtype() {
            AnnotSubtype::Widget => !opts.include_widgets,
            // An unapplied redaction mark stays a mark: drawn onto the page it
            // would hide content that is still in the file.
            AnnotSubtype::Redact => !opts.include_redactions,
            _ => kept.have(annot),
        };
        if passed_over || !select(annot) {
            fates.push(Fate::Stays);
            continue;
        }
        fates.push(match drawn(objects, annot, rules, opts) {
            Err(error) if error.is_one_annotation_s() => {
                kept.add(annot.id(), Some(annot.dict()));
                unread.push(UnreadAnnot {
                    index: annot.index().unwrap_or_default(),
                    id: annot.id(),
                    error,
                });
                Fate::Stays
            }
            fate => fate?,
        });
    }
    unread.sort_by_key(|one| one.index);

    let mut draws = Vec::new();
    let mut kept_slots = vec![true; raw_items.map_or(0, <[Object]>::len)];
    let mut removed_ids = Vec::new();
    let mut removed_count = 0usize;
    for (annot, fate) in annots.iter().zip(fates) {
        // A pop-up is decided before what it's of, where it's listed first.
        if matches!(fate, Fate::Stays) || kept.have(annot) {
            continue;
        }
        if let Some(slot) = annot.index()
            && let Some(flag) = kept_slots.get_mut(slot)
        {
            *flag = false;
        }
        removed_count += 1;
        removed_ids.extend(annot.id());
        if let Fate::Drawn(form, matrix) = fate {
            draws.push((form, matrix));
        }
    }

    let reserved = Reserved::read(objects, page_resources);
    let (overlay_content, xobject_bindings) = overlay(&draws, opts.artifact, &reserved);

    // The slots an annotation is at, one that didn't read among them, and the
    // first each object is at.
    let mut read_slots = vec![false; kept_slots.len()];
    let mut first_slots = HashMap::new();
    let read = annots.iter().map(|annot| (annot.index(), annot.id()));
    for (slot, id) in read.chain(unread.iter().map(|one| (Some(one.index), one.id))) {
        let Some(slot) = slot.filter(|&slot| slot < read_slots.len()) else {
            continue;
        };
        read_slots[slot] = true;
        if let Some(id) = id {
            first_slots.entry(id).or_insert(slot);
        }
    }
    let mut kept_annots = Vec::new();
    let mut taken = Vec::new();
    for (slot, item) in raw_items.unwrap_or_default().iter().enumerate() {
        if kept_slots[slot] && read_slots[slot] {
            kept_annots.push(item.clone());
            continue;
        }
        // Dangling and non-dictionary entries are dropped alongside
        // flattened slots, as is an annotation listed again, which ISO's
        // rules read once.
        let mut when = When::Always;
        if kept_slots[slot] && item.as_reference().is_some() {
            when = match named(objects, item, rules)? {
                None => When::NamesNone,
                Some(id) => {
                    let first = id.and_then(|id| first_slots.get(&id).copied());
                    let kept = first.filter(|&first| kept_slots[first]);
                    match kept.and_then(|first| Some((first, raw_items?[first].as_reference()?))) {
                        Some((first, of)) => When::Repeats { first, of },
                        None => When::Always,
                    }
                }
            };
        }
        taken.push(Taken {
            slot,
            element: item.clone(),
            when,
        });
    }

    Ok(FlattenPlan {
        overlay_content,
        xobject_bindings,
        kept_annots,
        removed_ids,
        drawn_count: draws.len(),
        removed_count,
        unread,
        taken,
        draws,
        artifact: opts.artifact,
    })
}
