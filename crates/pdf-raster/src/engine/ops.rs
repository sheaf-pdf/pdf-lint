//! Path, text, Type 3 `/CharProcs`, Image XObject / inline image, and `sh`
//! painting operations.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use pdf_content_streams::{Concat, FillRule, TextMode};
use pdf_fonts::{Font, FontKind};
use pdf_gfx::{
    BlendState, Event, ImageDrawn, ImageOf, Matrix, PathDrawn, Point, Rect, Seg, TextShow,
};
use pdf_images::DecodeOptions;
use pdf_objects::Why;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::{Object, Resolve, Streams};
use vello_cpu::Mask;
use vello_cpu::kurbo::{BezPath, PathEl};

use crate::builtin_glyphs::emit_builtin_glyph;
use crate::canvas2d::{Canvas2d, outline_verbs_to_bez_path, segs_to_bez_path};
use crate::engine::sinks::ImageSinkAdapter;
use crate::engine::stream::render_stream_into;
use crate::engine::{
    Decoded, RenderCtx, RenderState, check_cancelled, clamp_device_rect, rect_to_segs,
};
use crate::error::Error;
use crate::fallback::FontQuery;
use crate::fault::Fault;
use crate::paint::{
    ResolvedPaint, configure_paint_on_canvas, eval_solid_color, evaluate_shading_rect,
    lookup_resource_entry, resolve_active_paint,
};
use crate::phases::phase;

/// The bytes the elements of `paths` hold.
fn path_bytes(paths: &[&BezPath]) -> usize {
    paths
        .iter()
        .map(|path| path.elements().len())
        .sum::<usize>()
        .saturating_mul(size_of::<PathEl>())
}

