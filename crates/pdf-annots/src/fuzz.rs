//! In-process fuzzing entrypoints exercised by unit tests and `fuzz/fuzz_targets/annots.rs`.
//!
//! Verifies on arbitrary byte inputs:
//! 1. Zero panics across `page_annots`, `page_annots_with`, `page_tabs`,
//!    `DestTable::read`, `resolve_threads`, and `stream_placement_matrix`.
//! 2. Sink invariance: `&mut ()` and `Vec` fault sinks produce identical
//!    `Result<Vec<Annot>, Error>` under both `Rules::Iso` and `Rules::Pdfium`.
//! 3. `Debug` formatting never panics on any parsed `Annot`, `DestTable`,
//!    `AnnotThread`, or `Fault`.
//! 4. A `/Redact` mark synthesized from what was read (its quadrilaterals and
//!    overlay text) never panics, and its mark is `synth_annot`'s.
//! 5. Flattening with redaction marks drawn never keeps back what was drawn
//!    or removed without them: it draws and removes at least as many
//!    annotations, and keeps no more.
//! 6. `Border::read` of an annotation's dictionary gives the border
//!    `Annot::from_dict` read, with a sink and without, and tells what
//!    `Annot::from_dict_with` tells while it reads the border.
//! 7. The `AnnotMut` setters of `/MK`, `/AP /D`, and state dictionaries,
//!    each on a copy of an annotation's dictionary, write what they're given
//!    and keep what they say they keep, as `Appearances::read` and
//!    `Annot::from_dict` read the copy back: a slot holds the states given,
//!    in their order, or the one state set beside the others; the other slots
//!    and `/AS` are as they were; an `/AP` that isn't a direct dictionary is
//!    left as it is for `/R` and `/D`; a widget's `/MK` reads back as set,
//!    and a direct `/MK`'s other entries are kept. With no `/AS`, a slot's
//!    state is the same with `strict_state` and without by PDFium's rules,
//!    and none with it by ISO's.
//! 8. A widget's, a free text annotation's, or a redaction's own `/DA`, a
//!    string, is parsed once as the annotation is read: what's kept is what
//!    `pdf_gfx::DefaultAppearance::parse_with` gives of it, and what's told
//!    of it is what that tells, in its order, in the annotation's object
//!    (`Fault::DefaultAppearance`), or that same parse cut short by the
//!    read's budget; nothing of a `/DA` is told of any other annotation.
//! 9. Under `text-layout`, a `/FreeText`'s text and a `/Redact`'s overlay
//!    text drawn in a font given (the `*_with_font` synthesizers and
//!    builders) never panic; in Helvetica they give what the defaults give
//!    wherever the font can draw the text, a builder builds exactly where its
//!    synthesizer succeeds, keeping the font for the form's default resources
//!    (`BuiltAnnot::da_font`) where the defaults keep none, and in a font that
//!    can't draw the text the error leaves nothing built.
//! 10. An appearance is placed by its form's frame: what
//!     `stream_placement_matrix` gives is the box and matrix
//!     `pdf_gfx::FormHeader::read_frame` reads of the stream by the same
//!     rules, and `placement_matrix` of them, finite and of a box with a
//!     width and a height; none where the frame has no box or that gives
//!     none; and an error only where the frame's read is one.
//! 11. Each flattening plan, and each redaction built from what was read,
//!     written into an overlay of the file on the page (`FlattenPlan::apply`,
//!     `BuiltAnnot::apply`) is written as it says: the page's `/Annots` are
//!     the annotations the plan keeps, one added since after them, or none,
//!     or end with the one built; each form is bound in the page's
//!     `/Resources /XObject`, no name there bound otherwise than it was, and
//!     the overlay is the plan's where each has its name; the overlay is
//!     drawn after the content, in the `q`s and `Q`s its count gives, which
//!     leave the content's own room in `STATES`, or alone, in streams of its
//!     own; the built annotation's appearances are streams of their own; and
//!     nothing is put but the page and objects at numbers the file holds none
//!     at. A plan that changes nothing writes nothing, and an apply that fails
//!     changes nothing.
//! 12. With an object of the input that doesn't read, `page_annots_each` gives
//!     what `page_annots` gives where that reads, and where it fails for one
//!     annotation's reason, that annotation in its place with the same error,
//!     whether its sink wants faults or not; and a flattening keeps each it says
//!     didn't read, and is written as any other is.

use std::collections::{BTreeMap, HashMap};

use pdf_content_streams::Balance;
use pdf_gfx::{FormHeader, Rect, STATES};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::parse::Parser;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{Copied, ObjectStore, Overlay, Stored, copied};
use pdf_objects::{
    Dict, Object, ObjectId, Resolve, Str, Stream, Unreadable, Value, Why, access, dict,
};
use pdf_semantics::dest::DestTable;
use pdf_semantics::pages;

use crate::annot::{Annot, page_annots, page_annots_each, page_annots_with, page_tabs};
use crate::ap::{
    AppearanceEntry, AppearanceMode, Appearances, placement_matrix, stream_placement_matrix,
};
use crate::build::{AnnotMut, BuiltAnnot};
use crate::flatten::{FlattenOpts, FlattenPlan, FlattenTarget, plan_flatten};
use crate::replies::resolve_threads;
use crate::style::{AnnotColor, AppearanceChars, Border, DefaultAppearance};
use crate::subtypes::TypedAnnot;
use crate::synth::{RedactMark, synth_annot, synth_redact};
#[cfg(feature = "text-layout")]
use crate::{
    style::PaintStyle,
    synth::{synth_free_text, synth_free_text_with_font, synth_redact_with_font},
};

