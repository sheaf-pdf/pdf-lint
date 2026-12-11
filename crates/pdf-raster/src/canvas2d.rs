//! Private 2D fine rasterizer & PDF §11 blend compositor wrapping `vello_cpu`.
//!
//! No `vello_cpu`, `kurbo`, or `peniko` type ever appears in `pdf-raster`'s
//! public API. Coordinates are sanitized and clamped before reaching `kurbo`
//! curve flatteners, clip/layer stacks are depth-tracked so pops cannot
//! underflow, and eager strip/flattening calls as well as final scene
//! rasterization run inside `catch_unwind` (note: under `panic = "abort"`
//! profiles, upstream dependency panics abort rather than unwinding into
//! [`Error::RasterizerPanic`]).
//!
//! A canvas records what it's given and draws it all at the end, so what it
//! holds grows with every fill, stroke, clip, layer and image until then. Each
//! is charged to the render's memory before it's recorded, at what `vello_cpu`
//! keeps for it ([`DRAW_BYTES`], [`TILE_BYTES`] and [`ROW_BYTES`] over the
//! tiles of 4 × 4 pixels its edges pass through), and given back as the canvas
//! is drawn; a clip's as it's popped.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use pdf_content_streams::{Blend, FillRule, LineCap, LineJoin};
use pdf_fonts::OutlineVerb;
use pdf_gfx::{BlendState, DashPattern, Matrix, Point, Seg};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine, BezPath, Cap, Join, PathEl, Shape, Stroke};
use vello_cpu::peniko::{
    BlendMode, Compose, Extend, Fill, ImageAlphaType, ImageQuality, ImageSampler, Mix,
};
use vello_cpu::{
    Image, ImageSource, Level, Mask, Pixmap as VelloPixmap, RasterizerSettings, RenderContext,
    RenderMode, RenderSettings, Resources, TargetInit,
};

use crate::engine::RenderState;
use crate::error::Error;
use crate::limits::LimitKind;
use crate::pixmap::{PixelFormat, Pixmap, unpremul_rgba};

/// Coordinate clamp (`±1,000,000` user/device units) guarding `kurbo` curve
/// subdivision and dash expansion from runaway work on extreme floats.
const MAX_COORD: f64 = 1_000_000.0;

/// Maximum dash-pattern expansion count per stroke to prevent CPU exhaustion on
/// `0.0001`-unit dashes over huge paths.
const MAX_DASH_SEGMENTS: f64 = 32_768.0;

/// The side of the square tiles `vello_cpu` covers a path's edges in, in
/// pixels.
const TILE: f64 = 4.0;

/// What `vello_cpu` holds for one draw beside its tiles: its record and the
/// attributes it's drawn with, and the room its vectors keep spare.
const DRAW_BYTES: usize = 192;

/// What a draw whose paint is an image (a pattern's cell, a shading's grid, an
/// image) holds beside: the paint as `vello_cpu` encodes it.
const IMAGE_PAINT_BYTES: usize = 512;

/// What a tile a draw's edges pass through holds until the canvas is drawn:
/// its 16 bytes of coverage, its share of a strip, and the commands it's
/// sorted into as the canvas is drawn.
const TILE_BYTES: usize = 48;

/// What a row of tiles a draw spans holds beside: its strips' ends and the
/// command that fills between them.
const ROW_BYTES: usize = 64;

/// What a group's layer holds beside its clip.
const LAYER_BYTES: usize = 512;

/// What a clip's path holds while it's pushed, an element at a time:
/// `vello_cpu` keeps a copy to draw what's clipped by.
const CLIP_ELEMENT_BYTES: usize = 2 * size_of::<PathEl>();

/// A box of whole tiles: columns `c0..c1`, rows `r0..r1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tiles {
    c0: u32,
    r0: u32,
    c1: u32,
    r1: u32,
}

impl Tiles {
    /// The tiles the device box `x0..x1 × y0..y1` touches, within `within`.
    fn of(x0: f64, y0: f64, x1: f64, y1: f64, within: Tiles) -> Tiles {
        let at = |v: f64| (v / TILE).clamp(0.0, f64::from(u32::MAX));
        Tiles {
            c0: at(x0).floor() as u32,
            r0: at(y0).floor() as u32,
            c1: at(x1).ceil() as u32,
            r1: at(y1).ceil() as u32,
        }
        .within(within)
    }

    fn within(self, other: Tiles) -> Tiles {
        Tiles {
            c0: self.c0.max(other.c0),
            r0: self.r0.max(other.r0),
            c1: self.c1.min(other.c1),
            r1: self.r1.min(other.r1),
        }
    }

    fn count(self) -> usize {
        (self.c1.saturating_sub(self.c0) as usize)
            .saturating_mul(self.r1.saturating_sub(self.r0) as usize)
    }

    fn rows(self) -> usize {
        if self.count() == 0 {
            0
        } else {
            (self.r1 - self.r0) as usize
        }
    }
}

/// How far a path reaches on the canvas under a transform: the bounds of its
/// control points, the length of its control polygon (`|dx| + |dy|`, each
/// subpath closed, a line along a row of the tiles' grid left out, as
/// `vello_cpu` leaves it), and how many segments and subpaths it has.
#[derive(Clone, Copy, Debug)]
struct Reach {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    length: f64,
    segments: usize,
    subpaths: usize,
}

impl Reach {
    fn of(path: &BezPath, transform: Affine) -> Reach {
        let mut reach = Reach {
            x0: f64::INFINITY,
            y0: f64::INFINITY,
            x1: f64::NEG_INFINITY,
            y1: f64::NEG_INFINITY,
            length: 0.0,
            segments: 0,
            subpaths: 0,
        };
        let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
        for &el in path.elements() {
            let points: &[kurbo::Point] = match el {
                PathEl::MoveTo(p) => {
                    reach.length += line_length(last, start);
                    start = transform * p;
                    last = start;
                    reach.subpaths += 1;
                    reach.take_in(start);
                    continue;
                }
                PathEl::LineTo(p) => {
                    let p = transform * p;
                    reach.length += line_length(last, p);
                    reach.take_in(p);
                    last = p;
                    reach.segments += 1;
                    continue;
                }
                PathEl::QuadTo(a, p) => &[a, p],
                PathEl::CurveTo(a, b, p) => &[a, b, p],
                PathEl::ClosePath => {
                    reach.length += line_length(last, start);
                    last = start;
                    continue;
                }
            };
            for &p in points {
                let p = transform * p;
                reach.length += manhattan(last, p);
                reach.take_in(p);
                last = p;
            }
            reach.segments += 1;
        }
        reach.length += line_length(last, start);
        reach
    }

