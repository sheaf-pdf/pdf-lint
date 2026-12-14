//! Core zero-I/O page, Form XObject, Type 3 glyph, soft-mask, tiling-pattern,
//! OCG, annotation, and AcroForm widget rasterization engine.

pub(crate) mod annots;
pub(crate) mod mask;
pub(crate) mod ops;
pub(crate) mod sinks;
pub(crate) mod stream;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use pdf_content_streams::{Concat, FillRule, Join, Pushed, contents};
use pdf_gfx::{BlendState, Mark, MarkProps, PageGeom, Point, Rect, Seg, TransparencyGroup};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, BudgetExhausted, WORK_BYTES};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, Why};
use pdf_semantics::ocg::{OcEvent, OcState, read as read_oc_properties};
use pdf_semantics::pages::{Inheritable, Page};

use crate::canvas2d::{Canvas2d, segs_to_bez_path};
use crate::engine::annots::draw_page_annotations;
use crate::engine::mask::SoftMaskCacheKey;
use crate::engine::sinks::{Narrow, SemSinkAdapter};
use crate::engine::stream::render_stream_into;
use crate::error::Error;
use crate::fallback::{FontFallback, RenderCache};
use crate::fault::Fault;
use crate::limits::Caps;
use crate::opts::{RenderMedium, RenderOpts, RenderSummary, ResolvedViewport};
use crate::paint::ActiveColorKey;
use crate::phases::phase;
use crate::pixmap::Pixmap;
use crate::read;

pub(crate) type TileCacheKey = (ObjectId, u32, u32, u8, Option<[u8; 4]>);
pub(crate) type ImageCacheKey = (ObjectId, Option<[u8; 4]>);
pub(crate) type ColorCacheKey = (usize, usize, ActiveColorKey);

#[inline]
pub(crate) fn check_cancelled(opts: &RenderOpts) -> Result<(), Error> {
    if opts
        .stop
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
    {
        return Err(Error::Cancelled);
    }
    Ok(())
}

/// Whether the render approximates transparency group `group`
/// ([`Fault::ApproximatedGroup`]): one that isn't isolated, or is a knockout
/// group, or blends in a space other than the render's ([`is_srgb_group_cs`],
/// read only where the rest doesn't say, by `rules`).
pub(crate) fn approximates_group<'o, R: Resolve<'o> + Copy>(
    objects: R,
    group: &TransparencyGroup<'o>,
    rules: Rules,
) -> Result<bool, Unreadable> {
    Ok(!group.isolated
        || group.knockout
        || match group.color_space {
            Some(cs) => !is_srgb_group_cs(objects, cs, rules)?,
            None => false,
        })
}

/// Whether a transparency group's `/CS`, `cs_obj`, is `/DeviceRGB`, the space
/// the render blends in, so the group isn't said to be approximated: so too
/// where it names nothing, or is damaged, as a group with no `/CS` blends in
/// the page's. The space and an array's first element are each read by
/// `rules` ([`read::direct`]: one reference by PDFium's, the chain by
/// ISO's). Any other reason it doesn't read is the `Err`, as the group's own
/// does ([`TransparencyGroup::from_dict`]): what the render says it
/// approximated never rests on a read that couldn't happen.
fn is_srgb_group_cs<'o, R: Resolve<'o> + Copy>(
    objects: R,
    cs_obj: &'o Object,
    rules: Rules,
) -> Result<bool, Unreadable> {
    let Some(resolved) = read::direct(objects, cs_obj, rules)? else {
        return Ok(true);
    };
    if let Some(name) = resolved.as_name() {
        return Ok(matches!(name, b"DeviceRGB"));
    }
    if let Some(arr) = resolved.as_array()
        && let Some(first) = arr.first()
    {
        let head = read::direct(objects, first, rules)?;
        return Ok(head.is_some_and(|head| head.as_name() == Some(b"DeviceRGB")));
    }
    Ok(false)
}

/// Immutable shared context threaded through stream, soft-mask, pattern, text,
/// and annotation sub-renders.
pub(crate) struct RenderCtx<'o, 'a, O> {
    pub(crate) objects: Narrow<'o, O>,
    pub(crate) oc_state: Option<&'a OcState>,
    pub(crate) output_intent_icc: Option<&'a [u8]>,
    pub(crate) cache: &'a RenderCache,
    pub(crate) fallback: Option<&'a dyn FontFallback>,
    pub(crate) opts: &'a RenderOpts,
}

impl<'o, 'a, O: Copy> Clone for RenderCtx<'o, 'a, O> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'o, 'a, O: Copy> Copy for RenderCtx<'o, 'a, O> {}

impl<'o, 'a, O> RenderCtx<'o, 'a, O> {
    pub(crate) fn with_objects<'n, O2>(&self, objects: Narrow<'n, O2>) -> RenderCtx<'n, 'a, O2> {
        RenderCtx {
            objects,
            oc_state: self.oc_state,
            output_intent_icc: self.output_intent_icc,
            cache: self.cache,
            fallback: self.fallback,
            opts: self.opts,
        }
    }
}

/// How many events or glyphs pass between two looks at [`RenderOpts::stop`].
const POLL: u32 = 64;