/// Built-in seed inputs exercising links, destinations, action chains, text
/// markup, geometric annotations, ink, redaction, replies/review states,
/// appearance dictionaries, widgets' appearance characteristics and state
/// dictionaries, direct and by reference, and pages flattened whose
/// resources, content and annotations are given by reference or inherited.
pub const SEEDS: &[&[u8]] = &[
    b"",
    b"<< /Annots [1 0 R 2 0 R] /Tabs /S >>\xff<< /Type /Catalog /Pages 3 0 R /Names << /Dests << /Names [(sec1) [4 0 R /XYZ 0 700 null]] >> >> >>\xff<< /Subtype /Link /Rect [10 20 100 40] /Dest (sec1) /Border [0 0 1] /F 4 >>\xff<< /Subtype /Highlight /Rect [10 50 120 70] /QuadPoints [10 70 120 70 10 50 120 50] /C [1 1 0] /T (Alice) /Contents (Check this) >>\xff<< /Type /Pages /Kids [4 0 R] /Count 1 >>\xff<< /Type /Page /Parent 3 0 R /MediaBox [0 0 612 792] >>",
    b"<< /Annots [1 0 R 2 0 R 3 0 R] >>\xff<< /Type /Catalog /Pages 4 0 R >>\xff<< /Subtype /Text /Rect [20 20 40 40] /Name /Comment /T (Bob) /M (D:20261115120000Z) >>\xff<< /Subtype /Text /Rect [20 20 40 40] /IRT 1 0 R /StateModel (Review) /State (Accepted) >>\xff<< /Subtype /FreeText /Rect [50 50 200 100] /DA (/Helv 12 Tf 0 0 1 rg) /Q 1 /CL [50 50 30 30] /LE /OpenArrow >>\xff<< /Type /Pages /Kids [5 0 R] /Count 1 >>\xff<< /Type /Page /Parent 4 0 R /MediaBox [0 0 200 200] >>",
    b"<< /Annots [1 0 R 2 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /Ink /Rect [0 0 100 100] /InkList [[10 10 20 30 40 25]] /BS << /W 2 /S /D /D [4 2] >> >>\xff<< /Subtype /Redact /Rect [10 10 80 30] /IC [0 0 0] /OverlayText (REDACTED) /DA (/Helv 10 Tf 1 g) /AP << /N 3 0 R >> >>\xff<< /Subtype /Form /BBox [0 0 70 20] >>\nstream\n0 g 0 0 70 20 re f",
    b"<< /Annots [1 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /Redact /Rect [100 500 300 540] /C [0 0 1] /IC [0.5] /QuadPoints [100 540 200 540 100 520 200 520 210 502 290 506 285 526 205 521] /OverlayText (b\\(5\\)) /Repeat true /DA (/Helv 6 Tf 1 g) /Q 1 >>",
    b"<< /Annots [1 0 R 2 0 R 3 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /Redact /Rect [10 10 80 30] /Popup 2 0 R /OverlayText (\\251 x) /Repeat true /RO 4 0 R /AP << /N 4 0 R >> >>\xff<< /Subtype /Popup /Rect [90 10 190 60] /Parent 1 0 R /Open true >>\xff<< /Subtype /FreeText /Rect [50 50 200 100] /DA (/Helv 0 Tf 0 g) /Contents (Caf\\351 \\(1\\)) /Q 2 >>\xff<< /Subtype /Form /BBox [0 0 70 20] >>\nstream\n0 g 0 0 70 20 re f",
    b"<< /Annots [1 0 R 2 0 R 3 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /Widget /Rect [10 10 30 30] /FT /Btn /MK << /R 90 /BC [1 0 0] /BG [0.9] /CA (4) /AC (8) /I 4 0 R /IF << /SW /A >> >> /AS /Yes /AP << /N << /Yes 4 0 R /Off 5 0 R >> /D << /Yes 4 0 R >> >> /BS << /W 2 /S /B >> >>\xff<< /Subtype /Widget /Rect [40 10 60 30] /MK 6 0 R /AP 7 0 R /AS /Off /Border [0 0 1 [2 1]] >>\xff<< /Subtype /Widget /Rect [70 10 90 30] /AP << /N 4 0 R /D 5 0 R >> /BE << /S /C /I 1 >> >>\xff<< /Subtype /Form /BBox [0 0 20 20] >>\nstream\n0 g 0 0 20 20 re f\xff<< /Subtype /Form /BBox [0 0 20 20] >>\nstream\n1 g 0 0 20 20 re f\xff<< /CA (l) /I 4 0 R >>\xff<< /N << /On 4 0 R /Off 5 0 R >> /R 4 0 R >>",
    // Two appearances whose headers a reader might take otherwise: a box by
    // reference and a matrix of seven with a name in it; a box upside down
    // with a corner by a reference to a reference, and a matrix with a number
    // by reference.
    b"<< /Annots [1 0 R 2 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /Stamp /Rect [10 10 90 50] /AP << /N 3 0 R >> >>\xff<< /Subtype /Square /Rect [10 60 90 100] /AP << /N 4 0 R >> >>\xff<< /Subtype /Form /BBox 5 0 R /Matrix [0 1 -1 0 /X 6 0 R 9] >>\nstream\n0 0 20 10 re f\xff<< /Subtype /Form /BBox [20 10 0 6 0 R] /Matrix [1 0 7 0 R 1 0 0] >>\nstream\n0 0 20 10 re f\xff[0 0 20 10]\xff7 0 R\xff2",
    // A page flattened whose resources are by reference, its /XObject by
    // reference again, and whose content is an array of two streams; its
    // parent has resources of its own, which the page's own hide.
    b"<< /Annots [1 0 R 2 0 R] /Resources 4 0 R /Contents [5 0 R 6 0 R] /Parent 7 0 R >>\xff<< /Type /Catalog /Pages 7 0 R >>\xff<< /Subtype /Square /Rect [10 10 50 50] /F 4 /AP << /N 3 0 R >> >>\xff<< /Subtype /Widget /Rect [60 10 90 30] /F 4 /AP << /N 3 0 R >> >>\xff<< /Subtype /Form /BBox [0 0 40 40] >>\nstream\n0 g 0 0 40 40 re f\xff<< /XObject 8 0 R /Font << /F1 9 0 R >> >>\xff<< >>\nstream\n0.5 g 0 0 10 10 re f\xff<< >>\nstream\n1 g\xff<< /Type /Pages /Kids [] /Count 1 /Resources << /XObject << /Fm9 3 0 R >> >> >>\xff<< /Fm0 3 0 R >>",
    // A page flattened whose /Annots are by reference, whose content is one
    // stream by reference, and whose resources it inherits from its parent,
    // by reference; one annotation is kept.
    b"<< /Annots 6 0 R /Parent 4 0 R /Contents 5 0 R >>\xff<< /Type /Catalog >>\xff<< /Subtype /Stamp /Rect [10 10 90 50] /F 4 /AP << /N 2 0 R >> >>\xff<< /Subtype /Form /BBox [0 0 80 40] >>\nstream\n0 0 1 rg 0 0 80 40 re f\xff<< /Subtype /Link /Rect [0 0 20 20] /Border [0 0 0] >>\xff<< /Type /Pages /Resources 7 0 R >>\xff<< >>\nstream\n0 g\xff[1 0 R 3 0 R]\xff<< /XObject << /Fm0 2 0 R >> >>",
    // Replies by name, by a copy written in place, and in a loop of names; an
    // author and a state on a link and on a square.
    b"<< /Annots [1 0 R 2 0 R << /Subtype /Line /Rect [0 0 9 9] /L [0 0 9 9] /NM (c) /IRT (b) >> 3 0 R 4 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /Square /Rect [0 0 9 9] /NM (a) /T (Ada) /StateModel (Marked) /State (Marked) >>\xff<< /Subtype /Text /Rect [0 0 9 9] /NM (b) /IRT << /Subtype /Square /NM (a) >> /State (Accepted) >>\xff<< /Subtype /Ink /Rect [0 0 9 9] /InkList [[0 0 9 9]] /NM (d) /IRT (d) >>\xff<< /Subtype /Link /Rect [0 0 9 9] /T (Ada) /State (None) >>",
    // Two attachments: a file specification by reference, its file's stream
    // with parameters, and a name alone.
    b"<< /Annots [1 0 R 2 0 R] >>\xff<< /Type /Catalog >>\xff<< /Subtype /FileAttachment /Rect [0 0 20 20] /Name /Tag /FS 3 0 R >>\xff<< /Subtype /FileAttachment /Rect [30 0 50 20] /FS (a.txt) >>\xff<< /Type /Filespec /UF (a.txt) /F (A.TXT) /Desc (Notes) /AFRelationship /Odd /EF << /UF 4 0 R >> >>\xff<< /Subtype /text#2Fplain /Params << /Size 4 /ModDate (then) /CheckSum (0123456789abcdef) >> >>\nstream\ndata",
];