    fn take_in(&mut self, p: kurbo::Point) {
        self.x0 = self.x0.min(p.x);
        self.y0 = self.y0.min(p.y);
        self.x1 = self.x1.max(p.x);
        self.y1 = self.y1.max(p.y);
    }

    /// The most tiles a fill of the path covers edges in: a tile every 4
    /// pixels of its outline, and two more each segment and subpath, for
    /// where a piece of it turns within a tile.
    fn edges(&self) -> usize {
        edge_tiles(self.length)
            .saturating_add(self.segments)
            .saturating_add(2 * self.subpaths)
    }
}

fn manhattan(a: kurbo::Point, b: kurbo::Point) -> f64 {
    (b.x - a.x).abs() + (b.y - a.y).abs()
}

/// Whether `y` runs along a row of the tiles' grid: `vello_cpu` records no
/// tile for a level line there, since it changes no row's coverage.
fn on_grid(y: f64) -> bool {
    y.rem_euclid(TILE) == 0.0
}

/// A line's length as [`Reach`] counts it: none along the grid.
fn line_length(a: kurbo::Point, b: kurbo::Point) -> f64 {
    if a.y == b.y && on_grid(a.y) {
        0.0
    } else {
        manhattan(a, b)
    }
}

/// The tiles an outline `length` pixels long passes through, as far as its
/// length alone says.
fn edge_tiles(length: f64) -> usize {
    (length / TILE).ceil() as usize
}

/// The tiles of `rect`'s border, in device pixels, within `tiles`: a side
/// along a row of the grid has none.
fn border_tiles(rect: kurbo::Rect, tiles: Tiles) -> usize {
    if tiles.count() == 0 {
        return 0;
    }
    let at = |v: f64| (v / TILE).floor().clamp(-1.0, f64::from(u32::MAX)) as i64;
    let (left, right, top, bottom) = (at(rect.x0), at(rect.x1), at(rect.y0), at(rect.y1));
    let overlap = |a0: i64, a1: i64, b0: u32, b1: u32| {
        (a1.min(i64::from(b1)) - a0.max(i64::from(b0))).max(0) as usize
    };
    let mut border = 0usize;
    for col in [left, right]
        .into_iter()
        .take(if left == right { 1 } else { 2 })
    {
        if (i64::from(tiles.c0)..i64::from(tiles.c1)).contains(&col) {
            border += overlap(top, bottom + 1, tiles.r0, tiles.r1);
        }
    }
    let sides = [(top, rect.y0), (bottom, rect.y1)];
    for (row, y) in sides.into_iter().take(if top == bottom { 1 } else { 2 }) {
        if !on_grid(y) && (i64::from(tiles.r0)..i64::from(tiles.r1)).contains(&row) {
            border += overlap(left, right + 1, tiles.c0, tiles.c1);
        }
    }
    border
}

/// `path` under `transform`, where it's one rectangle whose sides run along
/// the canvas's axes: its bounds.
fn device_rect(path: &BezPath, transform: Affine) -> Option<kurbo::Rect> {
    let mut corners = [kurbo::Point::ZERO; 5];
    let mut n = 0;
    for (i, &el) in path.elements().iter().enumerate() {
        match el {
            PathEl::MoveTo(p) if i == 0 => {
                corners[0] = transform * p;
                n = 1;
            }
            PathEl::LineTo(p) if i > 0 && n < 5 => {
                corners[n] = transform * p;
                n += 1;
            }
            PathEl::ClosePath if i + 1 == path.elements().len() && i > 0 => {}
            _ => return None,
        }
    }
    if n == 5 && corners[4] == corners[0] {
        n = 4;
    }
    if n != 4 {
        return None;
    }
    let sides_on_axes = (0..4).all(|i| {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        a.x == b.x || a.y == b.y
    });
    sides_on_axes.then(|| {
        corners[1..4]
            .iter()
            .fold(kurbo::Rect::from_points(corners[0], corners[0]), |r, &p| {
                r.union_pt(p)
            })
    })
}

/// A clip pushed and not yet popped.
#[derive(Clone, Copy, Debug)]
struct Clip {
    /// What `vello_cpu` holds for it while it's pushed, charged to memory and
    /// given back as it's popped.
    held: usize,
    /// The tiles it and the clips under it leave of the canvas.
    bounds: Tiles,
    /// Where any of them is a rectangle along the axes, where they all meet,
    /// in device pixels: the clip's edges there are its border.
    rect: Option<kurbo::Rect>,
    /// The tiles the others' edges pass through, at the most.
    edges: usize,
}

/// The stroke `set_stroke_style` set last, as far as what drawing it records
/// goes.
#[derive(Clone, Copy, Debug)]
struct StrokeReach {
    /// The line's width, in the units of the transform it's drawn under.
    width: f64,
    /// How many widths a join or an end reaches past the path: one, or half
    /// the miter limit for mitered joins.
    reach: f64,
    /// How many dashes it's cut into.
    dashes: f64,
}

pub(crate) fn simd_level() -> Level {
    #[cfg(feature = "simd")]
    {
        Level::try_detect().unwrap_or(Level::baseline())
    }
    #[cfg(not(feature = "simd"))]
    {
        Level::baseline()
    }
}

pub(crate) struct Canvas2d {
    ctx: RenderContext,
    width: u16,
    height: u16,
    /// The clips pushed and not yet popped, the innermost last.
    clips: Vec<Clip>,
    layer_depth: usize,
    panicked: bool,
    /// The transform the next path is drawn under: as `set_transform`, or a
    /// clip, a layer or an image drawn, set it last.
    transform: Affine,
    /// The stroke `set_stroke_style` set last.
    stroke: StrokeReach,
    /// Whether the paint set last is an image.
    image_paint: bool,
    /// What's recorded so far, charged to the render's memory and given back
    /// as the canvas is drawn.
    recorded: usize,
}