pub(crate) struct RenderState {
    pub(crate) summary: RenderSummary,
    /// The call's budget, while the rasterizer's own code runs: lent to the
    /// interpreter for each content stream, and back in here for each event
    /// it hands over.
    pub(crate) budget: Budget,
    /// The constants the render's checks read ([`RenderOpts::caps`]).
    pub(crate) caps: Caps,
    /// Events and glyphs since the render last looked at its stop flag.
    polls: u32,
    /// What the scene caches below keep, charged to the budget's memory, at
    /// most half of it, and given back when they let it go.
    pub(crate) scene_memory_used: usize,
    /// What the scene caches have given back over the render, so that what a
    /// read charged while they let go is told whole
    /// ([`RenderState::charged_since`]).
    caches_let_go: usize,
    /// What the color spaces in `color_cache` hold, charged as each was
    /// prepared, and given back when the cache lets them go.
    pub(crate) color_held: usize,
    /// The bytes of glyph outlines the paths of text being drawn or clipped
    /// hold now, and the most they've held at once, which is what's charged.
    outlines_held: usize,
    outlines_peak: usize,
    pub(crate) active_streams: Vec<ObjectId>,
    pub(crate) tile_cache: HashMap<TileCacheKey, Arc<vello_cpu::Pixmap>>,
    pub(crate) image_cache: HashMap<ImageCacheKey, Arc<pdf_images::RgbaImage>>,
    pub(crate) smask_cache: HashMap<SoftMaskCacheKey, Option<vello_cpu::Mask>>,
    pub(crate) type3_stream_cache: HashMap<ObjectId, Arc<[u8]>>,
    pub(crate) color_cache: HashMap<ColorCacheKey, Option<pdf_color::PreparedSpace>>,
    pub(crate) warned_builtin_fonts: HashSet<usize>,
}

impl RenderState {
    /// A render's state, spending `budget`, the call's, moved in until the
    /// render gives it back.
    pub(crate) fn new(opts: &RenderOpts, budget: Budget) -> Self {
        Self {
            summary: RenderSummary {
                reported: true,
                ..RenderSummary::default()
            },
            budget,
            caps: opts.caps,
            polls: 0,
            scene_memory_used: 0,
            caches_let_go: 0,
            color_held: 0,
            outlines_held: 0,
            outlines_peak: 0,
            active_streams: Vec::new(),
            tile_cache: HashMap::new(),
            image_cache: HashMap::new(),
            smask_cache: HashMap::new(),
            type3_stream_cache: HashMap::new(),
            color_cache: HashMap::new(),
            warned_builtin_fonts: HashSet::new(),
        }
    }

    /// Looks at the stop flag once every [`POLL`] calls: each event and each
    /// glyph drawn.
    pub(crate) fn poll(&mut self, opts: &RenderOpts) -> Result<(), Error> {
        self.polls += 1;
        if self.polls >= POLL {
            self.polls = 0;
            check_cancelled(opts)?;
        }
        Ok(())
    }

