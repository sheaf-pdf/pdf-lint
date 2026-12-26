//! Page `/Annots` and interactive `/AcroForm` `/Subtype /Widget` overlay
//! rendering (written `/AP /N` streams and stateless synthesized appearances).

#[cfg(feature = "text-layout")]
use pdf_annots::Annot;
use pdf_annots::{
    AppearanceMode, Appearances as AnnotAppearances, TypedAnnot, page_annots_each,
    placement_matrix, synth_annot,
};
use pdf_content_streams::{Concat, FillRule, ResourceNeeds};
use pdf_gfx::{BlendState, FormHeader, Matrix, Rect, TransparencyGroup};
use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::Stored;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams};

use crate::canvas2d::{Canvas2d, segs_to_bez_path};
#[cfg(feature = "text-layout")]
use crate::engine::sinks::FormSinkAdapter;
use crate::engine::sinks::{AnnotSinkAdapter, Narrow};
use crate::engine::stream::render_stream_into;
use crate::engine::{
    Decoded, RenderCtx, RenderState, approximates_group, check_cancelled, rect_to_segs,
};
use crate::error::Error;
use crate::fault::Fault;
use crate::opts::{Appearances, RenderMedium};
use crate::phases::phase;

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_page_annotations<'o, 'a, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    #[cfg_attr(not(feature = "text-layout"), allow(unused_variables))] catalog: Option<&'o Dict>,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    page_to_device: Matrix,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let objects = ctx.objects;
    let opts = ctx.opts;
    check_cancelled(opts)?;
    let annots = {
        let mut asink = AnnotSinkAdapter(sink);
        page_annots_each(
            objects,
            page_dict,
            page_id,
            opts.rules,
            &mut state.budget,
            &mut asink,
        )?
    };
    phase!(DEBUG, "render_annots", count = annots.len());

    #[cfg(feature = "text-layout")]
    let mut lazy_form: Option<Option<pdf_forms::Form<'o>>> = None;

    for annot in &annots {
        check_cancelled(opts)?;
        let annot = match annot {
            Ok(annot) => annot,
            // Only one past a constant, which nothing the caller sets moves:
            // an object that doesn't read is the render's, as any it draws by.
            Err(unread) => {
                if !matches!(unread.error, pdf_annots::Error::Limit(_)) {
                    return Err(unread.error.clone().into());
                }
                let at = Place::new(unread.id.or(page_id), None);
                sink.fault(at, Fault::UnreadAnnot(unread.clone()));
                state.approximated = true;
                continue;
            }
        };
        let visible = match opts.medium {
            RenderMedium::Display => annot.is_visible_on_screen(),
            RenderMedium::Print => annot.is_printable(),
        };
        if !visible {
            continue;
        }
        if let (Some(oc), Some(oc_entry)) = (ctx.oc_state, annot.dict().get(b"OC"))
            && !oc.is_visible(objects, oc_entry, &mut state.budget)?
        {
            continue;
        }

        let is_widget = matches!(annot.typed(), TypedAnnot::Widget(_));
        if is_widget && !opts.draw.forms {
            continue;
        }
        if !is_widget && !opts.draw.annots {
            continue;
        }

        let rect = annot.rect();
        if rect.is_empty() || !rect.is_finite() {
            continue;
        }

        let strict_state = opts.appearances == Appearances::WrittenOnly && is_widget;
        let written = AnnotAppearances::read_with(
            objects,
            annot.dict(),
            annot.id(),
            opts.rules,
            &mut AnnotSinkAdapter(sink),
        )?;
        let written_ap = written
            .as_ref()
            .and_then(|ap| ap.stream(AppearanceMode::Normal, strict_state, false));

        if let Some(stream_id) = written_ap {
            if draw_written_appearance_stream(
                ctx,
                stream_id,
                rect,
                page_to_device,
                canvas,
                state,
                sink,
            )? {
                if is_widget {
                    state.forms_drawn += 1;
                } else {
                    state.annots_drawn += 1;
                }
            }
            continue;
        }

        if opts.appearances == Appearances::WrittenOnly {
            continue;
        }

        if matches!(annot.typed(), TypedAnnot::Redact(_)) {
            continue;
        }

        // An appearance that's written and gives nothing to draw, a state
        // `/AS` names that there isn't among them: PDFium makes none in its
        // place (as of chromium/8152) where a widget has an `/AP` at all, or
        // another annotation an `/N` that's a dictionary. But for a check box
        // or a radio button, for which it shows a placeholder, and an
        // appearance is made here.
        let undrawn = opts.rules == Rules::Pdfium
            && match is_widget {
                true => access::dict_for_with(
                    objects,
                    annot.dict(),
                    annot.id(),
                    b"AP",
                    opts.rules,
                    &mut (),
                )?
                .is_some(),
                false => written.is_some_and(|ap| ap.normal.is_some()),
            };
        if undrawn && !is_widget {
            continue;
        }

        if is_widget {
            #[cfg(feature = "text-layout")]
            {
                if lazy_form.is_none() {
                    // With this page alone: a widget only another page lists
                    // isn't drawn here.
                    let loaded = match catalog {
                        Some(cat) => {
                            let mut fsink = FormSinkAdapter(sink);
                            pdf_forms::Form::read_on(
                                objects,
                                cat,
                                [pdf_forms::FormPage::new(0, page_dict, page_id)],
                                opts.rules,
                                &mut state.budget,
                                &mut fsink,
                            )?
                        }
                        None => None,
                    };
                    lazy_form = Some(loaded);
                }
                if let Some(Some(ref form)) = lazy_form
                    && draw_synthesized_widget(
                        ctx,
                        form,
                        annot,
                        undrawn,
                        page_to_device,
                        canvas,
                        state,
                        sink,
                    )?
                {
                    state.forms_drawn += 1;
                }
            }
        } else if let Some(synth) = synth_annot(annot)
            && draw_ephemeral_appearance(
                ctx,
                &synth.content,
                &synth.needs,
                synth.bbox,
                synth.matrix,
                rect,
                page_to_device,
                canvas,
                state,
                sink,
            )?
        {
            state.annots_drawn += 1;
        }
    }

    Ok(())
}