impl Canvas2d {
    /// A canvas `width × height`, refused past 65,535 pixels a side, the most
    /// `vello_cpu` draws (kind 4: the pure-Rust engine's alone), with
    /// [`LimitKind::Dimensions`].
    pub(crate) fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 {
            return Err(Error::InvalidViewport(
                "canvas width and height must be >= 1",
            ));
        }
        let w = u16::try_from(width).map_err(|_| Error::Limit(LimitKind::Dimensions))?;
        let h = u16::try_from(height).map_err(|_| Error::Limit(LimitKind::Dimensions))?;
        let settings = RenderSettings {
            level: simd_level(),
            num_threads: 0,
        };
        Ok(Self {
            ctx: RenderContext::new_with(w, h, settings),
            width: w,
            height: h,
            clips: Vec::new(),
            layer_depth: 0,
            panicked: false,
            transform: Affine::IDENTITY,
            stroke: StrokeReach {
                width: 1.0,
                reach: 1.0,
                dashes: 0.0,
            },
            image_paint: false,
            recorded: 0,
        })
    }

    /// The canvas's tiles, as far as the clips pushed leave them.
    fn open_tiles(&self) -> Tiles {
        self.clips.last().map_or(
            Tiles {
                c0: 0,
                r0: 0,
                c1: (f64::from(self.width) / TILE).ceil() as u32,
                r1: (f64::from(self.height) / TILE).ceil() as u32,
            },
            |clip| clip.bounds,
        )
    }

    /// The tiles of the clip's edges within `tiles`, at the most: a draw
    /// clipped records them too where it covers them.
    fn clip_edges_in(&self, tiles: Tiles) -> usize {
        let Some(clip) = self.clips.last() else {
            return 0;
        };
        clip.rect
            .map_or(0, |rect| border_tiles(rect, tiles))
            .saturating_add(clip.edges.min(tiles.within(clip.bounds).count()))
    }

    /// What a draw that covers `edges` tiles of edges within `tiles` records:
    /// no more than every tile of them, the clip's edges among them.
    fn draw_bytes(&self, tiles: Tiles, edges: usize, image_paint: bool) -> usize {
        let covered = tiles
            .count()
            .min(edges.saturating_add(self.clip_edges_in(tiles)));
        DRAW_BYTES
            .saturating_add(if image_paint { IMAGE_PAINT_BYTES } else { 0 })
            .saturating_add(TILE_BYTES.saturating_mul(covered))
            .saturating_add(ROW_BYTES.saturating_mul(tiles.rows().min(covered)))
    }

    /// What filling `path` under `transform` records.
    fn fill_bytes(&self, path: &BezPath, transform: Affine, image_paint: bool) -> usize {
        let reach = Reach::of(path, transform);
        let tiles = Tiles::of(reach.x0, reach.y0, reach.x1, reach.y1, self.open_tiles());
        self.draw_bytes(tiles, reach.edges(), image_paint)
    }

    /// What stroking `path` records: its outline is both its sides, and as far
    /// as the line reaches at each join, end and dash.
    fn stroke_bytes(&self, path: &BezPath) -> usize {
        let reach = Reach::of(path, self.transform);
        let [a, b, c, d, _, _] = self.transform.as_coeffs();
        let width = self.stroke.width * (a * a + b * b + c * c + d * d).sqrt();
        let out = width * self.stroke.reach;
        let tiles = Tiles::of(
            reach.x0 - out,
            reach.y0 - out,
            reach.x1 + out,
            reach.y1 + out,
            self.open_tiles(),
        );
        let ends = (reach.segments + 2 * reach.subpaths) as f64 + 2.0 * self.stroke.dashes;
        let edges = edge_tiles(2.0 * reach.length + 2.0 * out * ends)
            .saturating_add(2 * (reach.segments + reach.subpaths))
            .saturating_add(2 * (self.stroke.dashes as usize));
        self.draw_bytes(tiles, edges, self.image_paint)
    }

    /// Charges `bytes` about to be recorded to the render's memory.
    fn record(&mut self, bytes: usize, state: &mut RenderState) -> Result<(), Error> {
        state.keep(bytes)?;
        self.recorded = self.recorded.saturating_add(bytes);
        Ok(())
    }

    /// What the canvas holds now, its recording and its clips.
    fn held(&self) -> usize {
        self.clips
            .iter()
            .fold(self.recorded, |held, clip| held.saturating_add(clip.held))
    }

    fn run_guarded(&mut self, f: impl FnOnce(&mut RenderContext)) -> bool {
        if self.panicked {
            return false;
        }
        let ctx = &mut self.ctx;
        if catch_unwind(AssertUnwindSafe(|| f(ctx))).is_err() {
            self.panicked = true;
            return false;
        }
        true
    }

    pub(crate) const fn width(&self) -> u16 {
        self.width
    }

    pub(crate) const fn height(&self) -> u16 {
        self.height
    }

    pub(crate) fn set_anti_alias(&mut self, enabled: bool) {
        if !self.panicked {
            self.ctx
                .set_aliasing_threshold(if enabled { None } else { Some(128) });
        }
    }

    pub(crate) fn set_transform(&mut self, m: Matrix) {
        self.transform = matrix_to_affine(m);
        if !self.panicked {
            self.ctx.set_transform(self.transform);
        }
    }

    pub(crate) fn set_fill_rule(&mut self, rule: FillRule) {
        if !self.panicked {
            self.ctx.set_fill_rule(fill_rule_to_peniko(rule));
        }
    }

    pub(crate) fn set_blend_mode(&mut self, mode: &BlendState) {
        if !self.panicked {
            self.ctx.set_blend_mode(blend_to_peniko(mode));
        }
    }

    pub(crate) fn set_solid_rgba8(&mut self, [r, g, b, a]: [u8; 4]) {
        self.image_paint = false;
        if !self.panicked {
            self.ctx.reset_paint_transform();
            self.ctx.reset_tint();
            self.ctx
                .set_paint(AlphaColor::<Srgb>::from_rgba8(r, g, b, a));
        }
    }

    pub(crate) fn set_tiling_paint(&mut self, tile: Arc<VelloPixmap>, paint_transform: Matrix) {
        self.image_paint = true;
        if !self.panicked {
            self.ctx.reset_tint();
            let brush = Image {
                image: ImageSource::Pixmap(tile),
                sampler: ImageSampler {
                    x_extend: Extend::Repeat,
                    y_extend: Extend::Repeat,
                    quality: ImageQuality::Medium,
                    alpha: 1.0,
                },
            };
            self.ctx.set_paint(brush);
            self.ctx
                .set_paint_transform(matrix_to_affine(paint_transform));
        }
    }

    pub(crate) fn set_shading_paint(&mut self, shading: Arc<VelloPixmap>, paint_transform: Matrix) {
        self.image_paint = true;
        if !self.panicked {
            self.ctx.reset_tint();
            let brush = Image {
                image: ImageSource::Pixmap(shading),
                sampler: ImageSampler {
                    x_extend: Extend::Pad,
                    y_extend: Extend::Pad,
                    quality: ImageQuality::Medium,
                    alpha: 1.0,
                },
            };
            self.ctx.set_paint(brush);
            self.ctx
                .set_paint_transform(matrix_to_affine(paint_transform));
        }
    }

    /// Configures stroke geometry and dash array on `self`, returning `true`
    /// when a non-degenerate dash pattern exceeded `MAX_DASH_SEGMENTS` and was
    /// approximated as a solid stroke.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_stroke_style(
        &mut self,
        line_width: f32,
        cap: LineCap,
        join: LineJoin,
        miter_limit: f32,
        dash: &DashPattern,
        ctm_to_device: Matrix,
        path_extent: f64,
    ) -> bool {
        if self.panicked {
            return false;
        }
        // ISO 32000-2 §8.4.3.2: a line width of 0 denotes the thinnest line
        // (~1 device pixel) that can be rendered at device resolution.
        let effective_width = if line_width.abs() <= 1e-6 {
            let sx = f64::from(ctm_to_device.a).hypot(f64::from(ctm_to_device.b));
            let sy = f64::from(ctm_to_device.c).hypot(f64::from(ctm_to_device.d));
            let scale = sx.max(sy);
            if scale > 1e-6 {
                (1.0 / scale).clamp(1e-4, MAX_COORD)
            } else {
                1.0
            }
        } else {
            f64::from(line_width.abs()).min(MAX_COORD)
        };

        let mut stroke = Stroke::new(effective_width)
            .with_caps(match cap {
                LineCap::Butt => Cap::Butt,
                LineCap::Round => Cap::Round,
                LineCap::Square => Cap::Square,
            })
            .with_join(match join {
                LineJoin::Miter => Join::Miter,
                LineJoin::Round => Join::Round,
                LineJoin::Bevel => Join::Bevel,
            })
            .with_miter_limit(f64::from(miter_limit.max(1.0)).min(1_000.0));

        let mut dense_dash = false;
        self.stroke = StrokeReach {
            width: effective_width,
            reach: if matches!(join, LineJoin::Miter) {
                (stroke.miter_limit / 2.0).max(1.0)
            } else {
                1.0
            },
            dashes: 0.0,
        };
        if !dash.is_solid() {
            let mut pattern: Vec<f64> = dash
                .array
                .iter()
                .take(64)
                .map(|&v| f64::from(v.max(0.0)).min(MAX_COORD))
                .collect();
            let cycle_sum: f64 = pattern.iter().sum();
            if cycle_sum > 1e-5 {
                if path_extent / cycle_sum <= MAX_DASH_SEGMENTS {
                    // Odd-length dash arrays repeat twice per cycle in PDF (§8.4.3.6).
                    let full_cycle = if pattern.len() % 2 == 1 {
                        let clone = pattern.clone();
                        pattern.extend_from_slice(&clone);
                        cycle_sum * 2.0
                    } else {
                        cycle_sum
                    };
                    let phase = f64::from(dash.phase).rem_euclid(full_cycle);
                    self.stroke.dashes =
                        (path_extent / full_cycle + 1.0).ceil() * (pattern.len() as f64 / 2.0);
                    stroke = stroke.with_dashes(phase, pattern);
                } else {
                    dense_dash = true;
                }
            }
        }
        self.ctx.set_stroke(stroke);
        dense_dash
    }

    /// Fills `path`, what it records charged to the render's memory first.
    pub(crate) fn fill_bez_path(
        &mut self,
        path: &BezPath,
        state: &mut RenderState,
    ) -> Result<(), Error> {
        if !path.is_empty() && !self.panicked {
            self.record(
                self.fill_bytes(path, self.transform, self.image_paint),
                state,
            )?;
            self.run_guarded(|ctx| ctx.fill_path(path));
        }
        Ok(())
    }

    /// Strokes `path`, what it records charged to the render's memory first.
    pub(crate) fn stroke_bez_path(
        &mut self,
        path: &BezPath,
        state: &mut RenderState,
    ) -> Result<(), Error> {
        if !path.is_empty() && !self.panicked {
            self.record(self.stroke_bytes(path), state)?;
            self.run_guarded(|ctx| ctx.stroke_path(path));
        }
        Ok(())
    }

    /// Clips what's drawn next to `path`, what the clip holds while it's
    /// pushed (the region it leaves, and its path) charged to the render's
    /// memory first and given back as it's popped ([`Canvas2d::pop_clip`]).
    pub(crate) fn push_clip(
        &mut self,
        path: &BezPath,
        rule: FillRule,
        transform: Matrix,
        state: &mut RenderState,
    ) -> Result<(), Error> {
        self.transform = matrix_to_affine(transform);
        if self.panicked {
            return Ok(());
        }
        let reach = Reach::of(path, self.transform);
        let bounds = Tiles::of(reach.x0, reach.y0, reach.x1, reach.y1, self.open_tiles());
        let under = self.clips.last();
        let (under_rect, under_edges) = (under.and_then(|c| c.rect), under.map_or(0, |c| c.edges));
        let (rect, edges) = match device_rect(path, self.transform) {
            Some(own) => (
                Some(under_rect.map_or(own, |r| r.intersect(own))),
                under_edges.min(bounds.count()),
            ),
            None => (
                under_rect,
                under_edges
                    .saturating_add(reach.edges())
                    .min(bounds.count()),
            ),
        };
        let tiles = rect
            .map_or(0, |r| border_tiles(r, bounds))
            .saturating_add(edges)
            .min(bounds.count());
        let held = DRAW_BYTES
            .saturating_add(TILE_BYTES.saturating_mul(tiles))
            .saturating_add(ROW_BYTES.saturating_mul(bounds.rows().min(tiles)))
            .saturating_add(CLIP_ELEMENT_BYTES.saturating_mul(path.elements().len()));
        state.keep(held)?;
        let affine = self.transform;
        if self.run_guarded(|ctx| {
            ctx.set_transform(affine);
            ctx.set_fill_rule(fill_rule_to_peniko(rule));
            ctx.push_clip_path(path);
        }) {
            self.clips.push(Clip {
                held,
                bounds,
                rect,
                edges,
            });
        } else {
            state.let_go(held);
        }
        Ok(())
    }

    /// Pops the clip pushed last, giving back what it held.
    pub(crate) fn pop_clip(&mut self, state: &mut RenderState) {
        if let Some(clip) = self.clips.pop() {
            state.let_go(clip.held);
            self.run_guarded(RenderContext::pop_clip);
        }
    }

    pub(crate) fn set_mask(&mut self, mask: Option<Mask>) {
        if !self.panicked {
            match mask {
                Some(m) => self.ctx.set_mask(m),
                None => self.ctx.reset_mask(),
            }
        }
    }

    /// Starts a group's layer, what it records (its clip, where it has one)
    /// charged to the render's memory first.
    pub(crate) fn push_group_layer(
        &mut self,
        clip_path: Option<(&BezPath, FillRule, Matrix)>,
        blend_mode: &BlendState,
        opacity: f32,
        mask: Option<Mask>,
        state: &mut RenderState,
    ) -> Result<(), Error> {
        let bm = blend_to_peniko(blend_mode);
        let op = opacity.clamp(0.0, 1.0);
        self.transform = clip_path.map_or(Affine::IDENTITY, |(_, _, transform)| {
            matrix_to_affine(transform)
        });
        if self.panicked {
            return Ok(());
        }
        let clip_bytes = clip_path.map_or(0, |(path, _, _)| {
            self.fill_bytes(path, self.transform, false)
        });
        self.record(LAYER_BYTES.saturating_add(clip_bytes), state)?;
        if self.run_guarded(|ctx| {
            let clip_bez = if let Some((path, rule, transform)) = clip_path {
                ctx.set_transform(matrix_to_affine(transform));
                ctx.set_fill_rule(fill_rule_to_peniko(rule));
                Some(path)
            } else {
                ctx.set_transform(Affine::IDENTITY);
                None
            };
            ctx.push_layer(clip_bez, Some(bm), Some(op), mask, None);
        }) {
            self.layer_depth += 1;
        }
        Ok(())
    }

    pub(crate) fn pop_layer(&mut self) {
        if self.layer_depth > 0 {
            self.layer_depth -= 1;
            self.run_guarded(RenderContext::pop_layer);
        }
    }

    /// Draws an `RGBA8` image (`img_w × img_h`) placed onto PDF's `[0, 1] × [0, 1]`
    /// unit square (`y = 0` bottom, `y = 1` top) under `unit_to_device`.
    ///
    /// When `smooth_downscale` is `true` and the target device extent along X or
    /// Y is smaller than half the source dimension, iteratively box-filters the
    /// image by `2×` in premultiplied alpha so high-DPI scanned text and line
    /// art remain crisp at thumbnail scales instead of aliasing.
    ///
    /// The pixels the canvas keeps of the image until it's drawn, and what
    /// filling its place records, are charged to the render's memory before
    /// they're made.
    ///
    /// Returns `false` if the final texture dimensions exceed `u16::MAX`
    /// (`65,535` px) and could not be drawn.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the render's memory can't hold what it keeps.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_rgba_image(
        &mut self,
        rgba: Cow<'_, [u8]>,
        img_w: u32,
        img_h: u32,
        unit_to_device: Matrix,
        interpolate: bool,
        smooth_downscale: bool,
        opacity: f32,
        blend: &BlendState,
        state: &mut RenderState,
    ) -> Result<bool, Error> {
        if img_w == 0 || img_h == 0 {
            return Ok(true);
        }
        if !unit_to_device.is_finite() || unit_to_device.determinant() == 0.0 {
            return Ok(true);
        }

        let dev_w = unit_to_device.a.hypot(unit_to_device.b);
        let dev_h = unit_to_device.c.hypot(unit_to_device.d);

        let mut cur_w = img_w;
        let mut cur_h = img_h;
        let mut cur_bytes = rgba;
        let mut downsampled = false;

        if smooth_downscale && dev_w > 0.0 && dev_h > 0.0 {
            while ((cur_w as f32) > dev_w * 2.0 && cur_w >= 2)
                || ((cur_h as f32) > dev_h * 2.0 && cur_h >= 2)
            {
                let half_x = (cur_w as f32) > dev_w * 2.0 && cur_w >= 2;
                let half_y = (cur_h as f32) > dev_h * 2.0 && cur_h >= 2;
                let (next_w, next_h, next_buf) =
                    downsample_rgba_box(&cur_bytes, cur_w, cur_h, half_x, half_y);
                cur_w = next_w;
                cur_h = next_h;
                cur_bytes = Cow::Owned(next_buf);
                downsampled = true;
            }
        }

        let (Ok(w), Ok(h)) = (u16::try_from(cur_w), u16::try_from(cur_h)) else {
            return Ok(false);
        };
        if self.panicked {
            return Ok(true);
        }

        // Image pixel space `[0..w] × [0..h]` (`y` down, row 0 = top) -> PDF unit
        // square `[0..1] × [0..1]` (`y` up, `y = 1` = top):
        // x_u = x_px / w, y_u = 1.0 - y_px / h.
        let img_to_unit = Matrix::new(
            1.0 / (cur_w as f32),
            0.0,
            0.0,
            -1.0 / (cur_h as f32),
            0.0,
            1.0,
        );
        let img_to_device = img_to_unit.then(unit_to_device);
        if !img_to_device.is_finite() || img_to_device.determinant() == 0.0 {
            return Ok(true);
        }
        let xf = matrix_to_affine(img_to_device);
        let rect = kurbo::Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        let place = rect.to_path(0.1);
        let pixels = usize::from(w) * usize::from(h) * 4;
        self.record(
            self.fill_bytes(&place, xf, true).saturating_add(pixels),
            state,
        )?;
        let Some(vello_pix) = build_vello_pixmap_straight(cur_bytes.into_owned(), w, h) else {
            return Ok(true);
        };

        let use_bilinear = interpolate || (downsampled && smooth_downscale);
        let brush = Image {
            image: ImageSource::Pixmap(Arc::new(vello_pix)),
            sampler: ImageSampler {
                x_extend: Extend::Pad,
                y_extend: Extend::Pad,
                quality: if use_bilinear {
                    ImageQuality::Medium
                } else {
                    ImageQuality::Low
                },
                alpha: opacity.clamp(0.0, 1.0),
            },
        };
        let bm = blend_to_peniko(blend);
        self.transform = xf;
        self.image_paint = true;
        self.run_guarded(move |ctx| {
            ctx.set_blend_mode(bm);
            ctx.reset_paint_transform();
            ctx.reset_tint();
            ctx.set_transform(xf);
            ctx.set_paint(brush);
            ctx.fill_rect(&rect);
        });
        Ok(true)
    }

    /// Rasterizes into an internal `VelloPixmap` (premultiplied `RGBA8`), used
    /// for offscreen soft-mask groups and tiling pattern cells, giving back to
    /// the render's memory what the canvas held.
    pub(crate) fn render_to_vello_pixmap(
        mut self,
        background: Option<[u8; 4]>,
        state: &mut RenderState,
    ) -> Result<VelloPixmap, Error> {
        state.let_go(self.held());
        if self.panicked {
            return Err(Error::RasterizerPanic);
        }
        let init = match background {
            Some([r, g, b, a]) => TargetInit::Clear(AlphaColor::<Srgb>::from_rgba8(r, g, b, a)),
            None => TargetInit::Clear(AlphaColor::TRANSPARENT),
        };
        let settings = RasterizerSettings {
            render_mode: RenderMode::OptimizeSpeed,
            target_init: init,
            ..RasterizerSettings::default()
        };
        let (w, h) = (self.width, self.height);
        catch_unwind(AssertUnwindSafe(move || {
            let mut resources = Resources::new();
            let mut target = VelloPixmap::new(w, h);
            self.ctx.flush();
            self.ctx.render_with(&mut target, &mut resources, settings);
            target
        }))
        .map_err(|_| Error::RasterizerPanic)
    }

    /// Finishes rasterization and converts the output into a [`Pixmap`] in
    /// `format`, giving back to the render's memory what the canvas held.
    pub(crate) fn finish(
        self,
        background: Option<[u8; 4]>,
        format: PixelFormat,
        state: &mut RenderState,
    ) -> Result<Pixmap, Error> {
        let (w, h) = (u32::from(self.width), u32::from(self.height));
        let vello_pix = self.render_to_vello_pixmap(background, state)?;
        let premul = vello_pix.data_as_u8_slice();
        let mut out = Vec::with_capacity(premul.len());
        match format {
            PixelFormat::Rgba8Premul => out.extend_from_slice(premul),
            PixelFormat::Rgba8 => {
                for px in premul.as_chunks::<4>().0 {
                    out.extend_from_slice(&unpremul_rgba(*px));
                }
            }
            PixelFormat::Bgra8 => {
                for px in premul.as_chunks::<4>().0 {
                    let [r, g, b, a] = unpremul_rgba(*px);
                    out.extend_from_slice(&[b, g, r, a]);
                }
            }
        }
        Pixmap::from_bytes(w, h, format, out)
    }
}

