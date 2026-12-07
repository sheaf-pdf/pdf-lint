//! Unified resource limits across all PDF reading and writing subsystems.

use pdf_objects::limits::Bounds;

/// Resource caps bounding memory and work across every subsystem when reading or writing a PDF.
///
/// Customize limits by mutating a copy of [`Limits::DEFAULT`] (for example,
/// `limits.gfx.operators = 1 << 20;`).
///
/// What each call is given to spend, its stream bytes, memory and work, is the
/// file's [`Options::bounds`](crate::Options::bounds): `pdfs` hands them down
/// to each crate's limits at each call, whatever those hold. How deep a tree
/// or content nests, and the page tree's size, are each crate's constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// What a font is read under, and a page's text, how deep and how often
    /// its forms are followed among it (pdf-fonts'). Its `bounds` are the
    /// file's at each call, whatever they're set to here.
    pub fonts: pdf_fonts::Limits,
    /// What a page's graphics and text state machine and content re-encoder run
    /// under (`pdf-gfx`'s): per-page caps on saved states, operators, glyphs,
    /// path segments, nested marked content, interpreted bytes, Form XObject
    /// depth, and decompressed bytes. Its `bounds` are the file's and its
    /// `fonts` [`fonts`](Limits::fonts) at each call.
    pub gfx: pdf_gfx::Limits,
    /// What page annotations, reply threads, and flattening run under
    /// (`pdf-annots`'s). Its `bounds` are the file's at each call.
    pub annots: pdf_annots::Limits,
    /// What Image XObjects and inline images decode under (`pdf-images`'s,
    /// `images` feature). Its `bounds` are the file's at each call.
    #[cfg(feature = "images")]
    pub images: pdf_images::Limits,
    /// What 2D page, tile, annotation, and form rasterization runs under
    /// (`pdf-raster`'s, `raster` feature). Its `bounds`, `gfx`, `images`,
    /// `annots`, and `forms` limits are synced from this struct's fields and
    /// the file's bounds at each call.
    #[cfg(feature = "raster")]
    pub raster: pdf_raster::Limits,
    /// What a file's linearization is checked under, and a document is
    /// linearized under (pdf-linearize's): the graph a plan is made of, its
    /// hint tables, the pages its page tree lists and the work each name
    /// tree's walk is given.
    pub linearize: pdf_linearize::Limits,
    /// What one call's fonts' streams, and a page's text's forms, may
    /// decompress to, in bytes, in all: 256 MiB by default. A font's cost is
    /// charged each time a call reads it, kept or not, and a form's content
    /// each time a page's text draws it. A page's own content isn't charged:
    /// the file's bounds' `stream_bytes` caps it.
    pub font_budget: usize,
    /// The file's bounds, handed down at each call: [`Bounds::DEFAULT`] until
    /// a file's opened under others.
    pub(crate) bounds: Bounds,
}