/// Runs annotation, destination, action, and reply-thread checks over an
/// arbitrary byte slice split on `0xFF`.
pub fn check(data: &[u8]) {
    let mut parts = data.split(|&b| b == 0xFF);
    let page_bytes = parts.next().unwrap_or_default();
    let cat_bytes = parts.next().unwrap_or_default();

    let mut parse_limits = pdf_objects::parse::Limits::DEFAULT;
    parse_limits.nesting = 16;
    parse_limits.values = 512;

    let page_dict = Parser::at(page_bytes, 0)
        .rules(Rules::Pdfium)
        .limits(parse_limits)
        .value(&mut ())
        .ok()
        .and_then(|o| match o.into_value() {
            Value::Dict(d) => Some(d),
            _ => None,
        })
        .unwrap_or_default();

    let cat_dict = Parser::at(cat_bytes, 0)
        .rules(Rules::Pdfium)
        .limits(parse_limits)
        .value(&mut ())
        .ok()
        .and_then(|o| match o.into_value() {
            Value::Dict(d) => Some(d),
            _ => None,
        });

    let mut map: BTreeMap<ObjectId, Object> = BTreeMap::new();
    for (idx, chunk) in parts.take(24).enumerate() {
        let id = ObjectId::new((idx + 1) as u32, 0);
        if let Some((dict_part, raw_stream)) = split_once_bytes(chunk, b"\nstream\n") {
            if let Ok(obj) = Parser::at(dict_part, 0)
                .rules(Rules::Pdfium)
                .limits(parse_limits)
                .value(&mut ())
                && let Value::Dict(d) = obj.into_value()
            {
                map.insert(id, Object::from(Stream::new(d, raw_stream.to_vec())));
            }
        } else if let Ok(obj) = Parser::at(chunk, 0)
            .rules(Rules::Pdfium)
            .limits(parse_limits)
            .value(&mut ())
        {
            map.insert(id, obj);
        }
    }

    let bounds = Bounds::DEFAULT.with_work(1 << 12).with_memory(1 << 20);

    let _ = DefaultAppearance::parse(page_bytes, &mut bounds.budget()).map(|da| da.to_bytes());

    for rules in [Rules::Iso, Rules::Pdfium] {
        let plain = page_annots(&map, &page_dict, None, rules, &mut bounds.budget());
        let mut faults = Vec::new();
        let with_sink = page_annots_with(
            &map,
            &page_dict,
            None,
            rules,
            &mut bounds.budget(),
            &mut faults,
        );
        assert_eq!(plain, with_sink);
        for (_, fault) in &faults {
            let _ = format!("{fault:?}");
            let _ = format!("{fault}");
        }
        let _ = page_tabs(&map, &page_dict, None, rules, &mut ());
        for (gone, why) in map.keys().zip([Why::Capped, Why::Locked, Why::Capped]) {
            read_without(&map, *gone, why, &page_dict, rules);
        }

        if let Ok(annots) = plain {
            for a in &annots {
                let _ = format!("{a:?}");
                if let Some(ap) = a.appearances()
                    && let Some(sid) = ap.stream(AppearanceMode::Normal, false, false)
                {
                    placed_by_its_header(&map, sid, a.rect(), rules);
                }
                let syn = synth_annot(a);
                if let Some(syn) = &syn {
                    let _ = format!("{syn:?}");
                }
                // A redaction mark as it was read, its quadrilaterals and
                // its overlay text among what's drawn: the mark's own
                // appearance is the one `synth_annot` gives.
                if let TypedAnnot::Redact(rd) = a.typed() {
                    let mark = RedactMark {
                        quads: &rd.quad_points,
                        stroke_color: a.color(),
                        interior_color: rd.interior_color,
                        overlay_text: rd.overlay_text.as_deref(),
                        repeat: rd.repeat,
                        da: rd.da.as_ref(),
                        quadding: rd.quadding,
                    };
                    let _ = format!("{mark:?}");
                    let both = synth_redact(a.rect(), &mark);
                    if a.has_valid_rect() {
                        assert_eq!(both.as_ref().map(|(ap, _)| ap), syn.as_ref());
                    }
                    if let Some((_, overlay)) = &both {
                        let _ = format!("{overlay:?}");
                    }
                    assert_eq!(mark.bounds().is_none(), {
                        let finite = |q: &crate::QuadPoints| q.0.iter().all(|v| v.is_finite());
                        !rd.quad_points.iter().any(finite)
                    });
                    if let Some(built) = BuiltAnnot::redact_quads(&mark) {
                        let _ = format!("{built:?}");
                        let (store, page) = with_page(&map, &page_dict);
                        built_as_written(store, page, built);
                    }
                    #[cfg(feature = "text-layout")]
                    redact_in_fonts(a.rect(), &mark, both.as_ref());
                }
                #[cfg(feature = "text-layout")]
                if let TypedAnnot::FreeText(ft) = a.typed() {
                    free_text_in_fonts(
                        a.rect(),
                        a.contents().unwrap_or(""),
                        ft.da.as_ref(),
                        ft.quadding,
                    );
                }
                border_read_alone(&map, a, rules, bounds);
                da_told_once(&map, a, rules, bounds);
                setters_read_back(&map, a, rules, bounds);
            }
            for target in [FlattenTarget::Display, FlattenTarget::Print] {
                if let Ok(plan) = plan_flatten(
                    &map,
                    &page_dict,
                    None,
                    page_dict.get(b"Resources"),
                    rules,
                    FlattenOpts::for_target(target),
                    &mut bounds.budget(),
                ) {
                    let _ = format!("{plan:?}");
                    for (content, added) in counts().into_iter().zip([false, true, false, true]) {
                        let (store, page) = with_page(&map, &page_dict);
                        flattened_as_planned(store, page, &plan, rules, content, added);
                    }
                    // Marked as artifacts, the same plan with each appearance
                    // drawn in a sequence of its own, written as it says.
                    let artifacts = plan_flatten(
                        &map,
                        &page_dict,
                        None,
                        page_dict.get(b"Resources"),
                        rules,
                        FlattenOpts::for_target(target).with_artifact(true),
                        &mut bounds.budget(),
                    )
                    .expect("planned without it");
                    assert_eq!(
                        artifacts.overlay_content.len(),
                        plan.overlay_content.len()
                            + plan.drawn_count * b"/Artifact BMC\nEMC\n".len()
                    );
                    assert_eq!(artifacts.xobject_bindings, plan.xobject_bindings);
                    assert_eq!(artifacts.kept_annots, plan.kept_annots);
                    let (store, page) = with_page(&map, &page_dict);
                    let content = Balance::default();
                    flattened_as_planned(store, page, &artifacts, rules, content, false);
                    // With redaction marks flattened too (a mark's own
                    // appearance may fail to read), nothing that was drawn
                    // or removed without them is kept back.
                    if let Ok(with_marks) = plan_flatten(
                        &map,
                        &page_dict,
                        None,
                        page_dict.get(b"Resources"),
                        rules,
                        FlattenOpts::for_target(target).with_redactions(true),
                        &mut bounds.budget(),
                    ) {
                        assert!(with_marks.drawn_count >= plan.drawn_count);
                        assert!(with_marks.removed_count >= plan.removed_count);
                        assert!(with_marks.kept_annots.len() <= plan.kept_annots.len());
                    }
                }
            }
            let mut rfaults = Vec::new();
            let threads = resolve_threads(&annots, &mut rfaults);
            for t in &threads {
                let _ = format!("{t:?}");
            }

            if let Some(cat) = cat_dict.as_ref()
                && let Ok(table) = pages::pages(&map, cat, rules, &mut ())
                && let Ok(dests) =
                    DestTable::read(&map, Some(cat), &table, rules, &mut tree_budget(), &mut ())
            {
                let _ = format!("{dests:?}");
                for a in &annots {
                    if let TypedAnnot::Link(lnk) = a.typed()
                        && let Some(d) = lnk.effective_dest()
                    {
                        let _ = dests.resolve(d, rules, &mut ());
                    }
                }
            }
        }
    }
}