/// Box-filter `2×` step in premultiplied straight-alpha `RGBA8` along `half_x`
/// and/or `half_y`, handling odd trailing columns/rows cleanly without haloing
/// transparent pixels.
fn downsample_rgba_box(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    half_x: bool,
    half_y: bool,
) -> (u32, u32, Vec<u8>) {
    let dst_w = if half_x { (src_w / 2).max(1) } else { src_w };
    let dst_h = if half_y { (src_h / 2).max(1) } else { src_h };
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0_u8; dw * dh * 4];

    for dy in 0..dh {
        let sy0 = if half_y { dy * 2 } else { dy };
        let sy1 = if half_y {
            if dy + 1 == dh {
                sh
            } else {
                (dy * 2 + 2).min(sh)
            }
        } else {
            sy0 + 1
        };
        for dx in 0..dw {
            let sx0 = if half_x { dx * 2 } else { dx };
            let sx1 = if half_x {
                if dx + 1 == dw {
                    sw
                } else {
                    (dx * 2 + 2).min(sw)
                }
            } else {
                sx0 + 1
            };

            let mut sum_pr = 0_u32;
            let mut sum_pg = 0_u32;
            let mut sum_pb = 0_u32;
            let mut sum_a = 0_u32;
            let mut count = 0_u32;

            for sy in sy0..sy1 {
                let row_base = sy * sw * 4;
                for sx in sx0..sx1 {
                    let idx = row_base + sx * 4;
                    let r = u32::from(src[idx]);
                    let g = u32::from(src[idx + 1]);
                    let b = u32::from(src[idx + 2]);
                    let a = u32::from(src[idx + 3]);
                    sum_pr += r * a;
                    sum_pg += g * a;
                    sum_pb += b * a;
                    sum_a += a;
                    count += 1;
                }
            }

            let dst_idx = (dy * dw + dx) * 4;
            if sum_a == 0 || count == 0 {
                out[dst_idx..dst_idx + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                let out_a = ((sum_a + count / 2) / count).min(255) as u8;
                let un = |sum_pc: u32| -> u8 { ((sum_pc + sum_a / 2) / sum_a).min(255) as u8 };
                out[dst_idx] = un(sum_pr);
                out[dst_idx + 1] = un(sum_pg);
                out[dst_idx + 2] = un(sum_pb);
                out[dst_idx + 3] = out_a;
            }
        }
    }
    (dst_w, dst_h, out)
}