fn draw_written_appearance_stream<'o, 'a, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    stream_id: ObjectId,
    annot_rect: Rect,
    page_to_device: Matrix,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<bool, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let objects = ctx.objects;
    let opts = ctx.opts;
    if state.active_streams.contains(&stream_id) {
        return Ok(false);
    }
    // The stream, read once by the read triage: one the file damaged is gone
    // without, told as its data would be, and any other reason it doesn't
    // read is the render's. It's placed by the frame it's drawn by, as
    // `stream_placement_matrix` places it, from the object read here.
    let mut damaged = Vec::new();
    let read = access::resolve_with(&objects, stream_id, None, None, &mut damaged)?;
    if !damaged.is_empty() {
        sink.fault(Place::new(Some(stream_id), None), Fault::SkippedStream);
        state.approximated = true;
        return Ok(false);
    }
    let Some(stream) = read.and_then(Object::as_stream) else {
        return Ok(false);
    };
    let (form_matrix, bbox) = FormHeader::read_frame(objects, &stream.dict, opts.rules)?;
    let Some(bbox) = bbox else {
        return Ok(false);
    };
    let Some(place) = placement_matrix(bbox, form_matrix, annot_rect) else {
        return Ok(false);
    };
    let data = match state.decoded_content(&objects, stream_id) {
        Ok(b) => b,
        Err(Decoded::Unreadable(e)) if e.goes_without() => {
            sink.fault(Place::new(Some(stream_id), None), Fault::SkippedStream);
            state.approximated = true;
            return Ok(false);
        }
        Err(e) => return Err(e.into()),
    };

    let form_to_page = form_matrix.then(place);
    let form_to_device = form_to_page.then(page_to_device);
    if !form_to_device.is_finite() || form_to_device.determinant() == 0.0 {
        return Ok(false);
    }

    let group = TransparencyGroup::from_dict(objects, &stream.dict)?;
    if let Some(ref g) = group
        && approximates_group(objects, g, opts.rules)?
    {
        sink.fault(Place::new(Some(stream_id), None), Fault::ApproximatedGroup);
        state.approximated = true;
    }
    let clip_segs = rect_to_segs(bbox);
    let (clip_bez, _) = segs_to_bez_path(&clip_segs);
    canvas.set_anti_alias(opts.anti_alias.paths);
    canvas.push_clip(&clip_bez, FillRule::NonZero, form_to_device, state)?;
    if group.is_some()
        && let Err(err) = canvas.push_group_layer(None, &BlendState::default(), 1.0, None, state)
    {
        canvas.pop_clip(state);
        return Err(err);
    }

    let slice: &[u8] = &data;
    let concat = Concat::new(&[slice]);
    let res = stream.dict.get(b"Resources");
    state.active_streams.push(stream_id);
    let res_run = render_stream_into(
        ctx,
        &concat,
        res,
        form_to_device,
        1,
        None,
        canvas,
        state,
        sink,
    );
    state.active_streams.pop();

    if group.is_some() {
        canvas.pop_layer();
    }
    canvas.pop_clip(state);
    let _ = res_run?;
    Ok(true)
}