/// A resolver of a map's objects but one, which doesn't read.
struct Without<'m> {
    map: &'m BTreeMap<ObjectId, Object>,
    gone: ObjectId,
    why: Why,
}

impl<'m> Resolve<'m> for &Without<'m> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
        if id == self.gone {
            return Err(Unreadable::new(id, self.why, "it doesn't read"));
        }
        Ok(self.map.get(&id))
    }
}

/// `page` read and flattened where object `gone` of `map` doesn't read for
/// `why`: the annotations [`page_annots_each`] gives are [`page_annots`]' where
/// that reads them all, and where it fails, that's the first that didn't read,
/// or the call's own failure; a flattening keeps each it says didn't read; and
/// what's planned is written as it says.
fn read_without(
    map: &BTreeMap<ObjectId, Object>,
    gone: ObjectId,
    why: Why,
    page: &Dict,
    rules: Rules,
) {
    // Work enough that an annotation that doesn't read doesn't end the call.
    let bounds = Bounds::DEFAULT.with_work(1 << 17).with_memory(1 << 20);
    let objects = Without { map, gone, why };
    let mut told = Vec::new();
    let each = page_annots_each(&objects, page, None, rules, &mut bounds.budget(), &mut told);
    let quiet = page_annots_each(&objects, page, None, rules, &mut bounds.budget(), &mut ());
    assert_eq!(each, quiet);
    let whole = page_annots(&objects, page, None, rules, &mut bounds.budget());
    match (each, whole) {
        (Ok(each), whole) => {
            let mut last = None;
            for read in &each {
                let index = match read {
                    Ok(annot) => annot.index(),
                    Err(one) => {
                        assert_ne!(why, Why::Locked, "a password's failure is the call's");
                        let _ = format!("{one:?} {one}");
                        Some(one.index)
                    }
                };
                assert!(index > last, "in the page's order");
                last = index;
            }
            let each: Result<Vec<_>, _> = each.into_iter().collect();
            assert_eq!(each.map_err(|one| one.error), whole);
        }
        (Err(_), whole) => assert!(whole.is_err()),
    }
    let resources = page.get(b"Resources");
    let opts = FlattenOpts::DEFAULT;
    let budget = &mut bounds.budget();
    let Ok(plan) = plan_flatten(&objects, page, None, resources, rules, opts, budget) else {
        return;
    };
    assert!(plan.unread.len() <= plan.kept_annots.len());
    assert!(plan.unread.is_sorted_by(|a, b| a.index < b.index));
    let after = map.keys().next_back().map_or(0, |id| id.number);
    let mut store = Overlay::new(&objects, after);
    let id = store.reserve();
    store.put(id, Object::from(page.clone()));
    flattened_as_planned(store, id, &plan, rules, Balance::default(), false);
}

/// An overlay of `map` with `page`, a page's dictionary read alone, put at a
/// number of its own past the map's, and that number.
fn with_page<'m>(
    map: &'m BTreeMap<ObjectId, Object>,
    page: &Dict,
) -> (Overlay<'m, &'m BTreeMap<ObjectId, Object>>, ObjectId) {
    let after = map.keys().next_back().map_or(0, |id| id.number);
    let mut store = Overlay::new(map, after);
    let id = store.reserve();
    store.put(id, Object::from(page.clone()));
    (store, id)
}

/// That nothing in `store` is put but object `page` and objects at numbers its
/// file holds none at.
fn puts_are_new<'o, R: Resolve<'o>>(store: &Overlay<'o, R>, page: ObjectId) {
    for &id in store.puts().keys() {
        let free = matches!(store.base().resolve(id), Ok(None));
        assert!(id == page || free, "{id} is the file's");
    }
}

/// Counts of a page's `q`s and `Q`s: none, one that leaves `q`s open, one
/// whose `Q`s restore states it didn't save, and one that does both, past the
/// `q`s written.
fn counts() -> [Balance; 4] {
    [(0, 0, 0), (2, 0, 2), (-1, -3, 1), (5, -200, 150)].map(|(net, min_prefix, max_prefix)| {
        let mut content = Balance::default();
        (content.net, content.min_prefix, content.max_prefix) = (net, min_prefix, max_prefix);
        content
    })
}

