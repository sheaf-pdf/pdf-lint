//! Pure-PDF invisible text layer emission, detection, and stripping
//! (ISO 32000-2, §9.3.6, §9.4, §14.6).
//!
//! This module provides three building blocks for searchable invisible text
//! layers without embedding any recognition or image-processing concepts:
//!
//! - **Emission ([`write_invisible_text`], [`write_invisible_text_lines`],
//!   [`emit_invisible_text`], [`emit_invisible_text_lines`]):** renders
//!   [`PlacedWord`]s or [`PlacedLine`]s using [`GlyphlessFont`] in text
//!   rendering mode `3 Tr` ([`TextMode::Invisible`]), computing upright `Tm`
//!   text matrices across all four page [`Rotation`](crate::Rotation)s and
//!   non-zero `/MediaBox` / `/CropBox` origins via [`PageGeom`], for words
//!   upright on the page as shown or turned on it
//!   ([`InvisibleTextOpts::turn`]), fitting each word's width with `Tz`
//!   (repeated inside every `BT` for Poppler compatibility), and emitting separately scaled inter-word spaces. When an
//!   optional [`MarkedLayer`] tag is requested, `q ... Q` is placed *inside*
//!   `BMC`/`BDC`...`EMC` so the marked range can later be removed surgically
//!   with [`pdf_content_streams::splice`].
//! - **Detection ([`detect_invisible_text`], [`detect_invisible_text_with`]):**
//!   interprets a page's content stream (and optionally its Form XObjects) to
//!   report visible vs. invisible character and glyph counts (`3 Tr`, `7 Tr`,
//!   and known glyphless fonts such as `GlyphLessFont` / `Occulta`), enclosing
//!   marked-content tags, and exact 2D image coverage of the page box, leaving
//!   policy thresholds to callers.
//! - **Stripping ([`strip_invisible_text`], [`strip_invisible_text_with`]):**
//!   removes either a caller-tagged marked-content block (using zero-copy
//!   surgical splicing via [`pdf_content_streams::splice`] whenever safe) or
//!   all `3 Tr` and non-clipping glyphless-font text runs while preserving
//!   every visible glyph, clipping text (`7 Tr`), path, image, inline image,
//!   and graphics state transition.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::ops::ControlFlow;

use pdf_content_streams::{
    CodedEnds, Concat, ContentWriter, Operator, Operators, Properties, Res, ResCx, ResError,
    Reserved, ResourceNeeds, SpliceError, TextMode, marked, splice,
};
use pdf_fonts::{Fonts, GlyphlessFont};
use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams};

use crate::encode::{
    InlineSnap, StreamOut, UseFrame, check_repeat_op, exact_real, finish_stream, validate_inline,
};
use crate::error::{Error, Unwritable};
use crate::fault::Fault;
use crate::geom::{Matrix, PageGeom, Point, Rect, Rotation};
use crate::interp::{Event, Forms, Kind, Opts, Unlexed, Wants, holding, interpret_held};
use crate::phases::phase;
use crate::state::{State, nums};

/// Maximum rectangles passed to the exact 2D sweep-line union area solver
/// before falling back to a bounded approximation for the remaining images.
const MAX_EXACT_UNION_RECTS: usize = 512;

/// Maximum marked-content tags retained in [`InvisibleTextReport::marked_tags`]
/// so hostile pages cannot grow the list without bound.
const MAX_REPORTED_TAGS: usize = 64;

/// Coordinate system used for [`PlacedWord::rect`] boxes passed to invisible
/// text emission.
///
/// Exhaustive on purpose: coordinates are either in PageSpace (`y` up, before
/// `/Rotate`) or ViewSpace (`(0, 0)` at visible top-left, `y` down, after
/// `/Rotate`), matching [`PageGeom`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CoordSpace {
    /// PageSpace: default PDF user space (`y` up, before `/Rotate`, in the
    /// page's `/MediaBox` / `/CropBox` coordinate frame).
    #[default]
    Page,
    /// ViewSpace: visible page coordinates (`(0, 0)` at top-left, `y` down,
    /// `[0..view_size.width] × [0..view_size.height]` after `/Rotate`),
    /// matching [`PageGeom::to_view`] and [`PageGeom::from_view`].
    View,
}

/// How [`PlacedWord::text`] character sequences and words on a line are
/// ordered when emitted into a left-to-right PDF content stream.
///
/// PDF text-showing operators lay glyphs out visually left-to-right along the
/// baseline, and viewers (PDFium, Poppler, Acrobat, and
/// `TextPage`) run UAX #9 visual-to-logical BiDi reordering on extracted
/// lines. Emitting logical-order Hebrew or Arabic text verbatim therefore
/// extracts backwards in viewers.
///
/// Exhaustive on purpose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextOrder {
    /// Input text is in logical Unicode order (standard UTF-8): right-to-left
    /// runs (Hebrew, Arabic, Syriac, Thaana, NKo) are converted to visual
    /// left-to-right order while keeping combining marks attached to their
    /// base letters, and words on each line are placed left-to-right by their
    /// visible `x0` so viewers reconstruct exact logical reading order and
    /// matching selection boxes. Left-to-right and CJK words are untouched.
    #[default]
    Logical,
    /// Input text and word order are emitted verbatim without BiDi reordering.
    AsGiven,
}

/// Optional marked-content wrapper (`BMC` or `BDC` ... `EMC`) around an
/// emitted invisible text layer (ISO 32000-2, §14.6).
///
/// Its `Debug` implementation truncates long tag names to keep output bounded.
#[derive(Clone, PartialEq, Eq)]
pub struct MarkedLayer {
    tag: String,
    properties: Option<Res>,
}

impl MarkedLayer {
    /// Creates a `BMC` marked-content wrapper with tag `tag` (without leading
    /// `/`) and no property dictionary.
    #[must_use]
    pub fn new(tag: impl Into<String>) -> MarkedLayer {
        MarkedLayer {
            tag: tag.into(),
            properties: None,
        }
    }

    /// Attaches a property dictionary (`BDC`, written into `/Resources
    /// /Properties`).
    ///
    /// # Errors
    ///
    /// Returns [`ResError`] if `properties` contains a stream whose data is
    /// not held in memory.
    pub fn with_properties(mut self, properties: Dict) -> Result<MarkedLayer, ResError> {
        self.properties = Some(Res::dict(properties)?);
        Ok(self)
    }

    /// Attaches a pre-built property list [`Res`] (`BDC`).
    #[must_use]
    pub fn with_properties_res(mut self, properties: Res) -> MarkedLayer {
        self.properties = Some(properties);
        self
    }

    /// The marked-content tag name (without leading `/`).
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The optional property-list resource (`BDC`), if any.
    #[must_use]
    pub fn properties(&self) -> Option<&Res> {
        self.properties.as_ref()
    }
}

impl fmt::Debug for MarkedLayer {
    /// Bounded output: quotes at most 64 bytes of `tag` and reports whether
    /// properties are attached.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkedLayer")
            .field("tag", &BoundedBytes(self.tag.as_bytes()))
            .field("has_properties", &self.properties.is_some())
            .finish()
    }
}

/// A single word with its target bounding rectangle to place in an invisible
/// text layer.
///
/// Its `Debug` implementation prints only `text_len` and `rect`, never raw
/// document text.
#[derive(Clone, PartialEq)]
pub struct PlacedWord {
    /// UTF-8 text of the word.
    pub text: String,
    /// Bounding rectangle of the word, interpreted in the [`CoordSpace`]
    /// specified by [`InvisibleTextOpts::space`].
    pub rect: Rect,
}

impl PlacedWord {
    /// Creates a placed word from `text` and `rect`.
    #[must_use]
    pub fn new(text: impl Into<String>, rect: Rect) -> PlacedWord {
        PlacedWord {
            text: text.into(),
            rect,
        }
    }
}

impl fmt::Debug for PlacedWord {
    /// Bounded output: prints byte length and geometry, never raw text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlacedWord")
            .field("text_len", &self.text.len())
            .field("rect", &self.rect)
            .finish()
    }
}

/// An ordered line of [`PlacedWord`]s emitted together inside a single
/// `BT ... ET` text object.
///
/// Its `Debug` implementation prints only the word count, never raw text.
#[derive(Clone, Default, PartialEq)]
pub struct PlacedLine {
    /// Words on this line in reading order along the baseline.
    pub words: Vec<PlacedWord>,
}

impl PlacedLine {
    /// Creates a line containing `words`.
    #[must_use]
    pub fn new(words: Vec<PlacedWord>) -> PlacedLine {
        PlacedLine { words }
    }
}

impl fmt::Debug for PlacedLine {
    /// Bounded output: prints only the word count.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlacedLine")
            .field("words", &self.words.len())
            .finish()
    }
}

/// Options controlling invisible text layer emission ([`write_invisible_text`],
/// [`emit_invisible_text`], and their `_lines` variants).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct InvisibleTextOpts {
    /// Coordinate space of input [`PlacedWord::rect`] boxes
    /// ([`CoordSpace::Page`] by default).
    pub space: CoordSpace,
    /// Clockwise turn that would make the words upright on the page as shown,
    /// after its `/Rotate` ([`Rotation::R0`], words already upright, by
    /// default).
    ///
    /// A page scanned sideways has lines that run up or down it: where they
    /// read upwards the turn is [`Rotation::R90`], downwards
    /// [`Rotation::R270`]. Boxes stay where they are on the page, in
    /// [`Self::space`]; the turn says only which way the text in them runs.
    ///
    /// Each word is found and selected in its place at any turn. The order a
    /// viewer copies them in is its own: PDFium takes the words of an
    /// upside-down line ([`Rotation::R180`]) backwards, and Poppler the lines
    /// of text that reads upwards last to first, as both do visible text. A
    /// page that is upside down as a whole is better given a `/Rotate`.
    pub turn: Rotation,
    /// Ordering policy for input word text ([`TextOrder::Logical`] by default).
    pub text_order: TextOrder,
    /// Optional marked-content wrapper around the emitted layer (`None` by
    /// default). When set, `q ... Q` is emitted *inside* `BMC`/`BDC`...`EMC`
    /// so the block can be stripped surgically by tag.
    pub marked: Option<MarkedLayer>,
    /// Minimum font size in points (`1.0` by default) to guard against
    /// degenerate zero-height boxes.
    pub min_font_size: f32,
    /// Minimum word width in points (`0.5` by default) to guard against
    /// degenerate zero-width boxes.
    pub min_word_width: f32,
    /// Minimum `Tz` horizontal scaling percentage (`1.0` by default).
    pub min_horizontal_scale: f32,
    /// Maximum `Tz` horizontal scaling percentage (`1000.0` by default).
    pub max_horizontal_scale: f32,
    /// Optional pre-built [`GlyphlessFont`] to draw with. When `None` (the
    /// default), a font is built automatically via
    /// [`GlyphlessFont::for_texts`] — reusing the cached canonical BMP font
    /// whenever all words lie in the Basic Multilingual Plane.
    pub font: Option<GlyphlessFont>,
}

impl Default for InvisibleTextOpts {
    fn default() -> Self {
        Self::new()
    }
}

impl InvisibleTextOpts {
    /// Default options: [`CoordSpace::Page`], upright words, unmarked,
    /// `min_font_size = 1.0`, `min_word_width = 0.5`, `Tz` clamped to
    /// `1.0..=1000.0`, automatic [`GlyphlessFont`].
    #[must_use]
    pub const fn new() -> InvisibleTextOpts {
        InvisibleTextOpts {
            space: CoordSpace::Page,
            turn: Rotation::R0,
            text_order: TextOrder::Logical,
            marked: None,
            min_font_size: 1.0,
            min_word_width: 0.5,
            min_horizontal_scale: 1.0,
            max_horizontal_scale: 1000.0,
            font: None,
        }
    }

    /// Sets the coordinate space of input word rectangles.
    #[must_use]
    pub const fn with_space(mut self, space: CoordSpace) -> Self {
        self.space = space;
        self
    }