impl Limits {
    /// The caps a file is read under unless it's given others: each crate's
    /// own defaults, and a font budget of 256 MiB.
    pub const DEFAULT: Limits = Limits {
        fonts: pdf_fonts::Limits::DEFAULT,
        gfx: pdf_gfx::Limits::DEFAULT,
        annots: pdf_annots::Limits::DEFAULT,
        #[cfg(feature = "images")]
        images: pdf_images::Limits::DEFAULT,
        #[cfg(feature = "raster")]
        raster: pdf_raster::Limits::DEFAULT,
        linearize: pdf_linearize::Limits::DEFAULT,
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

    /// [`fonts`](Limits::fonts), its `bounds` the file's.
    pub(crate) const fn reading_fonts(&self) -> pdf_fonts::Limits {
        let mut fonts = self.fonts;
        fonts.bounds = self.bounds;
        fonts
    }

    /// [`gfx`](Limits::gfx), its `bounds` the file's and its `fonts` synced
    /// from [`fonts`](Limits::fonts).
    pub(crate) const fn reading_gfx(&self) -> pdf_gfx::Limits {
        let mut gfx = self.gfx;
        gfx.bounds = self.bounds;
        gfx.fonts = self.reading_fonts();
        gfx
    }

    /// [`annots`](Limits::annots), its `bounds` the file's.
    pub(crate) const fn reading_annots(&self) -> pdf_annots::Limits {
        let mut annots = self.annots;
        annots.bounds = self.bounds;
        annots
    }

    /// `images`, its `bounds` the file's.
    #[cfg(feature = "images")]
    pub(crate) const fn reading_images(&self) -> pdf_images::Limits {
        let mut images = self.images;
        images.bounds = self.bounds;
        images
    }

    /// `raster`, its bounds the file's and its subsystem limits synced from
    /// this struct's fields.
    #[cfg(feature = "raster")]
    pub(crate) const fn reading_raster(&self) -> pdf_raster::Limits {
        let mut raster = self.raster;
        raster.bounds = self.bounds;
        raster.gfx = self.reading_gfx();
        raster.images = self.reading_images();
        raster.annots = self.reading_annots();
        raster.forms.annots = raster.annots;
        raster.forms.fonts = self.reading_fonts();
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

        r.gfx.bounds = min_bounds(&r.gfx.bounds, &other.gfx.bounds);
        r.gfx.fonts = min_fonts(r.gfx.fonts, other.gfx.fonts);
        r.gfx.form_depth = r.gfx.form_depth.min(other.gfx.form_depth);
        r.gfx.states = r.gfx.states.min(other.gfx.states);
        r.gfx.operators = r.gfx.operators.min(other.gfx.operators);
        r.gfx.glyphs = r.gfx.glyphs.min(other.gfx.glyphs);
        r.gfx.segments = r.gfx.segments.min(other.gfx.segments);
        r.gfx.marked = r.gfx.marked.min(other.gfx.marked);
        r.gfx.interpreted = r.gfx.interpreted.min(other.gfx.interpreted);
        r.gfx.decompressed = r.gfx.decompressed.min(other.gfx.decompressed);

        r.images.max_width = r.images.max_width.min(other.images.max_width);
        r.images.max_height = r.images.max_height.min(other.images.max_height);
        r.images.max_pixels = r.images.max_pixels.min(other.images.max_pixels);
        r.images.max_sample_bytes = r.images.max_sample_bytes.min(other.images.max_sample_bytes);
        r.images.max_encoded_bytes = r
            .images
            .max_encoded_bytes
            .min(other.images.max_encoded_bytes);
        r.images.bounds = min_bounds(&r.images.bounds, &other.images.bounds);

        r.annots = min_annots(r.annots, other.annots);

        r.forms.hops = r.forms.hops.min(other.forms.hops);
        r.forms.fields = r.forms.fields.min(other.forms.fields);
        r.forms.depth = r.forms.depth.min(other.forms.depth);
        r.forms.items = r.forms.items.min(other.forms.items);
        r.forms.annots = min_annots(r.forms.annots, other.forms.annots);
        r.forms.text = r.forms.text.min(other.forms.text);
        r.forms.comb_cells = r.forms.comb_cells.min(other.forms.comb_cells);
        r.forms.fonts = min_fonts(r.forms.fonts, other.forms.fonts);
        r.forms.font_budget = r.forms.font_budget.min(other.forms.font_budget);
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

#[cfg(feature = "raster")]
fn min_fonts(mut a: pdf_fonts::Limits, b: pdf_fonts::Limits) -> pdf_fonts::Limits {
    a.bounds = min_bounds(&a.bounds, &b.bounds);
    a.cmaps = a.cmaps.min(b.cmaps);
    a.type1_work = a.type1_work.min(b.type1_work);
    a.font_fuel = a.font_fuel.min(b.font_fuel);
    a.glyph_fuel = a.glyph_fuel.min(b.glyph_fuel);
    a.composite_glyphs = a.composite_glyphs.min(b.composite_glyphs);
    a.composite_depth = a.composite_depth.min(b.composite_depth);
    a.forms = a.forms.min(b.forms);
    a.form_uses = a.form_uses.min(b.form_uses);
    a
}

#[cfg(feature = "raster")]
fn min_annots(mut a: pdf_annots::Limits, b: pdf_annots::Limits) -> pdf_annots::Limits {
    a.hops = a.hops.min(b.hops);
    a.annots_per_page = a.annots_per_page.min(b.annots_per_page);
    a.reply_depth = a.reply_depth.min(b.reply_depth);
    a.quads = a.quads.min(b.quads);
    a.points = a.points.min(b.points);
    a.bounds = min_bounds(&a.bounds, &b.bounds);
    a
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defaults are each crate's own; and each crate's bounds are the
    /// file's at each call, whatever they're set to, fonts' among gfx's
    /// synced from fonts'.
    #[test]
    fn each_crates_defaults_and_the_files_bounds_handed_down() {
        let limits = Limits::DEFAULT;
        assert_eq!(limits.bounds, Bounds::DEFAULT);
        assert_eq!(limits.fonts, pdf_fonts::Limits::DEFAULT);
        assert_eq!(limits.gfx, pdf_gfx::Limits::DEFAULT);
        assert_eq!(limits.reading_gfx(), pdf_gfx::Limits::DEFAULT);
        assert_eq!(limits.annots, pdf_annots::Limits::DEFAULT);
        assert_eq!(limits.reading_annots(), pdf_annots::Limits::DEFAULT);
        #[cfg(feature = "images")]
        {
            assert_eq!(limits.images, pdf_images::Limits::DEFAULT);
            assert_eq!(limits.reading_images(), pdf_images::Limits::DEFAULT);
        }
        #[cfg(feature = "raster")]
        {
            assert_eq!(limits.raster, pdf_raster::Limits::DEFAULT);
            assert_eq!(limits.reading_raster(), pdf_raster::Limits::DEFAULT);
        }
        assert_eq!(limits.linearize, pdf_linearize::Limits::DEFAULT);
        assert_eq!(limits.font_budget, 256 << 20);
        let bounds = Bounds::DEFAULT.with_stream_bytes(9).with_work(7);
        let mut limits = Limits::DEFAULT.bounded(&bounds);
        limits.fonts.bounds = Bounds::DEFAULT.with_stream_bytes(99);
        limits.fonts.forms = 3;
        let fonts = limits.reading_fonts();
        assert_eq!((fonts.bounds, fonts.forms), (bounds, 3));
        limits.gfx.bounds = Bounds::DEFAULT.with_stream_bytes(77);
        limits.gfx.fonts.forms = 88;
        limits.gfx.operators = 42;
        let gfx = limits.reading_gfx();
        assert_eq!(
            (gfx.bounds, gfx.fonts.forms, gfx.operators),
            (bounds, 3, 42)
        );
        limits.annots.bounds = Bounds::DEFAULT.with_memory(5);
        assert_eq!(limits.reading_annots().bounds, bounds);
        #[cfg(feature = "raster")]
        {
            let raster = limits.reading_raster();
            let all = [
                raster.bounds,
                raster.gfx.bounds,
                raster.images.bounds,
                raster.annots.bounds,
                raster.forms.annots.bounds,
                raster.forms.fonts.bounds,
            ];
            assert_eq!(all, [bounds; 6]);
            let mut other = pdf_raster::Limits::DEFAULT;
            other.bounds = Bounds::DEFAULT.with_memory(5);
            other.gfx.bounds = Bounds::DEFAULT.with_work(3);
            let narrower = limits.narrower_raster(&other);
            assert_eq!(narrower.bounds, bounds.with_memory(5));
            assert_eq!(narrower.gfx.bounds, bounds.with_work(3));
        }
    }
}