    /// Charges `bytes` the render keeps, of file data or made from it, to the
    /// budget's memory. Where what's left can't hold them, the scene caches
    /// let go of what they keep first: they only save drawing it again.
    pub(crate) fn keep(&mut self, bytes: usize) -> Result<(), Error> {
        match self.budget.charge_memory(bytes) {
            Ok(()) => Ok(()),
            Err(_) if self.scene_memory_used > 0 => {
                self.let_go_caches();
                Ok(self.budget.charge_memory(bytes)?)
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Gives back `bytes` kept and no longer held.
    pub(crate) fn let_go(&mut self, bytes: usize) {
        self.budget.release_memory(bytes);
    }

    /// Where the budget's memory stands now, to tell what's charged after it
    /// ([`RenderState::charged_since`]).
    pub(crate) fn since(&self) -> Since {
        Since {
            used: self.budget.memory_used(),
            let_go: self.caches_let_go,
        }
    }

    /// What's been charged to the budget's memory since `since` and is still
    /// held, what the scene caches let go of meanwhile apart: what the reads
    /// since then keep, to give back when they're dropped
    /// ([`RenderState::let_go`]).
    pub(crate) fn charged_since(&self, since: Since) -> usize {
        let let_go = self.caches_let_go.saturating_sub(since.let_go);
        (self.budget.memory_used().saturating_add(let_go)).saturating_sub(since.used)
    }

    /// Lets the color spaces prepared for solid colors go
    /// ([`RenderState::color_cache`]), giving back what they held.
    pub(crate) fn let_go_colors(&mut self) {
        self.color_cache.clear();
        let held = std::mem::take(&mut self.color_held);
        self.let_go(held);
    }

    /// Runs `decode`, a decode by `pdf-images` within the budget, and gives
    /// back to its memory what the decode charged there, charging it to work
    /// instead, a unit each [`WORK_BYTES`]: what the decode made is dropped,
    /// or kept by the scene caches or the canvas, which charge what they keep,
    /// and the work bounds how much a render decodes in all, an image drawn
    /// again where the caches let it go decoded again. Where the work runs out
    /// on it, the decode fails as one that ran the budget out in `pdf-images`
    /// does.
    pub(crate) fn decode_image<T, E: From<BudgetExhausted>>(
        &mut self,
        decode: impl FnOnce(&mut Budget) -> Result<T, E>,
    ) -> Result<T, E> {
        let before = self.budget.memory_used();
        let decoded = decode(&mut self.budget);
        let spent = self.budget.memory_used().saturating_sub(before);
        self.let_go(spent);
        let charged = self.budget.charge_work((spent as u64).div_ceil(WORK_BYTES));
        match (decoded, charged) {
            (Ok(_), Err(err)) => Err(err.into()),
            (decoded, _) => decoded,
        }
    }

    /// Notes `bytes` more of glyph outlines held at once in the paths text is
    /// drawn or clipped into, charging the budget's memory as far as what's
    /// held passes the most held before.
    pub(crate) fn hold_outlines(&mut self, bytes: usize) -> Result<(), Error> {
        self.outlines_held = self.outlines_held.saturating_add(bytes);
        if self.outlines_held > self.outlines_peak {
            self.keep(self.outlines_held - self.outlines_peak)?;
            self.outlines_peak = self.outlines_held;
        }
        Ok(())
    }

    /// Notes `bytes` of glyph outlines no longer held.
    pub(crate) fn let_go_outlines(&mut self, bytes: usize) {
        self.outlines_held = self.outlines_held.saturating_sub(bytes);
    }

    /// Charges `units` of the budget's work.
    pub(crate) fn work(&mut self, units: u64) -> Result<(), Error> {
        Ok(self.budget.charge_work(units)?)
    }

    /// Charges an offscreen buffer of `width × height` pixels, a soft mask's,
    /// a stencil's filled with a pattern or a shading, a pattern's cell or a
    /// shading's grid, to the budget's memory, four bytes a pixel, before it's
    /// allocated, and gives back how many bytes that is. A group's layer isn't
    /// one: its canvas charges what it records of it.
    pub(crate) fn charge_offscreen(&mut self, width: u32, height: u32) -> Result<usize, Error> {
        let bytes = (u64::from(width) * u64::from(height))
            .checked_mul(4)
            .and_then(|b| usize::try_from(b).ok())
            .unwrap_or(usize::MAX);
        self.keep(bytes)?;
        Ok(bytes)
    }

    /// Content stream `id`, decoded within what the budget allows one stream
    /// ([`Budget::stream_limit`]), and not charged here: the interpreter charges
    /// the content it's given to the budget's memory while it reads it, and gives
    /// it back as it returns ([`pdf_gfx::interpret_with`]), so a glyph's or a
    /// pattern's content drawn many times is held once at a time; what the
    /// render's caches keep of it they charge. A stream past the budget's
    /// `stream_bytes` is refused alone ([`Why::Limit`], as
    /// [`Streams::decoded`] says); one past what's left of its memory is
    /// [`Error::Budget`] ([`RenderState::past`]). Any other refusal is
    /// `decoded`'s.
    pub(crate) fn decoded_content<'s, O: Streams>(
        &self,
        objects: &'s O,
        id: ObjectId,
    ) -> Result<std::borrow::Cow<'s, [u8]>, Decoded> {
        let limit = self.budget.stream_limit();
        match objects.decoded(id, limit) {
            Ok(bytes) if bytes.len() > limit => Err(self.past(id, None)),
            Ok(bytes) => Ok(bytes),
            Err(u) if u.why == Why::Limit => Err(self.past(id, Some(u))),
            Err(u) => Err(Decoded::Unreadable(u)),
        }
    }

    /// Why stream `id`, asked for within what the budget allows one stream
    /// ([`Budget::stream_limit`]), wasn't given whole: where what's left of the
    /// budget's memory was the lesser, or as much, its running out, at least a
    /// byte more than that asked for; else the stream past the budget's
    /// `stream_bytes` alone ([`Why::Limit`]), as `unreadable` says, or in the
    /// render's own words where none's given.
    pub(crate) fn past(&self, id: ObjectId, unreadable: Option<Unreadable>) -> Decoded {
        let room = self.budget.memory_remaining();
        if room <= self.budget.stream_bytes() {
            return Decoded::Budget(Error::Budget(BudgetExhausted::Memory {
                used: self.budget.memory_used(),
                requested: room.saturating_add(1),
                limit: self.budget.memory_limit(),
            }));
        }
        Decoded::Unreadable(unreadable.unwrap_or_else(|| {
            let limit = self.budget.stream_bytes();
            Unreadable::new(id, Why::Limit, format!("{id} R decodes past {limit} bytes"))
        }))
    }

    /// Stream `id`'s data, decoded as [`RenderState::decoded_content`] decodes
    /// it and charged to the budget's memory: data the rasterizer holds
    /// itself (a mesh's vertices).
    pub(crate) fn decoded_data<'s, O: Streams>(
        &mut self,
        objects: &'s O,
        id: ObjectId,
    ) -> Result<std::borrow::Cow<'s, [u8]>, Decoded> {
        let bytes = self.decoded_content(objects, id)?;
        // Within what was left, so the charge can't fail.
        self.keep(bytes.len()).map_err(Decoded::Budget)?;
        Ok(bytes)
    }

    /// Keeps `bytes` more in the scene caches, charged to the budget's memory.
    /// The caches keep at most half of it, so what else the render charges,
    /// its own and the other crates', always has the rest: past that, or where
    /// what's left can't hold them, they let everything go and give back what
    /// they kept first; where what's left still can't, nothing is kept and
    /// `false` says so, the entry drawn and dropped.
    pub(crate) fn keep_in_caches(&mut self, bytes: usize) -> bool {
        let most = self.budget.memory_limit() / 2;
        if bytes > most
            || bytes
                > self
                    .budget
                    .memory_remaining()
                    .saturating_add(self.scene_memory_used)
        {
            return false;
        }
        if self.scene_memory_used.saturating_add(bytes) > most {
            self.let_go_caches();
        }
        if self.keep(bytes).is_err() {
            return false;
        }
        self.scene_memory_used += bytes;
        true
    }

    /// Empties the scene caches, giving back what they kept.
    fn let_go_caches(&mut self) {
        self.tile_cache.clear();
        self.image_cache.clear();
        self.smask_cache.clear();
        self.type3_stream_cache.clear();
        self.budget.release_memory(self.scene_memory_used);
        self.caches_let_go = self.caches_let_go.saturating_add(self.scene_memory_used);
        self.scene_memory_used = 0;
    }
}

/// Where a render's budget's memory stood ([`RenderState::since`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Since {
    used: usize,
    let_go: usize,
}

/// Whether the render goes without an item whose data doesn't read, as
/// `unreadable` says, where it may go without one past what it may decode:
/// where the file broke it ([`Unreadable::goes_without`]), or it's past the
/// budget's `stream_bytes` ([`Why::Limit`]), refused alone, the rest of the
/// page drawn. An image and a mesh's data are gone without so; any other
/// reason is the caller's or the reader's own, and the render's
/// [`Error::Unreadable`].
pub(crate) fn goes_without_or_past(unreadable: &Unreadable) -> bool {
    unreadable.goes_without() || unreadable.why == Why::Limit
}

/// Why a stream the rasterizer decodes itself didn't decode: the budget's
/// memory run out, or the reader's refusal (one past the budget's
/// `stream_bytes` among them, [`Why::Limit`]).
pub(crate) enum Decoded {
    Budget(Error),
    Unreadable(Unreadable),
}