    /// Sets the clockwise turn that would make the words upright on the page
    /// as shown ([`Self::turn`]).
    #[must_use]
    pub const fn with_turn(mut self, turn: Rotation) -> Self {
        self.turn = turn;
        self
    }

    /// Sets the character/word ordering policy for emission.
    #[must_use]
    pub const fn with_text_order(mut self, text_order: TextOrder) -> Self {
        self.text_order = text_order;
        self
    }

    /// Wraps the emitted layer in `/<tag> BMC ... EMC`.
    #[must_use]
    pub fn with_marked_tag(mut self, tag: impl Into<String>) -> Self {
        self.marked = Some(MarkedLayer::new(tag));
        self
    }

    /// Wraps the emitted layer in the given [`MarkedLayer`] (`BMC` or `BDC`).
    #[must_use]
    pub fn with_marked(mut self, marked: MarkedLayer) -> Self {
        self.marked = Some(marked);
        self
    }

    /// Uses a caller-provided [`GlyphlessFont`] (for example, one built across
    /// all pages of a document with supplementary-plane characters).
    #[must_use]
    pub fn with_font(mut self, font: GlyphlessFont) -> Self {
        self.font = Some(font);
        self
    }

    /// Sets the minimum font size in points.
    #[must_use]
    pub const fn with_min_font_size(mut self, min_font_size: f32) -> Self {
        self.min_font_size = min_font_size;
        self
    }

    /// Sets the `Tz` horizontal scaling percentage clamp range.
    #[must_use]
    pub const fn with_horizontal_scale_bounds(mut self, min: f32, max: f32) -> Self {
        self.min_horizontal_scale = min;
        self.max_horizontal_scale = max;
        self
    }
}

/// Content stream bytes and resource needs produced by [`emit_invisible_text`]
/// or [`emit_invisible_text_lines`].
///
/// Its `Debug` implementation reports byte lengths and counts without printing
/// content stream bytes.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvisibleTextLayer {
    /// Encoded content-stream operations (empty when no valid words were
    /// placed).
    pub content: Vec<u8>,
    /// Resources referenced by `content` (the [`GlyphlessFont`] and, if `BDC`
    /// properties were attached, the `/Properties` dictionary).
    pub needs: ResourceNeeds,
    /// Number of non-empty words written.
    pub placed_words: usize,
    /// Number of `BT ... ET` lines written.
    pub placed_lines: usize,
}

impl InvisibleTextLayer {
    /// Returns `true` if no words were placed (`content` is empty).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.placed_words == 0
    }
}

impl fmt::Debug for InvisibleTextLayer {
    /// Bounded output: prints byte length and counts, never stream bytes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InvisibleTextLayer")
            .field("content_len", &self.content.len())
            .field("needs", &self.needs.0.len())
            .field("placed_words", &self.placed_words)
            .field("placed_lines", &self.placed_lines)
            .finish()
    }
}

/// The frame the words of a layer read upright in, and the matrix that takes
/// their boxes, in `opts.space`, into its ViewSpace.
///
/// Words turned by `opts.turn` on a page at some `/Rotate` run as upright
/// words do on the same page at the two turns' sum, so that page's geometry
/// places them.
fn text_frame(geom: &PageGeom, opts: &InvisibleTextOpts) -> (PageGeom, Matrix) {
    let frame = PageGeom {
        rotation: geom.rotation.plus(opts.turn),
        ..*geom
    };
    let into_frame = match opts.space {
        CoordSpace::Page => frame.to_view(),
        CoordSpace::View if opts.turn == Rotation::R0 => Matrix::IDENTITY,
        CoordSpace::View => geom.from_view().then(frame.to_view()),
    };
    (frame, into_frame)
}

/// Groups a flat slice of [`PlacedWord`]s into top-to-bottom, left-to-right
/// [`PlacedLine`]s as they read on the visible page (`geom`), their boxes in
/// `opts.space` and their text turned by `opts.turn`.
///
/// Words with empty text or non-finite rectangles are omitted. Output is
/// deterministic across runs and platforms.
#[must_use]
pub fn group_words_into_lines(
    words: &[PlacedWord],
    geom: &PageGeom,
    opts: &InvisibleTextOpts,
) -> Vec<PlacedLine> {
    struct ViewWord<'a> {
        word: &'a PlacedWord,
        view: Rect,
        cy: f32,
        index: usize,
    }

    let (_, into_frame) = text_frame(geom, opts);
    let mut items: Vec<ViewWord<'_>> = words
        .iter()
        .enumerate()
        .filter_map(|(index, word)| {
            if word.text.is_empty() || !word.rect.is_finite() {
                return None;
            }
            let norm = Rect::new(word.rect.x0, word.rect.y0, word.rect.x1, word.rect.y1);
            let view = into_frame.apply_rect(norm);
            if !view.is_finite() {
                return None;
            }
            let cy = 0.5 * (view.y0 + view.y1);
            Some(ViewWord {
                word,
                view,
                cy,
                index,
            })
        })
        .collect();

    if items.is_empty() {
        return Vec::new();
    }

    items.sort_by(|a, b| {
        a.cy.total_cmp(&b.cy)
            .then_with(|| a.view.x0.total_cmp(&b.view.x0))
            .then_with(|| a.index.cmp(&b.index))
    });

    struct Acc<'a> {
        words: Vec<ViewWord<'a>>,
        sum_cy: f64,
        sum_h: f64,
    }

    let mut lines: Vec<Acc<'_>> = Vec::new();
    for item in items {
        let h = f64::from(item.view.height().max(1.0));
        let placed = lines.last_mut().is_some_and(|line| {
            let n = line.words.len() as f64;
            let avg_cy = line.sum_cy / n;
            let avg_h = line.sum_h / n;
            let tol = 0.5 * avg_h.max(h);
            (f64::from(item.cy) - avg_cy).abs() <= tol
        });
        if placed {
            let line = lines.last_mut().expect("checked above");
            line.sum_cy += f64::from(item.cy);
            line.sum_h += h;
            line.words.push(item);
        } else {
            lines.push(Acc {
                sum_cy: f64::from(item.cy),
                sum_h: h,
                words: vec![item],
            });
        }
    }

    lines.sort_by(|a, b| {
        let ay = a.sum_cy / a.words.len() as f64;
        let by = b.sum_cy / b.words.len() as f64;
        ay.total_cmp(&by).then_with(|| {
            let ax = a
                .words
                .iter()
                .map(|w| w.view.x0)
                .fold(f32::INFINITY, f32::min);
            let bx = b
                .words
                .iter()
                .map(|w| w.view.x0)
                .fold(f32::INFINITY, f32::min);
            ax.total_cmp(&bx)
        })
    });

    lines
        .into_iter()
        .map(|mut acc| {
            acc.words.sort_by(|a, b| {
                a.view
                    .x0
                    .total_cmp(&b.view.x0)
                    .then_with(|| a.view.y0.total_cmp(&b.view.y0))
                    .then_with(|| a.index.cmp(&b.index))
            });
            PlacedLine {
                words: acc.words.into_iter().map(|w| w.word.clone()).collect(),
            }
        })
        .collect()
}

/// Writes an invisible `3 Tr` text layer for flat `words` (grouped into lines
/// via [`group_words_into_lines`]) directly into `writer`.
///
/// Returns `(placed_words, placed_lines)`. Writes nothing when no valid
/// non-empty words are present.
pub fn write_invisible_text(
    writer: &mut ContentWriter,
    words: &[PlacedWord],
    geom: &PageGeom,
    opts: &InvisibleTextOpts,
) -> (usize, usize) {
    let lines = group_words_into_lines(words, geom, opts);
    write_invisible_text_lines(writer, &lines, geom, opts)
}

