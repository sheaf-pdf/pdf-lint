//! The constants a render stops at, and what refused it ([`LimitKind`]).
//!
//! What a file's bytes drive (the content interpreted, the streams and images
//! decoded, the offscreen layers, pattern cells and shadings drawn, the
//! annotations and the form read) is spent from the
//! [`Budget`](pdf_objects::limits::Budget) the render is given; the rest are
//! constants: [`MAX_PIXELS`], the most a render draws in one call, a rule of
//! the API; and [`LAYER_DEPTH`], [`TILE_SIDE`] and [`SHADING_SAMPLES`], what
//! this engine draws a nested layer, a pattern's cell or a shading at, numbers
//! of ours. The pure-Rust engine also draws no more than 65,535 pixels a side,
//! as its 2D rasterizer can't.

use crate::error::Error;

/// The most pixels a render draws in one call: 7680 × 4320, the area of an 8K
/// screen (a rule of the API). It's a cap on the area, not on either side, the
/// same for every engine; a larger picture is drawn in tiles
/// ([`Viewport::Tile`](crate::Viewport::Tile)). A viewport past it is refused
/// as it's resolved ([`Viewport::resolve`](crate::Viewport::resolve)), before
/// any buffer is allocated, with [`LimitKind::Pixels`].
pub const MAX_PIXELS: u64 = 7680 * 4320;

/// How deep transparency groups, soft masks, tiling patterns and Type 3
/// glyphs nest in a render: a number of ours, as each holds an offscreen layer
/// and a frame of the stack while those inside it draw (kind 4). A soft mask,
/// a pattern or a glyph past it isn't drawn
/// ([`Fault::LayerDepthExceeded`](crate::Fault::LayerDepthExceeded)); a group
/// or a content stream past it stops the render ([`LimitKind::LayerDepth`]).
pub const LAYER_DEPTH: usize = 32;

/// The most pixels a side a tiling pattern's cell is drawn at: a number of
/// ours (kind 4). A cell that would be larger on the device is drawn at this
/// and scaled to fit, and the render is marked
/// [`approximated`](crate::RenderSummary::approximated).
pub const TILE_SIDE: u32 = 2_048;

/// How many samples one shading's paint evaluates at full resolution: a number
/// of ours (kind 4). A shading covering more pixels is evaluated on a grid of
/// at most this many, scaled up to cover them, and the render is marked
/// [`approximated`](crate::RenderSummary::approximated). A mesh shading
/// (`ShadingType` 4 and 5) reads at most `min(this, 65,536)` triangles and
/// steps over at most 4 times this many pixels; past either it's drawn as far
/// as it got ([`Fault::InvalidShading`](crate::Fault::InvalidShading)). Each
/// sample evaluated, and each pixel a mesh steps over, is a unit of the
/// render's work.
pub const SHADING_SAMPLES: u32 = 1_048_576;

/// The most triangles a mesh shading reads, where [`SHADING_SAMPLES`] isn't
/// fewer: a number of ours (kind 4).
pub(crate) const MESH_TRIANGLES: usize = 65_536;

/// How many entries of a page's `/Contents` array are drawn: a number of ours
/// (kind 4), kept until the page's content is read where its other readers
/// read it.
pub(crate) const CONTENTS: usize = 4_096;

/// Which constant refused a render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum LimitKind {
    /// A side past what the engine draws: 65,535 pixels in the pure-Rust
    /// engine (its 2D rasterizer's), or past what the integer types count.
    #[error("dimensions exceed maximum allowed side length")]
    Dimensions,
    /// A viewport whose area (`width * height`) is past [`MAX_PIXELS`].
    #[error("pixel count exceeds maximum allowed pixels")]
    Pixels,
    /// Transparency groups or content streams nested past [`LAYER_DEPTH`].
    #[error("nested layer or stream depth exceeds maximum")]
    LayerDepth,
}

/// The constants a render's checks read, [`Caps::DEFAULT`] on every public
/// path; the crate's own tests and fuzz body set them small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`MAX_PIXELS`].
    pub(crate) pixels: u64,
    /// [`LAYER_DEPTH`].
    pub(crate) layer_depth: usize,
    /// [`TILE_SIDE`].
    pub(crate) tile_side: u32,
    /// [`SHADING_SAMPLES`].
    pub(crate) shading_samples: u32,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        pixels: MAX_PIXELS,
        layer_depth: LAYER_DEPTH,
        tile_side: TILE_SIDE,
        shading_samples: SHADING_SAMPLES,
    };
}

/// Refuses a viewport whose area is past `pixels`, or with a side of zero,
/// before any buffer is allocated.
pub(crate) fn check_area(width: u32, height: u32, pixels: u64) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::InvalidViewport(
            "viewport width and height must be >= 1",
        ));
    }
    if u64::from(width) * u64::from(height) > pixels {
        return Err(Error::Limit(LimitKind::Pixels));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The area rule is the area alone: a long thin strip passes where its
    /// area does, and one pixel more doesn't.
    #[test]
    fn the_area_is_checked_not_the_sides() {
        assert_eq!(MAX_PIXELS, 33_177_600);
        assert!(check_area(7680, 4320, MAX_PIXELS).is_ok());
        assert!(check_area(4320, 7680, MAX_PIXELS).is_ok());
        assert!(check_area(70_000, 4, MAX_PIXELS).is_ok());
        assert!(check_area(33_177_600, 1, MAX_PIXELS).is_ok());
        for (w, h) in [
            (7681, 4320),
            (7680, 4321),
            (33_177_601, 1),
            (u32::MAX, u32::MAX),
        ] {
            assert!(
                matches!(
                    check_area(w, h, MAX_PIXELS),
                    Err(Error::Limit(LimitKind::Pixels))
                ),
                "{w} x {h}"
            );
        }
        assert!(matches!(
            check_area(0, 5, MAX_PIXELS),
            Err(Error::InvalidViewport(_))
        ));
        assert!(matches!(
            check_area(5, 0, 1),
            Err(Error::InvalidViewport(_))
        ));
        assert_eq!(Caps::DEFAULT.pixels, MAX_PIXELS);
    }
}
