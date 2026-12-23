//! Viewport resolution, overlay selection, anti-aliasing policy, and rendering
//! options ([`Viewport`], [`Draw`], [`Appearances`], [`RenderOpts`],
//! [`RenderSummary`]).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use pdf_gfx::{Matrix, PageGeom, Rotation};
use pdf_objects::pdf_tokenizer::Rules;

use crate::error::Error;
use crate::limits::{Caps, LimitKind, MAX_PIXELS, check_area};
use crate::pixmap::PixelFormat;

/// Resolved integer pixel dimensions and `PageSpace -> DeviceSpace` matrix
/// returned by [`Viewport::resolve`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedViewport {
    /// Target bitmap width in pixels (`>= 1`).
    pub width: u32,
    /// Target bitmap height in pixels (`>= 1`).
    pub height: u32,
    /// Exact affine matrix mapping PDF PageSpace (`y` up, before `/Rotate`) onto
    /// device pixel coordinates (`(0, 0)` at top-left, `y` down).
    pub page_to_device: Matrix,
}

/// Target region and scale to rasterize — shaped directly around viewer full-page
/// and tile rendering as well as DPI and custom affine views.
///
/// A render draws at most [`MAX_PIXELS`] (7680 × 4320, an 8K screen's area) in
/// one call, whatever the engine: a viewport whose pixels (the tile's, for
/// [`Viewport::Tile`]) come to more is refused as it's resolved, and a larger
/// picture is drawn in tiles. The pure-Rust engine also draws no more than
/// 65,535 pixels a side.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Viewport {
    /// Whole visible page scaled to `width` device pixels after applying extra
    /// clockwise `rotation`, computing
    /// `height = (width * shown.height / shown.width).round().max(1.0)`.
    Page {
        /// Target pixel width (`>= 1`).
        width: u32,
        /// Extra clockwise rotation added to the page's `/Rotate`.
        rotation: Rotation,
    },
    /// Sub-rectangle `(x, y, w, h)` of the full page scaled to
    /// `(page_width, page_height)` after extra clockwise `rotation`.
    Tile {
        /// Virtual full-page pixel width (`>= 1`).
        page_width: u32,
        /// Virtual full-page pixel height (`>= 1`).
        page_height: u32,
        /// Tile left offset in virtual page pixels.
        x: u32,
        /// Tile top offset in virtual page pixels.
        y: u32,
        /// Tile width in pixels (`>= 1`).
        w: u32,
        /// Tile height in pixels (`>= 1`).
        h: u32,
        /// Extra clockwise rotation added to the page's `/Rotate`.
        rotation: Rotation,
    },
    /// Dots per inch (`72.0` = 1 pixel per user unit; honors page `/UserUnit`
    /// under [`Rules::Iso`] and ignores `/UserUnit` under [`Rules::Pdfium`] as
    /// PDFium does), with extra clockwise `rotation`.
    Dpi {
        /// Resolution in dots per inch (`> 0.0`).
        dpi: f32,
        /// Extra clockwise rotation added to the page's `/Rotate`.
        rotation: Rotation,
    },
    /// Explicit pixel buffer dimensions and `PageSpace -> DeviceSpace` matrix.
    Custom {
        /// Target pixel width (`>= 1`).
        width: u32,
        /// Target pixel height (`>= 1`).
        height: u32,
        /// Transform from PageSpace onto `[0..width] × [0..height]` (`y` down).
        page_to_device: Matrix,
    },
}

impl Default for Viewport {
    fn default() -> Self {
        Self::Dpi {
            dpi: 72.0,
            rotation: Rotation::R0,
        }
    }
}

