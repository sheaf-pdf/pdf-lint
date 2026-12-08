//! Resource caps enforced before allocating framebuffers, offscreen group/mask
//! layers, tiling pattern cells, or shading meshes.

use pdf_objects::limits::Bounds;

/// Which [`Limits`] cap refused a rendering operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum LimitKind {
    /// Target viewport or offscreen side length exceeded [`Limits::max_width`] /
    /// [`Limits::max_height`] (or `u16::MAX`, `65,535`).
    #[error("dimensions exceed maximum allowed side length")]
    Dimensions,
    /// Target viewport or offscreen pixel count (`width * height`) exceeded
    /// [`Limits::max_pixels`].
    #[error("pixel count exceeds maximum allowed pixels")]
    Pixels,
    /// Target framebuffer byte size (`width * height * 4`) exceeded
    /// [`Limits::max_pixmap_bytes`].
    #[error("framebuffer byte size exceeds maximum allowed bytes")]
    PixmapBytes,
    /// Nested transparency group, soft-mask, tiling-pattern, or Type 3 recursion
    /// exceeded [`Limits::max_layer_depth`].
    #[error("nested layer or stream depth exceeds maximum")]
    LayerDepth,
    /// Tiling pattern cell pixel count exceeded [`Limits::max_tile_pixels`].
    #[error("tiling pattern cell pixel count exceeds maximum")]
    PatternCells,
    /// Shading pixel grid or mesh evaluation budget exceeded
    /// [`Limits::max_shading_samples`].
    #[error("shading sample or mesh budget exceeds maximum")]
    ShadingSamples,
    /// Annotation count on the page exceeded [`Limits::max_annots`].
    #[error("page annotation count exceeds maximum")]
    Annotations,
    /// Offscreen layer, pattern, shading, or mask byte budget exceeded
    /// [`Limits::max_scene_bytes`].
    #[error("offscreen scene memory exceeds maximum")]
    SceneBytes,
}

/// Resource limits for page, Form XObject, and appearance rasterization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum viewport or offscreen layer width in pixels (`<= 65,535`).
    pub max_width: u32,
    /// Maximum viewport or offscreen layer height in pixels (`<= 65,535`).
    pub max_height: u32,
    /// Maximum pixel count (`width * height`) per rendered pixmap.
    pub max_pixels: u64,
    /// Maximum framebuffer byte size (`width * height * 4`).
    pub max_pixmap_bytes: usize,
    /// Maximum nested layer/group/soft-mask/pattern/Type 3 recursion depth.
    pub max_layer_depth: usize,
    /// Maximum width or height (in device pixels, `<= 65,535`) of a rasterized
    /// tiling-pattern cell (`2,048` by default); larger cells are clamped to
    /// this side length and mark [`crate::RenderSummary::approximated`].
    pub max_tile_side: u32,
    /// Maximum pixel count (`tile_w * tile_h`, `4,194,304` by default) of a
    /// rasterized tiling-pattern cell.
    pub max_tile_pixels: u64,
    /// Maximum pixel grid area (`grid_w * grid_h`) evaluated at 1:1 resolution
    /// per shading paint before proportional downsampling, and maximum Gouraud
    /// mesh triangle budget (`1,048,576` by default).
    pub max_shading_samples: u32,
    /// Maximum total bytes retained across per-render offscreen caches (tiling
    /// pattern cells, decoded XObject images, soft masks, and Type 3 glyph
    /// streams) or a single offscreen buffer (`128 MiB` by default).
    pub max_scene_bytes: usize,
    /// Maximum annotations evaluated per page (`4,096` by default).
    pub max_annots: usize,
    /// The bounds each image's decoding (`pdf-images`), each fallback font
    /// program opened, and each color space, §7.10 function and
    /// optional-content read (`pdf-color`, `pdf-semantics`) is given a fresh
    /// budget of, and an ICC profile or a shading's sample data is decoded
    /// within (their `stream_bytes`); [`Bounds::DEFAULT`] by default. Its
    /// `work` and `memory` bound, too, the render's own counts across its
    /// content streams: the operators and the glyphs it draws (2,000,000 each
    /// at the most), the content bytes interpreted (256 MiB, a unit of work
    /// each 64) and the bytes decompressed (128 MiB). Each content stream's
    /// interpretation (`pdf-gfx`, with the fonts it reads) is given a budget
    /// of them whose work is no more than what's left of those counts and
    /// 2,000,000 path segments, and whose memory no more than what's left to
    /// decompress and those segments held.
    pub bounds: Bounds,
    /// Annotation inspection & appearance limits (`pdf-annots`).
    pub annots: pdf_annots::Limits,
    /// Interactive form tree & widget appearance limits (`pdf-forms`).
    pub forms: pdf_forms::Limits,
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The most operators one render's visitor sees across its content streams,
/// where the bounds' work isn't less.
pub(crate) const OPERATORS: usize = 2_000_000;

/// The most glyphs one render draws, where the bounds' work isn't less.
pub(crate) const GLYPHS: usize = 2_000_000;

/// The most content bytes one render interprets across its content streams,
/// where the bounds' work, a unit each 64 bytes, isn't less.
pub(crate) const INTERPRETED: usize = 256 << 20;

/// The most bytes one render decompresses across its content streams, where
/// the bounds' memory isn't less.
pub(crate) const DECOMPRESSED: usize = 128 << 20;

/// The path segments one content stream's interpretation may paint, and hold
/// at once, beside what's left of the render's own counts.
pub(crate) const SEGMENTS: usize = 2_000_000;

impl Limits {
    /// Default production resource caps (`16,384 × 16,384` max side,
    /// `67,108,864` max pixels, `256 MiB` max framebuffer, `128 MiB` scene
    /// cache cap).
    pub const DEFAULT: Self = Self {
        max_width: 16_384,
        max_height: 16_384,
        max_pixels: 67_108_864,
        max_pixmap_bytes: 268_435_456,
        max_layer_depth: 32,
        max_tile_side: 2_048,
        max_tile_pixels: 4_194_304,
        max_shading_samples: 1_048_576,
        max_scene_bytes: 134_217_728,
        max_annots: 4_096,
        bounds: Bounds::DEFAULT,
        annots: pdf_annots::Limits::DEFAULT,
        forms: pdf_forms::Limits::DEFAULT,
    };
}