/// `plan` written as it says ([`FlattenPlan::apply`]) onto the page whose
/// dictionary is object `page` of `store`, by `rules`, an annotation added to
/// the page since the plan was made where `added`: the page's `/Annots`
/// are the annotations it keeps, and the one added after them, or none where
/// that's none, but for a reference that named none and names one of
/// `store`'s puts now; each form it draws is bound in the page's
/// `/Resources /XObject`, by the plan's name but where that named another
/// object, and no name there names another than it did; the overlay is drawn
/// after the content, wrapped in streams of the `q`s and of the `Q`s
/// `content`, its count, gives, or alone, each a stream of its own; and
/// nothing is put but the page and objects at numbers the file holds none
/// at. A plan that changes nothing writes nothing, and one that fails
/// changes nothing.
fn flattened_as_planned<'o, R: Resolve<'o>>(
    mut store: Overlay<'o, R>,
    page: ObjectId,
    plan: &FlattenPlan,
    rules: Rules,
    content: Balance,
    added: bool,
) {
    let mut extra = None;
    if added
        && let Some(mut object) = store.lookup(page).ok().flatten().cloned()
        && let Some(dict) = object.as_dict_mut()
        && let Some(annots) = dict.get(b"Annots")
        && let Ok(Some(listed)) = access::follow(Stored::new(&store), annots)
        && let Some(listed) = listed.object.as_array()
    {
        let mut listed = listed.to_vec();
        let id = store.add(Object::from(dict! { "Subtype" => Object::name("Square") }));
        listed.push(Object::from(id));
        dict.set("Annots", listed);
        store.put(page, object);
        extra = Some(id);
    }
    let before = store.puts().clone();
    // What the page's `/XObject` names, as `apply` reads it.
    let bound = {
        let stored = Stored::new(&store);
        let page = store.lookup(page).ok().flatten().and_then(Object::as_dict);
        let resources = page.and_then(|page| {
            pages::inherited(stored, page, pages::Inheritable::Resources, rules)
                .ok()
                .flatten()
        });
        let resources = resources.and_then(|found| copied(&store, Some(found.written)).ok());
        let resources = resources.map(Copied::into_dict).unwrap_or_default();
        let xobjects = copied(&store, resources.get(b"XObject")).ok();
        xobjects.map(Copied::into_dict).unwrap_or_default()
    };
    let applied = plan.apply(&mut store, page, rules, content);
    if applied.is_err() || !plan.changed() {
        assert_eq!(store.puts(), &before);
        return;
    }
    match added {
        // The one added is at a number the file holds none at, and put
        // before the plan was applied.
        true => assert!(store.puts().keys().all(|id| {
            before.contains_key(id) || matches!(store.base().resolve(*id), Ok(None))
        })),
        false => puts_are_new(&store, page),
    }
    let puts = store.puts();
    let Some(dict) = puts.get(&page).and_then(Object::as_dict) else {
        panic!("the page is put");
    };
    let annots = dict.get(b"Annots").and_then(Object::as_array);
    assert!(annots.is_none_or(|annots| !annots.is_empty()));
    let mut annots = annots.unwrap_or_default().to_vec();
    if let Some(extra) = extra {
        assert_eq!(annots.pop(), Some(Object::from(extra)));
    }
    // A reference that named no annotation names one put since.
    let since = |element: &Object| {
        let reached = access::follow(Stored::new(&store), element).ok().flatten();
        let owner = reached.and_then(|reached| reached.owner);
        owner.is_some_and(|owner| before.contains_key(&owner))
    };
    let held = |listed: &[Object]| -> Vec<Object> {
        listed.iter().filter(|e| !since(e)).cloned().collect()
    };
    assert_eq!(held(&annots), held(&plan.kept_annots));
    // Whether each form has the name the plan gave it.
    let mut named = true;
    if !plan.xobject_bindings.is_empty() {
        let xobjects = (dict.get(b"Resources").and_then(Object::as_dict))
            .and_then(|resources| resources.get(b"XObject")?.as_dict());
        let Some(xobjects) = xobjects else {
            panic!("the bindings are in no /XObject");
        };
        for (name, was) in bound.iter() {
            assert_eq!(
                xobjects.get(name),
                bound.get(name),
                "{was:?} is bound still"
            );
        }
        let names = |form: ObjectId| {
            move |b: Option<&Object>| b.and_then(Object::as_reference) == Some(form)
        };
        for (name, form) in &plan.xobject_bindings {
            let is = names(*form);
            assert!(xobjects.iter().any(|(_, bound)| is(Some(bound))));
            if bound.get(name).is_none_or(|bound| is(Some(bound))) {
                continue;
            }
            named = false;
        }
        for (name, form) in &plan.xobject_bindings {
            assert!(!named || names(*form)(xobjects.get(name)));
        }
    }
    if !plan.overlay_content.is_empty() {
        // The data of a stream the apply put.
        let new = |value: &Object| {
            let id = value.as_reference()?;
            let new = id != page && !before.contains_key(&id);
            new.then(|| puts.get(&id)?.as_stream()?.data.bytes())
                .flatten()
        };
        let isolation = content.isolation(STATES);
        assert!(isolation.saves + content.max_prefix as usize <= STATES);
        let push = b"q\n".repeat(isolation.saves);
        let mut pop = b"\n".to_vec();
        pop.extend(b"Q\n".repeat(isolation.restores));
        let closing = pop.len();
        pop.extend_from_slice(&plan.overlay_content);
        // Under other names, an overlay of the same length: the names a
        // writer gives are all as long, or longer where one was taken.
        let overlaid = |written: Option<&[u8]>, expected: &[u8]| match named {
            true => assert_eq!(written, Some(expected)),
            false => assert!(written.is_some_and(|written| {
                written != expected
                    && written.len() >= expected.len()
                    && written.starts_with(&pop[..expected.len() - plan.overlay_content.len()])
            })),
        };
        let contents = dict.get(b"Contents");
        match contents.and_then(Object::as_array) {
            Some(array) => {
                assert_eq!(array.first().and_then(new), Some(&push[..]));
                overlaid(array.last().and_then(new), &pop);
            }
            None => overlaid(contents.and_then(new), &pop[closing..]),
        }
    }
}

/// `built` written ([`BuiltAnnot::apply`]) onto the page whose dictionary is
/// object `page` of `store`: it's the last of the page's `/Annots`, each of
/// its appearances a stream of its own, an overlay bound as `/AP /R` beside
/// `/N` as well as `/RO`; nothing is put but the page and objects at numbers
/// the file holds none at; and an apply that fails changes nothing.
fn built_as_written<'o, R: Resolve<'o>>(
    mut store: Overlay<'o, R>,
    page: ObjectId,
    built: BuiltAnnot,
) {
    let before = store.puts().clone();
    let (normal, overlay) = (built.normal_ap.is_some(), built.redact_overlay.is_some());
    let Ok(annot) = built.apply(&mut store, page, &mut HashMap::new()) else {
        assert_eq!(store.puts(), &before);
        return;
    };
    puts_are_new(&store, page);
    let puts = store.puts();
    let annots = (puts.get(&page).and_then(Object::as_dict))
        .and_then(|page| page.get(b"Annots")?.as_array());
    assert_eq!(
        annots.and_then(<[Object]>::last),
        Some(&Object::from(annot))
    );
    let Some(annot) = puts.get(&annot).and_then(Object::as_dict) else {
        panic!("the annotation is put");
    };
    let stream = |value: Option<&Object>| {
        let id = value.and_then(Object::as_reference);
        id.is_some_and(|id| puts.get(&id).and_then(Object::as_stream).is_some())
    };
    let ap = annot.get(b"AP").and_then(Object::as_dict);
    assert_eq!(stream(ap.and_then(|ap| ap.get(b"N"))), normal);
    assert_eq!(stream(annot.get(b"RO")), overlay);
    if normal && overlay {
        assert_eq!(ap.and_then(|ap| ap.get(b"R")), annot.get(b"RO"));
    }
}

/// The fonts the `*_with_font` entry points are driven with: Helvetica, the
/// defaults' own, and Symbol, whose encoding has none of the Latin letters
/// most text holds, so the error is reached.
#[cfg(feature = "text-layout")]
const FONTS: [pdf_fonts::Std14; 2] = [pdf_fonts::Std14::Helvetica, pdf_fonts::Std14::Symbol];

/// Draws a redaction's overlay text in each of [`FONTS`]; `default` is what
/// [`synth_redact`] gave for the same mark.
#[cfg(feature = "text-layout")]
fn redact_in_fonts(
    rect: pdf_gfx::Rect,
    mark: &RedactMark<'_>,
    default: Option<&(crate::SynthesizedAp, crate::SynthesizedAp)>,
) {
    use pdf_content_streams::Res;

    for font in FONTS {
        let Ok(res) = Res::dict(font.dict()) else {
            continue;
        };
        let drawn = synth_redact_with_font(rect, mark, res.clone(), &font);
        let built = BuiltAnnot::redact_with_font(rect, mark, res.clone(), &font);
        match (&drawn, &built) {
            (Ok(forms), Ok(built)) => {
                assert_eq!(forms.as_ref().map(|f| &f.0), built.normal_ap.as_ref());
                assert_eq!(forms.as_ref().map(|f| &f.1), built.redact_overlay.as_ref());
                assert_eq!(built.dict, BuiltAnnot::redact_mark(rect, mark).dict);
                // The font is kept for the form's default resources.
                assert_eq!(built.da_font.as_ref(), Some(&res));
                assert_eq!(BuiltAnnot::redact_mark(rect, mark).da_font, None);
                // The mark never depends on the font; in the defaults' own
                // font, neither does the overlay.
                assert_eq!(
                    forms.as_ref().map(|f| &f.0),
                    default.map(|f| &f.0),
                    "the mark is the default's"
                );
                if font == pdf_fonts::Std14::Helvetica {
                    assert_eq!(forms.as_ref(), default);
                }
                let _ = format!("{built:?}");
            }
            (Err(a), Err(b)) => {
                assert_eq!(a, b);
                assert!(mark.overlay_text.is_some_and(|t| !t.is_empty()));
            }
            _ => panic!("the builder and the synthesizer disagree"),
        }
    }
}