pub(crate) fn build_vello_pixmap_straight(
    mut rgba: Vec<u8>,
    width: u16,
    height: u16,
) -> Option<VelloPixmap> {
    let expected = usize::from(width) * usize::from(height) * 4;
    if rgba.len() != expected {
        return None;
    }
    // `VelloPixmap::from_parts` asserts `rgba.capacity() % 4 == 0` via `bytemuck`.
    if !rgba.capacity().is_multiple_of(4) {
        rgba.shrink_to_fit();
    }
    catch_unwind(AssertUnwindSafe(move || {
        VelloPixmap::from_parts(
            rgba,
            width,
            height,
            vello_cpu::PixelMetadata::new(ImageAlphaType::Alpha, true),
        )
    }))
    .ok()
}

pub(crate) fn matrix_to_affine(m: Matrix) -> Affine {
    let clamp = |v: f32| {
        if v.is_finite() {
            f64::from(v).clamp(-MAX_COORD, MAX_COORD)
        } else {
            0.0
        }
    };
    Affine::new([
        clamp(m.a),
        clamp(m.b),
        clamp(m.c),
        clamp(m.d),
        clamp(m.e),
        clamp(m.f),
    ])
}

pub(crate) fn segs_to_bez_path(segs: &[Seg]) -> (BezPath, f64) {
    let mut path = BezPath::with_capacity(segs.len());
    let mut prev = kurbo::Point::ZERO;
    let mut extent = 0.0f64;
    let pt = |p: Point| {
        kurbo::Point::new(
            f64::from(p.x).clamp(-MAX_COORD, MAX_COORD),
            f64::from(p.y).clamp(-MAX_COORD, MAX_COORD),
        )
    };
    for &seg in segs {
        match seg {
            Seg::Move(p) => {
                let q = pt(p);
                prev = q;
                path.push(PathEl::MoveTo(q));
            }
            Seg::Line(p) => {
                let q = pt(p);
                extent += (q.x - prev.x).hypot(q.y - prev.y);
                prev = q;
                path.push(PathEl::LineTo(q));
            }
            Seg::Curve(a, b, p) => {
                let (qa, qb, qp) = (pt(a), pt(b), pt(p));
                extent += (qa.x - prev.x).hypot(qa.y - prev.y)
                    + (qb.x - qa.x).hypot(qb.y - qa.y)
                    + (qp.x - qb.x).hypot(qp.y - qb.y);
                prev = qp;
                path.push(PathEl::CurveTo(qa, qb, qp));
            }
            Seg::Close => path.push(PathEl::ClosePath),
        }
    }
    (path, extent)
}