/// Draws the appearance made for `annot`'s widget, `form` read with its page
/// alone, or nothing where it's in none of the form's fields, or
/// `toggles_alone` and its field is no check box or radio button, or, by
/// PDFium's rules, the widget has `/Kids`, for which PDFium makes none (as of
/// chromium/8152).
#[cfg(feature = "text-layout")]
#[allow(clippy::too_many_arguments)]
fn draw_synthesized_widget<'o, 'a, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    form: &pdf_forms::Form<'o>,
    annot: &Annot<'o>,
    toggles_alone: bool,
    page_to_device: Matrix,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<bool, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    use pdf_forms::FieldKind;
    use pdf_forms::appearance::{
        choice_for_widget, push_for_widget, text_for_widget, toggle_for_widget,
    };

    let objects = ctx.objects;
    let opts = ctx.opts;
    // The form was read with the annotation's page alone, whose slots its
    // places are in the order of.
    let placed = form.placed();
    let place = annot
        .index()
        .and_then(|slot| placed.binary_search_by_key(&slot, |place| place.slot).ok());
    let Some(place) = place.map(|at| placed[at]) else {
        return Ok(false);
    };
    let field = &form.fields()[place.field];
    let widget = &field.widgets()[place.widget];
    if opts.rules == Rules::Pdfium && widget.has_kids() {
        return Ok(false);
    }
    let is_toggle = matches!(field.kind(), Some(FieldKind::CheckBox | FieldKind::Radio));
    if toggles_alone && !is_toggle {
        return Ok(false);
    }

    let chosen_ap: Option<pdf_forms::appearance::Appearance> = match field.kind() {
        Some(FieldKind::Text) => {
            let mut fsink = FormSinkAdapter(sink);
            match text_for_widget(
                objects,
                form,
                field,
                widget,
                ctx.cache.fonts(),
                opts.rules,
                None,
                &mut state.budget,
                &mut fsink,
            ) {
                Ok(made) => Some(made.appearance),
                Err(u) => {
                    unmade(&u, annot.id(), &mut state.approximated, sink)?;
                    None
                }
            }
        }
        Some(FieldKind::CheckBox | FieldKind::Radio) => {
            let mut fsink = FormSinkAdapter(sink);
            match toggle_for_widget(
                objects,
                form,
                field,
                widget,
                ctx.cache.fonts(),
                opts.rules,
                &mut state.budget,
                &mut fsink,
            ) {
                Ok(made) => {
                    let states = widget.states_with(objects, opts.rules, &mut fsink)?;
                    let active: Option<&[u8]> =
                        states.state.as_deref().or_else(|| match field.value() {
                            Some(pdf_forms::FieldValue::State(s)) => Some(*s),
                            _ => None,
                        });
                    if active.is_some_and(|s| s == made.on_state.as_slice()) {
                        Some(made.appearances.on)
                    } else {
                        made.appearances.off
                    }
                }
                Err(u) => {
                    unmade(&u, annot.id(), &mut state.approximated, sink)?;
                    None
                }
            }
        }
        Some(FieldKind::PushButton) => {
            let mut fsink = FormSinkAdapter(sink);
            match push_for_widget(
                objects,
                form,
                field,
                widget,
                ctx.cache.fonts(),
                opts.rules,
                &mut state.budget,
                &mut fsink,
            ) {
                Ok(made) => Some(made.appearances.normal),
                Err(u) => {
                    unmade(&u, annot.id(), &mut state.approximated, sink)?;
                    None
                }
            }
        }
        Some(FieldKind::Combo | FieldKind::List) => {
            let mut fsink = FormSinkAdapter(sink);
            match choice_for_widget(
                objects,
                form,
                field,
                widget,
                ctx.cache.fonts(),
                opts.rules,
                &mut state.budget,
                &mut fsink,
            ) {
                Ok(made) => Some(made.appearance),
                Err(u) => {
                    unmade(&u, annot.id(), &mut state.approximated, sink)?;
                    None
                }
            }
        }
        _ => None,
    };

    let Some(ap) = chosen_ap else {
        return Ok(false);
    };
    draw_ephemeral_appearance(
        ctx,
        &ap.content,
        &ap.needs,
        ap.bbox,
        ap.matrix,
        annot.rect(),
        page_to_device,
        canvas,
        state,
        sink,
    )
}