/// Draws a `/FreeText`'s text in each of [`FONTS`].
#[cfg(feature = "text-layout")]
fn free_text_in_fonts(
    rect: pdf_gfx::Rect,
    contents: &str,
    da: Option<&DefaultAppearance>,
    quadding: crate::Quadding,
) {
    use pdf_content_streams::Res;

    let style = PaintStyle::default();
    let default = synth_free_text(rect, contents, da, quadding, &style);
    for font in FONTS {
        let Ok(res) = Res::dict(font.dict()) else {
            continue;
        };
        let drawn =
            synth_free_text_with_font(rect, contents, da, quadding, &style, res.clone(), &font);
        match &drawn {
            Ok(ap) => {
                assert_eq!(ap.is_some(), default.is_some());
                if font == pdf_fonts::Std14::Helvetica {
                    assert_eq!(ap, &default);
                }
            }
            Err(_) => assert!(!contents.is_empty()),
        }
        if let Some(da) = da {
            let built = BuiltAnnot::free_text_with_font(
                rect,
                contents,
                da,
                quadding,
                &style,
                res.clone(),
                &font,
            );
            match (&drawn, &built) {
                (Ok(ap), Ok(built)) => {
                    assert_eq!(ap, &built.normal_ap);
                    let default = BuiltAnnot::free_text(rect, contents, da, quadding, &style);
                    assert_eq!(built.dict, default.dict);
                    // The font is kept for the form's default resources.
                    assert_eq!(built.da_font.as_ref(), Some(&res));
                    assert_eq!(default.da_font, None);
                }
                (Err(a), Err(b)) => assert_eq!(a, b),
                _ => panic!("the builder and the synthesizer disagree"),
            }
        }
    }
}

/// The budget a `/Names/Dests` tree is read within: 64 nodes' work, so
/// that a tree past it is reached.
fn tree_budget() -> Budget {
    Bounds::DEFAULT.with_work(64).budget()
}

/// Walks the first pages of a parsed PDF trailer and exercises `DestTable`,
/// `page_annots_with`, `page_tabs`, and `resolve_threads`.
pub fn over<'o, R: Resolve<'o> + Copy>(objects: R, trailer: &'o Dict) {
    let Ok(Some(cat)) = pdf_semantics::catalog(objects, trailer) else {
        return;
    };
    let bounds = Bounds::DEFAULT.with_work(1 << 12).with_memory(1 << 20);
    let Ok(table) = pages::pages(objects, cat, Rules::Pdfium, &mut ()) else {
        return;
    };
    let dests = DestTable::read(
        objects,
        Some(cat),
        &table,
        Rules::Pdfium,
        &mut tree_budget(),
        &mut (),
    )
    .ok();
    for page in table.iter().take(4) {
        let Some(pdict) = page.dict else {
            continue;
        };
        let p1 = page_annots(objects, pdict, page.id, Rules::Pdfium, &mut bounds.budget());
        let mut faults = Vec::new();
        let p2 = page_annots_with(
            objects,
            pdict,
            page.id,
            Rules::Pdfium,
            &mut bounds.budget(),
            &mut faults,
        );
        assert_eq!(p1, p2);
        for opts in [
            FlattenOpts::default(),
            FlattenOpts::default().with_redactions(true),
        ] {
            let plan = plan_flatten(
                objects,
                pdict,
                page.id,
                page.attribute(pdf_semantics::pages::Inheritable::Resources)
                    .map(|a| a.written),
                Rules::Pdfium,
                opts,
                &mut bounds.budget(),
            );
            // Written into an overlay of the file on the page it was made of,
            // new numbers the first the file holds none at.
            if let (Ok(plan), Some(id)) = (plan, page.id) {
                for (content, added) in counts().into_iter().zip([false, true, false, true]) {
                    let store = Overlay::searching(objects);
                    flattened_as_planned(store, id, &plan, Rules::Pdfium, content, added);
                }
            }
        }
        if let Ok(annots) = p1 {
            for a in &annots {
                if let Some(ap) = a.appearances()
                    && let Some(sid) = ap.stream(AppearanceMode::Normal, false, false)
                {
                    placed_by_its_header(objects, sid, a.rect(), Rules::Pdfium);
                }
            }
            let _ = resolve_threads(&annots, &mut ());
            if let Some(dt) = &dests {
                for a in &annots {
                    if let TypedAnnot::Link(lnk) = a.typed()
                        && let Some(d) = lnk.effective_dest()
                    {
                        let _ = dt.resolve(d, Rules::Pdfium, &mut ());
                    }
                }
            }
        }
    }
}

/// What [`stream_placement_matrix`] gives the appearance stream `stream` on
/// `rect` by `rules` is its form's frame's
/// ([`FormHeader::read_frame`](pdf_gfx::FormHeader::read_frame), the box and
/// matrix the form is drawn by): its box and matrix and [`placement_matrix`]
/// of them, which is finite; none where it has no box or they give no
/// placement; and an error exactly where the frame's read is one, the same.
/// Nothing is held of a stream reached through a chain of references, or not
/// at all.
fn placed_by_its_header<'o, R: Resolve<'o> + Copy>(
    objects: R,
    stream: ObjectId,
    rect: Rect,
    rules: Rules,
) {
    let placed = stream_placement_matrix(objects, stream, rect, rules);
    let form = objects.resolve(stream).ok().flatten();
    let Some(form) = form.and_then(Object::as_stream) else {
        return;
    };
    match (placed, FormHeader::read_frame(objects, &form.dict, rules)) {
        (Ok(placed), Ok((matrix, bbox))) => {
            let by_frame = bbox.and_then(|bbox| {
                let place = placement_matrix(bbox, matrix, rect)?;
                Some((bbox, matrix, place))
            });
            assert_eq!(placed, by_frame, "{rules:?}");
            assert!(placed.is_none_or(|(_, _, place)| place.is_finite()));
        }
        (Err(crate::Error::Unreadable(placed)), Err(frame)) => assert_eq!(placed, frame),
        (placed, frame) => panic!("placed {placed:?} by the frame {frame:?}"),
    }
}

/// `Border::read` of `annot`'s dictionary gives the border `Annot::from_dict`
/// read for it, with a sink and without, and tells what
/// `Annot::from_dict_with` tells while it reads the border: `Annot` tells, in
/// its order of reading, what's told of the dictionary's other entries, then
/// what `Border::read_with` tells, and where `/BS` is a dictionary what's told
/// of `/Border` once for `Annot::legacy_border`.
fn border_read_alone(
    map: &BTreeMap<ObjectId, Object>,
    annot: &Annot<'_>,
    rules: Rules,
    bounds: Bounds,
) {
    let (dict, id) = (annot.dict(), annot.id());
    let read = Border::read(map, dict, id, rules);
    assert_eq!(read.as_ref(), Ok(annot.border()));
    let mut told = Vec::new();
    assert_eq!(Border::read_with(map, dict, id, rules, &mut told), read);

    let mut whole = Vec::new();
    assert!(Annot::from_dict_with(map, dict, id, rules, &mut bounds.budget(), &mut whole).is_ok());
    let mut others = dict.clone();
    for key in ["BS", "Border", "BE"] {
        others.remove(key);
    }
    let mut rest = Vec::new();
    assert!(
        Annot::from_dict_with(map, &others, id, rules, &mut bounds.budget(), &mut rest).is_ok()
    );
    let has_bs_dict = crate::resolve::Reader {
        objects: map,
        rules,
        budget: &mut bounds.budget(),
        sink: &mut (),
    }
    .dict_entry(dict, id, "BS")
    .ok()
    .flatten()
    .is_some();
    let mut of_border = told;
    if has_bs_dict && let Some(legacy) = dict.get(b"Border") {
        let legacy = dict! { "Border" => legacy.clone() };
        assert!(Border::read_with(map, &legacy, id, rules, &mut of_border).is_ok());
    }
    assert!(
        (0..=rest.len()).any(|at| whole == [&rest[..at], &of_border[..], &rest[at..]].concat())
    );
}