impl From<Decoded> for Error {
    fn from(decoded: Decoded) -> Error {
        match decoded {
            Decoded::Budget(err) => err,
            Decoded::Unreadable(u) => Error::Unreadable(u),
        }
    }
}

impl Deref for RenderState {
    type Target = RenderSummary;

    fn deref(&self) -> &Self::Target {
        &self.summary
    }
}

impl DerefMut for RenderState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.summary
    }
}

/// Builder-style zero-I/O rasterizer binding [`RenderOpts`] with an optional
/// shared [`RenderCache`] and [`FontFallback`] provider.
#[derive(Clone, Copy)]
pub struct Renderer<'a> {
    opts: &'a RenderOpts,
    cache: Option<&'a RenderCache>,
    fallback: Option<&'a dyn FontFallback>,
}

impl fmt::Debug for Renderer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Renderer")
            .field("opts", &self.opts)
            .field("has_cache", &self.cache.is_some())
            .field("has_fallback", &self.fallback.is_some())
            .finish()
    }
}

impl<'a> Renderer<'a> {
    /// Creates a [`Renderer`] configured with `opts`.
    #[must_use]
    pub const fn new(opts: &'a RenderOpts) -> Self {
        Self {
            opts,
            cache: None,
            fallback: None,
        }
    }

    /// Reuses a cross-page [`RenderCache`] across renders.
    #[must_use]
    pub const fn with_cache(mut self, cache: &'a RenderCache) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Attaches a [`FontFallback`] provider for unembedded fonts.
    #[must_use]
    pub const fn with_fallback(mut self, fallback: &'a dyn FontFallback) -> Self {
        self.fallback = Some(fallback);
        self
    }

    /// Attaches an optional [`FontFallback`] provider.
    #[must_use]
    pub const fn with_fallback_opt(mut self, fallback: Option<&'a dyn FontFallback>) -> Self {
        self.fallback = fallback;
        self
    }

    /// Rasterizes `page` without collecting non-fatal [`Fault`]s, spending
    /// `budget` ([`render_page`]).
    ///
    /// # Errors
    ///
    /// As [`render_page`] fails.
    pub fn render_page<'o, O>(
        &self,
        objects: O,
        catalog: Option<&'o Dict>,
        page: &Page<'o>,
        budget: &mut Budget,
    ) -> Result<(Pixmap, RenderSummary), Error>
    where
        O: Resolve<'o> + Streams + Copy,
    {
        self.render_page_with(objects, catalog, page, budget, &mut ())
    }

    /// Rasterizes `page` over `objects` with zero file I/O, reporting
    /// recoverable ISO 32000-2 departures and visual approximations to `sink`.
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Renderer::render_page`].
    pub fn render_page_with<'o, O, S>(
        &self,
        objects: O,
        catalog: Option<&'o Dict>,
        page: &Page<'o>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(Pixmap, RenderSummary), Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        let owned_cache;
        let cache = match self.cache {
            Some(c) => c,
            None => {
                owned_cache = RenderCache::new();
                &owned_cache
            }
        };
        render_page_with(
            objects,
            catalog,
            page,
            cache,
            self.fallback,
            self.opts,
            budget,
            sink,
        )
    }

    /// Rasterizes a standalone decoded [`Concat`] content stream without
    /// collecting non-fatal [`Fault`]s, spending `budget`
    /// ([`render_content`]).
    ///
    /// # Errors
    ///
    /// As [`render_content`] fails.
    pub fn render_content<'o, O>(
        &self,
        objects: O,
        content: &Concat<'_>,
        resources: Option<&'o Object>,
        geom: &PageGeom,
        budget: &mut Budget,
    ) -> Result<(Pixmap, RenderSummary), Error>
    where
        O: Resolve<'o> + Streams + Copy,
    {
        self.render_content_with(objects, content, resources, geom, budget, &mut ())
    }

    /// Rasterizes a standalone decoded [`Concat`] content stream, reporting
    /// recoverable ISO 32000-2 departures and visual approximations to `sink`.
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Renderer::render_content`].
    pub fn render_content_with<'o, O, S>(
        &self,
        objects: O,
        content: &Concat<'_>,
        resources: Option<&'o Object>,
        geom: &PageGeom,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(Pixmap, RenderSummary), Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        let owned_cache;
        let cache = match self.cache {
            Some(c) => c,
            None => {
                owned_cache = RenderCache::new();
                &owned_cache
            }
        };
        render_content_with(
            objects,
            content,
            resources,
            geom,
            cache,
            self.fallback,
            self.opts,
            budget,
            sink,
        )
    }
}