/// Writes an invisible `3 Tr` text layer for pre-grouped `lines` directly into
/// `writer`.
///
/// Returns `(placed_words, placed_lines)`. Writes nothing when no valid
/// non-empty words are present.
pub fn write_invisible_text_lines(
    writer: &mut ContentWriter,
    lines: &[PlacedLine],
    geom: &PageGeom,
    opts: &InvisibleTextOpts,
) -> (usize, usize) {
    let (frame, into_frame) = text_frame(geom, opts);
    let from_view = frame.from_view();
    let min_fs = sanitize_positive(opts.min_font_size, 1.0);
    let min_w = sanitize_positive(opts.min_word_width, 0.5);
    let min_tz = sanitize_positive(opts.min_horizontal_scale, 1.0);
    let max_tz = sanitize_positive(opts.max_horizontal_scale, 1000.0).max(min_tz);

    // Filter to valid non-empty words per line and normalize rectangles into
    // the ViewSpace the text is upright in, so all 4 page rotations, all 4
    // turns of the text and non-zero MediaBox/CropBox origins share one exact
    // placement path.
    let mut prepared: Vec<Vec<(Cow<'_, str>, Rect)>> = lines
        .iter()
        .filter_map(|line| {
            let mut words: Vec<(Cow<'_, str>, Rect)> = line
                .words
                .iter()
                .filter_map(|w| {
                    if w.text.is_empty() || !w.rect.is_finite() {
                        return None;
                    }
                    let norm = Rect::new(w.rect.x0, w.rect.y0, w.rect.x1, w.rect.y1);
                    let vr = into_frame.apply_rect(norm);
                    if !vr.is_finite() {
                        return None;
                    }
                    let visual = match opts.text_order {
                        TextOrder::Logical => to_visual_rtl(&w.text),
                        TextOrder::AsGiven => Cow::Borrowed(w.text.as_str()),
                    };
                    Some((visual, vr))
                })
                .collect();
            if words.is_empty() {
                return None;
            }
            // In Logical mode, place words left-to-right along the visual
            // baseline so inter-word spaces bridge positive gaps and viewers'
            // visual-to-logical BiDi reordering restores logical RTL word order.
            if opts.text_order == TextOrder::Logical && words.len() > 1 {
                words.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
            }
            Some(words)
        })
        .collect();

    if prepared.is_empty() {
        return (0, 0);
    }

    let font = opts.font.clone().unwrap_or_else(|| {
        GlyphlessFont::for_texts(
            prepared
                .iter()
                .flat_map(|line| line.iter().map(|(t, _)| t.as_ref())),
        )
    });
    let font_res = font.res();
    let (a, b, c, d) = upright_text_basis(frame.rotation);

    // Emit optional marked-content wrapper OUTSIDE `q ... Q` so the marked
    // block is self-contained and removable via `pdf_content_streams::splice`.
    if let Some(layer) = &opts.marked {
        match &layer.properties {
            Some(props) => writer.begin_marked(&layer.tag, props.clone()),
            None => writer.begin_tagged(&layer.tag),
        }
    }
    writer.save();

    let mut placed_words = 0usize;
    let placed_lines = prepared.len();
    for line in &mut prepared {
        writer.begin_text();
        writer.text_mode(TextMode::Invisible);
        let mut active_fs: Option<f32> = None;

        for i in 0..line.len() {
            let (text, vr) = (&line[i].0, line[i].1);
            let h = vr.height().max(min_fs);
            let w = vr.width().max(min_w);
            if active_fs.is_none_or(|prev| (prev - h).abs() > 1e-3) {
                writer.font(font_res.clone(), h);
                active_fs = Some(h);
            }
            let origin = from_view.apply(Point::new(vr.x0, vr.y1));
            writer.text_matrix([a, b, c, d, origin.x, origin.y]);

            let mut codes = font.encode(text);
            let word_glyphs = (codes.len() / 2).max(1) as f32;
            let trailing_space = line.get(i + 1).and_then(|(next_text, next_vr)| {
                let already_spaced = text.ends_with(char::is_whitespace)
                    || next_text.starts_with(char::is_whitespace);
                (!already_spaced).then_some(next_vr.x0 - vr.x1)
            });

            // Append inter-word space to the word's own `Tj` rather than a
            // standalone 1-char `Tj` (a standalone 1-char space on `/Rotate
            // 270` triggers a spurious line break in PDFium). When `gap >
            // 0.25`, fit `word`'s own glyphs to `vr.width()` so character
            // boxes stay exact; when boxes touch or overlap (`gap <= 0.25`),
            // include the space in the fitted glyph count so it starts before
            // the next word and Poppler does not drop it.
            let fit_glyphs = match trailing_space {
                Some(gap) => {
                    codes.extend_from_slice(&[0x00, 0x20]);
                    if gap > 0.25 {
                        word_glyphs
                    } else {
                        word_glyphs + 1.0
                    }
                }
                None => word_glyphs,
            };
            // `/DW 500`: each glyph advances `0.5 * fs * (Tz / 100)`.
            let tz = (200.0 * w / (h * fit_glyphs)).clamp(min_tz, max_tz);
            writer.horizontal_scale(tz);
            writer.show(&codes);
            placed_words += 1;
        }
        writer.end_text();
    }

    writer.restore();
    if opts.marked.is_some() {
        writer.end_marked();
    }

    (placed_words, placed_lines)
}

/// Builds a standalone invisible text layer for flat `words` (grouped into
/// lines via [`group_words_into_lines`]), naming resources against `reserved`.
#[must_use]
pub fn emit_invisible_text(
    words: &[PlacedWord],
    geom: &PageGeom,
    opts: &InvisibleTextOpts,
    reserved: &Reserved,
) -> InvisibleTextLayer {
    let lines = group_words_into_lines(words, geom, opts);
    emit_invisible_text_lines(&lines, geom, opts, reserved)
}

/// Builds a standalone invisible text layer for pre-grouped `lines`, naming
/// resources against `reserved`.
#[must_use]
pub fn emit_invisible_text_lines(
    lines: &[PlacedLine],
    geom: &PageGeom,
    opts: &InvisibleTextOpts,
    reserved: &Reserved,
) -> InvisibleTextLayer {
    let mut writer = ContentWriter::new();
    let (placed_words, placed_lines) = write_invisible_text_lines(&mut writer, lines, geom, opts);
    if placed_words == 0 {
        return InvisibleTextLayer::default();
    }
    let (content, needs) = writer.finish(reserved);
    InvisibleTextLayer {
        content,
        needs,
        placed_words,
        placed_lines,
    }
}

/// Unit baseline and ascent basis `(a, b, c, d)` in PageSpace that produces
/// upright left-to-right text after applying the page's `/Rotate`.
const fn upright_text_basis(rotation: Rotation) -> (f32, f32, f32, f32) {
    match rotation {
        Rotation::R0 => (1.0, 0.0, 0.0, 1.0),
        Rotation::R90 => (0.0, 1.0, -1.0, 0.0),
        Rotation::R180 => (-1.0, 0.0, 0.0, -1.0),
        Rotation::R270 => (0.0, -1.0, 1.0, 0.0),
    }
}

fn sanitize_positive(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// Converts a logical-order word into visual left-to-right order when it
/// contains strong right-to-left characters (Hebrew, Arabic, Syriac, Thaana,
/// NKo), keeping combining marks attached to their base character and keeping
/// embedded LTR/digit subruns in forward order. Returns `Cow::Borrowed` at
/// zero cost for pure LTR/CJK/ASCII words.
fn to_visual_rtl(word: &str) -> Cow<'_, str> {
    if !word.chars().any(is_strong_rtl) {
        return Cow::Borrowed(word);
    }

    // Group into base + trailing combining-mark slices so diacritics stay
    // attached after their base character when reversed.
    let mut clusters: Vec<&str> = Vec::new();
    let mut iter = word.char_indices().peekable();
    while let Some((start, _)) = iter.next() {
        let mut end = word.len();
        while let Some(&(next_i, next_ch)) = iter.peek() {
            if is_combining_mark(next_ch) {
                iter.next();
            } else {
                end = next_i;
                break;
            }
        }
        clusters.push(&word[start..end]);
    }

    // Reverse the overall cluster sequence (RTL base direction), then re-reverse
    // any contiguous run of strong-LTR or ASCII/Arabic-Indic digit clusters so
    // embedded numbers/Latin tokens remain left-to-right.
    clusters.reverse();
    let mut i = 0;
    while i < clusters.len() {
        if is_ltr_or_digit_cluster(clusters[i]) {
            let mut j = i + 1;
            while j < clusters.len() && is_ltr_or_digit_cluster(clusters[j]) {
                j += 1;
            }
            clusters[i..j].reverse();
            i = j;
        } else {
            i += 1;
        }
    }

    let mut out = String::with_capacity(word.len());
    for cluster in clusters {
        // Mirror ASCII paired delimiters inside RTL words.
        if cluster.len() == 1 {
            let ch = cluster.chars().next().expect("non-empty");
            out.push(mirror_ascii_bracket(ch));
        } else {
            out.push_str(cluster);
        }
    }
    Cow::Owned(out)
}

fn is_strong_rtl(c: char) -> bool {
    matches!(
        c as u32,
        0x0590..=0x05FF   // Hebrew
        | 0x0600..=0x06FF // Arabic
        | 0x0700..=0x074F // Syriac
        | 0x0750..=0x077F // Arabic Supplement
        | 0x0780..=0x07BF // Thaana
        | 0x07C0..=0x07FF // NKo
        | 0x08A0..=0x08FF // Arabic Extended-A
        | 0xFB1D..=0xFDFF // Hebrew/Arabic Presentation Forms-A
        | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
    ) && !is_combining_mark(c)
        && !matches!(c as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9)
}

fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
        | 0x0591..=0x05BD
        | 0x05BF
        | 0x05C1..=0x05C2
        | 0x05C4..=0x05C5
        | 0x05C7
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8
        | 0x06EA..=0x06ED
        | 0x200C..=0x200D
        | 0xFE20..=0xFE2F
    )
}

fn is_ltr_or_digit_cluster(cluster: &str) -> bool {
    let Some(first) = cluster.chars().next() else {
        return false;
    };
    first.is_ascii_alphanumeric() || matches!(first as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9)
}

fn mirror_ascii_bracket(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Summary of visible text, invisible text, glyphless-font text, enclosing
/// marked-content tags, and image coverage found on a page by
/// [`detect_invisible_text`].
///
/// Reports raw PDF facts without heuristic thresholds so callers choose their
/// own policies.
///
/// Its `Debug` implementation bounds reported marked-content tag names.
#[derive(Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct InvisibleTextReport {
    /// Total non-whitespace Unicode characters decoded across all text runs
    /// (both visible and invisible).
    pub total_chars: usize,
    /// Non-whitespace Unicode characters rendered in `3 Tr`
    /// ([`TextMode::Invisible`]) or `7 Tr` ([`TextMode::Clip`]).
    pub invisible_mode_chars: usize,
    /// Non-whitespace Unicode characters rendered in a known glyphless font
    /// ([`GlyphlessFont::is_glyphless`]).
    pub glyphless_font_chars: usize,
    /// Non-whitespace Unicode characters classified as invisible by *either*
    /// rendering mode (`3 Tr` / `7 Tr`) or a known glyphless font.
    pub invisible_chars: usize,
    /// Non-whitespace Unicode characters classified as visible.
    pub visible_chars: usize,
    /// Total character codes (glyphs, including spaces and unmapped codes)
    /// across all text runs.
    pub total_glyphs: usize,
    /// Character codes rendered in `3 Tr` / `7 Tr` or a known glyphless font.
    pub invisible_glyphs: usize,
    /// Number of [`TextShow`](crate::TextShow) runs classified as invisible.
    pub invisible_runs: usize,
    /// Number of [`TextShow`](crate::TextShow) runs classified as visible.
    pub visible_runs: usize,
    /// Number of images (Image XObjects and inline images) drawn on the page.
    pub image_count: usize,
    /// Fraction (`0.0..=1.0`) of the page's visible box covered by the 2D
    /// union of clipped image bounding boxes (`0.0` when `page_box` is empty).
    pub image_coverage: f32,
    /// Axis-aligned bounding box uniting all invisible text glyphs in
    /// PageSpace, if any had finite geometry.
    pub invisible_bounds: Option<Rect>,
    /// Distinct marked-content tags (without leading `/`, in first-seen order,
    /// up to 64) enclosing invisible text runs on the page.
    pub marked_tags: Vec<Vec<u8>>,
}

impl InvisibleTextReport {
    /// Returns `true` if any non-whitespace invisible characters were found.
    #[must_use]
    pub const fn has_invisible_text(&self) -> bool {
        self.invisible_chars > 0
    }

    /// Returns `true` if any non-whitespace visible characters were found.
    #[must_use]
    pub const fn has_visible_text(&self) -> bool {
        self.visible_chars > 0
    }

    /// Returns `true` if `tag` (without leading `/`) enclosed at least one
    /// invisible text run on the page.
    #[must_use]
    pub fn has_marked_tag(&self, tag: &[u8]) -> bool {
        self.marked_tags.iter().any(|t| t.as_slice() == tag)
    }
}

impl fmt::Debug for InvisibleTextReport {
    /// Bounded output: truncates marked-content tags to at most 64 bytes each
    /// and prints at most 16 tags.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tags: Vec<BoundedBytes<'_>> = self
            .marked_tags
            .iter()
            .take(16)
            .map(|t| BoundedBytes(t))
            .collect();
        f.debug_struct("InvisibleTextReport")
            .field("total_chars", &self.total_chars)
            .field("invisible_mode_chars", &self.invisible_mode_chars)
            .field("glyphless_font_chars", &self.glyphless_font_chars)
            .field("invisible_chars", &self.invisible_chars)
            .field("visible_chars", &self.visible_chars)
            .field("total_glyphs", &self.total_glyphs)
            .field("invisible_glyphs", &self.invisible_glyphs)
            .field("invisible_runs", &self.invisible_runs)
            .field("visible_runs", &self.visible_runs)
            .field("image_count", &self.image_count)
            .field("image_coverage", &self.image_coverage)
            .field("invisible_bounds", &self.invisible_bounds)
            .field("marked_tags_count", &self.marked_tags.len())
            .field("marked_tags_sample", &tags)
            .finish()
    }
}

/// Inspects `content` (and Form XObjects according to `forms`) for visible and
/// invisible text runs, glyphless fonts, enclosing marked-content tags, and
/// image coverage of `page_box`, without collecting non-fatal [`Fault`]s.
///
/// # Errors
///
/// Returns any [`Error`] raised by [`interpret`](crate::interpret), including
/// [`Error::Budget`] if `budget` is exhausted.
pub fn detect_invisible_text<'o, O>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    page_box: Rect,
    forms: Forms,
    budget: &mut Budget,
) -> Result<InvisibleTextReport, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    detect_invisible_text_with(
        objects,
        content,
        resources,
        fonts,
        page_box,
        forms,
        budget,
        &mut (),
    )
}

/// [`detect_invisible_text`], reporting recoverable ISO 32000-2 departures to
/// `sink`.
///
/// # Errors
///
/// Same error conditions as [`detect_invisible_text`].
#[allow(clippy::too_many_arguments)]
pub fn detect_invisible_text_with<'o, O, S>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    page_box: Rect,
    forms: Forms,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<InvisibleTextReport, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    phase!(
        DEBUG,
        "detect_invisible_text",
        bytes = content.bytes().len()
    );
    holding(content, budget, |budget, held| {
        detect_held(
            objects, content, resources, fonts, page_box, forms, budget, held, sink,
        )
    })
}