/// `annot` read alone parses its own `/DA` once, by
/// `pdf_gfx::DefaultAppearance::parse_with`, and tells what that tells, in its
/// order, each in the annotation's object
/// (`Fault::DefaultAppearance`): a widget's, a free text annotation's, or a
/// redaction's, a direct string; and keeps what it parses. Nothing is told of
/// a `/DA` for any other. Where the read's budget, spent on the dictionary's
/// other entries first, runs out in the string where the string's alone
/// doesn't, the read tells that last and keeps none.
fn da_told_once(map: &BTreeMap<ObjectId, Object>, annot: &Annot<'_>, rules: Rules, bounds: Bounds) {
    use pdf_objects::fault::Place;

    let (dict, id) = (annot.dict(), annot.id());
    let mut told = Vec::new();
    let Ok(read) = Annot::from_dict_with(map, dict, id, rules, &mut bounds.budget(), &mut told)
    else {
        return;
    };
    let of_da: Vec<pdf_gfx::Fault> = told
        .into_iter()
        .filter_map(|(place, fault)| match fault {
            crate::Fault::DefaultAppearance(fault) => {
                assert_eq!(place, Place::new(id, None), "a /DA told in its annotation");
                Some(fault)
            }
            _ => None,
        })
        .collect();
    let kept = match read.typed() {
        TypedAnnot::Widget(widget) => &widget.da,
        TypedAnnot::FreeText(free_text) => &free_text.da,
        TypedAnnot::Redact(redact) => &redact.da,
        _ => {
            assert!(
                of_da.is_empty(),
                "a /DA told of an annotation that has none"
            );
            return;
        }
    };
    let Some(string) = dict.get(b"DA").and_then(Object::as_bytes) else {
        return;
    };
    let mut alone = Vec::new();
    let parsed = DefaultAppearance::parse_with(string, &mut bounds.budget(), &mut alone);
    let alone: Vec<pdf_gfx::Fault> = alone.into_iter().map(|(_, fault)| fault).collect();
    if of_da == alone {
        assert_eq!(*kept, parsed, "a /DA kept as it parses");
    } else {
        assert!(
            matches!(
                of_da.last(),
                Some(pdf_gfx::Fault::DefaultAppearanceUnreadable(_))
            ) && kept.is_none(),
            "a /DA told as it parses"
        );
    }
}

/// The keys of `/MK` that `AnnotMut::set_appearance_chars` writes.
const MK_KEYS: [&[u8]; 7] = [b"R", b"BC", b"BG", b"CA", b"RC", b"AC", b"TP"];

/// The state drawn of a state dictionary with no `/AS`: by PDFium's rules one
/// answer whatever `strict_state` is, a stream of the dictionary's or none;
/// by ISO's, none where the state may not be guessed.
fn state_with_no_as(ap: &Appearances, rules: Rules) {
    for mode in [
        AppearanceMode::Normal,
        AppearanceMode::Rollover,
        AppearanceMode::Down,
    ] {
        let Some(AppearanceEntry::States(states)) = ap.entry(mode) else {
            continue;
        };
        let strict = ap.stream(mode, true, false);
        if rules == Rules::Pdfium && ap.state.as_deref().is_none_or(<[u8]>::is_empty) {
            assert_eq!(strict, ap.stream(mode, false, false));
            assert!(strict.is_none_or(|id| states.iter().any(|(_, state)| *state == id)));
        } else if ap.state.is_none() {
            assert_eq!(strict, None);
        }
    }
}

