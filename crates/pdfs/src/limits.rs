//! Unified resource limits across all PDF reading and writing subsystems.

use pdf_objects::limits::{Bounds, Budget};

/// Resource caps bounding memory and work across every subsystem when reading or writing a PDF.
///
/// Customize limits by mutating a copy of [`Limits::DEFAULT`] (for example,
/// `limits.font_budget = 1 << 20;`).
///
/// What each call is given to spend, its stream bytes, memory and work, is the
/// file's [`Options::bounds`](crate::Options::bounds): `pdfs` hands a budget
/// of them to each call that spends one (a page's interpretation, its fonts
/// and text, an image's decoding, its annotations, a file's linearization
/// checked or made), and them to the rasterizer's limits, whatever those
/// hold. How deep a tree or content nests, and the page tree's size, are each
/// crate's constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// What 2D page, tile, annotation, and form rasterization runs under
    /// (`pdf-raster`'s, `raster` feature). Its `bounds` are the file's at
    /// each call.
    #[cfg(feature = "raster")]
    pub raster: pdf_raster::Limits,
    /// What one call's fonts, and a page's text's forms, may spend of memory,
    /// in bytes, in all: 256 MiB by default, the memory of the budget of the
    /// file's bounds such a call is given. A font's cost is charged each time
    /// a call reads it, kept or not, and a form's content each time a page's
    /// text draws it. A page's own content isn't charged: the file's bounds'
    /// `stream_bytes` caps it.
    pub font_budget: usize,
    /// The file's bounds, handed down at each call: [`Bounds::DEFAULT`] until
    /// a file's opened under others.
    pub(crate) bounds: Bounds,
}

impl Limits {
    /// The caps a file is read under unless it's given others: the
    /// rasterizer's own defaults, and a font budget of 256 MiB.
    pub const DEFAULT: Limits = Limits {
        #[cfg(feature = "raster")]
        raster: pdf_raster::Limits::DEFAULT,
        font_budget: 256 << 20,
        bounds: Bounds::DEFAULT,
    };

    /// These, under `bounds`, the file's.
    pub(crate) const fn bounded(mut self, bounds: &Bounds) -> Limits {
        self.bounds = *bounds;
        self
    }

    /// The bounds handed down: the file's.
    pub(crate) const fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    /// A budget of the file's bounds whose memory is what's left of `budget`,
    /// a caller's byte budget ([`font_budget`](Limits::font_budget)), handed
    /// to `spend`; what it spends of memory is taken off `budget` after.
    pub(crate) fn spending<T>(
        &self,
        budget: &mut usize,
        spend: impl FnOnce(&mut Budget) -> T,
    ) -> T {
        let mut spent = self.bounds.with_memory(*budget).budget();
        let done = spend(&mut spent);
        *budget = budget.saturating_sub(spent.bytes_used());
        done
    }

    /// `raster`, its bounds the file's.
    #[cfg(feature = "raster")]
    pub(crate) const fn reading_raster(&self) -> pdf_raster::Limits {
        let mut raster = self.raster;
        raster.bounds = self.bounds;
        raster
    }

    /// Element-wise narrower of [`Self::reading_raster`] and `other`, so
    /// customizing one cap on `RenderOpts::limits` never drops any cap the
    /// `Pdf` was opened with (and vice versa).
    #[cfg(feature = "raster")]
    pub(crate) fn narrower_raster(&self, other: &pdf_raster::Limits) -> pdf_raster::Limits {
        let mut r = self.reading_raster();
        r.max_width = r.max_width.min(other.max_width);
        r.max_height = r.max_height.min(other.max_height);
        r.max_pixels = r.max_pixels.min(other.max_pixels);
        r.max_pixmap_bytes = r.max_pixmap_bytes.min(other.max_pixmap_bytes);
        r.max_layer_depth = r.max_layer_depth.min(other.max_layer_depth);
        r.max_tile_side = r.max_tile_side.min(other.max_tile_side);
        r.max_tile_pixels = r.max_tile_pixels.min(other.max_tile_pixels);
        r.max_shading_samples = r.max_shading_samples.min(other.max_shading_samples);
        r.max_scene_bytes = r.max_scene_bytes.min(other.max_scene_bytes);
        r.max_annots = r.max_annots.min(other.max_annots);
        r.bounds = min_bounds(&r.bounds, &other.bounds);
        r
    }
}

/// The lesser of `a` and `b`, each of their bounds.
#[cfg(feature = "raster")]
fn min_bounds(a: &Bounds, b: &Bounds) -> Bounds {
    Bounds::DEFAULT
        .with_stream_bytes(a.stream_bytes.min(b.stream_bytes))
        .with_memory(a.memory.min(b.memory))
        .with_work(a.work.min(b.work))
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defaults are the rasterizer's own; and its bounds are the file's
    /// at each call, whatever they're set to; and a font budget spent is the
    /// memory of a budget of them.
    #[test]
    fn each_crates_defaults_and_the_files_bounds_handed_down() {
        let limits = Limits::DEFAULT;
        assert_eq!(limits.bounds, Bounds::DEFAULT);
        #[cfg(feature = "raster")]
        {
            assert_eq!(limits.raster, pdf_raster::Limits::DEFAULT);
            assert_eq!(limits.reading_raster(), pdf_raster::Limits::DEFAULT);
        }
        assert_eq!(limits.font_budget, 256 << 20);
        let bounds = Bounds::DEFAULT.with_stream_bytes(9).with_work(7);
        let limits = Limits::DEFAULT.bounded(&bounds);
        let mut font_budget = 100;
        let given = limits.spending(&mut font_budget, |budget| {
            budget.charge_bytes(60).unwrap();
            budget.clone()
        });
        assert_eq!((given.stream_bytes(), given.work_limit()), (9, 7));
        assert_eq!((given.bytes_limit(), font_budget), (100, 40));
        #[cfg(feature = "raster")]
        {
            let raster = limits.reading_raster();
            assert_eq!(raster.bounds, bounds);
            let mut other = pdf_raster::Limits::DEFAULT;
            other.bounds = Bounds::DEFAULT.with_memory(5);
            let narrower = limits.narrower_raster(&other);
            assert_eq!(narrower.bounds, bounds.with_memory(5));
        }
    }
}