/// Rasterizes `page` without collecting non-fatal [`Fault`]s.
///
/// What the render does with the file's bytes is spent from `budget`, the
/// call's, across the page's content and the forms, patterns, soft masks and
/// Type 3 glyphs it draws, the images it decodes, and its annotations and
/// form. Of its work: what `pdf-gfx` charges for each content stream
/// interpreted (an operator, a glyph, a path segment, each
/// [`WORK_BYTES`] of content), a unit each
/// content stream drawn inside another, a unit each sample a shading
/// evaluates and each pixel a mesh shading steps over, and a unit each
/// [`WORK_BYTES`] an image decodes to. Of its
/// memory: each stream it decodes itself, what its canvases record of each
/// fill, stroke, clip, layer and image until they're drawn (a clip's until
/// it's popped), each buffer drawn offscreen, a soft mask's, a stencil's
/// filled with a pattern or a shading, a pattern's cell and a shading's grid
/// (four bytes a pixel), the outlines of the text it draws, what its scene
/// caches keep (at most half of it, given back as they let it go), and what
/// `pdf-gfx`, `pdf-color`, `pdf-annots` and `pdf-forms` charge; an image's
/// pixels are charged as a canvas or the caches keep them. A host that draws
/// a page in tiles under one budget passes the same one to each. An offscreen
/// buffer stays charged until the render returns, a bound on what a page
/// composites in all, so what its masks and cells cost grows with the
/// resolution it's drawn at: a page of many soft masks that needs a fraction
/// of [`Bounds::DEFAULT`](pdf_objects::limits::Bounds::DEFAULT)'s memory at 72
/// dpi can need more than all of it at 300 dpi.
///
/// It draws at most [`MAX_PIXELS`](crate::MAX_PIXELS) (7680 × 4320) in one
/// call, and the pure-Rust engine no more than 65,535 pixels a side; a larger
/// picture is drawn in tiles ([`Viewport::Tile`](crate::Viewport::Tile)).
///
/// # Errors
///
/// Returns [`Error::InvalidViewport`] on an invalid viewport, [`Error::Limit`]
/// on one past [`MAX_PIXELS`](crate::MAX_PIXELS) (refused before anything is
/// allocated) or a side past what the engine draws, or layers nested past
/// [`LAYER_DEPTH`](crate::LAYER_DEPTH), [`Error::Cancelled`] when stopped,
/// [`Error::Budget`] when the budget runs out on what the rasterizer spends
/// itself (or the error of the crate whose charge ran it out, such as
/// [`Error::Gfx`]), and [`Error::Unreadable`] on unreadable objects/streams
/// (one past the budget's `stream_bytes` among them, refused alone).
pub fn render_page<'o, O>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &Page<'o>,
    cache: &RenderCache,
    fallback: Option<&dyn FontFallback>,
    opts: &RenderOpts,
    budget: &mut Budget,
) -> Result<(Pixmap, RenderSummary), Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    render_page_with(
        objects,
        catalog,
        page,
        cache,
        fallback,
        opts,
        budget,
        &mut (),
    )
}

/// Rasterizes `page` over `objects` with zero file I/O, spending `budget`
/// ([`render_page`]), reporting recoverable ISO 32000-2 departures and visual
/// approximations to `sink`.
///
/// Passing `&mut ()` disables fault collection and produces the exact same
/// [`Pixmap`], [`RenderSummary`], and [`Error`]s as any active sink.
///
/// # Errors
///
/// As [`render_page`] fails.
#[allow(clippy::too_many_arguments)]
pub fn render_page_with<'o, O, S>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &Page<'o>,
    cache: &RenderCache,
    fallback: Option<&dyn FontFallback>,
    opts: &RenderOpts,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<(Pixmap, RenderSummary), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    check_cancelled(opts)?;
    let mut geom = PageGeom::from_page(page);
    if let Some(dict) = page.dict {
        geom = geom.with_page_boxes(objects, dict, opts.rules);
    }
    let resolved_vp = opts
        .viewport
        .resolve_within(&geom, opts.rules, opts.caps.pixels)?;
    phase!(
        DEBUG,
        "render_page",
        width = resolved_vp.width,
        height = resolved_vp.height
    );
    // The budget is the render's until it returns, however it ends.
    let mut state = RenderState::new(opts, budget.take());
    let drawn = draw_page(
        objects,
        catalog,
        page,
        &geom,
        &resolved_vp,
        cache,
        fallback,
        opts,
        &mut state,
        sink,
    );
    *budget = state.budget.take();
    Ok((drawn?, state.summary))
}

#[allow(clippy::too_many_arguments)]
fn draw_page<'o, O, S>(
    objects: O,
    catalog: Option<&'o Dict>,
    page: &Page<'o>,
    geom: &PageGeom,
    resolved_vp: &ResolvedViewport,
    cache: &RenderCache,
    fallback: Option<&dyn FontFallback>,
    opts: &RenderOpts,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<Pixmap, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let oc_state = load_oc_state(objects, catalog, opts, sink)?;
    // The profile device colors are drawn through, held and charged for the
    // render. One gone without on the way to it is told: its data broken in
    // the file, through a filter the reader doesn't take, or past what the
    // budget allows one stream.
    let output_intent = match catalog {
        Some(catalog) => {
            pdf_color::output_intent(&objects, catalog, opts.rules, &mut state.budget)?
        }
        None => pdf_color::OutputIntent::default(),
    };
    for passed in &output_intent.passed {
        sink.fault(Place::new(Some(passed.id), None), Fault::SkippedStream);
        state.approximated = true;
    }
    let output_intent_icc = (output_intent.profile.as_ref()).map(|(_, data)| &data[..]);
    let ctx = RenderCtx {
        objects: Narrow::new(objects),
        oc_state: oc_state.as_ref(),
        output_intent_icc,
        cache,
        fallback,
        opts,
    };

    let mut canvas = Canvas2d::new(resolved_vp.width, resolved_vp.height)?;

    let crop_segs = rect_to_segs(geom.crop_box);
    let (crop_bez, _) = segs_to_bez_path(&crop_segs);
    canvas.set_anti_alias(opts.anti_alias.paths);
    canvas.push_clip(
        &crop_bez,
        FillRule::NonZero,
        resolved_vp.page_to_device,
        state,
    )?;

    let page_group = page
        .dict
        .map(|d| TransparencyGroup::from_dict(objects, d))
        .transpose()?
        .flatten();
    if let Some(ref g) = page_group
        && approximates_group(ctx.objects, g, opts.rules)?
    {
        sink.fault(Place::new(page.id, None), Fault::ApproximatedGroup);
        state.approximated = true;
    }
    let pushed_page_group = if page_group.is_some_and(|g| g.isolated) {
        canvas.push_group_layer(None, &BlendState::default(), 1.0, None, state)?;
        true
    } else {
        false
    };

    let concat = page_content(objects, page.dict, opts, state, sink)?;
    if concat.stream_count() > 0 {
        let page_resources = page.attribute(Inheritable::Resources).map(|a| a.value);
        let stream_summary = render_stream_into(
            &ctx,
            &concat,
            page_resources,
            resolved_vp.page_to_device,
            0,
            None,
            &mut canvas,
            state,
            sink,
        );
        if let Err(err) = stream_summary {
            if pushed_page_group {
                canvas.pop_layer();
            }
            canvas.pop_clip(state);
            return Err(err);
        }
        state.gfx = stream_summary?;
    }
    // Let go as the interpreter gave it back, before the annotations are drawn.
    drop(concat);

    if pushed_page_group {
        canvas.pop_layer();
    }

    if (opts.draw.annots || opts.draw.forms)
        && let Some(page_dict) = page.dict
    {
        draw_page_annotations(
            &ctx,
            catalog,
            page_dict,
            page.id,
            resolved_vp.page_to_device,
            &mut canvas,
            state,
            sink,
        )?;
    }

    check_cancelled(opts)?;
    canvas.pop_clip(state);
    canvas.finish(opts.background, opts.format, state)
}