impl Viewport {
    /// Resolves pixel dimensions and the closed-form `PageSpace -> DeviceSpace`
    /// [`Matrix`] from `geom` under [`Rules::Iso`] (honoring `geom.user_unit`
    /// on [`Viewport::Dpi`]), refusing an area past [`MAX_PIXELS`] before any
    /// buffer is allocated.
    ///
    /// Use [`Viewport::resolve_with_rules`] when matching a specific [`Rules`]
    /// policy (`Rules::Pdfium` ignores `/UserUnit`, matching PDFium).
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidViewport`] on zero/non-finite dimensions or
    /// singular transforms, [`Error::Limit`] with [`LimitKind::Pixels`] where
    /// the pixels drawn would pass [`MAX_PIXELS`], or with
    /// [`LimitKind::Dimensions`] where a side passes `u32::MAX`.
    pub fn resolve(&self, geom: &PageGeom) -> Result<ResolvedViewport, Error> {
        self.resolve_with_rules(geom, Rules::Iso)
    }

    /// Resolves pixel dimensions and the closed-form `PageSpace -> DeviceSpace`
    /// [`Matrix`] from `geom` under `rules`, refusing an area past
    /// [`MAX_PIXELS`] before any buffer is allocated.
    ///
    /// On [`Viewport::Dpi`], [`Rules::Iso`] scales by `geom.user_unit`
    /// (ISO 32000-2, §7.7.3.3, Table 31), whereas [`Rules::Pdfium`] uses a unit
    /// scale of `1.0` (matching PDFium as of `chromium/8152`, which ignores
    /// `/UserUnit`).
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Viewport::resolve`].
    pub fn resolve_with_rules(
        &self,
        geom: &PageGeom,
        rules: Rules,
    ) -> Result<ResolvedViewport, Error> {
        self.resolve_within(geom, rules, MAX_PIXELS)
    }

    /// [`Viewport::resolve_with_rules`], the area refused past `pixels`.
    pub(crate) fn resolve_within(
        &self,
        geom: &PageGeom,
        rules: Rules,
        pixels: u64,
    ) -> Result<ResolvedViewport, Error> {
        match *self {
            Viewport::Page { width, rotation } => {
                if width == 0 {
                    return Err(Error::InvalidViewport("page viewport width must be >= 1"));
                }
                let mut rotated = *geom;
                rotated.rotation = geom.rotation.plus(rotation);
                let shown = rotated.view_size();
                if !(shown.width > 0.0
                    && shown.height > 0.0
                    && shown.width.is_finite()
                    && shown.height.is_finite())
                {
                    return Err(Error::InvalidViewport("page visible box has empty extent"));
                }
                let raw_h = (f64::from(width) * f64::from(shown.height) / f64::from(shown.width))
                    .round()
                    .max(1.0);
                if raw_h > f64::from(u32::MAX) {
                    return Err(Error::Limit(LimitKind::Dimensions));
                }
                let height = raw_h as u32;
                check_area(width, height, pixels)?;
                let sx = (width as f32) / shown.width;
                let sy = (height as f32) / shown.height;
                let page_to_device = rotated.to_view().then(Matrix::scale(sx, sy));
                if !page_to_device.is_finite() || page_to_device.determinant() == 0.0 {
                    return Err(Error::InvalidViewport("singular page viewport matrix"));
                }
                Ok(ResolvedViewport {
                    width,
                    height,
                    page_to_device,
                })
            }
            Viewport::Tile {
                page_width,
                page_height,
                x,
                y,
                w,
                h,
                rotation,
            } => {
                if page_width == 0 || page_height == 0 || w == 0 || h == 0 {
                    return Err(Error::InvalidViewport(
                        "tile and page dimensions must be >= 1",
                    ));
                }
                check_area(w, h, pixels)?;
                let mut rotated = *geom;
                rotated.rotation = geom.rotation.plus(rotation);
                let shown = rotated.view_size();
                if !(shown.width > 0.0 && shown.height > 0.0) {
                    return Err(Error::InvalidViewport("page visible box has empty extent"));
                }
                let sx = (page_width as f32) / shown.width;
                let sy = (page_height as f32) / shown.height;
                let page_to_device = rotated
                    .to_view()
                    .then(Matrix::scale(sx, sy))
                    .then(Matrix::translate(-(x as f32), -(y as f32)));
                if !page_to_device.is_finite() || page_to_device.determinant() == 0.0 {
                    return Err(Error::InvalidViewport("singular tile viewport matrix"));
                }
                Ok(ResolvedViewport {
                    width: w,
                    height: h,
                    page_to_device,
                })
            }
            Viewport::Dpi { dpi, rotation } => {
                if !(dpi > 0.0 && dpi.is_finite()) {
                    return Err(Error::InvalidViewport("DPI must be positive and finite"));
                }
                let mut rotated = *geom;
                rotated.rotation = geom.rotation.plus(rotation);
                let shown = rotated.view_size();
                if !(shown.width > 0.0 && shown.height > 0.0) {
                    return Err(Error::InvalidViewport("page visible box has empty extent"));
                }
                let user_unit = match rules {
                    Rules::Iso => f64::from(rotated.user_unit),
                    _ => 1.0,
                };
                let unit_scale = user_unit * f64::from(dpi) / 72.0;
                let raw_w = (f64::from(shown.width) * unit_scale).round().max(1.0);
                let raw_h = (f64::from(shown.height) * unit_scale).round().max(1.0);
                if raw_w > f64::from(u32::MAX) || raw_h > f64::from(u32::MAX) {
                    return Err(Error::Limit(LimitKind::Dimensions));
                }
                let (width, height) = (raw_w as u32, raw_h as u32);
                check_area(width, height, pixels)?;
                let sx = (width as f32) / shown.width;
                let sy = (height as f32) / shown.height;
                let page_to_device = rotated.to_view().then(Matrix::scale(sx, sy));
                if !page_to_device.is_finite() || page_to_device.determinant() == 0.0 {
                    return Err(Error::InvalidViewport("singular DPI viewport matrix"));
                }
                Ok(ResolvedViewport {
                    width,
                    height,
                    page_to_device,
                })
            }
            Viewport::Custom {
                width,
                height,
                page_to_device,
            } => {
                check_area(width, height, pixels)?;
                if !page_to_device.is_finite() || page_to_device.determinant() == 0.0 {
                    return Err(Error::InvalidViewport(
                        "custom page_to_device matrix must be finite and non-singular",
                    ));
                }
                Ok(ResolvedViewport {
                    width,
                    height,
                    page_to_device,
                })
            }
        }
    }
}