/// [`detect_invisible_text_with`]'s work, `content` held by it ([`holding`]).
#[allow(clippy::too_many_arguments)]
fn detect_held<'o, O, S>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    page_box: Rect,
    forms: Forms,
    budget: &mut Budget,
    held: &mut usize,
    sink: &mut S,
) -> Result<InvisibleTextReport, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let mut report = InvisibleTextReport::default();
    let mut image_rects: Vec<Rect> = Vec::new();
    let valid_page = !page_box.is_empty() && page_box.is_finite();
    let mut stop_err: Option<Error> = None;

    let opts = Opts {
        forms,
        wants: Wants {
            ops: Operators::NONE,
            text: true,
            paths: false,
        },
    };

    interpret_held(
        objects,
        content,
        resources,
        fonts,
        opts,
        budget,
        held,
        Unlexed::Fails,
        sink,
        &mut |event| {
            match event.kind {
                Kind::Text(show) => {
                    let is_invisible_mode =
                        matches!(show.mode, TextMode::Invisible | TextMode::Clip);
                    let is_glyphless = show.font.is_some_and(GlyphlessFont::is_glyphless);
                    let is_invisible = is_invisible_mode || is_glyphless;

                    if is_invisible {
                        report.invisible_runs += 1;
                        for mark in event.marks.iter() {
                            if !mark.tag.is_empty()
                                && report.marked_tags.len() < MAX_REPORTED_TAGS
                                && !report
                                    .marked_tags
                                    .iter()
                                    .any(|t| t.as_slice() == &*mark.tag)
                            {
                                if let Err(exhausted) = event.budget.charge_memory(mark.tag.len()) {
                                    stop_err = Some(Error::Budget(exhausted));
                                    return ControlFlow::Break(());
                                }
                                report.marked_tags.push(mark.tag.to_vec());
                            }
                        }
                    } else {
                        report.visible_runs += 1;
                    }

                    for glyph in show.glyphs() {
                        report.total_glyphs += 1;
                        if is_invisible {
                            report.invisible_glyphs += 1;
                            let b = glyph.quad.bounds();
                            if b.is_finite() {
                                report.invisible_bounds = Some(match report.invisible_bounds {
                                    Some(prev) => prev.union(b),
                                    None => b,
                                });
                            }
                        }
                        if let Some(text) = glyph.text() {
                            let non_ws = text.chars().filter(|c| !c.is_whitespace()).count();
                            report.total_chars += non_ws;
                            if is_invisible_mode {
                                report.invisible_mode_chars += non_ws;
                            }
                            if is_glyphless {
                                report.glyphless_font_chars += non_ws;
                            }
                            if is_invisible {
                                report.invisible_chars += non_ws;
                            } else {
                                report.visible_chars += non_ws;
                            }
                        }
                    }
                }
                Kind::Image(img) => {
                    report.image_count += 1;
                    if valid_page && let Some(clipped) = img.quad.bounds().intersect(page_box) {
                        if let Err(exhausted) = event.budget.charge_memory(size_of::<Rect>()) {
                            stop_err = Some(Error::Budget(exhausted));
                            return ControlFlow::Break(());
                        }
                        image_rects.push(clipped);
                    }
                }
                _ => {}
            }
            ControlFlow::Continue(())
        },
    )?;

    if let Some(err) = stop_err {
        return Err(err);
    }

    if valid_page && !image_rects.is_empty() {
        let page_area = f64::from(page_box.width()) * f64::from(page_box.height());
        if page_area > 0.0 && page_area.is_finite() {
            let union_area = rect_union_area(&mut image_rects);
            report.image_coverage = ((union_area / page_area) as f32).clamp(0.0, 1.0);
        }
    }

    Ok(report)
}

/// Computes the 2D union area of axis-aligned rectangles via exact coordinate
/// compression sweep-line (up to [`MAX_EXACT_UNION_RECTS`], conservatively
/// bounding any additional smaller rects).
fn rect_union_area(rects: &mut [Rect]) -> f64 {
    if rects.is_empty() {
        return 0.0;
    }
    let exact_slice = if rects.len() > MAX_EXACT_UNION_RECTS {
        rects.sort_by(|a, b| {
            let area_a = f64::from(a.width()) * f64::from(a.height());
            let area_b = f64::from(b.width()) * f64::from(b.height());
            area_b.total_cmp(&area_a)
        });
        &rects[..MAX_EXACT_UNION_RECTS]
    } else {
        &*rects
    };

    let mut xs: Vec<f32> = Vec::with_capacity(exact_slice.len() * 2);
    for r in exact_slice {
        xs.push(r.x0);
        xs.push(r.x1);
    }
    xs.sort_by(f32::total_cmp);
    xs.dedup();

    let mut intervals: Vec<(f32, f32)> = Vec::new();
    let mut area = 0.0f64;
    for pair in xs.windows(2) {
        let (x0, x1) = (pair[0], pair[1]);
        let dx = f64::from(x1) - f64::from(x0);
        if dx <= 0.0 {
            continue;
        }
        intervals.clear();
        for r in exact_slice {
            if r.x0 <= x0 && r.x1 >= x1 {
                intervals.push((r.y0, r.y1));
            }
        }
        if intervals.is_empty() {
            continue;
        }
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let mut cur_y0 = intervals[0].0;
        let mut cur_y1 = intervals[0].1;
        let mut covered_y = 0.0f64;
        for &(y0, y1) in &intervals[1..] {
            if y0 <= cur_y1 {
                cur_y1 = cur_y1.max(y1);
            } else {
                covered_y += f64::from(cur_y1) - f64::from(cur_y0);
                cur_y0 = y0;
                cur_y1 = y1;
            }
        }
        covered_y += f64::from(cur_y1) - f64::from(cur_y0);
        area += dx * covered_y;
    }

    if rects.len() > MAX_EXACT_UNION_RECTS {
        for r in &rects[MAX_EXACT_UNION_RECTS..] {
            area += f64::from(r.width()) * f64::from(r.height());
        }
    }
    area
}

// ---------------------------------------------------------------------------
// Stripping
// ---------------------------------------------------------------------------

/// Which invisible text elements [`strip_invisible_text`] removes from a page.
///
/// Its `Debug` implementation truncates long tag names to keep output bounded.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum StripTarget {
    /// Remove all non-clipping invisible text runs: text shown in `3 Tr`
    /// ([`TextMode::Invisible`]) or in a known glyphless font
    /// ([`GlyphlessFont::is_glyphless`], unless the rendering mode adds text
    /// to the clip, i.e. `4..=7 Tr`).
    #[default]
    InvisibleText,
    /// Remove marked-content sequences (`BMC` / `BDC` ... `EMC`) whose tag
    /// equals the given bytes (without leading `/`). Uses zero-copy surgical
    /// splicing via [`pdf_content_streams::splice`] whenever safe.
    MarkedTag(Vec<u8>),
    /// Remove marked-content sequences matching the given tag **and** any
    /// remaining untagged `3 Tr` or non-clipping glyphless-font text runs.
    MarkedTagOrInvisible(Vec<u8>),
}

impl StripTarget {
    /// Creates [`StripTarget::MarkedTag`] from a UTF-8 tag name (without
    /// leading `/`).
    #[must_use]
    pub fn marked_tag(tag: impl AsRef<[u8]>) -> StripTarget {
        StripTarget::MarkedTag(tag.as_ref().to_vec())
    }

    /// Creates [`StripTarget::MarkedTagOrInvisible`] from a tag name (without
    /// leading `/`).
    #[must_use]
    pub fn marked_tag_or_invisible(tag: impl AsRef<[u8]>) -> StripTarget {
        StripTarget::MarkedTagOrInvisible(tag.as_ref().to_vec())
    }

    fn tag(&self) -> Option<&[u8]> {
        match self {
            StripTarget::InvisibleText => None,
            StripTarget::MarkedTag(tag) | StripTarget::MarkedTagOrInvisible(tag) => Some(tag),
        }
    }

    fn strips_invisible(&self) -> bool {
        matches!(
            self,
            StripTarget::InvisibleText | StripTarget::MarkedTagOrInvisible(_)
        )
    }
}

impl fmt::Debug for StripTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StripTarget::InvisibleText => f.write_str("InvisibleText"),
            StripTarget::MarkedTag(tag) => f
                .debug_tuple("MarkedTag")
                .field(&BoundedBytes(tag))
                .finish(),
            StripTarget::MarkedTagOrInvisible(tag) => f
                .debug_tuple("MarkedTagOrInvisible")
                .field(&BoundedBytes(tag))
                .finish(),
        }
    }
}

/// Options controlling [`strip_invisible_text`] and
/// [`strip_invisible_text_with`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StripOpts {
    /// What to remove ([`StripTarget::InvisibleText`] by default).
    pub target: StripTarget,
    /// Whether to descend into Form XObjects (`Do`, [`Forms::Descend`] by
    /// default).
    pub forms: Forms,
}

impl StripOpts {
    /// Strips all untagged `3 Tr` and non-clipping glyphless-font text runs
    /// (descending into Form XObjects).
    #[must_use]
    pub fn invisible_text() -> StripOpts {
        StripOpts::default()
    }

    /// Strips marked-content sequences matching `tag` (without leading `/`).
    #[must_use]
    pub fn marked_tag(tag: impl AsRef<[u8]>) -> StripOpts {
        StripOpts {
            target: StripTarget::marked_tag(tag),
            forms: Forms::Descend,
        }
    }

    /// Strips marked-content sequences matching `tag` as well as any untagged
    /// `3 Tr` or non-clipping glyphless-font text runs.
    #[must_use]
    pub fn marked_tag_or_invisible(tag: impl AsRef<[u8]>) -> StripOpts {
        StripOpts {
            target: StripTarget::marked_tag_or_invisible(tag),
            forms: Forms::Descend,
        }
    }

    /// Sets the Form XObject traversal policy.
    #[must_use]
    pub const fn with_forms(mut self, forms: Forms) -> Self {
        self.forms = forms;
        self
    }
}

/// Replacement content for a page's `/Contents` streams returned inside
/// [`StrippedPage`].
///
/// Exhaustive on purpose: replacement content is either per-stream surgical
/// slices or one combined rewritten stream. Its `Debug` implementation reports
/// stream counts and byte lengths rather than raw content bytes.
#[derive(Clone, PartialEq, Eq)]
pub enum StrippedStreams {
    /// Surgical per-stream splice matching the input [`Concat`] stream order:
    /// `None` means that stream is untouched and may be kept verbatim;
    /// `Some(bytes)` replaces that stream's bytes (empty bytes indicate the
    /// stream became empty).
    PerStream(Vec<Option<Vec<u8>>>),
    /// Single rewritten content stream replacing all of the page's `/Contents`.
    Combined(Vec<u8>),
}

impl fmt::Debug for StrippedStreams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StrippedStreams::PerStream(slots) => {
                let lens: Vec<Option<usize>> =
                    slots.iter().map(|s| s.as_ref().map(Vec::len)).collect();
                f.debug_tuple("PerStream").field(&lens).finish()
            }
            StrippedStreams::Combined(bytes) => {
                f.debug_tuple("Combined").field(&bytes.len()).finish()
            }
        }
    }
}

/// Result of [`strip_invisible_text`] and [`strip_invisible_text_with`].
///
/// Its `Debug` implementation prints counts and byte lengths without raw
/// content bytes.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StrippedPage {
    /// Replacement page content stream(s), or `None` when the page's own
    /// content stream was unchanged.
    pub page: Option<StrippedStreams>,
    /// Rewritten bytes of each Form XObject whose content changed, in first-
    /// visited order.
    pub forms: Vec<(ObjectId, Vec<u8>)>,
    /// Number of text-showing operations (`Tj`, `TJ`, `'`, `"`) removed by the
    /// operator rewriter.
    pub removed_runs: usize,
    /// Number of marked-content ranges (`BMC` / `BDC` ... `EMC`) removed.
    pub removed_marks: usize,
}

impl StrippedPage {
    /// Returns `true` if either the page content or any Form XObject changed.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.page.is_some() || !self.forms.is_empty()
    }
}

impl fmt::Debug for StrippedPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let form_lens: Vec<(ObjectId, usize)> =
            self.forms.iter().map(|(id, b)| (*id, b.len())).collect();
        f.debug_struct("StrippedPage")
            .field("page", &self.page)
            .field("forms", &form_lens)
            .field("removed_runs", &self.removed_runs)
            .field("removed_marks", &self.removed_marks)
            .finish()
    }
}