/// Rasterizes a standalone decoded [`Concat`] content stream (such as a Form
/// XObject, synthesized appearance stream, or `Canvas` output) without
/// collecting non-fatal [`Fault`]s, spending `budget` as [`render_page`]
/// spends one.
///
/// # Errors
///
/// As [`render_page`] fails.
#[allow(clippy::too_many_arguments)]
pub fn render_content<'o, O>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    geom: &PageGeom,
    cache: &RenderCache,
    fallback: Option<&dyn FontFallback>,
    opts: &RenderOpts,
    budget: &mut Budget,
) -> Result<(Pixmap, RenderSummary), Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    render_content_with(
        objects,
        content,
        resources,
        geom,
        cache,
        fallback,
        opts,
        budget,
        &mut (),
    )
}

/// Rasterizes a standalone decoded [`Concat`] content stream, spending
/// `budget` ([`render_content`]), reporting recoverable ISO 32000-2 departures
/// and visual approximations to `sink`.
///
/// # Errors
///
/// Same error conditions as [`render_content`].
#[allow(clippy::too_many_arguments)]
pub fn render_content_with<'o, O, S>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    geom: &PageGeom,
    cache: &RenderCache,
    fallback: Option<&dyn FontFallback>,
    opts: &RenderOpts,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<(Pixmap, RenderSummary), Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    check_cancelled(opts)?;
    let resolved_vp = opts
        .viewport
        .resolve_within(geom, opts.rules, opts.caps.pixels)?;
    phase!(
        DEBUG,
        "render_content",
        width = resolved_vp.width,
        height = resolved_vp.height
    );
    let ctx = RenderCtx {
        objects: Narrow::new(objects),
        oc_state: None,
        output_intent_icc: None,
        cache,
        fallback,
        opts,
    };
    let canvas = Canvas2d::new(resolved_vp.width, resolved_vp.height)?;
    // The budget is the render's until it returns, however it ends.
    let mut state = RenderState::new(opts, budget.take());

    let drawn = draw_content(
        &ctx,
        content,
        resources,
        geom,
        &resolved_vp,
        canvas,
        &mut state,
        sink,
    );
    *budget = state.budget.take();
    Ok((drawn?, state.summary))
}

#[allow(clippy::too_many_arguments)]
fn draw_content<'o, O, S>(
    ctx: &RenderCtx<'o, '_, O>,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    geom: &PageGeom,
    resolved_vp: &ResolvedViewport,
    mut canvas: Canvas2d,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<Pixmap, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let crop_segs = rect_to_segs(geom.crop_box);
    let (crop_bez, _) = segs_to_bez_path(&crop_segs);
    canvas.set_anti_alias(ctx.opts.anti_alias.paths);
    canvas.push_clip(
        &crop_bez,
        FillRule::NonZero,
        resolved_vp.page_to_device,
        state,
    )?;

    state.gfx = render_stream_into(
        ctx,
        content,
        resources,
        resolved_vp.page_to_device,
        0,
        None,
        &mut canvas,
        state,
        sink,
    )?;

    check_cancelled(ctx.opts)?;
    canvas.pop_clip(state);
    canvas.finish(ctx.opts.background, ctx.opts.format, state)
}

/// A page's content: the streams its `/Contents` names, as PDFium reads it
/// ([`contents`]), joined with a space between each, within what the budget
/// allows one stream as the render stands ([`Join::for_budget`]), and not
/// charged here: the interpreter charges the content it's given to the
/// budget's memory while it reads it, and gives it back as it returns
/// ([`pdf_gfx::interpret_with`]), and the render lets the content go then,
/// before it draws the page's annotations. Each element is a unit
/// of the render's work and a look at its stop flag, which is what bounds an
/// array of elements that name nothing.
///
/// An element that's no stream is an empty one, its place kept, and untold:
/// the file's reading tells its damage. A stream whose data the file broke,
/// or through a filter the reader doesn't take, is an empty one too
/// ([`Join::push_or_empty`]), and so is an element, or `/Contents` itself,
/// whose own object is in an object stream through one
/// ([`Join::push_without`]): each told once the streams are joined, in their
/// order ([`Fault::SkippedStream`]), and the render marked approximated.
///
/// # Errors
///
/// [`Error::Unreadable`] where `/Contents`, an element or a stream's data
/// doesn't read for a reason that isn't the file's, and where a stream takes
/// the joined content past the budget's `stream_bytes` ([`Why::Limit`], at
/// that stream); [`Error::Budget`] where it's what's left of the budget's
/// memory the content is past, or its work runs out; [`Error::Cancelled`].
fn page_content<'o, O, S>(
    objects: O,
    page_dict: Option<&'o Dict>,
    opts: &RenderOpts,
    state: &mut RenderState,
    sink: &mut S,
) -> Result<Concat<'static>, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let mut join = Join::for_budget(&state.budget);
    let Some(written) = page_dict.and_then(|dict| dict.get(b"Contents")) else {
        return Ok(join.finish());
    };
    // The most the joined content may come to: nothing is charged, or let
    // go, while it's joined.
    let cap = join.room();
    for element in contents(objects, written, opts.rules) {
        check_cancelled(opts)?;
        state.work(1)?;
        let (id, pushed) = match element {
            Ok(Some(id)) => (id, join.push_or_empty(&objects, id)),
            // No stream: an empty one. Where the space before it is past the
            // cap it's passed over: the next stream is refused there by its
            // own number, and with none after it the page's content fit.
            Ok(None) => {
                let _ = join.push(&[]);
                continue;
            }
            // An element, or `/Contents` itself, whose object the file broke
            // so, in an object stream through a filter the reader doesn't
            // take, is gone without as a stream whose data is: an empty one,
            // told with them. Any other reason is the caller's.
            Err(unreadable) => (unreadable.id, join.push_without(unreadable)),
        };
        match pushed {
            Ok(()) => {}
            Err(Pushed::Decode(unreadable)) => return Err(Error::Unreadable(unreadable)),
            // Past the cap, which is the budget's stream limit; and any other
            // refusal, which leaves the page unread as that does. The join
            // keeps no reader's words for a limit, so they're the render's.
            Err(_) => {
                let words = format!("{id} R takes the page's content past {cap} bytes");
                let past = Unreadable::new(id, Why::Limit, words);
                return Err(state.past(id, Some(past)).into());
            }
        }
    }
    let content = join.finish();
    for undecoded in content.undecoded() {
        sink.fault(Place::new(Some(undecoded.id), None), Fault::SkippedStream);
        state.approximated = true;
    }
    Ok(content)
}