/// Each `AnnotMut` setter of `/MK`, `/AP /D`, and a state dictionary, on a
/// copy of `annot`'s dictionary, writes what it's given and keeps what it
/// says it keeps, as `Appearances::read` and `Annot::from_dict` read the copy
/// back.
fn setters_read_back(
    map: &BTreeMap<ObjectId, Object>,
    annot: &Annot<'_>,
    rules: Rules,
    bounds: Bounds,
) {
    // Two forms of the fuzzer's own, at numbers no input chunk has. An input
    // may still refer to them, so what was there is read with them too.
    let forms = [ObjectId::new(1 << 20, 0), ObjectId::new((1 << 20) + 1, 0)];
    let mut objects = map.clone();
    for (byte, id) in b"01".iter().zip(forms) {
        let bbox = vec![
            Object::from(0),
            Object::from(0),
            Object::from(1),
            Object::from(1),
        ];
        let form = dict! { "Subtype" => Object::name("Form"), "BBox" => bbox };
        objects.insert(id, Object::from(Stream::new(form, vec![*byte])));
    }
    let (dict, id) = (annot.dict(), annot.id());
    let objects = &objects;
    let appearances =
        |dict: &Dict| Appearances::read(objects, dict, id, rules).expect("no object fails");
    let whole = Annot::from_dict(objects, dict, id, rules, &mut bounds.budget()).is_ok();
    // `Annot::from_dict` reads the copy where it reads the dictionary, the
    // copy's appearances those `Appearances::read` reads.
    let read_back = |copy: &Dict, ap: &Option<Appearances>| {
        if whole {
            let read = Annot::from_dict(objects, copy, id, rules, &mut bounds.budget());
            assert_eq!(read.expect("the copy is read").appearances(), ap.as_ref());
        }
    };

    let before = appearances(dict);
    if let Some(ap) = &before {
        state_with_no_as(ap, rules);
    }
    let direct = AnnotMut::new(&mut dict.clone()).has_direct_appearance();
    let had_ap = dict.get(b"AP").is_some();
    // The states set: the annotation's own normal states' names but `Off`, a
    // few, or `Yes` where it has none, each given a form, and the first given
    // again with the other form. No `Off` is given, so none may be written.
    let own: Vec<&[u8]> = match before.as_ref().and_then(|ap| ap.normal.as_ref()) {
        Some(AppearanceEntry::States(states)) => states
            .iter()
            .map(|(name, _)| &**name)
            .filter(|&name| name != b"Off")
            .take(4)
            .collect(),
        _ => Vec::new(),
    };
    let names = if own.is_empty() {
        vec![&b"Yes"[..]]
    } else {
        own
    };
    let mut given: Vec<(&[u8], ObjectId)> = names
        .iter()
        .zip(forms.iter().cycle())
        .map(|(&n, &f)| (n, f))
        .collect();
    given.push((names[0], forms[1]));
    let mut once: Vec<(Box<[u8]>, ObjectId)> = Vec::new();
    for &(name, form) in &given {
        match once.iter_mut().find(|(n, _)| &**n == name) {
            Some(state) => state.1 = form,
            None => once.push((Box::from(name), form)),
        }
    }
    let one = names[names.len() - 1];

    // What a setter binding `mode` leaves of the slots it doesn't bind: as
    // they were in a direct `/AP`, none in one it made or replaced; and `/AS`
    // as it was. Where it binds nothing, all as it was.
    let others_held = |mode: AppearanceMode, bound: bool, after: &Option<Appearances>| {
        if !bound {
            assert_eq!(after, &before);
            return;
        }
        let after = after.as_ref().expect("an /AP was bound");
        for other in [
            AppearanceMode::Normal,
            AppearanceMode::Rollover,
            AppearanceMode::Down,
        ] {
            if other != mode {
                let was = before.as_ref().and_then(|ap| ap.entry(other));
                assert_eq!(after.entry(other), if direct { was } else { None });
            }
        }
        assert_eq!(after.state, before.as_ref().and_then(|ap| ap.state.clone()));
    };

    for mode in [
        AppearanceMode::Normal,
        AppearanceMode::Rollover,
        AppearanceMode::Down,
    ] {
        let bound = direct || !had_ap || mode == AppearanceMode::Normal;

        let mut copy = dict.clone();
        AnnotMut::new(&mut copy).set_appearance_states(mode, &given);
        let after = appearances(&copy);
        others_held(mode, bound, &after);
        if bound {
            let slot = after.as_ref().and_then(|ap| ap.entry(mode));
            assert_eq!(slot, Some(&AppearanceEntry::States(once.clone())));
        }
        read_back(&copy, &after);

        let mut copy = dict.clone();
        AnnotMut::new(&mut copy).set_state_appearance(mode, one, forms[0]);
        let after = appearances(&copy);
        others_held(mode, bound, &after);
        if bound {
            let Some(AppearanceEntry::States(states)) =
                after.as_ref().and_then(|ap| ap.entry(mode))
            else {
                panic!("a state dictionary is bound");
            };
            let slot_direct = direct
                && dict
                    .get(b"AP")
                    .and_then(Object::as_dict)
                    .and_then(|ap| ap.get(mode.key()))
                    .is_some_and(|slot| matches!(slot.value(), Value::Dict(_)));
            let set: Vec<_> = states.iter().filter(|(n, _)| &**n == one).collect();
            assert_eq!(set, [&(Box::from(one), forms[0])]);
            let kept: Vec<_> = states.iter().filter(|(n, _)| &**n != one).collect();
            match before.as_ref().and_then(|ap| ap.entry(mode)) {
                Some(AppearanceEntry::States(was)) if slot_direct => {
                    let was: Vec<_> = was.iter().filter(|(n, _)| &**n != one).collect();
                    assert_eq!(kept, was);
                }
                _ => assert!(kept.is_empty()),
            }
        }
        read_back(&copy, &after);
    }

    let mut copy = dict.clone();
    AnnotMut::new(&mut copy).set_down_appearance(forms[1]);
    let after = appearances(&copy);
    let bound = direct || !had_ap;
    others_held(AppearanceMode::Down, bound, &after);
    if bound {
        let down = after.as_ref().and_then(|ap| ap.down.as_ref());
        assert_eq!(down, Some(&AppearanceEntry::Single(forms[1])));
    }
    read_back(&copy, &after);

    // `/MK`: the widget's own as it was read, where it has one, and one cut
    // from what was read of the annotation.
    let own = match annot.typed() {
        TypedAnnot::Widget(widget) => widget.appearance_chars.clone(),
        _ => None,
    };
    let cut = AppearanceChars {
        rotation: 90,
        border_color: annot.color(),
        background_color: Some(AnnotColor::Transparent),
        normal_caption: annot.contents().map(String::from),
        rollover_caption: annot.name().map(String::from),
        down_caption: None,
        text_position: Some(7),
        // Given, and written only in a `/MK` that's made.
        icon: Some(forms[0]),
    };
    // The icon the annotation's own `/MK` has, which is left where that's a
    // direct dictionary: read with the forms among the objects, as the copy
    // is.
    let kept = dict
        .get(b"MK")
        .is_some_and(|mk| matches!(mk.value(), Value::Dict(_)));
    let held = Annot::from_dict(objects, dict, id, rules, &mut bounds.budget())
        .ok()
        .and_then(|read| match read.typed() {
            TypedAnnot::Widget(widget) if kept => widget.appearance_chars.as_ref()?.icon,
            _ => None,
        });
    let mk_others = |dict: &Dict| -> Option<Vec<(Vec<u8>, Object)>> {
        let mk = dict.get(b"MK")?;
        let Value::Dict(mk) = mk.value() else {
            return None;
        };
        let others = mk.entries().iter().filter(|e| !MK_KEYS.contains(&e.key()));
        Some(
            others
                .map(|e| (e.key().to_vec(), e.value().clone()))
                .collect(),
        )
    };
    for chars in own.iter().chain([&cut]) {
        let mut copy = dict.clone();
        let _ = format!("{:?}", AnnotMut::new(&mut copy).set_appearance_chars(chars));
        let mk = copy.get(b"MK").and_then(Object::as_dict).expect("a /MK");
        let had: [bool; 7] = [
            chars.rotation != 0,
            chars.border_color.is_some(),
            chars.background_color.is_some(),
            chars.normal_caption.is_some(),
            chars.rollover_caption.is_some(),
            chars.down_caption.is_some(),
            chars.text_position.is_some(),
        ];
        for (key, had) in MK_KEYS.iter().zip(had) {
            assert_eq!(mk.has(key), had);
        }
        let icon = if kept { held } else { chars.icon };
        let made = chars.icon.map(|icon| (b"I".to_vec(), Object::from(icon)));
        assert_eq!(
            mk_others(&copy).unwrap_or_default(),
            mk_others(dict).unwrap_or_else(|| made.into_iter().collect())
        );
        if whole && let TypedAnnot::Widget(_) = annot.typed() {
            let read = Annot::from_dict(objects, &copy, id, rules, &mut bounds.budget())
                .expect("the copy is read");
            let TypedAnnot::Widget(widget) = read.typed() else {
                panic!("a widget is read as one");
            };
            let as_written = |text: &Option<String>| {
                text.as_deref()
                    .map(|text| match Object::text(text).into_value() {
                        Value::String(Str::Bytes(bytes), _) => {
                            pdf_objects::text::decode_str(&bytes, rules)
                        }
                        _ => String::new(),
                    })
            };
            let expected = AppearanceChars {
                normal_caption: as_written(&chars.normal_caption),
                rollover_caption: as_written(&chars.rollover_caption),
                down_caption: as_written(&chars.down_caption),
                icon,
                ..chars.clone()
            };
            assert_eq!(widget.appearance_chars.as_ref(), Some(&expected));
        }
    }
}

fn split_once_bytes<'a>(haystack: &'a [u8], needle: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let pos = haystack.windows(needle.len()).position(|w| w == needle)?;
    Some((&haystack[..pos], &haystack[pos + needle.len()..]))
}

#[cfg(test)]
mod tests {
    use super::SEEDS;

    /// `PDF_ANNOTS_FUZZ_SEEDS` names a folder: writes the seed inputs there for
    /// `just fuzz annots` to begin from.
    #[test]
    #[ignore = "needs PDF_ANNOTS_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir = std::env::var_os("PDF_ANNOTS_FUZZ_SEEDS")
            .expect("PDF_ANNOTS_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, seed) in SEEDS.iter().enumerate() {
            std::fs::write(dir.join(format!("seed-{i}")), seed).unwrap();
        }
    }
}