/// Strips matching invisible text or marked-content layers from `content` (and
/// Form XObjects according to `opts.forms`) without collecting non-fatal
/// [`Fault`]s.
///
/// When `opts.target` is [`StripTarget::MarkedTag`] and no Form XObjects hold
/// that tag, this attempts a zero-copy surgical splice via
/// [`pdf_content_streams::splice`] first so untouched page streams stay
/// byte-for-byte identical. Otherwise (or if splicing is refused because the
/// marked block leaks graphics state), it rewrites the affected streams via
/// [`interpret_with`](crate::interpret_with) while preserving visible glyphs (including exact
/// positioning when visible and invisible text share one `BT ... ET`),
/// clipping text (`7 Tr`), paths, images, and inline images.
///
/// # Errors
///
/// Returns [`Error::PageStream`] if `content.undecoded()` is non-empty,
/// [`Error::CappedInlineImage`] or [`Error::Unwritable`] if an inline image or
/// rewritten text position cannot be written back safely, [`Error::Budget`] if
/// `budget` runs out, or any [`Error`] from [`interpret`](crate::interpret).
pub fn strip_invisible_text<'o, O>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    opts: &StripOpts,
    budget: &mut Budget,
) -> Result<StrippedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    strip_invisible_text_with(objects, content, resources, fonts, opts, budget, &mut ())
}

/// [`strip_invisible_text`], reporting recoverable ISO 32000-2 departures to
/// `sink`.
///
/// # Errors
///
/// Same error conditions as [`strip_invisible_text`].
pub fn strip_invisible_text_with<'o, O, S>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    opts: &StripOpts,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<StrippedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    phase!(DEBUG, "strip_invisible_text", bytes = content.bytes().len());
    if let Some(unreadable) = content.undecoded().first() {
        return Err(Error::PageStream(unreadable.clone()));
    }
    // The content is held once while it's scanned and rewritten.
    holding(content, budget, |budget, held| {
        // Fast path: surgical zero-copy splice when targeting a MarkedTag alone
        // and no Form XObject holds that tag.
        if let StripTarget::MarkedTag(tag) = &opts.target
            && let Some(spliced) =
                try_splice_marked_tag(objects, content, resources, fonts, tag, opts.forms, budget)?
        {
            return Ok(spliced);
        }

        strip_via_interpret(objects, content, resources, fonts, opts, budget, held, sink)
    })
}

/// Attempts surgical removal of top-level marked-content ranges matching `tag`
/// using [`pdf_content_streams::splice`].
///
/// Returns `Ok(Some(result))` when handled definitively (either nothing to
/// remove or cleanly spliced), `Ok(None)` when we should fall back to the full
/// interpreter rewrite (e.g. the tag also appears inside a Form XObject,
/// marked content is unbalanced, or `splice` refuses a range as unsafe).
fn try_splice_marked_tag<'o, O>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    tag: &[u8],
    forms: Forms,
    budget: &mut Budget,
) -> Result<Option<StrippedPage>, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    // If descending into Form XObjects, quickly check whether `tag` appears in
    // any Form XObject. `Wants::NONE` still emits `MarkedBegin` cheaply.
    if forms == Forms::Descend {
        let mut found_in_form = false;
        let mut found_on_page = false;
        // The forms the scan reads are let go as it ends, and given back then:
        // the rewrite reads them again.
        let mut scanned = 0;
        let scan = interpret_held(
            objects,
            content,
            resources,
            fonts,
            Opts {
                forms: Forms::Descend,
                wants: Wants::NONE,
            },
            budget,
            &mut scanned,
            Unlexed::Fails,
            &mut (),
            &mut |event| {
                if let Kind::MarkedBegin(mark) = event.kind
                    && &*mark.tag == tag
                {
                    if event.at.stream.is_some() {
                        found_in_form = true;
                        return ControlFlow::Break(());
                    }
                    found_on_page = true;
                }
                ControlFlow::Continue(())
            },
        );
        budget.release_memory(scanned);
        scan?;
        if found_in_form {
            return Ok(None);
        }
        if !found_on_page {
            return Ok(Some(StrippedPage::default()));
        }
    }

    let res_cx = ResCx::read(objects, resources, budget)?;
    let props = Properties::default();
    let ranges = match marked(content, &props, &res_cx, CodedEnds::StandIn, budget) {
        Ok(ranges) => ranges,
        Err(err) => {
            if matches!(
                err.kind,
                pdf_content_streams::ErrorKind::Marked | pdf_content_streams::ErrorKind::Emc
            ) {
                return Ok(None);
            }
            return Err(Error::Content {
                form: None,
                error: err,
            });
        }
    };

    // Select outermost matching ranges (skip any nested range whose parent
    // also matched `tag`).
    let mut spans = Vec::new();
    let mut skip_deeper_than: Option<u16> = None;
    for m in &ranges {
        if let Some(d) = skip_deeper_than {
            if m.depth > d {
                continue;
            }
            skip_deeper_than = None;
        }
        if m.tag.as_slice() == tag {
            spans.push(m.span);
            skip_deeper_than = Some(m.depth);
        }
    }

    if spans.is_empty() {
        return Ok(Some(StrippedPage::default()));
    }

    let kept = match splice(content, &res_cx, CodedEnds::StandIn, &spans, budget) {
        Ok(kept) => kept,
        Err(SpliceError::Unsafe(_)) => return Ok(None),
        Err(SpliceError::Budget(b)) => return Err(Error::Budget(b)),
        Err(SpliceError::Capped(span)) => {
            let at = content.offset(span.start).unwrap_or(0);
            return Err(Error::CappedInlineImage { form: None, at });
        }
        Err(SpliceError::Read(err)) => {
            return Err(Error::Content {
                form: None,
                error: err,
            });
        }
        Err(_) => return Ok(None),
    };

    let mut slots: Vec<Option<Vec<u8>>> = Vec::with_capacity(kept.len());
    let mut any_changed = false;
    for cow in kept {
        match cow {
            Cow::Borrowed(_) => slots.push(None),
            Cow::Owned(bytes) => {
                any_changed = true;
                slots.push(Some(bytes));
            }
        }
    }

    Ok(Some(StrippedPage {
        page: any_changed.then_some(StrippedStreams::PerStream(slots)),
        forms: Vec::new(),
        removed_runs: 0,
        removed_marks: spans.len(),
    }))
}

/// Full interpreter-backed stripping pass over the page and (when enabled)
/// every Form XObject it draws, `content` held by the caller ([`holding`]).
#[allow(clippy::too_many_arguments)]
fn strip_via_interpret<'o, O, S>(
    objects: O,
    content: &Concat<'_>,
    resources: Option<&'o Object>,
    fonts: &Fonts,
    opts: &StripOpts,
    budget: &mut Budget,
    held: &mut usize,
    sink: &mut S,
) -> Result<StrippedPage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let mut page = StripStream::default();
    let mut form_index: HashMap<ObjectId, usize> = HashMap::new();
    let mut forms: Vec<(ObjectId, StripStream)> = Vec::new();
    let mut uses: Vec<UseFrame> = Vec::new();
    let mut stop_err: Option<Error> = None;

    let interp_opts = Opts {
        forms: opts.forms,
        wants: Wants {
            ops: Operators::ALL,
            text: true,
            paths: false,
        },
    };

    interpret_held(
        objects,
        content,
        resources,
        fonts,
        interp_opts,
        budget,
        held,
        Unlexed::Fails,
        sink,
        &mut |mut event| {
            match &event.kind {
                Kind::FormBegin(form) => {
                    // Flush any pending text op in the enclosing stream before
                    // entering the Form XObject.
                    let flush_res = match uses.last_mut() {
                        None => page.flush_pending(None, opts, event.budget),
                        Some(u) if u.first => {
                            forms[u.idx]
                                .1
                                .flush_pending(Some(u.form), opts, event.budget)
                        }
                        Some(_) => Ok(()),
                    };
                    if let Err(err) = flush_res {
                        stop_err = Some(err);
                        return ControlFlow::Break(());
                    }
                    let (idx, first) = match form_index.get(&form.form) {
                        Some(&idx) => (idx, false),
                        None => {
                            let idx = forms.len();
                            form_index.insert(form.form, idx);
                            forms.push((form.form, StripStream::default()));
                            (idx, true)
                        }
                    };
                    uses.push(UseFrame {
                        form: form.form,
                        idx,
                        first,
                        inline_cursor: 0,
                    });
                }
                Kind::FormEnd(_) => {
                    if let Some(ended) = uses.pop() {
                        if ended.first {
                            if let Err(err) = forms[ended.idx].1.finish_frames(
                                Some(ended.form),
                                opts,
                                event.budget,
                            ) {
                                stop_err = Some(err);
                                return ControlFlow::Break(());
                            }
                        } else {
                            let expected = &forms[ended.idx].1.out.inlines;
                            if ended.inline_cursor != expected.len() {
                                let at = expected.get(ended.inline_cursor).map_or(0, |s| s.orig_at);
                                stop_err = Some(Error::Unwritable {
                                    form: Some(ended.form),
                                    at,
                                    why: Unwritable::InlineStream,
                                });
                                return ControlFlow::Break(());
                            }
                        }
                    }
                }
                Kind::Text(show) => {
                    let is_invisible = show.mode == TextMode::Invisible
                        || (!show.mode.clips()
                            && show.font.is_some_and(GlyphlessFont::is_glyphless));
                    match uses.last_mut() {
                        None => page.record_text(is_invisible),
                        Some(u) if u.first => forms[u.idx].1.record_text(is_invisible),
                        Some(_) => {}
                    }
                }
                Kind::Op => {
                    let res = match uses.last_mut() {
                        None => page.handle_op(None, &mut event, opts),
                        Some(u) if u.first => {
                            forms[u.idx].1.handle_op(Some(u.form), &mut event, opts)
                        }
                        Some(u) => check_repeat_op(
                            &mut forms[u.idx].1.out,
                            u.form,
                            &mut u.inline_cursor,
                            &event.at,
                        ),
                    };
                    if let Err(err) = res {
                        stop_err = Some(err);
                        return ControlFlow::Break(());
                    }
                }
                _ => {}
            }
            ControlFlow::Continue(())
        },
    )?;

    if let Some(err) = stop_err {
        return Err(err);
    }

    page.finish_frames(None, opts, budget)?;

    let mut total_runs = page.removed_runs;
    let mut total_marks = page.removed_marks;
    let reserved = Reserved::default();
    let mut verified_bytes = 0usize;

    let page_out = if page.changed {
        let bytes = finish_stream(page.out, None, &reserved, budget, &mut verified_bytes)?;
        Some(StrippedStreams::Combined(bytes))
    } else {
        None
    };

    let mut out_forms = Vec::new();
    for (id, form_strip) in forms {
        total_runs += form_strip.removed_runs;
        total_marks += form_strip.removed_marks;
        if form_strip.changed {
            let bytes = finish_stream(
                form_strip.out,
                Some(id),
                &reserved,
                budget,
                &mut verified_bytes,
            )?;
            out_forms.push((id, bytes));
        }
    }

    Ok(StrippedPage {
        page: page_out,
        forms: out_forms,
        removed_runs: total_runs,
        removed_marks: total_marks,
    })
}

/// One raw operation buffered inside a `q ... Q` frame while deciding whether
/// the entire `q ... Q` block is pure invisible text and can be elided.
struct BufferedOp {
    operands: Vec<Vec<u8>>,
    op: Vec<u8>,
    bytes_len: usize,
}

impl BufferedOp {
    fn from_slices<'a>(operands: impl IntoIterator<Item = &'a [u8]>, op: &[u8]) -> BufferedOp {
        let operands: Vec<Vec<u8>> = operands.into_iter().map(<[u8]>::to_vec).collect();
        let bytes_len = op.len() + 1 + operands.iter().map(|o| o.len() + 1).sum::<usize>();
        BufferedOp {
            operands,
            op: op.to_vec(),
            bytes_len,
        }
    }
}