pub(crate) fn outline_verbs_to_bez_path(
    verbs: &[OutlineVerb],
    glyph_to_target: Matrix,
    out: &mut BezPath,
) -> f64 {
    let mut prev = kurbo::Point::ZERO;
    let mut extent = 0.0f64;
    let map = |x: f32, y: f32| {
        let p = glyph_to_target.apply(Point::new(x, y));
        kurbo::Point::new(
            f64::from(p.x).clamp(-MAX_COORD, MAX_COORD),
            f64::from(p.y).clamp(-MAX_COORD, MAX_COORD),
        )
    };
    for &verb in verbs {
        match verb {
            OutlineVerb::MoveTo(x, y) => {
                let q = map(x, y);
                prev = q;
                out.push(PathEl::MoveTo(q));
            }
            OutlineVerb::LineTo(x, y) => {
                let q = map(x, y);
                extent += (q.x - prev.x).hypot(q.y - prev.y);
                prev = q;
                out.push(PathEl::LineTo(q));
            }
            OutlineVerb::QuadTo(cx, cy, x, y) => {
                let (qc, qp) = (map(cx, cy), map(x, y));
                extent += (qc.x - prev.x).hypot(qc.y - prev.y) + (qp.x - qc.x).hypot(qp.y - qc.y);
                prev = qp;
                out.push(PathEl::QuadTo(qc, qp));
            }
            OutlineVerb::CurveTo(cx0, cy0, cx1, cy1, x, y) => {
                let (q0, q1, qp) = (map(cx0, cy0), map(cx1, cy1), map(x, y));
                extent += (q0.x - prev.x).hypot(q0.y - prev.y)
                    + (q1.x - q0.x).hypot(q1.y - q0.y)
                    + (qp.x - q1.x).hypot(qp.y - q1.y);
                prev = qp;
                out.push(PathEl::CurveTo(q0, q1, qp));
            }
            OutlineVerb::Close => out.push(PathEl::ClosePath),
        }
    }
    extent
}