fn load_oc_state<'o, O, S>(
    objects: O,
    catalog: Option<&'o Dict>,
    opts: &RenderOpts,
    sink: &mut S,
) -> Result<Option<OcState>, Error>
where
    O: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(cat) = catalog else {
        return Ok(None);
    };
    let mut ssink = SemSinkAdapter(sink);
    let Some(props) = read_oc_properties(objects, cat, opts.rules, &mut ssink)? else {
        return Ok(None);
    };
    let event = match opts.medium {
        RenderMedium::Display => OcEvent::View,
        RenderMedium::Print => OcEvent::Print,
    };
    Ok(Some(props.default_state_for_event(event, opts.rules)))
}

pub(crate) fn is_mark_hidden_by_oc<'a, R: Resolve<'a> + Copy>(
    objects: R,
    mark: &Mark,
    oc_state: Option<&OcState>,
) -> Result<bool, Error> {
    let Some(oc) = oc_state else {
        return Ok(false);
    };
    if mark.tag != b"OC" {
        return Ok(false);
    }
    let narrow = Narrow::new(objects);
    if let Some(oid) = mark.oc {
        let oc_obj = Object::from(oid);
        return Ok(!oc.is_visible(narrow, &oc_obj)?);
    }
    if let Some(dict) = mark.props.as_ref().and_then(MarkProps::dict) {
        let inline_obj = Object::from(dict.clone());
        return Ok(!oc.is_visible(narrow, &inline_obj)?);
    }
    Ok(false)
}

pub(crate) fn rect_to_segs(r: Rect) -> [Seg; 6] {
    [
        Seg::Move(Point::new(r.x0, r.y0)),
        Seg::Line(Point::new(r.x1, r.y0)),
        Seg::Line(Point::new(r.x1, r.y1)),
        Seg::Line(Point::new(r.x0, r.y1)),
        Seg::Line(Point::new(r.x0, r.y0)),
        Seg::Close,
    ]
}