/// What the render makes of a widget's appearance that couldn't be made,
/// the widget having none written to draw: the budget run out fails the
/// render ([`Error::Budget`]); an object that doesn't read goes by the read
/// triage, gone without and told where the file damaged it, the render's
/// error ([`Error::Unreadable`]) for any other reason, as the maker gave it
/// having gone without the stream data it uses by the use rule already (a
/// value's text stream, a font's program); a widget with no box to draw in
/// is nothing to draw, untold; and every other reason, one pdf-forms adds
/// later among them, is told at the widget with why
/// ([`Fault::SkippedWidget`]) and the render marked approximated whatever
/// the sink, as the page shows nothing where the widget is.
#[cfg(feature = "text-layout")]
fn unmade<S: Sink<Fault> + ?Sized>(
    unmade: &pdf_forms::appearance::Unmade,
    widget: Option<ObjectId>,
    approximated: &mut bool,
    sink: &mut S,
) -> Result<(), Error> {
    use pdf_forms::appearance::Unmade;

    if let Some(spent) = unmade.budget() {
        return Err(Error::Budget(*spent));
    }
    if let Some(unreadable) = unmade.unreadable()
        && unreadable.why != pdf_objects::Why::Damaged
    {
        return Err(Error::Unreadable(unreadable.clone()));
    }
    match unmade {
        Unmade::NoBox => Ok(()),
        _ => {
            if sink.wants() {
                let skipped = Fault::SkippedWidget(unmade.clone());
                sink.fault(Place::new(widget, None), skipped);
            }
            *approximated = true;
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ephemeral_appearance<'o, 'a, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    content_bytes: &[u8],
    needs: &ResourceNeeds,
    bbox: Rect,
    form_matrix: Matrix,
    annot_rect: Rect,
    page_to_device: Matrix,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<bool, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(place) = placement_matrix(bbox, form_matrix, annot_rect) else {
        return Ok(false);
    };
    let form_to_page = form_matrix.then(place);
    let form_to_device = form_to_page.then(page_to_device);
    if !form_to_device.is_finite() || form_to_device.determinant() == 0.0 {
        return Ok(false);
    }

    // What it draws with, put in an overlay over the render's objects at the
    // numbers the render's cache gives each made resource, and bound into a
    // resources dictionary of its own; the overlay is dropped once it's drawn.
    let (overlay, resources) = ctx.cache.made().bound(ctx.objects, needs);
    let res_obj = Object::from(resources);

    let clip_segs = rect_to_segs(bbox);
    let (clip_bez, _) = segs_to_bez_path(&clip_segs);
    canvas.set_anti_alias(ctx.opts.anti_alias.paths);
    canvas.push_clip(&clip_bez, FillRule::NonZero, form_to_device, state)?;

    let concat = Concat::new(&[content_bytes]);
    let overlay_ctx = ctx.with_objects(Narrow::new(Stored::new(&overlay)));
    let run_res = render_stream_into(
        &overlay_ctx,
        &concat,
        Some(&res_obj),
        form_to_device,
        1,
        None,
        canvas,
        state,
        sink,
    );

    canvas.pop_clip(state);
    let _ = run_res?;
    Ok(true)
}

#[cfg(all(test, feature = "text-layout"))]
mod tests {
    use pdf_forms::appearance::Unmade;
    use pdf_objects::limits::Bounds;
    use pdf_objects::{ObjectId, Unreadable, Why};

    use super::*;

    /// Each reason an appearance isn't made, as the render takes it: the budget's, whichever
    /// crate's arm holds it, fails the render; an object that doesn't read fails it but where
    /// the file damaged it, gone without, told and approximated (a filter the reader doesn't
    /// take, which a maker gives only for an object it read, fails it, as the read triage
    /// has it); a widget with no box is nothing, untold; and every other reason is told at the
    /// widget, and approximated whatever the sink.
    #[test]
    fn an_unmade_appearance_fails_on_the_budget_and_by_the_read_triage_and_is_told_else() {
        let widget = Some(ObjectId::new(4, 0));
        let spent = Bounds::DEFAULT
            .with_work(8)
            .budget()
            .charge_work(9)
            .unwrap_err();
        let unreadable = |why| Unreadable::new(ObjectId::new(7, 0), why, "probe");
        let budgets = [
            Unmade::Budget(spent),
            Unmade::Annots(pdf_annots::Error::Budget(spent)),
            Unmade::Fonts(pdf_fonts::Error::Budget(spent)),
        ];
        for made in &budgets {
            let (mut approximated, mut told) = (false, Vec::new());
            let routed = unmade(made, widget, &mut approximated, &mut told);
            assert!(
                matches!(routed, Err(Error::Budget(s)) if s == spent),
                "{made:?}"
            );
            assert!(!approximated && told.is_empty(), "{made:?}");
        }
        let whys = [
            Why::Damaged,
            Why::Limit,
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
            Why::Filter,
            Why::Detached,
        ];
        for why in whys {
            for made in [
                Unmade::Unreadable(unreadable(why)),
                Unmade::Annots(pdf_annots::Error::Unreadable(unreadable(why))),
                Unmade::Fonts(pdf_fonts::Error::Unreadable(unreadable(why))),
            ] {
                let (mut approximated, mut told) = (false, Vec::new());
                let routed = unmade(&made, widget, &mut approximated, &mut told);
                if why == Why::Damaged {
                    assert!(routed.is_ok(), "{made:?}");
                    assert!(approximated, "{made:?}");
                    let skipped = Fault::SkippedWidget(made.clone());
                    assert_eq!(told, [(Place::new(widget, None), skipped)]);
                } else {
                    assert!(
                        matches!(&routed, Err(Error::Unreadable(u)) if *u == unreadable(why)),
                        "{made:?}: {routed:?}"
                    );
                    assert!(!approximated && told.is_empty(), "{made:?}");
                }
            }
        }
        let (mut approximated, mut told) = (false, Vec::<(Place, Fault)>::new());
        assert!(unmade(&Unmade::NoBox, widget, &mut approximated, &mut told).is_ok());
        assert!(!approximated && told.is_empty());
        let told_ones = [
            Unmade::Unencodable(pdf_gfx::UnencodableChar {
                at: 0,
                character: 'x',
            }),
            Unmade::NotFinite,
            Unmade::Limit(pdf_forms::Cap::CombCells),
            Unmade::NotText,
            Unmade::FontNotBindable,
            Unmade::NotButton,
            Unmade::Icon,
            Unmade::NotChoice,
            Unmade::NoCatalog(ObjectId::new(1, 0)),
            Unmade::Annots(pdf_annots::Error::NoPage(ObjectId::new(3, 0))),
        ];
        for made in &told_ones {
            for quiet in [false, true] {
                let (mut approximated, mut told) = (false, Vec::new());
                let routed = match quiet {
                    true => unmade(made, widget, &mut approximated, &mut ()),
                    false => unmade(made, widget, &mut approximated, &mut told),
                };
                assert!(routed.is_ok(), "{made:?}");
                assert!(approximated, "{made:?}");
                if !quiet {
                    let skipped = Fault::SkippedWidget(made.clone());
                    assert_eq!(told, [(Place::new(widget, None), skipped)]);
                }
            }
        }
    }
}