fn fill_rule_to_peniko(rule: FillRule) -> Fill {
    match rule {
        FillRule::NonZero => Fill::NonZero,
        FillRule::EvenOdd => Fill::EvenOdd,
    }
}

pub(crate) fn blend_to_peniko(mode: &BlendState) -> BlendMode {
    let mix = match mode {
        BlendState::Mode(b) => match b {
            Blend::Normal => Mix::Normal,
            Blend::Multiply => Mix::Multiply,
            Blend::Screen => Mix::Screen,
            Blend::Overlay => Mix::Overlay,
            Blend::Darken => Mix::Darken,
            Blend::Lighten => Mix::Lighten,
            Blend::ColorDodge => Mix::ColorDodge,
            Blend::ColorBurn => Mix::ColorBurn,
            Blend::HardLight => Mix::HardLight,
            Blend::SoftLight => Mix::SoftLight,
            Blend::Difference => Mix::Difference,
            Blend::Exclusion => Mix::Exclusion,
            Blend::Hue => Mix::Hue,
            Blend::Saturation => Mix::Saturation,
            Blend::Color => Mix::Color,
            Blend::Luminosity => Mix::Luminosity,
        },
        BlendState::Compatible | BlendState::Other(_) | _ => Mix::Normal,
    };
    BlendMode {
        mix,
        compose: Compose::SrcOver,
    }
}

#[cfg(test)]
mod tests {
    use pdf_objects::limits::{Bounds, BudgetExhausted};

    use super::*;
    use crate::RenderOpts;