/// Which overlays above the page's `/Contents` stream are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Draw {
    /// Non-widget `/Annots` (`FPDF_ANNOT`).
    pub annots: bool,
    /// `/Subtype /Widget` interactive form annotations (`FPDF_FFLDraw` /
    /// `pdf-forms`).
    pub forms: bool,
}

impl Default for Draw {
    fn default() -> Self {
        Self::ALL
    }
}

impl Draw {
    /// Draw page content, non-widget annotations, and interactive form widgets.
    pub const ALL: Self = Self {
        annots: true,
        forms: true,
    };
    /// Draw only the page's `/Contents` stream (skipping all `/Annots`).
    pub const CONTENT_ONLY: Self = Self {
        annots: false,
        forms: false,
    };

    /// Constructs a [`Draw`] configuration selecting non-widget `annots` and
    /// interactive `forms`.
    #[must_use]
    pub const fn new(annots: bool, forms: bool) -> Self {
        Self { annots, forms }
    }

    /// Returns a copy with `annots` set.
    #[must_use]
    pub const fn with_annots(mut self, annots: bool) -> Self {
        self.annots = annots;
        self
    }

    /// Returns a copy with `forms` set.
    #[must_use]
    pub const fn with_forms(mut self, forms: bool) -> Self {
        self.forms = forms;
        self
    }
}