/// Active `q ... Q` frame buffered to allow eliding pure invisible-text
/// `q ... Q` blocks without leaving dead text-state shells behind.
struct SaveFrame {
    ops: Vec<BufferedOp>,
    /// True if any visible content, non-text-state drawing/clip, inline image,
    /// XObject, shading, or unbalanced BT/mark happened inside this `q ... Q`.
    has_kept_visible: bool,
    /// True if at least one invisible text run or target mark was stripped
    /// inside this `q ... Q`.
    has_stripped: bool,
    /// Text-object nesting depth when `q` ran (so `BT` crossing `q...Q`
    /// prevents elision).
    in_text_at_start: bool,
    /// Open marked-content depth when `q` ran (so marks crossing `q...Q`
    /// prevent elision).
    mark_depth_at_start: usize,
}

/// A text-showing operation (`Tj`, `TJ`, `'`, `"`) stashed on `Kind::Op` until
/// its `Kind::Text` event(s) arrive immediately after.
struct PendingTextOp {
    op: Operator,
    operands: Vec<Vec<u8>>,
    name: Vec<u8>,
    start: usize,
    state_before: State,
    moved_after: Option<State>,
    in_target_mark: bool,
    saw_invisible: bool,
    saw_visible: bool,
}

#[derive(Default)]
struct StripStream {
    out: StreamOut,
    frames: Vec<SaveFrame>,
    pending: Option<PendingTextOp>,
    /// True after stripping a `Tj`/`TJ` inside a `BT...ET` before the next
    /// explicit positioning operator resets the pen.
    pen_dirty: bool,
    /// Whether we are currently inside `BT ... ET`.
    in_text: bool,
    /// Depth of enclosing marked-content ranges matching `opts.target.tag()`.
    target_mark_depth: usize,
    changed: bool,
    removed_runs: usize,
    removed_marks: usize,
}

impl StripStream {
    fn record_text(&mut self, is_invisible: bool) {
        if let Some(pending) = &mut self.pending {
            if is_invisible {
                pending.saw_invisible = true;
            } else {
                pending.saw_visible = true;
            }
        }
    }

    fn emit_raw<'a>(
        &mut self,
        operands: impl IntoIterator<Item = &'a [u8]>,
        op: &[u8],
        visible: bool,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        if let Some(frame) = self.frames.last_mut() {
            let item = BufferedOp::from_slices(operands, op);
            budget.charge_memory(item.bytes_len)?;
            if visible {
                frame.has_kept_visible = true;
            }
            frame.ops.push(item);
        } else {
            let before = self.out.kept;
            self.out.operation(operands, op);
            budget.charge_memory(self.out.kept - before)?;
        }
        Ok(())
    }

    fn mark_stripped_in_frame(&mut self) {
        self.changed = true;
        if let Some(frame) = self.frames.last_mut() {
            frame.has_stripped = true;
        }
    }

    fn flush_pending(
        &mut self,
        form: Option<ObjectId>,
        opts: &StripOpts,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        let strip_by_mark = pending.in_target_mark;
        let strip_by_invisible = opts.target.strips_invisible()
            && !pending.saw_visible
            && (pending.saw_invisible || pending.state_before.text.mode == TextMode::Invisible);
        let should_strip = strip_by_mark || strip_by_invisible;

        if should_strip {
            self.removed_runs += 1;
            self.mark_stripped_in_frame();
            // When dropping an entire target marked block, omit everything
            // inside it; otherwise preserve non-showing side effects (`Tw`,
            // `Tc`, `T*`) of `'` and `"` and mark pen dirty for `Tj`/`TJ`.
            if !strip_by_mark {
                match pending.op {
                    Operator::NextLineShow => {
                        self.emit_raw([], b"T*", false, budget)?;
                        self.pen_dirty = false;
                    }
                    Operator::NextLineShowSpaced => {
                        if let Some(after) = &pending.moved_after {
                            let tw = exact_real_at(form, pending.start, after.text.word_space)?;
                            let tc = exact_real_at(form, pending.start, after.text.char_space)?;
                            self.emit_raw([tw.as_slice()], b"Tw", false, budget)?;
                            self.emit_raw([tc.as_slice()], b"Tc", false, budget)?;
                        }
                        self.emit_raw([], b"T*", false, budget)?;
                        self.pen_dirty = false;
                    }
                    Operator::Show | Operator::ShowArray => {
                        self.pen_dirty = true;
                    }
                    _ => {}
                }
            }
            return Ok(());
        }

        // Keeping a visible text-showing op: if an earlier `Tj`/`TJ` on this
        // line was stripped, restore exact `Tm` + `Td` pen position first!
        if self.pen_dirty && matches!(pending.op, Operator::Show | Operator::ShowArray) {
            let text = &pending.state_before.text;
            let Matrix { a, b, c, d, e, f } = text.matrix;
            let tm = [
                exact_real_at(form, pending.start, a)?,
                exact_real_at(form, pending.start, b)?,
                exact_real_at(form, pending.start, c)?,
                exact_real_at(form, pending.start, d)?,
                exact_real_at(form, pending.start, e)?,
                exact_real_at(form, pending.start, f)?,
            ];
            self.emit_raw(tm.iter().map(Vec::as_slice), b"Tm", true, budget)?;
            if text.pen != Point::ZERO {
                let td = [
                    exact_real_at(form, pending.start, text.pen.x)?,
                    exact_real_at(form, pending.start, text.pen.y)?,
                ];
                self.emit_raw(td.iter().map(Vec::as_slice), b"Td", true, budget)?;
            }
            self.pen_dirty = false;
        } else if matches!(
            pending.op,
            Operator::NextLineShow | Operator::NextLineShowSpaced
        ) {
            self.pen_dirty = false;
        }

        self.emit_raw(
            pending.operands.iter().map(Vec::as_slice),
            &pending.name,
            true,
            budget,
        )
    }

    fn handle_op(
        &mut self,
        form: Option<ObjectId>,
        event: &mut Event<'_>,
        opts: &StripOpts,
    ) -> Result<(), Error> {
        self.flush_pending(form, opts, event.budget)?;

        let at = &event.at;
        let Some(step) = at.operation() else {
            return Ok(());
        };
        let start = step.at().start;
        let op = step.operator();

        // Handle target marked-content sequences (`BMC` / `BDC` ... `EMC`)
        // when stripping by tag in the interpreter path.
        if let Some(target_tag) = opts.target.tag() {
            match op {
                Operator::BeginMarked | Operator::BeginMarkedProps => {
                    let op_tag = if op == Operator::BeginMarked {
                        step.arg(0).and_then(|a| a.name())
                    } else {
                        step.arg(1).and_then(|a| a.name())
                    };
                    if self.target_mark_depth > 0 || op_tag.as_deref() == Some(target_tag) {
                        if self.target_mark_depth == 0 {
                            self.removed_marks += 1;
                        }
                        self.target_mark_depth += 1;
                        self.mark_stripped_in_frame();
                        return Ok(());
                    }
                }
                Operator::EndMarked if self.target_mark_depth > 0 => {
                    self.target_mark_depth -= 1;
                    self.mark_stripped_in_frame();
                    return Ok(());
                }
                _ if self.target_mark_depth > 0 => {
                    if matches!(
                        op,
                        Operator::Show
                            | Operator::ShowArray
                            | Operator::NextLineShow
                            | Operator::NextLineShowSpaced
                    ) {
                        self.removed_runs += 1;
                    }
                    self.mark_stripped_in_frame();
                    return Ok(());
                }
                _ => {}
            }
        }

        // Inline images: validate identically to `encode::encode_with` and
        // mark any enclosing `q ... Q` frame as having visible content.
        if let Some(image) = step.inline_image() {
            let raw_inline = validate_inline(form, start, at.content(), &image)?;
            let snap = InlineSnap::of(&image);
            event.budget.charge_memory(size_of::<InlineSnap>())?;
            self.out.inlines.push(snap);
            self.out.kept = self.out.kept.saturating_add(size_of::<InlineSnap>());
            self.out.record_res(at.res);
            return self.emit_raw(
                step.operands().map(|o| o.bytes()),
                raw_inline,
                true,
                event.budget,
            );
        }
        if op == Operator::BeginInlineImage {
            return Err(Error::Unwritable {
                form,
                at: start,
                why: Unwritable::LoneBi,
            });
        }

        // Track `q` / `Q` frames for eliding pure invisible-text `q ... Q`
        // blocks.
        if op == Operator::Save {
            self.frames.push(SaveFrame {
                ops: Vec::new(),
                has_kept_visible: false,
                has_stripped: false,
                in_text_at_start: self.in_text,
                mark_depth_at_start: event.marks.iter().count(),
            });
            return Ok(());
        }
        if op == Operator::Restore
            && let Some(frame) = self.frames.pop()
        {
            let elide = frame.has_stripped
                && !frame.has_kept_visible
                && !frame.in_text_at_start
                && !self.in_text
                && event.marks.iter().count() == frame.mark_depth_at_start;
            if elide {
                self.mark_stripped_in_frame();
                return Ok(());
            }
            // Otherwise flush `q`, its ops, and `Q` into parent frame or out.
            self.emit_frame_into_parent(frame, true, event.budget)?;
            return Ok(());
        }

        // Track `BT` / `ET` and positioning ops that reset `pen_dirty`.
        match op {
            Operator::BeginText => {
                self.in_text = true;
                self.pen_dirty = false;
            }
            Operator::EndText => {
                self.in_text = false;
                self.pen_dirty = false;
            }
            Operator::MoveLine
            | Operator::MoveLineLeading
            | Operator::TextMatrix
            | Operator::NextLine => {
                self.pen_dirty = false;
            }
            Operator::Show
            | Operator::ShowArray
            | Operator::NextLineShow
            | Operator::NextLineShowSpaced => {
                let moved_after = (op == Operator::NextLineShowSpaced && nums::<3>(step).is_some())
                    .then(|| event.state.moved(op, step));
                self.pending = Some(PendingTextOp {
                    op,
                    operands: step.operands().map(|o| o.bytes().to_vec()).collect(),
                    name: step.name().to_vec(),
                    start,
                    state_before: event.state.clone(),
                    moved_after,
                    in_target_mark: false,
                    saw_invisible: false,
                    saw_visible: false,
                });
                return Ok(());
            }
            _ => {}
        }

        // Only pure text-object/text-state/positioning operators are allowed
        // inside an elidable `q ... Q` invisible-text block; anything else
        // (paths, colors, transforms, XObjects, shadings, marks, etc.) marks
        // the frame as visible/non-elidable.
        let is_pure_text_setup = matches!(
            op,
            Operator::BeginText
                | Operator::EndText
                | Operator::Font
                | Operator::RenderMode
                | Operator::Scale
                | Operator::CharSpace
                | Operator::WordSpace
                | Operator::Leading
                | Operator::Rise
                | Operator::TextMatrix
                | Operator::MoveLine
                | Operator::MoveLineLeading
                | Operator::NextLine
        );
        self.emit_raw(
            step.operands().map(|o| o.bytes()),
            step.name(),
            !is_pure_text_setup,
            event.budget,
        )
    }

    fn emit_frame_into_parent(
        &mut self,
        frame: SaveFrame,
        close_with_restore: bool,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        if let Some(parent) = self.frames.last_mut() {
            parent.has_kept_visible |= frame.has_kept_visible;
            parent.has_stripped |= frame.has_stripped;
            let q = BufferedOp::from_slices([], b"q");
            budget.charge_memory(q.bytes_len)?;
            parent.ops.push(q);
            parent.ops.extend(frame.ops);
            if close_with_restore {
                let cap_q = BufferedOp::from_slices([], b"Q");
                budget.charge_memory(cap_q.bytes_len)?;
                parent.ops.push(cap_q);
            }
        } else {
            let before = self.out.kept;
            self.out.operation([], b"q");
            for item in &frame.ops {
                self.out
                    .operation(item.operands.iter().map(Vec::as_slice), &item.op);
            }
            if close_with_restore {
                self.out.operation([], b"Q");
            }
            budget.charge_memory(self.out.kept - before)?;
        }
        Ok(())
    }

    fn finish_frames(
        &mut self,
        form: Option<ObjectId>,
        opts: &StripOpts,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        self.flush_pending(form, opts, budget)?;
        let frames = std::mem::take(&mut self.frames);
        // Unclosed `q` frames (malformed PDF): emit verbatim without adding a
        // synthetic `Q`.
        for frame in frames {
            self.emit_frame_into_parent(frame, false, budget)?;
        }
        Ok(())
    }
}