    fn state(memory: usize) -> RenderState {
        RenderState::new(
            &RenderOpts::default(),
            Bounds::DEFAULT.with_memory(memory).budget(),
        )
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> BezPath {
        kurbo::Rect::new(x0, y0, x1, y1).to_path(0.1)
    }

    /// Each fill is charged to the render's memory before it's recorded, and
    /// what the canvas recorded is given back as it's drawn: a fan-out of
    /// one-pixel fills stops on the memory.
    #[test]
    fn what_a_canvas_records_is_charged_until_it_is_drawn() {
        let mut state = state(1 << 20);
        let mut canvas = Canvas2d::new(64, 64).unwrap();
        let dot = rect(1.5, 1.5, 2.5, 2.5);
        canvas.fill_bez_path(&dot, &mut state).unwrap();
        let one = state.budget.memory_used();
        assert!(one >= DRAW_BYTES + TILE_BYTES + ROW_BYTES, "{one}");
        let mut fills = 1;
        let err = loop {
            match canvas.fill_bez_path(&dot, &mut state) {
                Ok(()) => fills += 1,
                Err(err) => break err,
            }
        };
        assert!(
            matches!(err, Error::Budget(BudgetExhausted::Memory { .. })),
            "{err:?}"
        );
        assert_eq!(fills, (1 << 20) / one);
        canvas.render_to_vello_pixmap(None, &mut state).unwrap();
        assert_eq!(state.budget.memory_used(), 0);
    }

    /// A clip holds what it leaves until it's popped. A rectangle with its
    /// sides between tiles leaves no edges in a fill well inside it; a
    /// path's edges are charged to each fill they cross.
    #[test]
    fn a_clip_is_charged_while_pushed_and_its_edges_to_what_it_clips() {
        let mut state = state(1 << 30);
        let mut canvas = Canvas2d::new(256, 256).unwrap();
        let fill = rect(8.5, 8.5, 200.5, 200.5);
        let bare = canvas.fill_bytes(&fill, Affine::IDENTITY, false);

        canvas
            .push_clip(
                &rect(0.0, 0.0, 256.0, 256.0),
                FillRule::NonZero,
                Matrix::IDENTITY,
                &mut state,
            )
            .unwrap();
        assert!(state.budget.memory_used() > 0);
        assert_eq!(canvas.fill_bytes(&fill, Affine::IDENTITY, false), bare);
        canvas.pop_clip(&mut state);
        assert_eq!(state.budget.memory_used(), 0);

        let round = kurbo::Circle::new((128.0, 128.0), 100.0).to_path(0.1);
        canvas
            .push_clip(&round, FillRule::NonZero, Matrix::IDENTITY, &mut state)
            .unwrap();
        let held = state.budget.memory_used();
        assert!(canvas.fill_bytes(&fill, Affine::IDENTITY, false) > bare);
        canvas.set_transform(Matrix::IDENTITY);
        canvas.fill_bez_path(&fill, &mut state).unwrap();
        assert!(state.budget.memory_used() > held);
        canvas.pop_clip(&mut state);
        let recorded = state.budget.memory_used();
        assert_eq!(recorded, canvas.held());
        canvas.render_to_vello_pixmap(None, &mut state).unwrap();
        assert_eq!(state.budget.memory_used(), 0);
    }

    /// A level side along a row of the tiles' grid records no tiles, as
    /// `vello_cpu` leaves it out: a band across the canvas whose top and
    /// bottom are on the grid records the tiles of its ends, and one half a
    /// pixel off records every tile along it.
    #[test]
    fn a_level_side_along_the_grid_records_no_tiles() {
        let canvas = Canvas2d::new(256, 64).unwrap();
        let on = canvas.fill_bytes(&rect(0.5, 8.0, 200.5, 16.0), Affine::IDENTITY, false);
        let off = canvas.fill_bytes(&rect(0.5, 8.5, 200.5, 16.5), Affine::IDENTITY, false);
        assert!(on < DRAW_BYTES + 16 * (TILE_BYTES + ROW_BYTES), "{on}");
        assert!(off > DRAW_BYTES + 100 * TILE_BYTES, "{off}");
    }

    /// An image's pixels and what drawing it records are charged before
    /// they're kept, and the image isn't drawn where the memory can't hold
    /// them: an image of four times the pixels over the same place is charged
    /// four times the pixels' bytes more.
    #[test]
    fn an_images_pixels_are_charged_before_they_are_kept() {
        let draw = |side: u32, canvas: &mut Canvas2d, state: &mut RenderState| {
            let pixels = vec![200_u8; (side * side * 4) as usize];
            canvas.draw_rgba_image(
                Cow::Owned(pixels),
                side,
                side,
                Matrix::new(32.0, 0.0, 0.0, 32.0, 0.0, 0.0),
                false,
                false,
                1.0,
                &BlendState::default(),
                state,
            )
        };
        let used = |side: u32| {
            let mut roomy = state(1 << 20);
            let mut canvas = Canvas2d::new(64, 64).unwrap();
            assert!(draw(side, &mut canvas, &mut roomy).unwrap());
            roomy.budget.memory_used()
        };
        let (small, large) = (used(16), used(32));
        assert!(
            small >= 16 * 16 * 4 + DRAW_BYTES + IMAGE_PAINT_BYTES,
            "{small}"
        );
        assert_eq!(large - small, (32 * 32 - 16 * 16) * 4);

        let mut short = state(small - 1);
        let mut canvas = Canvas2d::new(64, 64).unwrap();
        assert!(matches!(
            draw(16, &mut canvas, &mut short),
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
        assert_eq!(short.budget.memory_used(), 0);
    }

    /// A group's layer, and its clip where it has one, are charged as it's
    /// pushed, and given back as the canvas is drawn.
    #[test]
    fn a_layer_is_charged_until_the_canvas_is_drawn() {
        let mut state = state(1 << 20);
        let mut canvas = Canvas2d::new(64, 64).unwrap();
        let blend = BlendState::default();
        canvas
            .push_group_layer(None, &blend, 1.0, None, &mut state)
            .unwrap();
        assert_eq!(state.budget.memory_used(), LAYER_BYTES);
        let round = kurbo::Circle::new((32.0, 32.0), 20.0).to_path(0.1);
        let clip = Some((&round, FillRule::NonZero, Matrix::IDENTITY));
        canvas
            .push_group_layer(clip, &blend, 0.5, None, &mut state)
            .unwrap();
        assert!(state.budget.memory_used() > 2 * LAYER_BYTES + DRAW_BYTES);
        canvas.pop_layer();
        canvas.pop_layer();
        canvas.render_to_vello_pixmap(None, &mut state).unwrap();
        assert_eq!(state.budget.memory_used(), 0);
    }

    /// A path is charged every tile it passes through, though its outline is
    /// short: one zigzagging across a row of the grid, a pixel a step, and
    /// back along the row, passes through the tiles on both sides of it.
    #[test]
    fn a_zigzag_is_charged_every_tile_it_passes_through() {
        let canvas = Canvas2d::new(256, 64).unwrap();
        let mut zigzag = BezPath::new();
        zigzag.move_to((0.5, 7.9));
        for step in 1..=200 {
            let y = if step % 2 == 0 { 7.9 } else { 8.1 };
            zigzag.line_to((0.5 + f64::from(step), y));
        }
        zigzag.line_to((200.5, 8.0));
        zigzag.line_to((0.5, 8.0));
        zigzag.close_path();
        let tiles = 2 * 51;
        assert!(
            canvas.fill_bytes(&zigzag, Affine::IDENTITY, false) >= DRAW_BYTES + tiles * TILE_BYTES
        );
    }
}