#[inline]
fn note_blend_mode<S: Sink<Fault> + ?Sized>(
    mode: &BlendState,
    state: &mut RenderState,
    sink: &mut S,
) {
    if matches!(mode, BlendState::Other(_)) {
        sink.fault(Place::new(None, None), Fault::UnsupportedBlendMode);
        state.approximated = true;
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_path<'o, 'a, 'e, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    drawn: &PathDrawn<'e>,
    stream_base_ctm: Matrix,
    page_to_device: Matrix,
    layer_depth: usize,
    uncolored_override: Option<[u8; 4]>,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let fills = drawn.paint.fills();
    let strokes = drawn.paint.strokes();
    if fills.is_none() && !strokes {
        return Ok(());
    }

    let user_to_device = event.state.ctm.then(page_to_device);
    if !user_to_device.is_finite() {
        return Ok(());
    }

    let dev_rect = page_to_device.apply_rect(drawn.bounds);
    let dev_bbox = clamp_device_rect(
        dev_rect,
        u32::from(canvas.width()),
        u32::from(canvas.height()),
    );
    note_blend_mode(&event.state.blend_mode, state, sink);

    canvas.set_anti_alias(ctx.opts.anti_alias.paths);
    canvas.set_blend_mode(&event.state.blend_mode);

    if let Some(rule) = fills {
        let paint = resolve_active_paint(
            ctx,
            event,
            false,
            dev_bbox,
            stream_base_ctm,
            page_to_device,
            layer_depth,
            uncolored_override,
            state,
            sink,
        )?;
        canvas.set_transform(page_to_device);
        if configure_paint_on_canvas(canvas, &paint, page_to_device) {
            let (fill_bez, _) = segs_to_bez_path(drawn.segments);
            canvas.set_fill_rule(rule);
            canvas.fill_bez_path(&fill_bez, state)?;
        }
    }

    if strokes && user_to_device.determinant() != 0.0 {
        let paint = resolve_active_paint(
            ctx,
            event,
            true,
            dev_bbox,
            stream_base_ctm,
            page_to_device,
            layer_depth,
            uncolored_override,
            state,
            sink,
        )?;
        canvas.set_transform(user_to_device);
        if configure_paint_on_canvas(canvas, &paint, user_to_device) {
            let (stroke_bez, extent) = segs_to_bez_path(drawn.user_segments);
            if canvas.set_stroke_style(
                event.state.line_width,
                event.state.line_cap,
                event.state.line_join,
                event.state.miter_limit,
                &event.state.dash,
                user_to_device,
                extent,
            ) {
                sink.fault(Place::new(None, None), Fault::DenseDash);
                state.approximated = true;
            }
            canvas.stroke_bez_path(&stroke_bez, state)?;
        }
    }

    Ok(())
}

/// Accumulates text-clip glyph outlines (`4..=7 Tr`) when inside hidden optional
/// content without painting glyphs.
pub(crate) fn accum_text_clip_only<'o, 'a, 'e, O>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    show: &TextShow<'e>,
    page_to_device: Matrix,
    state: &mut RenderState,
    bt_clip_bez: &mut BezPath,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    let Some(font) = show.font else {
        return Ok(());
    };
    let clips = show.mode.clips() && font.kind() != FontKind::Type3;
    if !clips {
        return Ok(());
    }

    let trm_dev = show.trm().then(page_to_device);
    let ppem_y = trm_dev.c.hypot(trm_dev.d);
    let hint_ppem =
        (ctx.opts.hint_fonts && ctx.opts.anti_alias.text && ppem_y >= 4.0).then_some(ppem_y);
    let size_scale = show.size / 1000.0;
    let text_scale = event.state.text.scale;
    let rise = event.state.text.rise;
    let mut verbs = Vec::new();

    for glyph in show.glyphs() {
        state.poll(ctx.opts)?;
        verbs.clear();
        let h_stretch = resolve_glyph_outline(
            ctx,
            font,
            glyph.code,
            glyph.text().and_then(|s| s.chars().next()),
            hint_ppem,
            false,
            state,
            &mut (),
            &mut verbs,
        );
        if verbs.is_empty() {
            continue;
        }
        let v_shift = if font.is_vertical() {
            let v = font.vertical(glyph.code);
            let (vx, vy) = v.map_or((0.0, 0.0), |v| (v.vx, v.vy));
            Matrix::translate(-vx, -vy)
        } else {
            Matrix::IDENTITY
        };
        let glyph_to_page = v_shift
            .then(Matrix::scale(
                size_scale * text_scale * h_stretch,
                size_scale,
            ))
            .then(Matrix::translate(glyph.pen.x, glyph.pen.y + rise))
            .then(event.state.text.matrix)
            .then(event.state.ctm);
        let before = path_bytes(&[bt_clip_bez]);
        let _ = outline_verbs_to_bez_path(&verbs, glyph_to_page, bt_clip_bez);
        // The clip's outlines are held until its text object ends.
        state.hold_outlines(path_bytes(&[bt_clip_bez]) - before)?;
    }
    Ok(())
}