fn exact_real_at(form: Option<ObjectId>, at: usize, x: f32) -> Result<Vec<u8>, Error> {
    exact_real(x).map_err(|why| Error::Unwritable { form, at, why })
}

/// Bounded escaped byte preview (at most 64 bytes) for `Debug` impls.
struct BoundedBytes<'a>(&'a [u8]);

impl fmt::Debug for BoundedBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const LIMIT: usize = 64;
        let bytes = self.0;
        let shown = &bytes[..bytes.len().min(LIMIT)];
        let text = String::from_utf8_lossy(shown);
        if bytes.len() > LIMIT {
            write!(f, "{text:?}…({} bytes)", bytes.len())
        } else {
            write!(f, "{text:?}")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use pdf_content_streams::{Color, Res, Reserved, ResourceNeeds};
    use pdf_fonts::{Fonts, Std14};
    use pdf_objects::limits::Budget;
    use pdf_objects::store::Overlay;
    use pdf_objects::{Data, Dict, Object, ObjectId, Unreadable, Why, WithStreams, dict};

    use super::*;
    use crate::Canvas;

    /// Materializes `needs` into an in-memory object map and `/Resources` dict
    /// usable by `pdf-gfx` interpreters.
    fn materialize(
        needs: &ResourceNeeds,
    ) -> (
        BTreeMap<ObjectId, Object>,
        BTreeMap<ObjectId, Vec<u8>>,
        Object,
    ) {
        let base = BTreeMap::new();
        let mut store = Overlay::new(&base, 0);
        let mut written = HashMap::new();
        let res_dict = needs.bound(&mut store, &mut written);
        let mut objs = BTreeMap::new();
        let mut streams = BTreeMap::new();
        for (id, obj) in store.puts() {
            if let Some(stream) = obj.as_stream()
                && let Data::Bytes(bytes) = &stream.data
            {
                streams.insert(*id, bytes.clone());
            }
            objs.insert(*id, obj.clone());
        }
        (objs, streams, Object::from(res_dict))
    }

    fn make_streams<'a>(
        objs: &'a BTreeMap<ObjectId, Object>,
        streams: &'a BTreeMap<ObjectId, Vec<u8>>,
    ) -> impl Resolve<'a> + Streams + Copy {
        WithStreams::new(objs, move |id: ObjectId, limit: usize| {
            let bytes = streams
                .get(&id)
                .ok_or_else(|| Unreadable::new(id, Why::Damaged, "missing stream"))?;
            if bytes.len() > limit {
                return Err(Unreadable::new(id, Why::Limit, "over limit"));
            }
            Ok(bytes.clone())
        })
    }

    #[test]
    fn emit_round_trips_all_four_rotations_and_offset_mediabox() {
        let media = Rect::new(20.0, 30.0, 632.0, 822.0); // 612 x 792 at (20, 30)
        for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
            let geom = PageGeom::new(media, None, rotation);
            // Place two words in ViewSpace (top-left origin, y down).
            let w1 = PlacedWord::new("Hello", Rect::new(50.0, 100.0, 110.0, 118.0));
            let w2 = PlacedWord::new("World!", Rect::new(122.0, 100.0, 194.0, 118.0));
            let w3 = PlacedWord::new("Line2", Rect::new(50.0, 140.0, 105.0, 156.0));
            let opts = InvisibleTextOpts::new()
                .with_space(CoordSpace::View)
                .with_marked_tag("TextLayer");

            let layer = emit_invisible_text(
                &[w3.clone(), w2.clone(), w1.clone()],
                &geom,
                &opts,
                &Reserved::default(),
            );
            assert_eq!(layer.placed_words, 3);
            assert_eq!(layer.placed_lines, 2);

            let (objs, streams, resources) = materialize(&layer.needs);
            let reader = make_streams(&objs, &streams);
            let concat = Concat::new(&[&layer.content]);
            let fonts = Fonts::default();
            let mut budget = Budget::default();

            // Detection finds all invisible characters and the marked tag.
            let report = detect_invisible_text(
                reader,
                &concat,
                Some(&resources),
                &fonts,
                geom.visible_box(),
                Forms::Descend,
                &mut budget,
            )
            .unwrap();
            assert_eq!(report.total_chars, 16); // "Hello" (5) + "World!" (6) + "Line2" (5)
            assert_eq!(report.invisible_chars, 16);
            assert_eq!(report.invisible_mode_chars, 16);
            assert_eq!(report.glyphless_font_chars, 16);
            assert_eq!(report.visible_chars, 0);
            assert!(report.has_marked_tag(b"TextLayer"));

            // Check that every glyph quad maps back to the exact ViewSpace box!
            let to_view = geom.to_view();
            let inv_view = to_view.apply_rect(report.invisible_bounds.unwrap());
            assert!(
                (inv_view.x0 - 50.0).abs() < 0.5,
                "{rotation:?}: {inv_view:?}"
            );
            assert!(
                (inv_view.y0 - 100.0).abs() < 0.5,
                "{rotation:?}: {inv_view:?}"
            );
            assert!(
                (inv_view.x1 - 194.0).abs() < 1.0,
                "{rotation:?}: {inv_view:?}"
            );
            assert!(
                (inv_view.y1 - 156.0).abs() < 0.5,
                "{rotation:?}: {inv_view:?}"
            );

            #[cfg(feature = "text-layout")]
            {
                let tp = crate::TextPage::extract(
                    reader,
                    &concat,
                    Some(&resources),
                    &fonts,
                    crate::TextPageOpts::default(),
                    &mut Budget::default(),
                )
                .unwrap();
                assert_eq!(tp.text(), "Hello World!\nLine2", "rotation={rotation:?}");
            }
        }
    }

    /// Words turned on the page, at every turn on every `/Rotate`: written as
    /// upright words are on the page turned by both, placed in their boxes,
    /// grouped and ordered as they read, and read back so.
    #[test]
    fn turned_words_are_written_as_upright_ones_on_the_page_turned_by_both() {
        const TURNS: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
        let media = Rect::new(20.0, 30.0, 632.0, 822.0);
        let crop = Rect::new(50.0, 70.0, 600.0, 800.0);
        // Boxes in the frame the text is upright in; given out of order.
        let upright = [
            PlacedWord::new("row", Rect::new(130.0, 140.0, 160.0, 156.0)),
            PlacedWord::new("line", Rect::new(122.0, 100.0, 160.0, 118.0)),
            PlacedWord::new("Second", Rect::new(50.0, 140.0, 115.0, 156.0)),
            PlacedWord::new("First", Rect::new(50.0, 100.0, 110.0, 118.0)),
        ];
        for rotate in TURNS {
            for turn in TURNS {
                let at = format!("rotate={rotate:?} turn={turn:?}");
                let geom = PageGeom::new(media, Some(crop), rotate);
                let frame = PageGeom::new(media, Some(crop), rotate.plus(turn));
                let expected = emit_invisible_text(
                    &upright,
                    &frame,
                    &InvisibleTextOpts::new().with_space(CoordSpace::View),
                    &Reserved::default(),
                );

                for space in [CoordSpace::Page, CoordSpace::View] {
                    // Where each word lies on the page, in the caller's space.
                    let placed = upright.clone().map(|w| {
                        let on_page = frame.from_view().apply_rect(w.rect);
                        let rect = match space {
                            CoordSpace::Page => on_page,
                            CoordSpace::View => geom.to_view().apply_rect(on_page),
                        };
                        PlacedWord::new(w.text, rect)
                    });
                    let opts = InvisibleTextOpts::new().with_space(space).with_turn(turn);
                    let layer = emit_invisible_text(&placed, &geom, &opts, &Reserved::default());
                    assert_eq!((layer.placed_words, layer.placed_lines), (4, 2), "{at}");
                    assert_eq!(
                        String::from_utf8_lossy(&layer.content),
                        String::from_utf8_lossy(&expected.content),
                        "{at} {space:?}"
                    );

                    // Lines the caller groups go the same way.
                    let [row, line, second, first] = placed;
                    let lines = [
                        PlacedLine::new(vec![first, line]),
                        PlacedLine::new(vec![second, row]),
                    ];
                    let by_lines =
                        emit_invisible_text_lines(&lines, &geom, &opts, &Reserved::default());
                    assert_eq!(by_lines, layer, "{at} {space:?}");

                    #[cfg(feature = "text-layout")]
                    {
                        let (objs, streams, resources) = materialize(&layer.needs);
                        let page = crate::TextPage::extract(
                            make_streams(&objs, &streams),
                            &Concat::new(&[&layer.content]),
                            Some(&resources),
                            &Fonts::default(),
                            crate::TextPageOpts::default(),
                            &mut Budget::default(),
                        )
                        .unwrap();
                        assert_eq!(page.text(), "First line\nSecond row", "{at} {space:?}");
                    }
                }
            }
        }
    }

    /// Right-to-left words turned on the page are ordered along the way they
    /// run, not across the page as shown.
    #[cfg(feature = "text-layout")]
    #[test]
    fn turned_right_to_left_words_keep_their_reading_order() {
        let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
        for turn in [Rotation::R90, Rotation::R180, Rotation::R270] {
            let frame = PageGeom::new(Rect::LETTER, None, turn);
            let on_page = |r: Rect| frame.from_view().apply_rect(r);
            let words = [
                PlacedWord::new("שלום", on_page(Rect::new(200.0, 100.0, 260.0, 118.0))),
                PlacedWord::new("עולם", on_page(Rect::new(120.0, 100.0, 185.0, 118.0))),
            ];
            let opts = InvisibleTextOpts::new().with_turn(turn);
            let layer = emit_invisible_text(&words, &geom, &opts, &Reserved::default());
            let (objs, streams, resources) = materialize(&layer.needs);
            let page = crate::TextPage::extract(
                make_streams(&objs, &streams),
                &Concat::new(&[&layer.content]),
                Some(&resources),
                &Fonts::default(),
                crate::TextPageOpts::default(),
                &mut Budget::default(),
            )
            .unwrap();
            assert_eq!(page.text(), "שלום עולם", "{turn:?}");
        }
    }

    #[test]
    fn emit_and_strip_preserves_visible_text_and_paths() {
        let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
        let mut canvas = Canvas::new();
        let helv = Res::dict(Std14::Helvetica.dict()).unwrap();
        canvas.fill_color(Color::Rgb([0.1, 0.2, 0.3]));
        canvas.fill_rect(Rect::from_xywh(10.0, 10.0, 50.0, 50.0));
        canvas.text_at(helv, 12.0, Point::new(72.0, 700.0), b"Visible");

        let mut writer = canvas.into_writer();
        let opts = InvisibleTextOpts::new()
            .with_space(CoordSpace::Page)
            .with_marked_tag("HiddenText");
        let words = [
            PlacedWord::new("Secret", Rect::new(72.0, 600.0, 130.0, 614.0)),
            PlacedWord::new("Emoji😀", Rect::new(140.0, 600.0, 210.0, 614.0)),
        ];
        let (nw, nl) = write_invisible_text(&mut writer, &words, &geom, &opts);
        assert_eq!((nw, nl), (2, 1));
        let (bytes, needs) = writer.finish(&Reserved::default());

        let (objs, streams, resources) = materialize(&needs);
        let reader = make_streams(&objs, &streams);
        let concat = Concat::new(&[&bytes]);
        let fonts = Fonts::default();

        // Detect both visible and invisible text.
        let before = detect_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &fonts,
            geom.visible_box(),
            Forms::Descend,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(before.visible_chars, 7); // "Visible"
        assert_eq!(before.invisible_chars, 12); // "Secret" (6) + "Emoji😀" (6)
        assert!(before.has_marked_tag(b"HiddenText"));

        // 1. Surgical splice strip by MarkedTag!
        let spliced = strip_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &fonts,
            &StripOpts::marked_tag("HiddenText"),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(spliced.changed());
        assert_eq!(spliced.removed_marks, 1);
        let StrippedStreams::PerStream(slots) = spliced.page.unwrap() else {
            panic!("expected surgical PerStream splice");
        };
        let spliced_bytes = slots[0].as_ref().unwrap();
        let after_splice = detect_invisible_text(
            reader,
            &Concat::new(&[spliced_bytes]),
            Some(&resources),
            &fonts,
            geom.visible_box(),
            Forms::Descend,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(after_splice.visible_chars, 7);
        assert_eq!(after_splice.invisible_chars, 0);
        assert!(!after_splice.has_marked_tag(b"HiddenText"));

        // 2. Untagged interpreter-backed InvisibleText strip!
        let stripped = strip_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &fonts,
            &StripOpts::invisible_text(),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(stripped.changed());
        assert!(stripped.removed_runs >= 2);
        let StrippedStreams::Combined(rewritten_bytes) = stripped.page.unwrap() else {
            panic!("expected Combined rewrite");
        };
        let after_strip = detect_invisible_text(
            reader,
            &Concat::new(&[&rewritten_bytes]),
            Some(&resources),
            &fonts,
            geom.visible_box(),
            Forms::Descend,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(after_strip.visible_chars, 7);
        assert_eq!(after_strip.invisible_chars, 0);
        // The pure-invisible `q ... Q` shell was elided completely!
        assert!(!String::from_utf8_lossy(&rewritten_bytes).contains("3 Tr"));
    }

    #[test]
    fn mixed_bt_et_strip_preserves_visible_glyph_positions_and_7tr_clip() {
        let res_dict = Object::from(dict! {
            "Font" => dict! { "F1" => Std14::Helvetica.dict() },
        });
        let objs = BTreeMap::<ObjectId, Object>::new();
        let streams = BTreeMap::<ObjectId, Vec<u8>>::new();
        let reader = make_streams(&objs, &streams);
        let fonts = Fonts::default();

        // Mix invisible `3 Tr`, visible `0 Tr`, and clipping `7 Tr` in one stream.
        let content_bytes = b"BT /F1 12 Tf 72 700 Td 3 Tr (Hidden) Tj 0 Tr (Kept) Tj ET\n\
                              q BT /F1 12 Tf 72 650 Td 7 Tr (Clipped) Tj ET 0 0 100 100 re f Q\n";
        let concat = Concat::new(&[content_bytes]);

        // Measure exact origin of "Kept" before stripping.
        let kept_origin = |bytes: &[u8]| -> (Point, usize) {
            let mut origin = None;
            let mut clip_runs = 0usize;
            crate::interpret(
                reader,
                &Concat::new(&[bytes]),
                Some(&res_dict),
                &fonts,
                Opts::default(),
                &mut Budget::default(),
                |ev| {
                    if let Kind::Text(show) = ev.kind {
                        if show.string == b"Kept" {
                            origin = show.glyphs().next().map(|g| g.origin);
                        }
                        if show.mode == TextMode::Clip {
                            clip_runs += 1;
                        }
                    }
                    ControlFlow::Continue(())
                },
            )
            .unwrap();
            (origin.unwrap(), clip_runs)
        };

        let (orig_before, clips_before) = kept_origin(content_bytes);
        assert_eq!(clips_before, 1);

        let stripped = strip_invisible_text(
            reader,
            &concat,
            Some(&res_dict),
            &fonts,
            &StripOpts::invisible_text(),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(stripped.changed());
        assert_eq!(stripped.removed_runs, 1);
        let StrippedStreams::Combined(after_bytes) = stripped.page.unwrap() else {
            panic!("expected Combined");
        };

        let (orig_after, clips_after) = kept_origin(&after_bytes);
        assert_eq!(clips_after, 1, "7 Tr clipping text must not be stripped");
        assert!(
            (orig_before.x - orig_after.x).abs() < 1e-3
                && (orig_before.y - orig_after.y).abs() < 1e-3,
            "visible glyph shifted: before={orig_before:?}, after={orig_after:?}"
        );

        let report = detect_invisible_text(
            reader,
            &Concat::new(&[&after_bytes]),
            Some(&res_dict),
            &fonts,
            Rect::LETTER,
            Forms::Descend,
            &mut Budget::default(),
        )
        .unwrap();
        // Only "Clipped" (7 Tr) remains in invisible_mode_chars; "Hidden" (3 Tr) is gone.
        assert_eq!(report.visible_chars, 4); // "Kept"
        assert_eq!(report.invisible_mode_chars, 7); // "Clipped"
    }

    #[test]
    fn exact_image_coverage_handles_overlapping_and_tiled_images() {
        let mut rects = vec![
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Rect::new(0.0, 25.0, 100.0, 75.0), // overlaps half of first
            Rect::new(0.0, 75.0, 100.0, 100.0), // touches top of second
        ];
        let area = rect_union_area(&mut rects);
        assert!((area - 10_000.0).abs() < 1e-3, "got {area}");

        // Two tiny corner images must NOT inflate to full bounding box.
        let mut corners = vec![
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(90.0, 90.0, 100.0, 100.0),
        ];
        assert!((rect_union_area(&mut corners) - 200.0).abs() < 1e-3);
    }

    #[test]
    fn debug_implementations_are_bounded() {
        let long = crate::hygiene::long();
        let word = PlacedWord::new(long.clone(), Rect::new(0.0, 0.0, 100.0, 12.0));
        let line = PlacedLine::new(vec![word.clone()]);
        let mark = MarkedLayer::new(long.clone())
            .with_properties(Dict::new())
            .unwrap();
        let target = StripTarget::marked_tag(long.as_bytes());
        let mut report = InvisibleTextReport::default();
        report.marked_tags.push(long.as_bytes().to_vec());

        for (name, shown) in [
            ("PlacedWord", format!("{word:?}")),
            ("PlacedLine", format!("{line:?}")),
            ("MarkedLayer", format!("{mark:?}")),
            ("StripTarget", format!("{target:?}")),
            ("InvisibleTextReport", format!("{report:?}")),
        ] {
            crate::hygiene::bounded(name, &shown);
        }
    }

    #[test]
    fn multi_stream_splice_leaves_untouched_streams_borrowed() {
        let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
        let orig_stream = b"0 0 50 50 re f\n".to_vec();
        let opts = InvisibleTextOpts::new().with_marked_tag("Layer");
        let layer = emit_invisible_text(
            &[PlacedWord::new("Hidden", Rect::new(10.0, 10.0, 60.0, 22.0))],
            &geom,
            &opts,
            &Reserved::default(),
        );
        let (objs, streams, resources) = materialize(&layer.needs);
        let reader = make_streams(&objs, &streams);
        let concat = Concat::new(&[&orig_stream, &layer.content]);

        let stripped = strip_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &Fonts::default(),
            &StripOpts::marked_tag("Layer"),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(stripped.changed());
        assert_eq!(stripped.removed_marks, 1);
        let StrippedStreams::PerStream(slots) = stripped.page.unwrap() else {
            panic!("expected PerStream splice");
        };
        assert_eq!(slots.len(), 2);
        assert!(slots[0].is_none(), "original stream must stay untouched");
        assert!(
            slots[1].as_ref().unwrap().trim_ascii().is_empty(),
            "tagged stream should become empty"
        );
    }

    #[test]
    fn glyphless_font_in_fill_mode_and_form_xobject_are_detected_and_stripped() {
        // A font named `ABCDEF+Occulta` drawn in `0 Tr` (fill mode) is still
        // recognized as invisible text and stripped cleanly, including inside
        // a Form XObject.
        let occulta = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("ABCDEF+Occulta"),
            "Encoding" => Object::name("WinAnsiEncoding"),
        };
        let form_id = ObjectId::new(10, 0);
        let form_bytes = b"q BT /F1 12 Tf 0 Tr 10 20 Td (FormGhost) Tj ET Q\n".to_vec();
        let form_obj = Object::from(pdf_objects::Stream::new(
            dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Form"),
                "BBox" => vec![
                    Object::from(0),
                    Object::from(0),
                    Object::from(200),
                    Object::from(200),
                ],
                "Resources" => dict! { "Font" => dict! { "F1" => occulta.clone() } },
            },
            form_bytes.clone(),
        ));
        let objs = BTreeMap::from([(form_id, form_obj)]);
        let streams = BTreeMap::from([(form_id, form_bytes)]);
        let resources = Object::from(dict! {
            "XObject" => dict! { "Fm0" => form_id },
        });
        let reader = make_streams(&objs, &streams);
        let concat = Concat::new(&[b"/Fm0 Do\n"]);
        let fonts = Fonts::default();

        // Forms::Skip sees nothing; Forms::Descend sees the glyphless run.
        let skipped = detect_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &fonts,
            Rect::LETTER,
            Forms::Skip,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(skipped.invisible_chars, 0);

        let desc = detect_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &fonts,
            Rect::LETTER,
            Forms::Descend,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(desc.invisible_chars, 9);
        assert_eq!(desc.glyphless_font_chars, 9);
        assert_eq!(desc.invisible_mode_chars, 0);
        assert_eq!(desc.visible_chars, 0);

        let stripped = strip_invisible_text(
            reader,
            &concat,
            Some(&resources),
            &fonts,
            &StripOpts::invisible_text(),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(stripped.changed());
        assert!(stripped.page.is_none(), "page stream itself did not change");
        assert_eq!(stripped.forms.len(), 1);
        assert_eq!(stripped.forms[0].0, form_id);
        assert_eq!(stripped.removed_runs, 1);
        assert!(
            !String::from_utf8_lossy(&stripped.forms[0].1).contains("FormGhost"),
            "stripped form still contained text"
        );
    }

    #[test]
    fn degenerate_words_are_skipped_and_spaces_not_duplicated() {
        let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
        let words = [
            PlacedWord::new("", Rect::new(10.0, 10.0, 50.0, 22.0)),
            PlacedWord::new(
                "NaN",
                Rect {
                    x0: f32::NAN,
                    y0: 10.0,
                    x1: 50.0,
                    y1: 22.0,
                },
            ),
            PlacedWord::new("Inf", Rect::new(f32::INFINITY, 10.0, 50.0, 22.0)),
            PlacedWord::new("hello ", Rect::new(10.0, 100.0, 60.0, 112.0)),
            PlacedWord::new("world", Rect::new(55.0, 100.0, 110.0, 112.0)), // overlaps previous slightly
        ];
        let layer = emit_invisible_text(
            &words,
            &geom,
            &InvisibleTextOpts::new().with_space(CoordSpace::View),
            &Reserved::default(),
        );
        assert_eq!(layer.placed_words, 2);
        assert_eq!(layer.placed_lines, 1);

        let (objs, streams, resources) = materialize(&layer.needs);
        let reader = make_streams(&objs, &streams);
        let concat = Concat::new(&[&layer.content]);
        let fonts = Fonts::default();

        #[cfg(feature = "text-layout")]
        {
            let tp = crate::TextPage::extract(
                reader,
                &concat,
                Some(&resources),
                &fonts,
                crate::TextPageOpts::default(),
                &mut Budget::default(),
            )
            .unwrap();
            assert_eq!(tp.text(), "hello world");
        }
        #[cfg(not(feature = "text-layout"))]
        {
            let rep = detect_invisible_text(
                reader,
                &concat,
                Some(&resources),
                &fonts,
                geom.visible_box(),
                Forms::Descend,
                &mut Budget::default(),
            )
            .unwrap();
            assert_eq!(rep.invisible_chars, 10);
        }
    }
}