/// How annotations and widgets lacking a written `/AP /N` stream are handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Appearances {
    /// Synthesize missing `/AP /N` streams on the fly via `pdf-annots` and
    /// `pdf-forms` without mutating the document (viewer default).
    #[default]
    Synthesize,
    /// Draw only written `/AP /N` streams. Of a widget's states with no
    /// `/AS`, none is drawn under `Rules::Iso`, and under `Rules::Pdfium` the
    /// one PDFium's reading gives (`pdf_annots::Appearances::stream`).
    WrittenOnly,
}

/// Target output medium controlling annotation flags (`Print` vs `NoView`) and
/// optional-content (`/OCProperties`) intent/usage evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum RenderMedium {
    /// Screen viewing (`Annot::is_visible_on_screen`).
    #[default]
    Display,
    /// Print output (`Annot::is_printable`, `FPDF_PRINTING`).
    Print,
}

/// Per-category anti-aliasing / smoothing switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AntiAlias {
    /// Analytic area coverage on filled and stroked vector paths.
    pub paths: bool,
    /// Analytic area coverage on glyph outlines.
    pub text: bool,
    /// Area-averaged downsampling on downscaled images and bilinear
    /// interpolation on images whose `/Interpolate` flag is `true`.
    pub images: bool,
}

impl Default for AntiAlias {
    fn default() -> Self {
        Self::ALL
    }
}

impl AntiAlias {
    /// Smooth paths, text, and downscaled / `/Interpolate true` images (viewer
    /// default).
    pub const ALL: Self = Self {
        paths: true,
        text: true,
        images: true,
    };
    /// Crisp aliased coverage (`FPDF_RENDER_NO_SMOOTH*`) for deterministic
    /// geometric and colorimetric testing.
    pub const NONE: Self = Self {
        paths: false,
        text: false,
        images: false,
    };

    /// Constructs an [`AntiAlias`] configuration from per-category flags.
    #[must_use]
    pub const fn new(paths: bool, text: bool, images: bool) -> Self {
        Self {
            paths,
            text,
            images,
        }
    }

    /// Returns a copy with `paths` set.
    #[must_use]
    pub const fn with_paths(mut self, paths: bool) -> Self {
        self.paths = paths;
        self
    }

    /// Returns a copy with `text` set.
    #[must_use]
    pub const fn with_text(mut self, text: bool) -> Self {
        self.text = text;
        self
    }

    /// Returns a copy with `images` set.
    #[must_use]
    pub const fn with_images(mut self, images: bool) -> Self {
        self.images = images;
        self
    }
}

/// Complete configuration for rasterizing a PDF page or content stream.
///
/// It carries no limits: what a render spends of a file's bytes is the
/// [`Budget`](pdf_objects::limits::Budget) it's given beside these, and the
/// most it draws is [`MAX_PIXELS`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RenderOpts {
    /// Target viewport and resolution: at most [`MAX_PIXELS`] drawn in one
    /// call, whatever the engine.
    pub viewport: Viewport,
    /// Display vs. print medium.
    pub medium: RenderMedium,
    /// Initial backdrop color in straight `[R, G, B, A]` (`Some([255, 255, 255, 255])`
    /// opaque white by default; `None` for transparent `[0, 0, 0, 0]`).
    pub background: Option<[u8; 4]>,
    /// Output pixel channel layout.
    pub format: PixelFormat,
    /// Annotation and form-widget overlay selection.
    pub draw: Draw,
    /// Policy for annotations/widgets without `/AP /N`.
    pub appearances: Appearances,
    /// Anti-aliasing switches.
    pub anti_alias: AntiAlias,
    /// Whether to apply TrueType outline hinting at the effective device pixel
    /// size (`true` by default).
    pub hint_fonts: bool,
    /// Strict ISO 32000-2 (`Rules::Iso`, the default, as every library crate of the family
    /// reads) or viewer (`Rules::Pdfium`) semantics.
    pub rules: Rules,
    /// The constants the render's checks read: themselves, but in the crate's
    /// own tests and fuzz body.
    pub(crate) caps: Caps,
    /// Optional cooperative cancellation flag: when set to `true` from another
    /// thread (e.g. when a viewer user scrolls past a queued tile), rendering
    /// aborts promptly with [`Error::Cancelled`].
    pub stop: Option<Arc<AtomicBool>>,
}