pub(crate) fn clamp_device_rect(r: Rect, vp_w: u32, vp_h: u32) -> Option<(u32, u32, u32, u32)> {
    if !r.is_finite() {
        return None;
    }
    let x0 = r.x0.floor().max(0.0);
    let y0 = r.y0.floor().max(0.0);
    let x1 = r.x1.ceil().min(vp_w as f32);
    let y1 = r.y1.ceil().min(vp_h as f32);
    if !(x0 < x1 && y0 < y1) {
        return None;
    }
    Some((x0 as u32, y0 as u32, x1 as u32, y1 as u32))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::WithStreams;
    use pdf_objects::limits::Bounds;

    use super::*;

    fn state(memory: usize) -> RenderState {
        let mut state = RenderState::new(
            &RenderOpts::default(),
            Bounds::DEFAULT.with_memory(memory).budget(),
        );
        state.budget.charge_memory(10).unwrap();
        state
    }

    /// The scene caches keep at most half the budget's memory: past that they
    /// let everything go and give back what they kept first, and what's more
    /// than half, or more than what's left with what they keep, isn't kept,
    /// nothing changed. What else the render keeps has the rest, the caches
    /// letting go to make room for it.
    #[test]
    fn the_scene_caches_keep_within_half_the_budget_and_give_back_what_they_let_go() {
        let mut state = state(220);
        let id = ObjectId::new(1, 0);
        let used = |state: &RenderState| (state.budget.memory_used(), state.scene_memory_used);
        assert!(state.keep_in_caches(60));
        state.type3_stream_cache.insert(id, Arc::from(&b"x"[..]));
        assert_eq!(used(&state), (70, 60));
        // Up to half, 110, they keep it all.
        assert!(state.keep_in_caches(50));
        assert_eq!(used(&state), (120, 110));
        // Past it, the caches are emptied, their 110 given back.
        assert!(state.keep_in_caches(40));
        assert!(state.type3_stream_cache.is_empty());
        assert_eq!(used(&state), (50, 40));
        // More than half is never kept: nothing changes.
        state.type3_stream_cache.insert(id, Arc::from(&b"x"[..]));
        assert!(!state.keep_in_caches(111));
        assert_eq!(state.type3_stream_cache.len(), 1);
        assert_eq!(used(&state), (50, 40));
        // Nor more than what's left with what they keep.
        state.keep(150).unwrap();
        assert!(!state.keep_in_caches(61));
        assert_eq!(state.type3_stream_cache.len(), 1);
        assert_eq!(used(&state), (200, 40));
        // Where what's left can't hold what else the render keeps, the
        // caches let go for it; where that isn't enough, nothing changes.
        state.keep(30).unwrap();
        assert!(state.type3_stream_cache.is_empty());
        assert_eq!(used(&state), (190, 0));
        assert!(matches!(
            state.keep(31),
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
        assert_eq!(used(&state), (190, 0));
        state.let_go(180);
        assert_eq!(used(&state), (10, 0));
    }

    /// What's charged since a mark is told whole across the scene caches
    /// letting go meanwhile; and what the solid colors' spaces hold is given
    /// back when their cache lets them go.
    #[test]
    fn what_a_read_holds_is_told_across_the_caches_letting_go() {
        let mut state = state(110);
        assert!(state.keep_in_caches(50));
        let since = state.since();
        state.keep(20).unwrap();
        assert_eq!(state.charged_since(since), 20);
        // The caches let their 50 go to make room for 40: what's charged
        // since is still the 60 kept.
        state.keep(40).unwrap();
        assert_eq!(
            (state.budget.memory_used(), state.scene_memory_used),
            (70, 0)
        );
        assert_eq!(state.charged_since(since), 60);
        state.let_go(60);
        assert_eq!(state.charged_since(since), 0);
        state.keep(30).unwrap();
        state.color_held = 30;
        state
            .color_cache
            .insert((0, 0, ActiveColorKey::DeviceRgb), None);
        state.let_go_colors();
        assert!(state.color_cache.is_empty());
        assert_eq!((state.budget.memory_used(), state.color_held), (10, 0));
    }

    /// What an image's decode charged to memory is given back and charged to
    /// work instead, a unit each 64 bytes.
    #[test]
    fn an_images_decode_is_charged_to_work_not_memory() {
        let mut state = state(1 << 20);
        let work = state.budget.work_used();
        let decoded = state.decode_image(|budget| budget.charge_memory(1_000).map(|()| 7));
        assert_eq!(decoded, Ok(7));
        assert_eq!(state.budget.memory_used(), 10);
        assert_eq!(state.budget.work_used() - work, 16);
        // Where the work can't hold it, the decode fails on the budget.
        let mut short = RenderState::new(
            &RenderOpts::default(),
            Bounds::DEFAULT.with_work(15).budget(),
        );
        let decoded = short.decode_image(|budget| budget.charge_memory(1_000).map(|()| 7));
        assert!(matches!(decoded, Err(BudgetExhausted::Work { .. })));
        assert_eq!(short.budget.memory_used(), 0);
    }

    /// Outlines are charged as far as what's held at once passes the most
    /// held before.
    #[test]
    fn outlines_are_charged_at_the_most_held_at_once() {
        let mut state = state(10 + 150);
        state.hold_outlines(100).unwrap();
        state.let_go_outlines(100);
        state.hold_outlines(60).unwrap();
        assert_eq!(state.budget.memory_used(), 110);
        state.hold_outlines(60).unwrap();
        assert_eq!(state.budget.memory_used(), 130);
        state.let_go_outlines(120);
        state.hold_outlines(150).unwrap();
        assert_eq!(state.budget.memory_used(), 160);
        assert!(matches!(
            state.hold_outlines(1),
            Err(Error::Budget(BudgetExhausted::Memory { requested: 1, .. }))
        ));
    }

    /// An offscreen buffer is charged four bytes a pixel, and one past the
    /// budget's memory stops the render.
    #[test]
    fn an_offscreen_buffer_is_charged_four_bytes_a_pixel() {
        let mut state = state(10 + 400);
        state.charge_offscreen(10, 10).unwrap();
        assert_eq!(state.budget.memory_used(), 410);
        assert!(matches!(
            state.charge_offscreen(1, 1),
            Err(Error::Budget(BudgetExhausted::Memory {
                used: 410,
                requested: 4,
                limit: 410,
            }))
        ));
        assert!(matches!(
            state.charge_offscreen(u32::MAX, u32::MAX),
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
    }

    /// A content stream is decoded within what one stream may come to and
    /// what's left of the memory, and not charged; past the first it's
    /// refused alone, past the second the budget's run out. Data the
    /// rasterizer holds itself is charged.
    #[test]
    fn a_stream_is_decoded_within_what_the_budget_has_left() {
        let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let provider = WithStreams::new(&objects, |_, limit| {
            if limit < 100 {
                Err(Unreadable::new(ObjectId::new(7, 0), Why::Limit, "past"))
            } else {
                Ok(vec![b'x'; 100])
            }
        });
        let id = ObjectId::new(7, 0);
        let mut state = RenderState::new(
            &RenderOpts::default(),
            Bounds::DEFAULT
                .with_stream_bytes(150)
                .with_memory(299)
                .budget(),
        );
        assert_eq!(
            state.decoded_content(&provider, id).ok().map(|b| b.len()),
            Some(100)
        );
        assert_eq!(state.budget.memory_used(), 0);
        // What's held leaves 98 of the 299.
        state.keep(201).unwrap();
        assert!(matches!(
            state.decoded_content(&provider, id),
            Err(Decoded::Budget(Error::Budget(BudgetExhausted::Memory {
                used: 201,
                requested: 99,
                limit: 299,
            })))
        ));
        state.let_go(201);
        assert!(state.decoded_data(&provider, id).is_ok());
        assert!(state.decoded_data(&provider, id).is_ok());
        assert_eq!(state.budget.memory_used(), 200);
        assert!(matches!(
            state.decoded_data(&provider, id),
            Err(Decoded::Budget(_))
        ));
        // A stream past `stream_bytes` with memory to spare is refused alone.
        let mut state = RenderState::new(
            &RenderOpts::default(),
            Bounds::DEFAULT.with_stream_bytes(99).budget(),
        );
        assert!(matches!(
            state.decoded_data(&provider, id),
            Err(Decoded::Unreadable(u)) if u.why == Why::Limit
        ));
        assert_eq!(state.budget.memory_used(), 0);
    }
}
