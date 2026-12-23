//! Zero-I/O page annotation flattening (`plan_flatten`, ISO 32000-2 §12.5.5).

use std::collections::{HashMap, VecDeque};
use std::fmt;

use pdf_content_streams::{Balance, Res, ResBody, ResKind, Reserved};
use pdf_gfx::{Canvas, Matrix};
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Value};

use crate::annot::{Annot, page_annots};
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
}

impl FlattenOpts {
    /// Default flattening options (`Display`, `strict_state: true`,
    /// `include_widgets: true`, `include_redactions: false`).
    pub const DEFAULT: Self = Self {
        target: FlattenTarget::Display,
        strict_state: true,
        include_widgets: true,
        include_redactions: false,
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
}

impl Default for FlattenOpts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The most `q`s written before a page's content to isolate it: pdf-gfx
/// refuses a stream that saves more than [`STATES`](pdf_gfx::STATES) states,
/// so a page's own `q`s are left as much room again.
const OPENING: u64 = 128;

/// The `q`s before a page's content and the `Q`s after it that isolate it, a
/// line each, `content` its count ([`Balance::isolation`]). At most
/// [`OPENING`] `q`s, but every `Q`: counted from the `q`s written they'd fall
/// short where the content saves states after `Q`s that restored nothing,
/// and one too many restores nothing.
pub(crate) fn isolating(content: Balance) -> (Vec<u8>, Vec<u8>) {
    let (open, close) = content.isolation();
    let lines = |line: &[u8], count: u64| line.repeat(usize::try_from(count).unwrap_or(usize::MAX));
    (lines(b"q\n", open.min(OPENING)), lines(b"Q\n", close))
}

/// The overlay that draws each of `draws`, a form under a matrix, in order
/// (`q`, `cm`, `Do`, `Q`), and each form's name in it, clear of `reserved`.
pub(crate) fn overlay(
    draws: &[(ObjectId, Matrix)],
    reserved: &Reserved,
) -> (Vec<u8>, Vec<(Vec<u8>, ObjectId)>) {
    let mut canvas = Canvas::new();
    for &(form, matrix) in draws {
        canvas.draw_xobject(Res::written(form), matrix);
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

/// What `element` of `/Annots` names, read as [`page_annots`] reads it: none
/// where that's no dictionary, else the dictionary's object, none for one
/// that's the element itself.
fn named<'o, R: Resolve<'o>>(
    objects: R,
    element: &'o Object,
    rules: Rules,
) -> Result<Option<Option<ObjectId>>, Error> {
    let mut reader = Reader {
        objects,
        rules,
        budget: &mut Budget::default(),
        sink: &mut (),
    };
    let (entry, _) = reader.element(element, None, Fault::AnnotNotDict)?;
    let entry = entry.filter(|(object, _)| matches!(object.value(), Value::Dict(_)));
    Ok(entry.map(|(_, id)| id))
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
    /// appearance).
    ///
    /// Drawn after an existing page stream, it's isolated from that stream's
    /// graphics state by as many `q`s before the stream and `Q`s after it as
    /// the stream's own leave needed ([`Balance::isolation`]), as
    /// [`Self::combine_with_page`] and [`Self::apply`] write them.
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
    /// The elements of `/Annots` that aren't kept, in order.
    pub(crate) taken: Vec<Taken>,
    /// Each form `overlay_content` draws, and the matrix it's placed by, in
    /// order.
    pub(crate) draws: Vec<(ObjectId, Matrix)>,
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
    /// At most 128 `q`s are written, half what pdf-gfx reads of a stream
    /// ([`STATES`](pdf_gfx::STATES)): what a page sets after more `Q`s than
    /// that restore nothing isn't kept from the overlay.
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
/// read as `rules` reads them ([`page_annots`], [`stream_placement_matrix`]).
///
/// `/Redact` marks are kept on the page, undrawn, unless
/// [`FlattenOpts::include_redactions`] is set: painting a mark over content
/// that is still in the file would only make the page look redacted.
/// Flattening never removes the content under a mark.
///
/// # Errors
///
/// Returns [`Error`] if reading `/Annots` or an appearance Form XObject stream
/// fails.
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
/// [`FlattenOpts::include_redactions`] is set: those are kept whatever it
/// would answer.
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
    let annots = page_annots(objects, page_dict, page_id, rules, budget)?;
    phase!(DEBUG, "plan_flatten", annots = annots.len());
    if annots.is_empty() {
        return Ok(FlattenPlan::default());
    }

    // The array `page_annots` read, read as it was, so each annotation's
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

    let mut draws = Vec::new();
    let mut kept_slots = vec![true; raw_items.map_or(0, <[Object]>::len)];
    let mut removed_ids = Vec::new();
    let mut drawn_count = 0usize;
    let mut removed_count = 0usize;

    // The pop-ups of the redaction marks that are passed over: the ones a
    // mark's `/Popup` names, and the ones whose `/Parent` is a mark.
    let mut mark_ids = Vec::new();
    let mut mark_popups = Vec::new();
    if !opts.include_redactions {
        for annot in &annots {
            if *annot.subtype() == AnnotSubtype::Redact {
                mark_ids.extend(annot.id());
                mark_popups.extend(annot.markup().and_then(|m| m.popup));
            }
        }
    }

    for annot in &annots {
        let is_widget = *annot.subtype() == AnnotSubtype::Widget;
        if is_widget && !opts.include_widgets {
            continue;
        }
        // An unapplied redaction mark stays a mark: drawn onto the page it
        // would hide content that is still in the file.
        let is_redaction = *annot.subtype() == AnnotSubtype::Redact;
        if is_redaction && !opts.include_redactions {
            continue;
        }
        // A kept mark keeps its pop-up, so its `/Popup` still names an
        // annotation of the page.
        if let TypedAnnot::Popup(popup) = annot.typed()
            && (annot.id().is_some_and(|id| mark_popups.contains(&id))
                || popup.parent.is_some_and(|id| mark_ids.contains(&id)))
        {
            continue;
        }
        if !select(annot) {
            continue;
        }

        if let Some(slot) = annot.index()
            && let Some(flag) = kept_slots.get_mut(slot)
        {
            *flag = false;
        }
        removed_count += 1;
        if let Some(id) = annot.id() {
            removed_ids.push(id);
        }

        // `/Popup` UI windows never flatten visually onto page content.
        if *annot.subtype() == AnnotSubtype::Popup {
            continue;
        }
        let visible = match opts.target {
            FlattenTarget::Display => annot.is_visible_on_screen(),
            FlattenTarget::Print => annot.is_printable(),
        };
        if !visible || !annot.has_valid_rect() {
            continue;
        }
        let Some(ap) = annot.appearances() else {
            continue;
        };
        let Some(form_id) = ap.stream(AppearanceMode::Normal, opts.strict_state, false) else {
            continue;
        };
        let Some((_, _, place_mat)) =
            stream_placement_matrix(objects, form_id, annot.rect(), rules)?
        else {
            continue;
        };
        draws.push((form_id, place_mat));
        drawn_count += 1;
    }

    let reserved = Reserved::read(objects, page_resources);
    let (overlay_content, xobject_bindings) = overlay(&draws, &reserved);

    // The slots an annotation was read from, and the first each object is at.
    let mut read_slots = vec![false; kept_slots.len()];
    let mut first_slots = HashMap::new();
    for annot in &annots {
        let Some(slot) = annot.index().filter(|&slot| slot < read_slots.len()) else {
            continue;
        };
        read_slots[slot] = true;
        if let Some(id) = annot.id() {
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
        drawn_count,
        removed_count,
        taken,
        draws,
    })
}