impl Default for RenderOpts {
    fn default() -> Self {
        Self {
            viewport: Viewport::default(),
            medium: RenderMedium::Display,
            background: Some([255, 255, 255, 255]),
            format: PixelFormat::Rgba8,
            draw: Draw::ALL,
            appearances: Appearances::Synthesize,
            anti_alias: AntiAlias::ALL,
            hint_fonts: true,
            rules: Rules::Iso,
            caps: Caps::DEFAULT,
            stop: None,
        }
    }
}

impl RenderOpts {
    /// Creates [`RenderOpts`] for `viewport` with the defaults (`Rules::Iso`,
    /// opaque white background, `PixelFormat::Rgba8`, `Draw::ALL`).
    #[must_use]
    pub fn with_viewport(viewport: Viewport) -> Self {
        Self {
            viewport,
            ..Self::default()
        }
    }

    /// Creates [`RenderOpts`] at `dpi` dots per inch (`72.0` = 1 px/pt) with no
    /// extra rotation and the defaults.
    #[must_use]
    pub fn dpi(dpi: f32) -> Self {
        Self::with_viewport(Viewport::Dpi {
            dpi,
            rotation: Rotation::R0,
        })
    }

    /// Creates [`RenderOpts`] scaling the visible page to `width` pixels with no
    /// extra rotation and the defaults.
    #[must_use]
    pub fn page_width(width: u32) -> Self {
        Self::with_viewport(Viewport::Page {
            width,
            rotation: Rotation::R0,
        })
    }

    /// Attaches a cooperative cancellation flag (`stop`). Setting `stop` to
    /// `true` causes in-flight rendering to abort with [`Error::Cancelled`].
    #[must_use]
    pub fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }
}

/// Aggregate work and approximation metrics returned alongside a rendered
/// [`crate::Pixmap`].
///
/// Check [`RenderSummary::reported`] before interpreting zero counts: external
/// engines such as `PdfiumBackend` return [`RenderSummary::unreported`]
/// (`reported == false`) rather than per-operator counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RenderSummary {
    /// `true` when the rendering backend populated this summary; `false` when
    /// the backend does not report internal counters (e.g. `PdfiumBackend`).
    pub reported: bool,
    /// Underlying `pdf-gfx` content-stream interpretation summary.
    pub gfx: pdf_gfx::Summary,
    /// Image XObjects and inline images decoded and painted.
    pub images_drawn: usize,
    /// Shading fills (`sh` and `PatternType 2`) painted.
    pub shadings_drawn: usize,
    /// Tiling pattern fills/strokes (`PatternType 1`) painted.
    pub patterns_drawn: usize,
    /// Non-widget annotations drawn above the page content.
    pub annots_drawn: usize,
    /// Interactive form widget annotations drawn above the page content.
    pub forms_drawn: usize,
    /// Glyphs rendered using a fallback or built-in substitute font because the
    /// PDF font omitted an embedded font program.
    pub substituted_glyphs: usize,
    /// `true` if any visual element was approximated or skipped: font metric or
    /// glyph substitution, non-isolated/knockout/custom-space transparency
    /// group, unrecognized blend mode, unimplemented `ShadingType 6`/`7` patch
    /// mesh, downsampled large shading grid or clamped tiling cell, dense dash
    /// drawn solid, oversized `> 65,535` px image, exceeded layer depth, or
    /// skipped damaged stream/form/image/pattern/soft-mask.
    pub approximated: bool,
}

impl RenderSummary {
    /// Returns an empty summary marked `reported = false` for backends that do
    /// not expose internal draw counters.
    #[must_use]
    pub fn unreported() -> Self {
        Self {
            reported: false,
            ..Self::default()
        }
    }
}