/// Extracts `code`'s contour from `font`, substituting a fallback or built-in
/// contour **only** when `font` has no readable embedded program
/// (`OutlineOutcome::NoProgram`), never when an embedded program simply omits a
/// glyph (`NoGlyph`, matching PDFium) or hit its per-glyph cap (`BudgetExceeded`).
#[allow(clippy::too_many_arguments)]
fn resolve_glyph_outline<'o, 'a, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    font: &Font,
    code: u32,
    decoded_char: Option<char>,
    hint_ppem: Option<f32>,
    visible_paint: bool,
    state: &mut RenderState,
    sink: &mut S,
    verbs: &mut Vec<pdf_fonts::OutlineVerb>,
) -> f32
where
    S: Sink<Fault> + ?Sized,
{
    use pdf_fonts::OutlineOutcome;

    let mut h_stretch = 1.0_f32;
    match font.outline_status(code, hint_ppem, verbs) {
        OutlineOutcome::Drawn | OutlineOutcome::NoGlyph => {}
        OutlineOutcome::BudgetExceeded => {
            state.approximated = true;
        }
        OutlineOutcome::NoProgram | _ => {
            state.substituted_glyphs += 1;
            state.approximated = true;
            let target_w = font.width(code);
            let used_external = if let (Some(fb), Some(ch)) = (ctx.fallback, decoded_char) {
                let query = FontQuery::from_font(font).with_sample_char(Some(ch));
                if let Some(prog) = ctx.cache.fallback_program(fb, query) {
                    if let Some(fb_adv) = prog.outline_char(ch, hint_ppem, verbs) {
                        if target_w > 10.0 && fb_adv > 10.0 {
                            h_stretch = (target_w / fb_adv).clamp(0.4, 2.5);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if !used_external {
                if visible_paint
                    && state
                        .warned_builtin_fonts
                        .insert(std::ptr::from_ref(font) as usize)
                {
                    sink.fault(Place::new(font.id(), None), Fault::SubstitutedFont);
                }
                emit_builtin_glyph(
                    decoded_char,
                    code,
                    target_w,
                    font.std14(),
                    font.style(),
                    font.glyph_box(code),
                    verbs,
                );
            }
        }
    }
    h_stretch
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_text<'o, 'a, 'e, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    show: &TextShow<'e>,
    stream_base_ctm: Matrix,
    page_to_device: Matrix,
    layer_depth: usize,
    uncolored_override: Option<[u8; 4]>,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
    bt_clip_bez: &mut BezPath,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(font) = show.font else {
        return Ok(());
    };
    let mode = show.mode;
    let fills = matches!(
        mode,
        TextMode::Fill | TextMode::FillStroke | TextMode::FillClip | TextMode::FillStrokeClip
    );
    let strokes = matches!(
        mode,
        TextMode::Stroke | TextMode::FillStroke | TextMode::StrokeClip | TextMode::FillStrokeClip
    );
    let clips = mode.clips() && font.kind() != FontKind::Type3;
    if !fills && !strokes && !clips {
        return Ok(());
    }

    if font.approx().any() {
        state.approximated = true;
    }

    if font.kind() == FontKind::Type3 {
        return paint_type3_text(
            ctx,
            event,
            show,
            font,
            page_to_device,
            layer_depth,
            uncolored_override,
            canvas,
            state,
            sink,
        );
    }

    let trm_dev = show.trm().then(page_to_device);
    let ppem_y = trm_dev.c.hypot(trm_dev.d);
    let hint_ppem =
        (ctx.opts.hint_fonts && ctx.opts.anti_alias.text && ppem_y >= 4.0).then_some(ppem_y);

    let size_scale = show.size / 1000.0;
    let text_scale = event.state.text.scale;
    let rise = event.state.text.rise;

    let mut run_bez = BezPath::new();
    let mut user_bez = BezPath::new();
    let mut stroke_extent = 0.0f64;
    let mut verbs = Vec::new();
    let mut run_bounds: Option<Rect> = None;

    for glyph in show.glyphs() {
        state.poll(ctx.opts)?;
        verbs.clear();
        let h_stretch = resolve_glyph_outline(
            ctx,
            font,
            glyph.code,
            glyph.text().and_then(|s| s.chars().next()),
            hint_ppem,
            fills || strokes,
            state,
            sink,
            &mut verbs,
        );

        if verbs.is_empty() {
            continue;
        }

        let v_shift = if font.is_vertical() {
            let v = font.vertical(glyph.code);
            let (vx, vy) = v.map_or((0.0, 0.0), |v| (v.vx, v.vy));
            Matrix::translate(-vx, -vy)
        } else {
            Matrix::IDENTITY
        };
        let glyph_to_tm = v_shift
            .then(Matrix::scale(
                size_scale * text_scale * h_stretch,
                size_scale,
            ))
            .then(Matrix::translate(glyph.pen.x, glyph.pen.y + rise));
        let glyph_to_user = glyph_to_tm.then(event.state.text.matrix);
        let glyph_to_page = glyph_to_user.then(event.state.ctm);

        let g_rect = glyph.quad.bounds();
        run_bounds = Some(match run_bounds {
            Some(r) => r.union(g_rect),
            None => g_rect,
        });

        let before = path_bytes(&[&run_bez, &user_bez, bt_clip_bez]);
        if fills || clips {
            let _ = outline_verbs_to_bez_path(&verbs, glyph_to_page, &mut run_bez);
        }
        if clips {
            let _ = outline_verbs_to_bez_path(&verbs, glyph_to_page, bt_clip_bez);
        }
        if strokes {
            stroke_extent += outline_verbs_to_bez_path(&verbs, glyph_to_user, &mut user_bez);
        }
        // The outline is held in each path it's drawn or clipped into: until
        // the string is painted, or for a clip until its text object ends.
        state.hold_outlines(path_bytes(&[&run_bez, &user_bez, bt_clip_bez]) - before)?;
    }

    let painted = paint_text_paths(
        ctx,
        event,
        TextPaths {
            fills,
            strokes,
            run_bez: &run_bez,
            user_bez: &user_bez,
            stroke_extent,
            run_bounds,
        },
        stream_base_ctm,
        page_to_device,
        layer_depth,
        uncolored_override,
        canvas,
        state,
        sink,
    );
    state.let_go_outlines(path_bytes(&[&run_bez, &user_bez]));
    painted
}

/// The paths one string's glyphs are drawn into.
struct TextPaths<'p> {
    fills: bool,
    strokes: bool,
    run_bez: &'p BezPath,
    user_bez: &'p BezPath,
    stroke_extent: f64,
    run_bounds: Option<Rect>,
}

/// Fills and strokes one string's glyph outlines, as its mode says.
#[allow(clippy::too_many_arguments)]
fn paint_text_paths<'o, 'a, 'e, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    paths: TextPaths<'_>,
    stream_base_ctm: Matrix,
    page_to_device: Matrix,
    layer_depth: usize,
    uncolored_override: Option<[u8; 4]>,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let TextPaths {
        fills,
        strokes,
        run_bez,
        user_bez,
        stroke_extent,
        run_bounds,
    } = paths;
    if !fills && !strokes {
        return Ok(());
    }

    let dev_bbox = run_bounds.and_then(|b| {
        clamp_device_rect(
            page_to_device.apply_rect(b),
            u32::from(canvas.width()),
            u32::from(canvas.height()),
        )
    });
    note_blend_mode(&event.state.blend_mode, state, sink);
    canvas.set_anti_alias(ctx.opts.anti_alias.text);
    canvas.set_blend_mode(&event.state.blend_mode);

    if fills && !run_bez.is_empty() {
        let paint = resolve_active_paint(
            ctx,
            event,
            false,
            dev_bbox,
            stream_base_ctm,
            page_to_device,
            layer_depth,
            uncolored_override,
            state,
            sink,
        )?;
        canvas.set_transform(page_to_device);
        if configure_paint_on_canvas(canvas, &paint, page_to_device) {
            canvas.set_fill_rule(FillRule::NonZero);
            canvas.fill_bez_path(run_bez, state)?;
        }
    }

    let user_to_device = event.state.ctm.then(page_to_device);
    if strokes && !user_bez.is_empty() && user_to_device.determinant() != 0.0 {
        let paint = resolve_active_paint(
            ctx,
            event,
            true,
            dev_bbox,
            stream_base_ctm,
            page_to_device,
            layer_depth,
            uncolored_override,
            state,
            sink,
        )?;
        canvas.set_transform(user_to_device);
        if configure_paint_on_canvas(canvas, &paint, user_to_device) {
            if canvas.set_stroke_style(
                event.state.line_width,
                event.state.line_cap,
                event.state.line_join,
                event.state.miter_limit,
                &event.state.dash,
                user_to_device,
                stroke_extent,
            ) {
                sink.fault(Place::new(None, None), Fault::DenseDash);
                state.approximated = true;
            }
            canvas.stroke_bez_path(user_bez, state)?;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn paint_type3_text<'o, 'a, 'e, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    show: &TextShow<'e>,
    font: &Font,
    page_to_device: Matrix,
    layer_depth: usize,
    uncolored_override: Option<[u8; 4]>,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let objects = ctx.objects;
    if layer_depth + 1 > state.caps.layer_depth {
        sink.fault(Place::new(font.id(), None), Fault::LayerDepthExceeded);
        state.approximated = true;
        return Ok(());
    }
    let Some(fm_arr) = font.type3_matrix() else {
        return Ok(());
    };
    let font_matrix = Matrix::from_array(fm_arr);
    let type3_res = font
        .type3_resources_in(objects)?
        .or_else(|| event.at.resources());
    let text_scale = event.state.text.scale;
    let rise = event.state.text.rise;

    let d1_color = match uncolored_override {
        Some(c) => Some(c),
        None => eval_solid_color(
            ctx,
            &event.state.fill_color_space,
            event.state.fill_color.as_slice(),
            event.state.fill_alpha,
            event.at.resources(),
            event.at.page_resources(),
            state,
            sink,
        )?,
    };

    for glyph in show.glyphs() {
        check_cancelled(ctx.opts)?;
        let Some(t3) = font.type3_glyph(glyph.code) else {
            continue;
        };
        if state.active_streams.contains(&t3.stream) {
            continue;
        }
        let data: Arc<[u8]> = if let Some(cached) = state.type3_stream_cache.get(&t3.stream) {
            cached.clone()
        } else {
            match state.decoded_content(&objects, t3.stream, 0) {
                Ok(b) => {
                    let arc: Arc<[u8]> = Arc::from(b.into_owned());
                    if state.keep_in_caches(arc.len()) {
                        state.type3_stream_cache.insert(t3.stream, arc.clone());
                    }
                    arc
                }
                Err(Decoded::Unreadable(e)) if matches!(e.why, Why::Damaged | Why::Filter) => {
                    sink.fault(Place::new(Some(t3.stream), None), Fault::SkippedStream);
                    state.approximated = true;
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        };
        let glyph_to_page = font_matrix
            .then(Matrix::scale(show.size * text_scale, show.size))
            .then(Matrix::translate(glyph.pen.x, glyph.pen.y + rise))
            .then(event.state.text.matrix)
            .then(event.state.ctm);
        let glyph_to_device = glyph_to_page.then(page_to_device);
        if !glyph_to_device.is_finite() || glyph_to_device.determinant() == 0.0 {
            continue;
        }
        let override_color = if t3.uncolored {
            let Some(c) = d1_color else {
                continue;
            };
            Some(c)
        } else {
            uncolored_override
        };
        let slice: &[u8] = &data;
        let concat = Concat::new(&[slice]);
        state.active_streams.push(t3.stream);
        let glyph_res = render_stream_into(
            ctx,
            &concat,
            type3_res,
            glyph_to_device,
            layer_depth + 1,
            override_color,
            canvas,
            state,
            sink,
        );
        state.active_streams.pop();
        let _ = glyph_res?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_image<'o, 'a, 'e, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    img: &ImageDrawn,
    stream_base_ctm: Matrix,
    page_to_device: Matrix,
    layer_depth: usize,
    uncolored_override: Option<[u8; 4]>,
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
    if let (Some(oc), Some(oid)) = (ctx.oc_state, img.oc) {
        let oc_obj = Object::from(oid);
        if !oc.is_visible(objects, &oc_obj)? {
            return Ok(());
        }
    }

    let unit_to_device = event.state.ctm.then(page_to_device);
    if !unit_to_device.is_finite() || unit_to_device.determinant() == 0.0 {
        return Ok(());
    }

    let fill_alpha = event.state.fill_alpha;
    // Only evaluate active fill paint when `/ImageMask` is `true`! Non-stencil
    // images carry their own `/ColorSpace` and ignore `state.fill_color`.
    let stencil_paint = if img.stencil {
        let dev_bbox = clamp_device_rect(
            page_to_device.apply_rect(img.quad.bounds()),
            u32::from(canvas.width()),
            u32::from(canvas.height()),
        );
        let paint = resolve_active_paint(
            ctx,
            event,
            false,
            dev_bbox,
            stream_base_ctm,
            page_to_device,
            layer_depth,
            uncolored_override,
            state,
            sink,
        )?;
        if matches!(paint, ResolvedPaint::None) {
            return Ok(());
        }
        Some(paint)
    } else {
        None
    };

    let solid_stencil_rgba = match &stencil_paint {
        Some(ResolvedPaint::Solid(rgba)) => *rgba,
        _ => [255, 255, 255, 255],
    };

    let active_res = event.at.resources().or_else(|| event.at.page_resources());
    let mut dec_opts = DecodeOptions::from_resources(objects, opts.rules, active_res)?;
    dec_opts.color.output_intent_profile = ctx.output_intent_icc;
    dec_opts.stencil_color = [
        solid_stencil_rgba[0],
        solid_stencil_rgba[1],
        solid_stencil_rgba[2],
        255,
    ];

    let rgba_arc: Arc<pdf_images::RgbaImage> = match &img.of {
        ImageOf::XObject(id) => {
            let cache_key = (*id, img.stencil.then_some(dec_opts.stencil_color));
            if let Some(cached) = state.image_cache.get(&cache_key).cloned() {
                cached
            } else {
                let mut img_sink = ImageSinkAdapter(sink);
                match state.decode_image(|budget| {
                    pdf_images::decode_xobject_with(
                        objects,
                        *id,
                        active_res,
                        &dec_opts,
                        budget,
                        &mut img_sink,
                    )
                }) {
                    Ok(im) => {
                        let arc = Arc::new(im);
                        if state.keep_in_caches(arc.as_bytes().len()) {
                            state.image_cache.insert(cache_key, arc.clone());
                        }
                        arc
                    }
                    Err(pdf_images::Error::Unreadable(u))
                        if matches!(
                            u.why,
                            Why::Locked | Why::Bounds | Why::Capped | Why::Source | Why::Detached
                        ) =>
                    {
                        return Err(Error::Unreadable(u));
                    }
                    Err(_) => {
                        sink.fault(Place::new(Some(*id), None), Fault::SkippedImage);
                        state.approximated = true;
                        return Ok(());
                    }
                }
            }
        }
        ImageOf::Inline { .. } => {
            let Some(inline) = event.at.inline_image() else {
                return Ok(());
            };
            let mut img_sink = ImageSinkAdapter(sink);
            match state.decode_image(|budget| {
                pdf_images::decode_inline_with(
                    objects,
                    &inline,
                    event.at.content(),
                    active_res,
                    &dec_opts,
                    budget,
                    &mut img_sink,
                )
            }) {
                Ok(im) => Arc::new(im),
                Err(pdf_images::Error::Unreadable(u))
                    if matches!(
                        u.why,
                        Why::Locked | Why::Bounds | Why::Capped | Why::Source | Why::Detached
                    ) =>
                {
                    return Err(Error::Unreadable(u));
                }
                Err(_) => {
                    sink.fault(Place::new(None, None), Fault::SkippedImage);
                    state.approximated = true;
                    return Ok(());
                }
            }
        }
        _ => return Ok(()),
    };

    let (w, h) = (rgba_arc.width(), rgba_arc.height());
    phase!(DEBUG, "draw_image", width = w, height = h);
    note_blend_mode(&event.state.blend_mode, state, sink);
    let interpolate = img.interpolate && opts.anti_alias.images;
    let smooth_downscale = opts.anti_alias.images;
    let obj_place = match img.of {
        ImageOf::XObject(id) => Place::new(Some(id), None),
        _ => Place::new(None, None),
    };

    // Pattern- or shading-filled `/ImageMask true` stencil: rasterize the
    // stencil into an alpha mask and fill the unit quad with the pattern/shading!
    if let Some(paint @ (ResolvedPaint::Tiled { .. } | ResolvedPaint::Shading { .. })) =
        stencil_paint
    {
        let (vp_w, vp_h) = (u32::from(canvas.width()), u32::from(canvas.height()));
        state.charge_offscreen(vp_w, vp_h)?;
        let mut mask_canvas = Canvas2d::new(vp_w, vp_h)?;
        let drawn = mask_canvas.draw_rgba_image(
            Cow::Borrowed(rgba_arc.as_bytes()),
            w,
            h,
            unit_to_device,
            interpolate,
            smooth_downscale,
            1.0,
            &BlendState::default(),
            state,
        );
        if !image_drawn(drawn, obj_place, (w, h), state, sink)? {
            return Ok(());
        }
        let mask_pix = mask_canvas.render_to_vello_pixmap(None, state)?;
        let stencil_mask = catch_unwind(AssertUnwindSafe(|| Mask::new_alpha(&mask_pix)))
            .map_err(|_| Error::RasterizerPanic)?;

        let unit_corners = [
            unit_to_device.apply(Point::new(0.0, 0.0)),
            unit_to_device.apply(Point::new(1.0, 0.0)),
            unit_to_device.apply(Point::new(1.0, 1.0)),
            unit_to_device.apply(Point::new(0.0, 1.0)),
        ];
        let quad_segs = [
            Seg::Move(unit_corners[0]),
            Seg::Line(unit_corners[1]),
            Seg::Line(unit_corners[2]),
            Seg::Line(unit_corners[3]),
            Seg::Line(unit_corners[0]),
            Seg::Close,
        ];
        let (quad_bez, _) = segs_to_bez_path(&quad_segs);

        canvas.set_anti_alias(opts.anti_alias.paths);
        canvas.push_group_layer(
            None,
            &event.state.blend_mode,
            1.0,
            Some(stencil_mask),
            state,
        )?;
        canvas.set_blend_mode(&BlendState::default());
        canvas.set_transform(Matrix::IDENTITY);
        let filled = if configure_paint_on_canvas(canvas, &paint, Matrix::IDENTITY) {
            canvas.set_fill_rule(FillRule::NonZero);
            canvas.fill_bez_path(&quad_bez, state)
        } else {
            Ok(())
        };
        canvas.pop_layer();
        filled?;
        state.images_drawn += 1;
        return Ok(());
    }

    let (cow_bytes, opacity) = if img.stencil {
        (
            Cow::Borrowed(rgba_arc.as_bytes()),
            f32::from(solid_stencil_rgba[3]) / 255.0,
        )
    } else if let Some([ur, ug, ub, ua]) = uncolored_override {
        let mut bytes = rgba_arc.as_bytes().to_vec();
        for px in bytes.as_chunks_mut::<4>().0 {
            px[0] = ur;
            px[1] = ug;
            px[2] = ub;
            px[3] = ((u16::from(px[3]) * u16::from(ua) + 127) / 255) as u8;
        }
        (Cow::Owned(bytes), fill_alpha)
    } else {
        match Arc::try_unwrap(rgba_arc) {
            Ok(owned) => (Cow::Owned(owned.into_bytes()), fill_alpha),
            Err(shared) => (Cow::Owned(shared.as_bytes().to_vec()), fill_alpha),
        }
    };

    canvas.set_anti_alias(opts.anti_alias.paths);
    let drawn = canvas.draw_rgba_image(
        cow_bytes,
        w,
        h,
        unit_to_device,
        interpolate,
        smooth_downscale,
        opacity,
        &event.state.blend_mode,
        state,
    );
    if image_drawn(drawn, obj_place, (w, h), state, sink)? {
        state.images_drawn += 1;
    }
    Ok(())
}

/// Whether an image was drawn ([`Canvas2d::draw_rgba_image`]): one too large
/// to draw is told as [`Fault::OversizedImage`], and one whose pixels the
/// budget's memory can't hold as [`Fault::SkippedImage`], as one whose decode
/// it couldn't hold is.
fn image_drawn<S: Sink<Fault> + ?Sized>(
    drawn: Result<bool, Error>,
    place: Place,
    (width, height): (u32, u32),
    state: &mut RenderState,
    sink: &mut S,
) -> Result<bool, Error> {
    let fault = match drawn {
        Ok(true) => return Ok(true),
        Ok(false) => Fault::OversizedImage { width, height },
        Err(Error::Budget(_)) => Fault::SkippedImage,
        Err(err) => return Err(err),
    };
    sink.fault(place, fault);
    state.approximated = true;
    Ok(false)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_shading_operator<'o, 'a, 'e, O, S>(
    ctx: &RenderCtx<'o, 'a, O>,
    event: &Event<'e>,
    bounds_in_page: Option<Rect>,
    page_to_device: Matrix,
    canvas: &mut Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<(), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(name) = event.at.operand(0).and_then(|o| o.name()) else {
        return Ok(());
    };
    let Some(sh_obj) = lookup_resource_entry(
        ctx.objects,
        event.at.resources(),
        event.at.page_resources(),
        b"Shading",
        &name,
    )?
    else {
        return Ok(());
    };

    let (vp_w, vp_h) = (u32::from(canvas.width()), u32::from(canvas.height()));
    let dev_bounds = match bounds_in_page {
        Some(b) => match clamp_device_rect(page_to_device.apply_rect(b), vp_w, vp_h) {
            Some(r) => r,
            None => return Ok(()),
        },
        None => (0, 0, vp_w, vp_h),
    };

    let shading_to_device = event.state.ctm.then(page_to_device);
    let alpha = event.state.fill_alpha;
    // ISO 32000-2 §8.7.4.3 Table 76: `/Background` is NOT applied when painting
    // directly with `sh` (`include_background = false`).
    let Some((pixmap, transform)) = evaluate_shading_rect(
        ctx,
        sh_obj,
        shading_to_device,
        dev_bounds,
        false,
        alpha,
        event.at.resources(),
        event.at.page_resources(),
        state,
        sink,
    )?
    else {
        return Ok(());
    };

    note_blend_mode(&event.state.blend_mode, state, sink);
    canvas.set_anti_alias(ctx.opts.anti_alias.paths);
    canvas.set_blend_mode(&event.state.blend_mode);
    canvas.set_transform(Matrix::IDENTITY);
    canvas.set_shading_paint(pixmap, transform);
    let (x0, y0, x1, y1) = dev_bounds;
    let rect_segs = rect_to_segs(Rect::new(x0 as f32, y0 as f32, x1 as f32, y1 as f32));
    let (bez, _) = segs_to_bez_path(&rect_segs);
    canvas.set_fill_rule(FillRule::NonZero);
    canvas.fill_bez_path(&bez, state)?;
    state.shadings_drawn += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use pdf_objects::limits::{Bounds, BudgetExhausted};

    use super::*;
    use crate::RenderOpts;

    /// An image whose pixels the budget can't hold is skipped, one too large
    /// to draw told as such, the render approximated and going on; any other
    /// error stops it.
    #[test]
    fn an_image_the_budget_cannot_hold_is_skipped_not_the_render() {
        let mut state = RenderState::new(&RenderOpts::default(), Bounds::DEFAULT.budget());
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let place = Place::new(None, None);
        let mut drawn = |outcome, size| image_drawn(outcome, place, size, &mut state, &mut faults);
        assert!(drawn(Ok(true), (1, 1)).unwrap());
        let out = Error::Budget(BudgetExhausted::Bytes {
            used: 0,
            requested: 1,
            limit: 0,
        });
        assert!(!drawn(Err(out), (1, 1)).unwrap());
        assert!(!drawn(Ok(false), (70_000, 1)).unwrap());
        assert!(matches!(
            drawn(Err(Error::Cancelled), (1, 1)),
            Err(Error::Cancelled)
        ));
        assert!(state.approximated);
        assert!(matches!(
            faults[..],
            [
                (_, Fault::SkippedImage),
                (
                    _,
                    Fault::OversizedImage {
                        width: 70_000,
                        height: 1
                    }
                )
            ]
        ));
    }
}
