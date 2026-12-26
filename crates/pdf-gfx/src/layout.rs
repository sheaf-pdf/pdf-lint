//! Spatial text assembly, reading-order reconstruction, selection geometry, and
//! search (`feature = "text-layout"`), modeled after PDFium's `CPDF_TextPage`
//! and `CPDF_TextPageFind` (`as of chromium/8152`).
//!
//! [`TextPage`] runs [`interpret_with`](crate::interpret_with) with
//! `Wants { text: true, ..Wants::NONE }` and assembles placed glyphs into
//! reading-order lines and characters:
//! - takes what each operator shows as one text object, a `TJ`'s strings together,
//!   its glyphs in the order they're drawn;
//! - coalesces `/ActualText` marked-content spans into replacement text, none where
//!   nothing in it prints;
//! - suppresses a text object drawn again within the next 5, and faux-bold / shadow
//!   duplicate glyphs (`< 0.07 * size` within the preceding 7 characters);
//! - sorts neighboring text objects that are level across the page, and synthesizes
//!   inter-word spaces (`' '`) and inter-line breaks (`'\n'`), by the gap `TJ` and
//!   `Tc` leave within an object and by the glyphs' widths between two;
//! - marks soft-wrapped line-end hyphens (`'-'` and `U+00AD` between letters);
//! - gives a ligature's or another presentation form's letters, and a space or hyphen
//!   for WinAnsi's second ones, for the character drawn;
//! - reorders visual RTL runs into logical reading order via `unicode-bidi`, a line
//!   more of whose words are RTL read from its right, and turns their brackets about,
//!   where a font says which each is seen as;
//! - provides hit-testing ([`TextPage::char_index_at`]), rectangular text
//!   queries ([`TextPage::text_in_rect`]), merged per-line selection quads
//!   ([`TextPage::selection_quads`]), and Unicode search ([`TextPage::search`]).

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::f32::consts::FRAC_1_SQRT_2;
use std::fmt;
use std::ops::{ControlFlow, Range};

use pdf_content_streams::Concat;
use pdf_fonts::{Font, FontKind, Fonts};
use pdf_objects::fault::Sink;
use pdf_objects::limits::{Budget, BudgetExhausted};
use pdf_objects::{ObjectId, Resolve, Streams};
use unicode_bidi::{BidiClass, BidiInfo, Level};
use unicode_normalization::UnicodeNormalization;

use crate::error::Error;
use crate::fault::Fault;
use crate::geom::{Matrix, Point, Quad, Rect, Rotation};
use crate::interp::{Forms, Kind, Opts, Summary, Unlexed, Wants, holding, interpret_held};
use crate::marked::Marks;
use crate::phases::phase;
use crate::text::TextShow;
use crate::xobject::UseId;

/// Lookback window for faux-bold / shadow duplicate glyph suppression
/// (`CPDF_TextPage::ProcessTextObjectItems`).
const SAME_WITHIN: usize = 7;

/// Maximum origin distance (as a fraction of effective font size) treated as an
/// overlapping duplicate of the same character.
const SAME_NEAR_FACTOR: f32 = 0.07;

/// Widest gap (as a fraction of the space width) at which two neighboring
/// characters of a selection still share a quad.
const MERGE_SPACE_FACTOR: f32 = 0.6;

/// Fallback space width (as a fraction of font size) when a font's space glyph
/// has zero width.
const FALLBACK_SPACE_EM: f32 = 0.30;

/// Narrowest text object laid out, in points: a lone space's outlines take none
/// (`kSizeEpsilon` in `cpdf_textpage.cpp`).
const NO_ROOM: f32 = 0.01;

/// How many text objects back one drawn again is looked for
/// (`CPDF_TextPage::IsSameAsPreTextObject`).
const SAME_OBJECTS: usize = 5;

/// Options controlling [`TextPage::extract`] and [`TextPage::extract_with`].
///
/// Built from [`TextPageOpts::DEFAULT`] (its [`Default`]) with its `with_`
/// methods, as a release may add an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextPageOpts {
    /// Whether to descend into Form XObjects (`Forms::Descend` by default).
    pub forms: Forms,
    /// Whether to retain invisible (`3 Tr`) and clip-only (`7 Tr`) text runs
    /// such as searchable OCR text layers (`true` by default, matching PDFium).
    pub include_invisible: bool,
    /// Whether to suppress overlapping faux-bold / shadow duplicate glyphs
    /// (`true` by default, matching PDFium).
    pub dedup_overlaps: bool,
    /// Whether to substitute marked-content `/ActualText` strings in place of
    /// enclosed glyphs (`true` by default, matching PDFium).
    pub actual_text: bool,
    /// Whether to reorder visual right-to-left runs on each line into logical
    /// reading order via the Unicode Bidirectional Algorithm (`true` by
    /// default, matching PDFium).
    pub bidi: bool,
    /// How the page is turned to be shown, its `/Rotate`: which way is across it,
    /// by which text drawn level is put in order. `None` (by default) takes the way
    /// most of the page's text runs.
    pub rotation: Option<Rotation>,
}

impl TextPageOpts {
    /// PDFium's: forms descended into, invisible text kept, overlapping
    /// duplicates suppressed, `/ActualText` taken and right-to-left runs
    /// reordered.
    pub const DEFAULT: Self = Self {
        forms: Forms::Descend,
        include_invisible: true,
        dedup_overlaps: true,
        actual_text: true,
        bidi: true,
        rotation: None,
    };

    /// These options, with [`forms`](Self::forms) set.
    #[must_use]
    pub const fn with_forms(mut self, forms: Forms) -> Self {
        self.forms = forms;
        self
    }

    /// These options, with [`include_invisible`](Self::include_invisible) set.
    #[must_use]
    pub const fn with_include_invisible(mut self, include_invisible: bool) -> Self {
        self.include_invisible = include_invisible;
        self
    }

    /// These options, with [`dedup_overlaps`](Self::dedup_overlaps) set.
    #[must_use]
    pub const fn with_dedup_overlaps(mut self, dedup_overlaps: bool) -> Self {
        self.dedup_overlaps = dedup_overlaps;
        self
    }

    /// These options, with [`actual_text`](Self::actual_text) set.
    #[must_use]
    pub const fn with_actual_text(mut self, actual_text: bool) -> Self {
        self.actual_text = actual_text;
        self
    }

    /// These options, with [`bidi`](Self::bidi) set.
    #[must_use]
    pub const fn with_bidi(mut self, bidi: bool) -> Self {
        self.bidi = bidi;
        self
    }

    /// These options, with [`rotation`](Self::rotation) set.
    #[must_use]
    pub const fn with_rotation(mut self, rotation: Option<Rotation>) -> Self {
        self.rotation = rotation;
        self
    }
}

impl Default for TextPageOpts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One logical character in a [`TextPage`].
///
/// Its `Debug` implementation reports byte offsets and geometry without
/// printing raw document text.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct PageChar {
    /// Unicode scalar value (`' '` for generated spaces, `'\n'` for generated
    /// line breaks, and `'-'` when normalized from a soft hyphen `U+00AD`).
    pub ch: char,
    /// UTF-8 byte offset of `ch` inside [`TextPage::text`].
    pub byte_offset: usize,
    /// Baseline origin in PageSpace.
    pub origin: Point,
    /// Oriented loose bounding quadrilateral in PageSpace.
    pub quad: Quad,
    /// Axis-aligned tight glyph bounding box in PageSpace (matching
    /// `FPDFText_GetCharBox`).
    pub tight_box: Rect,
    /// Effective font size in PageSpace units.
    pub font_size: f32,
    /// `true` when synthesized by layout (`' '` or `'\n'`) rather than decoded
    /// from content-stream glyphs (`FPDFText_IsGenerated`).
    pub generated: bool,
    /// `true` when this character is a line-ending hyphen (`'-'` or `U+00AD`)
    /// wrapping an alphabetic word onto the following line (`FPDFText_IsHyphen`),
    /// spaces drawn after it or not.
    pub soft_hyphen: bool,
    /// `true` when drawn in `3 Tr` (`Invisible`) or `7 Tr` (`Clip`).
    pub invisible: bool,
    /// `true` when enclosed in an `/Artifact` marked-content sequence.
    pub in_artifact: bool,
    /// Innermost `/MCID` enclosing this character, if any.
    pub mcid: Option<u32>,
    line: usize,
    op_id: u32,
    proj_start: f32,
    proj_end: f32,
    space_page: f32,
}

impl PageChar {
    /// UTF-8 byte range of this character inside [`TextPage::text`].
    #[must_use]
    pub const fn byte_range(&self) -> Range<usize> {
        self.byte_offset..(self.byte_offset + self.ch.len_utf8())
    }

    /// Zero-based index of the [`TextLine`] containing this character (for a
    /// generated `'\n'`, the line it terminates).
    #[must_use]
    pub const fn line_index(&self) -> usize {
        self.line
    }
}

impl fmt::Debug for PageChar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageChar")
            .field("byte_offset", &self.byte_offset)
            .field("utf8_len", &self.ch.len_utf8())
            .field("origin", &self.origin)
            .field("quad", &self.quad)
            .field("tight_box", &self.tight_box)
            .field("font_size", &self.font_size)
            .field("generated", &self.generated)
            .field("soft_hyphen", &self.soft_hyphen)
            .field("invisible", &self.invisible)
            .field("in_artifact", &self.in_artifact)
            .field("mcid", &self.mcid)
            .finish()
    }
}

/// One assembled line of text in a [`TextPage`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextLine {
    /// Range of [`PageChar`] indices on this line (excluding any trailing
    /// generated `'\n'`).
    pub chars: Range<usize>,
    /// UTF-8 byte range of this line inside [`TextPage::text`] (excluding any
    /// trailing `'\n'`).
    pub bytes: Range<usize>,
    /// Axis-aligned bounding box uniting all non-generated characters on this
    /// line in PageSpace.
    pub bounds: Rect,
    /// Baseline origin of the first character on this line in PageSpace.
    pub origin: Point,
    /// Unit baseline progression vector in PageSpace (`(1, 0)` for upright
    /// horizontal text).
    pub direction: Point,
}

/// Options controlling [`TextPage::search`].
///
/// Built from [`SearchOpts::DEFAULT`] (its [`Default`]) or
/// [`SearchOpts::PDFIUM`] with its `with_` methods, as a release may add an
/// option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchOpts {
    /// Require exact case matching (`false` by default; mirrors
    /// `FPDF_MATCHCASE`).
    pub match_case: bool,
    /// Require word boundaries before and after each match (`false` by default;
    /// mirrors `FPDF_MATCHWHOLEWORD`).
    pub whole_word: bool,
    /// Advance by a single character after a match so overlapping occurrences
    /// are returned (`false` by default; mirrors `FPDF_CONSECUTIVE`).
    pub consecutive: bool,
    /// Match seamlessly across soft-wrapped line-end hyphens such as
    /// `"inter-\nnational"` (`true` by default; set `false` via
    /// [`SearchOpts::PDFIUM`] for strict `FPDFText_FindStart` behavior).
    pub ignore_soft_hyphens: bool,
}

impl SearchOpts {
    /// The defaults: [`SearchOpts::PDFIUM`]'s, but that a match is found across
    /// a soft-wrapped line-end hyphen (`ignore_soft_hyphens: true`).
    pub const DEFAULT: Self = Self {
        match_case: false,
        whole_word: false,
        consecutive: false,
        ignore_soft_hyphens: true,
    };

    /// Strict PDFium `FPDFText_FindStart` defaults (`match_case: false`,
    /// `whole_word: false`, `consecutive: false`, `ignore_soft_hyphens: false`).
    pub const PDFIUM: Self = Self {
        match_case: false,
        whole_word: false,
        consecutive: false,
        ignore_soft_hyphens: false,
    };

    /// These options, with [`match_case`](Self::match_case) set.
    #[must_use]
    pub const fn with_match_case(mut self, match_case: bool) -> Self {
        self.match_case = match_case;
        self
    }

    /// These options, with [`whole_word`](Self::whole_word) set.
    #[must_use]
    pub const fn with_whole_word(mut self, whole_word: bool) -> Self {
        self.whole_word = whole_word;
        self
    }

    /// These options, with [`consecutive`](Self::consecutive) set.
    #[must_use]
    pub const fn with_consecutive(mut self, consecutive: bool) -> Self {
        self.consecutive = consecutive;
        self
    }

    /// These options, with [`ignore_soft_hyphens`](Self::ignore_soft_hyphens)
    /// set.
    #[must_use]
    pub const fn with_ignore_soft_hyphens(mut self, ignore_soft_hyphens: bool) -> Self {
        self.ignore_soft_hyphens = ignore_soft_hyphens;
        self
    }
}

impl Default for SearchOpts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One match returned by [`TextPage::search`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextMatch {
    /// Character index range in [`TextPage::chars`].
    pub chars: Range<usize>,
    /// UTF-8 byte range in [`TextPage::text`].
    pub bytes: Range<usize>,
    /// Merged per-line highlight quadrilaterals in PageSpace.
    pub quads: Vec<Quad>,
}

/// Positioned reading-order text, line geometry, and search index for a page.
///
/// Its `Debug` implementation reports character/byte/line counts and
/// [`Summary`] without exposing document plaintext.
#[derive(Clone, PartialEq)]
pub struct TextPage {
    text: String,
    chars: Vec<PageChar>,
    lines: Vec<TextLine>,
    summary: Summary,
}

impl fmt::Debug for TextPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPage")
            .field("chars_len", &self.chars.len())
            .field("text_len", &self.text.len())
            .field("lines_len", &self.lines.len())
            .field("summary", &self.summary)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ActualKey {
    stream: Option<UseId>,
    at: Range<usize>,
}

#[derive(Clone, PartialEq, Eq)]
struct OpKey {
    stream: Option<UseId>,
    op_start: usize,
}

/// The text one glyph is, or a whole `/ActualText`, placed.
struct RawCluster {
    /// Empty for a code with no text.
    text: String,
    code: Option<u32>,
    /// Whether the gap before it, in its own text object, is a space.
    space_before: bool,
    origin: Point,
    quad: Quad,
    tight_box: Rect,
    proj_start: f32,
    proj_end: f32,
    space_page: f32,
}

impl RawCluster {
    /// What it keeps, in bytes, charged to the call's budget as it's kept:
    /// itself and its text.
    fn kept(&self) -> usize {
        size_of::<RawCluster>().saturating_add(self.text.len())
    }
}

/// A text object's first or last glyph, as the gap between two objects is
/// measured from it.
#[derive(Clone, Copy)]
struct Edge {
    /// Where its pen is, in PageSpace.
    pen: Point,
    /// Its width, in thousandths of the font size.
    units: f32,
    /// The font size along the line, in PageSpace.
    em: f32,
    /// Whether it's a space.
    space: bool,
}

impl Edge {
    fn width(self) -> f32 {
        self.units * self.em / 1000.0
    }
}

/// What one operator shows, its strings together: PDFium's text object, within
/// which text runs as it's drawn, whatever its glyphs' places.
struct TextObject {
    op: OpKey,
    font: Option<ObjectId>,
    /// Which way its text runs, in PageSpace.
    dir: Point,
    /// Where its text begins, in PageSpace.
    origin: Point,
    /// `Tf`'s size, as written.
    size: f32,
    /// Text space's scale onto PageSpace, along its line and across it.
    along: f32,
    across: f32,
    /// How far below and above its baseline its glyphs' boxes reach, in PageSpace.
    reach: (f32, f32),
    eff_size: f32,
    /// How near another drawing of a glyph of it is the same one.
    near: f32,
    invisible: bool,
    in_artifact: bool,
    mcid: Option<u32>,
    first: Edge,
    last: Edge,
    /// Whether it's a space shown alone: read only where the gap it's drawn in, of
    /// the objects beside it, is one.
    blank: bool,
    clusters: Vec<RawCluster>,
}

/// A text object as its strings are read.
struct OpenObject {
    object: TextObject,
    actual: Option<(ActualKey, String)>,
    /// `Tc`, in PageSpace.
    char_space: f32,
    /// Each cluster's: what `TJ` moves the pen on by before it, in PageSpace, and
    /// how wide a gap is a space there.
    gaps: Vec<(f32, f32)>,
    /// What its glyphs' boxes take, in text space.
    room: Option<Rect>,
    /// Text space onto PageSpace.
    start: Matrix,
    /// How much larger its strokes make it, on every side.
    stroke: f32,
}

/// A text object drawn, as a later one is told from it by
/// (`CPDF_TextPage::IsSameTextObject`).
struct Drawn {
    stream: Option<UseId>,
    bounds: Rect,
    size: f32,
    origin: Point,
    /// The last glyph's width, in thousandths of the font size.
    last_units: f32,
    codes: Vec<u32>,
}

impl Drawn {
    /// Whether `self`, drawn after `before`, is it drawn again: the same codes at
    /// the same size, over half of it where the other is.
    fn again(&self, before: &Drawn) -> bool {
        let (a, b) = (self.bounds, before.bounds);
        let over = Rect {
            x0: a.x0.max(b.x0),
            y0: a.y0.max(b.y0),
            x1: a.x1.min(b.x1),
            y1: a.y1.min(b.y1),
        };
        let empty = |r: Rect| r.x0 >= r.x1 || r.y0 >= r.y1;
        let (width, height) = (over.x1 - over.x0, over.y1 - over.y0);
        // Spaces alone have boxes of no height, over nothing.
        let level =
            empty(a) && empty(b) || !empty(over) && (width - a.width()).abs() <= a.width() / 2.0;
        level
            && self.stream == before.stream
            && self.size == before.size
            && self.codes == before.codes
            && (self.origin.x - before.origin.x).abs()
                <= 0.9 * before.last_units * self.size.abs() / 1000.0
            && (self.origin.y - before.origin.y).abs() <= width.max(height).max(self.size) / 8.0
    }
}

struct ActualPending {
    key: ActualKey,
    replacement: String,
    /// The first object the text replaces, of one cluster.
    object: TextObject,
    /// What it takes, as the way its text runs is across and what's left of that up.
    room: Rect,
    tight: Rect,
    proj_end: f32,
}

impl TextPage {
    /// Extracts reading-order text and geometry from `content` without
    /// collecting recoverable [`Fault`]s, spending `budget` as
    /// [`interpret`](crate::interpret) does, and charging its memory what's kept
    /// as it's kept: each glyph placed, with its text, and what laying them out
    /// holds, the characters and lines of the page given back included.
    ///
    /// Content that doesn't lex to its end, a string, an array, a dictionary or
    /// an inline image the file leaves open, is read as far as it lexes, as
    /// PDFium reads it: the page has the text drawn before it, and a form so cut
    /// the text of what it's drawn in ([`Fault::ContentUnlexed`]).
    ///
    /// # Errors
    ///
    /// Propagates any [`Error`] returned by [`interpret_with`](crate::interpret_with)
    /// but [`Error::Content`] for content that doesn't lex to its end, which is
    /// none here (a cap of `pdf-content-streams` passed still is), and
    /// [`Error::Budget`] where what's kept is past what's left of `budget`'s
    /// memory.
    pub fn extract<'a, S>(
        streams: S,
        content: &Concat<'_>,
        resources: Option<&'a pdf_objects::Object>,
        fonts: &Fonts,
        opts: TextPageOpts,
        budget: &mut Budget,
    ) -> Result<Self, Error>
    where
        S: Resolve<'a> + Streams + Copy,
    {
        Self::extract_with(streams, content, resources, fonts, opts, budget, &mut ())
    }

    /// Extracts reading-order text and geometry from `content`, reporting
    /// recoverable [`Fault`]s to `sink`, spending and charging `budget` as
    /// [`TextPage::extract`] does.
    ///
    /// # Errors
    ///
    /// As [`TextPage::extract`] fails.
    pub fn extract_with<'a, S, F>(
        streams: S,
        content: &Concat<'_>,
        resources: Option<&'a pdf_objects::Object>,
        fonts: &Fonts,
        opts: TextPageOpts,
        budget: &mut Budget,
        sink: &mut F,
    ) -> Result<Self, Error>
    where
        S: Resolve<'a> + Streams + Copy,
        F: Sink<Fault> + ?Sized,
    {
        phase!(DEBUG, "gfx.text_page", content_len = content.bytes().len());
        holding(content, budget, |budget, held| {
            Self::extract_held(streams, content, resources, fonts, opts, budget, held, sink)
        })
    }

    /// [`TextPage::extract_with`]'s work, `content` held by it ([`holding`]).
    #[allow(clippy::too_many_arguments)]
    fn extract_held<'a, S, F>(
        streams: S,
        content: &Concat<'_>,
        resources: Option<&'a pdf_objects::Object>,
        fonts: &Fonts,
        opts: TextPageOpts,
        budget: &mut Budget,
        held: &mut usize,
        sink: &mut F,
    ) -> Result<Self, Error>
    where
        S: Resolve<'a> + Streams + Copy,
        F: Sink<Fault> + ?Sized,
    {
        let mut collected = Collector::new(opts);
        let mut ran_out = None;

        let interp_opts = Opts {
            forms: opts.forms,
            wants: Wants {
                text: true,
                ..Wants::NONE
            },
        };

        let summary = interpret_held(
            streams,
            content,
            resources,
            fonts,
            interp_opts,
            budget,
            held,
            Unlexed::Ends,
            sink,
            &mut |ev| {
                let op = OpKey {
                    stream: ev.at.stream.cloned(),
                    op_start: ev.at.op_range().start,
                };
                let show = match ev.kind {
                    Kind::Text(show) => Some(show),
                    _ => None,
                };
                collected.event(op, ev.marks, show);
                // Each cluster is charged to the budget's memory as it's kept,
                // as a glyph's work is spent, so that what a page's forms make
                // it keep is bounded by the budget too.
                let kept = std::mem::take(&mut collected.kept);
                if let Err(exhausted) = ev.budget.charge_memory(kept) {
                    ran_out = Some(exhausted);
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            },
        )?;
        if let Some(exhausted) = ran_out {
            return Err(Error::Budget(exhausted));
        }

        collected.close();
        collected.flush_actual();
        budget.charge_memory(collected.kept)?;

        Ok(assemble_page(collected.objects, opts, summary, budget)?)
    }

    /// Interpreter summary recorded while reading the page.
    #[must_use]
    pub const fn summary(&self) -> Summary {
        self.summary
    }

    /// Number of [`PageChar`]s on the page (including generated `' '` and
    /// `'\n'` characters).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.chars.len()
    }

    /// Returns `true` if the page contains zero characters.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// Assembled UTF-8 text of the page (`'\n'`-separated lines).
    ///
    /// Every [`PageChar`] maps to `&self.text()[c.byte_range()]`.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns [`TextPage::text`] with soft-wrapped line-end hyphens and what
    /// follows them to the next line, spaces and the generated `'\n'`, removed so
    /// hyphenated words read continuously.
    #[must_use]
    pub fn text_dehyphenated(&self) -> Cow<'_, str> {
        if !self.chars.iter().any(|c| c.soft_hyphen) {
            return Cow::Borrowed(&self.text);
        }
        let mut out = String::with_capacity(self.text.len());
        let mut skip_newline = false;
        for c in &self.chars {
            if c.soft_hyphen {
                skip_newline = true;
                continue;
            }
            if skip_newline && c.ch == ' ' {
                continue;
            }
            if skip_newline && c.generated && c.ch == '\n' {
                skip_newline = false;
                continue;
            }
            skip_newline = false;
            out.push(c.ch);
        }
        Cow::Owned(out)
    }

    /// Slice of reading-order [`PageChar`]s on the page.
    #[must_use]
    pub fn chars(&self) -> &[PageChar] {
        &self.chars
    }

    /// Slice of reading-order [`TextLine`]s on the page.
    #[must_use]
    pub fn lines(&self) -> &[TextLine] {
        &self.lines
    }

    /// Finds the index of the non-generated character at or nearest `point`
    /// within `(tolerance_x, tolerance_y)` in PageSpace (matching
    /// `FPDFText_GetCharIndexAtPos`).
    #[must_use]
    pub fn char_index_at(&self, point: Point, tolerance_x: f32, tolerance_y: f32) -> Option<usize> {
        let tx = tolerance_x.max(0.0);
        let ty = tolerance_y.max(0.0);
        let mut best: Option<(usize, f32)> = None;
        for (idx, c) in self.chars.iter().enumerate() {
            if c.generated {
                continue;
            }
            let b = c.tight_box;
            if point.x >= b.x0 && point.x <= b.x1 && point.y >= b.y0 && point.y <= b.y1 {
                return Some(idx);
            }
            let dx = if point.x < b.x0 {
                b.x0 - point.x
            } else if point.x > b.x1 {
                point.x - b.x1
            } else {
                0.0
            };
            let dy = if point.y < b.y0 {
                b.y0 - point.y
            } else if point.y > b.y1 {
                point.y - b.y1
            } else {
                0.0
            };
            if dx <= tx && dy <= ty {
                let dist2 = dx * dx + dy * dy;
                if best.is_none_or(|(_, best_d)| dist2 < best_d) {
                    best = Some((idx, dist2));
                }
            }
        }
        best.map(|(i, _)| i)
    }

    /// Extracts the UTF-8 text of characters whose tight boxes intersect `rect`
    /// (preserving inter-word spaces and line breaks between matched lines,
    /// analogous to `FPDFText_GetBoundedText`). A line none of which is in `rect`
    /// is left out whole, and a space drawn beside what's left out is as one
    /// made between words: it begins no line and follows no other space. So with
    /// every character in `rect` it's [`TextPage::text`].
    #[must_use]
    pub fn text_in_rect(&self, rect: Rect) -> String {
        let query = Rect::new(rect.x0, rect.y0, rect.x1, rect.y1);
        let mut out = String::new();
        let mut last_line: Option<usize> = None;
        let mut pending_space = false;
        // The line a character was left out of since one was last kept.
        let mut cut: Option<usize> = None;

        for c in &self.chars {
            if c.generated {
                if c.ch == ' ' && last_line == Some(c.line) {
                    pending_space = true;
                }
                continue;
            }
            let b = c.tight_box;
            let inside =
                b.x1 >= query.x0 && b.x0 <= query.x1 && b.y1 >= query.y0 && b.y0 <= query.y1;
            if !inside {
                cut = Some(c.line);
                continue;
            }
            if c.ch == ' ' && cut == Some(c.line) {
                if last_line == Some(c.line) {
                    pending_space = true;
                }
                continue;
            }
            if let Some(prev_line) = last_line
                && prev_line != c.line
            {
                out.push('\n');
            } else if pending_space && !out.ends_with(' ') {
                out.push(' ');
            }
            pending_space = false;
            last_line = Some(c.line);
            cut = None;
            out.push(c.ch);
        }
        out
    }

    /// Computes merged per-line selection [`Quad`]s covering `chars` in
    /// PageSpace (suitable for viewer selection highlights and PDF annotation
    /// `/QuadPoints`).
    #[must_use]
    pub fn selection_quads(&self, chars: Range<usize>) -> Vec<Quad> {
        let start = chars.start.min(self.chars.len());
        let end = chars.end.min(self.chars.len());
        if start >= end {
            return Vec::new();
        }
        merge_selection(&self.chars[start..end], &self.lines)
            .into_iter()
            .map(|(quad, _)| quad)
            .collect()
    }

    /// Computes merged per-line axis-aligned tight [`Rect`]s covering `chars`
    /// in PageSpace (analogous to `FPDFText_CountRects` / `FPDFText_GetRect`).
    #[must_use]
    pub fn selection_rects(&self, chars: Range<usize>) -> Vec<Rect> {
        let start = chars.start.min(self.chars.len());
        let end = chars.end.min(self.chars.len());
        if start >= end {
            return Vec::new();
        }
        merge_selection(&self.chars[start..end], &self.lines)
            .into_iter()
            .map(|(_, tight)| tight)
            .collect()
    }

    /// Searches the page for `query` under `opts`, returning every match with
    /// its [`PageChar`] range, UTF-8 byte range in [`TextPage::text`], and
    /// merged highlight [`Quad`]s.
    ///
    /// Whitespace runs in `query` match any whitespace (`' '` or `'\n'`) on the
    /// page (matching PDFium's cross-line search), and empty queries return an
    /// empty vector.
    #[must_use]
    pub fn search(&self, query: &str, opts: SearchOpts) -> Vec<TextMatch> {
        if query.is_empty() || self.chars.is_empty() {
            return Vec::new();
        }

        let needle = normalize_needle(query, opts.match_case);
        if needle.is_empty() {
            return Vec::new();
        }

        // Build normalized haystack units mapped back to `self.chars` indices.
        let mut hay: Vec<(char, usize)> = Vec::with_capacity(self.chars.len());
        let mut skip_wrap_nl = false;
        for (idx, pc) in self.chars.iter().enumerate() {
            if opts.ignore_soft_hyphens {
                if pc.soft_hyphen {
                    skip_wrap_nl = true;
                    continue;
                }
                if skip_wrap_nl && pc.ch == ' ' {
                    continue;
                }
                if skip_wrap_nl && pc.generated && pc.ch == '\n' {
                    skip_wrap_nl = false;
                    continue;
                }
                skip_wrap_nl = false;
            } else if pc.soft_hyphen {
                // In strict PDFium mode, a soft-hyphenated wrap inserts a
                // non-character separator (`0xFFFE`) that neither `' '` nor
                // contiguous letters match across.
                hay.push(('\u{FFFE}', idx));
                continue;
            }

            if pc.ch.is_whitespace() {
                if hay.last().is_none_or(|&(prev, _)| prev != ' ') {
                    hay.push((' ', idx));
                }
            } else if opts.match_case {
                hay.push((pc.ch, idx));
            } else {
                for lc in pc.ch.to_lowercase() {
                    hay.push((lc, idx));
                }
            }
        }

        if hay.len() < needle.len() {
            return Vec::new();
        }

        let mut matches = Vec::new();
        let mut pos = 0usize;
        while pos + needle.len() <= hay.len() {
            if hay[pos..pos + needle.len()]
                .iter()
                .zip(&needle)
                .all(|((hc, _), nc)| hc == nc)
            {
                let start_char = hay[pos].1;
                let last_hay_char = hay[pos + needle.len() - 1].1;
                // Expand `end_char` past any trailing whitespace chars collapsed
                // into the final `' '` of the match, or include `last_hay_char + 1`.
                let mut end_char = last_hay_char + 1;
                if needle.last() == Some(&' ') {
                    while end_char < self.chars.len() && self.chars[end_char].ch.is_whitespace() {
                        end_char += 1;
                    }
                }

                let word_ok = !opts.whole_word
                    || (is_word_boundary_before(&self.chars, start_char)
                        && is_word_boundary_after(&self.chars, end_char));

                if word_ok {
                    let byte_start = self.chars[start_char].byte_offset;
                    let byte_end = self.chars[end_char - 1].byte_range().end;
                    let quads = self.selection_quads(start_char..end_char);
                    matches.push(TextMatch {
                        chars: start_char..end_char,
                        bytes: byte_start..byte_end,
                        quads,
                    });
                    if opts.consecutive {
                        pos += 1;
                    } else {
                        pos += needle.len();
                    }
                    continue;
                }
            }
            pos += 1;
        }

        matches
    }
}

fn outermost_actual(marks: &Marks) -> Option<(ActualKey, String)> {
    let mut found = None;
    for m in marks.iter() {
        if let Some(ref txt) = m.actual_text {
            found = Some((
                ActualKey {
                    stream: m.stream.clone(),
                    at: m.at.clone(),
                },
                txt.clone(),
            ));
        }
    }
    found
}

/// Whether PDFium takes `c` to print.
fn prints(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{81}'..='\u{FFFC}')
}

/// What a page shows, gathered into text objects as it's interpreted.
struct Collector {
    opts: TextPageOpts,
    objects: Vec<TextObject>,
    open: Option<OpenObject>,
    actual: Option<ActualPending>,
    /// The last text objects drawn, [`SAME_OBJECTS`] at most.
    drawn: VecDeque<Drawn>,
    /// What's kept and not yet charged, in bytes.
    kept: usize,
}

impl Collector {
    fn new(opts: TextPageOpts) -> Collector {
        Collector {
            opts,
            objects: Vec::new(),
            open: None,
            actual: None,
            drawn: VecDeque::new(),
            kept: 0,
        }
    }

    /// What operator `op` does under `marks`, `show` where it shows a string.
    fn event(&mut self, op: OpKey, marks: &Marks, show: Option<TextShow<'_>>) {
        let same = |open: &OpenObject| show.is_some() && open.object.op == op;
        if self.open.as_ref().is_some_and(|open| !same(open)) {
            self.close();
        }
        let actual = if self.opts.actual_text {
            outermost_actual(marks)
        } else {
            None
        };
        if let Some(pend) = &self.actual
            && actual.as_ref().map(|(key, _)| key) != Some(&pend.key)
        {
            self.flush_actual();
        }
        if let Some(show) = show {
            self.show(&show, marks, op, actual);
        }
    }

    /// A string shown, its glyphs put to the text object its operator is.
    fn show(
        &mut self,
        show: &TextShow<'_>,
        marks: &Marks,
        op: OpKey,
        actual: Option<(ActualKey, String)>,
    ) {
        let Some(font) = show.font else {
            return;
        };
        let frame = Frame::of(show, font);
        let open = self.open.get_or_insert_with(|| {
            let pen = show.start.apply(Point::ZERO);
            let edge = Edge {
                pen,
                units: 0.0,
                em: frame.em,
                space: false,
            };
            OpenObject {
                object: TextObject {
                    op,
                    font: font.id(),
                    dir: frame.dir,
                    origin: pen,
                    size: show.size,
                    along: frame.along,
                    across: frame.across,
                    reach: (0.0, 0.0),
                    eff_size: frame.eff_size,
                    near: SAME_NEAR_FACTOR * frame.em,
                    invisible: false,
                    in_artifact: marks.in_artifact(),
                    mcid: marks.innermost_mcid(),
                    first: edge,
                    last: edge,
                    blank: false,
                    clusters: Vec::new(),
                },
                actual,
                char_space: show.text.char_space * (frame.along + frame.across) / 2.0,
                gaps: Vec::new(),
                room: None,
                start: show.start,
                stroke: show.stroke,
            }
        });
        self.kept += open.string(show, font, &frame, self.opts.include_invisible);
    }

    /// The open text object, whole: laid out by itself, or in its `/ActualText`.
    fn close(&mut self) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        if open.object.clusters.is_empty() {
            return;
        }
        let has_room = open.has_room();
        if self.opts.dedup_overlaps {
            let drawn = open.drawn();
            let again = has_room && self.drawn.iter().any(|before| drawn.again(before));
            self.kept += size_of::<Drawn>() + drawn.codes.len() * size_of::<u32>();
            if self.drawn.len() == SAME_OBJECTS {
                self.drawn.pop_front();
            }
            self.drawn.push_back(drawn);
            if again {
                return;
            }
        }
        if !has_room {
            let object = &mut open.object;
            object.blank = open.actual.is_none() && object.clusters.iter().all(|c| c.text == " ");
            if !object.blank {
                return;
            }
        }
        open.find_spaces();
        let room = open.room.unwrap_or_default();
        let (low, high) = open.object.across_line(open.start, room);
        open.object.reach = (low - open.stroke, high + open.stroke);
        self.kept += size_of::<TextObject>();
        let Some((key, replacement)) = open.actual else {
            self.objects.push(open.object);
            return;
        };
        let mut object = open.object;
        let way = self.actual.as_ref().map_or(object.dir, |a| a.object.dir);
        let quads = (object.clusters.iter()).map(|c| turned(c.quad, back(way)).bounds());
        let room = quads.reduce(|a, b| a.union(b)).unwrap_or_default();
        let boxes = object.clusters.iter().map(|c| c.tight_box);
        let tight = boxes.reduce(|a, b| a.union(b)).unwrap_or_default();
        let ends = object.clusters.iter().map(|c| c.proj_end);
        let proj_end = ends.fold(f32::NEG_INFINITY, f32::max);
        match &mut self.actual {
            Some(pend) => {
                pend.room = pend.room.union(room);
                pend.tight = pend.tight.union(tight);
                pend.proj_end = pend.proj_end.max(proj_end);
                pend.object.last = object.last;
            }
            None => {
                object.clusters.truncate(1);
                self.actual = Some(ActualPending {
                    key,
                    replacement,
                    object,
                    room,
                    tight,
                    proj_end,
                });
            }
        }
    }

    /// The `/ActualText` of what's shown, in its place: nothing where none of it
    /// prints, as a tab's doesn't (`CPDF_TextPage::PreMarkedContent`).
    fn flush_actual(&mut self) {
        let Some(mut pend) = self.actual.take() else {
            return;
        };
        // PDFium lays a space out for one that doesn't print.
        let shown = |c: char| if c.is_ascii() && !prints(c) { ' ' } else { c };
        let text = plain_text(&pend.replacement)
            .chars()
            .filter(|c| !matches!(c, '\u{FFFD}'..))
            .map(shown)
            .collect::<String>();
        let Some(cluster) = pend
            .object
            .clusters
            .first_mut()
            .filter(|_| pend.replacement.chars().any(prints))
        else {
            return;
        };
        self.kept += text.len();
        cluster.text = text;
        cluster.code = None;
        cluster.quad = turned(Quad::from_rect(pend.room), pend.object.dir);
        cluster.tight_box = pend.tight;
        cluster.proj_end = pend.proj_end;
        self.objects.push(pend.object);
    }
}

/// `quad` turned about the page's origin, what's along x to run along `way`, a unit
/// long.
fn turned(quad: Quad, way: Point) -> Quad {
    Quad(
        quad.0
            .map(|p| Point::new(p.x * way.x - p.y * way.y, p.x * way.y + p.y * way.x)),
    )
}

/// The way that [`turned`] turns back by what it turns by `way`.
fn back(way: Point) -> Point {
    Point::new(way.x, -way.y)
}

/// Which way a string runs, and its scale onto PageSpace.
struct Frame {
    vertical: bool,
    /// Which way its text runs, a unit long: against the text matrix's axis at a
    /// negative font size.
    dir: Point,
    /// The scale along the line, and across it.
    along: f32,
    across: f32,
    /// The font size along the line, and the larger of it and the one across.
    em: f32,
    eff_size: f32,
}

impl Frame {
    fn of(show: &TextShow<'_>, font: &Font) -> Frame {
        let vertical = font.is_vertical();
        let p0 = show.start.apply(Point::ZERO);
        let unit = |x, y| {
            let p = show.start.apply(Point::new(x, y));
            Point::new(p.x - p0.x, p.y - p0.y)
        };
        let (on, up) = match vertical {
            true => (unit(0.0, -1.0), unit(1.0, 0.0)),
            false => (unit(1.0, 0.0), unit(0.0, 1.0)),
        };
        let (along, across) = (on.x.hypot(on.y), up.x.hypot(up.y));
        let sign = if show.size < 0.0 { -1.0 } else { 1.0 };
        let dir = if along > 1e-6 {
            Point::new(sign * on.x / along, sign * on.y / along)
        } else {
            Point::new(sign, 0.0)
        };
        Frame {
            vertical,
            dir,
            along,
            across,
            em: show.size.abs() * along,
            eff_size: (show.size.abs() * across.max(along)).max(0.001),
        }
    }
}

impl OpenObject {
    /// `show`'s glyphs, put after those of the strings before it. What they keep, in
    /// bytes.
    fn string(
        &mut self,
        show: &TextShow<'_>,
        font: &Font,
        frame: &Frame,
        include_invisible: bool,
    ) -> usize {
        let Frame { vertical, dir, .. } = *frame;
        let space_units = (font.space_code()).map_or(0.0, |code| font.width(code));
        let space_page = match space_units > 0.0 {
            true => space_units * frame.em / 1000.0,
            false => frame.eff_size * FALLBACK_SPACE_EM,
        };
        // What `TJ` moves the pen by before the string, on where it's positive.
        let sign = if vertical { 1.0 } else { -1.0 };
        let mut moved = sign * show.adjust * frame.em / 1000.0;
        let mut kept = 0;
        let mut local_at = show.offset;
        for glyph in show.glyphs() {
            let code = glyph.code;
            let v = font.vertical(code);
            let units = match v {
                Some(v) => v.w1,
                None => font.width(code),
            };
            let width_local = units * show.size / 1000.0;
            let (pen, origin_local) = match v {
                Some(v) => (
                    Point::new(0.0, local_at),
                    Point::new(
                        -show.size * v.vx / 1000.0,
                        local_at - show.size * v.vy / 1000.0,
                    ),
                ),
                None => (Point::new(local_at, 0.0), Point::new(local_at, 0.0)),
            };
            let text = glyph.text();
            let said = text.as_deref().is_some_and(|text| text != "\u{FFFD}");
            let text = match text {
                Some(_) if font.draws_hyphen(code) => String::from("-"),
                Some(s) => plain_text(&s),
                None => char::from_u32(code).unwrap_or('\u{FFFD}').to_string(),
            };
            let b = glyph_room(font, code, text == " ", said);
            let [x0, y0, x1, y1] = [b.x0, b.y0, b.x1, b.y1].map(|v| v * show.size / 1000.0);
            let taken = Rect::new(
                x0 + origin_local.x,
                y0 + origin_local.y,
                x1 + origin_local.x,
                y1 + origin_local.y,
            );
            self.room = Some(self.room.map_or(taken, |room| room.union(taken)));
            let mut next_local = local_at + width_local;
            if font.word_spaced(code, glyph.bytes.len()) {
                next_local += show.text.word_space;
            }
            next_local += show.text.char_space;
            let step = (next_local - local_at).abs() * frame.along;
            local_at = next_local;

            if glyph.invisible && !include_invisible {
                continue;
            }
            let units = advance_units(font, code);
            let edge = Edge {
                pen: show.start.apply(pen),
                units,
                em: frame.em,
                space: text.starts_with(' '),
            };
            if self.object.clusters.is_empty() {
                self.object.first = edge;
            }
            self.object.last = Edge {
                space: text.ends_with(' '),
                ..edge
            };
            self.object.invisible = glyph.invisible;
            let threshold = space_threshold(space_units, units) * frame.em / 1000.0;
            self.gaps.push((std::mem::take(&mut moved), threshold));
            let proj_start = glyph.origin.x * dir.x + glyph.origin.y * dir.y;
            let tight =
                tight_glyph_box(font, code, show.start, show.size, origin_local, width_local);
            let cluster = RawCluster {
                text,
                code: Some(code),
                space_before: false,
                origin: glyph.origin,
                quad: glyph.quad,
                tight_box: tight.unwrap_or_else(|| glyph.quad.bounds()),
                proj_start,
                proj_end: proj_start + step,
                space_page,
            };
            kept += cluster.kept() + size_of::<(f32, f32)>();
            self.object.clusters.push(cluster);
        }
        kept
    }

    /// What its glyphs' boxes take, in PageSpace.
    fn bounds(&self) -> Rect {
        let Rect { x0, y0, x1, y1 } = self.start.apply_rect(self.room.unwrap_or_default());
        let by = self.stroke;
        Rect::new(x0 - by, y0 - by, x1 + by, y1 + by)
    }

    /// Whether its glyphs' boxes take any room. PDFium lays out no object whose
    /// don't.
    fn has_room(&self) -> bool {
        let bounds = self.bounds();
        bounds.width().max(bounds.height()) >= NO_ROOM
    }

    /// Marks the clusters a space comes before, as PDFium finds them within a text
    /// object (`ProcessTextObjectItems`): where `TJ`, with what of `Tc` isn't every
    /// character's, moves the pen on by half a space or more. The least gap `Tc`
    /// leaves, with a `TJ` that takes it back, is no gap (`CalculateBaseSpace`).
    fn find_spaces(&mut self) {
        let tc = self.char_space;
        let moved = |gap: &&(f32, f32)| gap.0 != 0.0;
        let least = (self.gaps.iter().filter(moved)).fold(tc, |least, gap| least.min(gap.0 + tc));
        let kerned = self.gaps.iter().any(|gap| gap.0 != 0.0);
        let base = match tc == 0.0 || least < 0.0 || self.gaps.len() == 2 && kerned {
            true => 0.0,
            false => least,
        };
        let mut after_space = false;
        for (i, (cluster, gap)) in self.object.clusters.iter_mut().zip(&self.gaps).enumerate() {
            let moved = if after_space { 0.0 } else { gap.0 };
            cluster.space_before = i > 0 && gap.1 > 0.0 && moved + tc - base >= gap.1;
            after_space = cluster.text.ends_with(' ');
        }
    }

    /// It as what's drawn after it is told from it.
    fn drawn(&self) -> Drawn {
        Drawn {
            stream: self.object.op.stream.clone(),
            bounds: self.bounds(),
            size: self.object.size,
            origin: self.object.origin,
            last_units: self.object.last.units,
            codes: self.object.clusters.iter().filter_map(|c| c.code).collect(),
        }
    }
}

/// The box of `code`'s glyph, in thousandths of the font size: its outline's, or,
/// where that isn't known, none of a space's, and of another's a cell as wide as it
/// moves the pen on and as high as its font; `said` whether the font says its text.
fn glyph_room(font: &Font, code: u32, space: bool, said: bool) -> Rect {
    let boxed = if font.outlined() {
        font.char_box(code)
    } else {
        font.glyph_box(code)
    };
    match boxed {
        Some(b) => Rect::new(b.x0, b.y0, b.x1, b.y1),
        None if space || font.kind() == FontKind::Type3 => Rect::default(),
        // A tab in a font drawn without a program, say, which has no glyph of it.
        None if font.draws_none(code) => Rect::default(),
        // Nor is there one of a code whose CMap says no glyph and whose text isn't said.
        None if font.cid(code) == Some(0) && !said => Rect::default(),
        None => {
            let metrics = font.metrics();
            Rect::new(0.0, metrics.descent, font.width(code), metrics.ascent)
        }
    }
}

/// How far `code` moves the pen on, in thousandths of the font size, or how wide
/// its box is where that's nothing (`GetCharWidth` in `cpdf_textpage.cpp`).
fn advance_units(font: &Font, code: u32) -> f32 {
    let units = match font.vertical(code) {
        Some(v) => v.w1.abs(),
        None => font.width(code),
    };
    if units > 0.0 {
        return units;
    }
    let boxed = if font.outlined() {
        font.char_box(code)
    } else {
        font.glyph_box(code)
    };
    boxed.map_or(0.0, |b| (b.x1 - b.x0).max(0.0))
}

/// `units` over what PDFium takes of a glyph's width for a gap to be a space, less
/// of a wider one's (`NormalizeThreshold`).
fn part_of(units: f32, steps: [f32; 3]) -> f32 {
    match steps.iter().position(|&step| units < step) {
        Some(0) => units / 2.0,
        Some(1) => units / 4.0,
        Some(2) => units / 5.0,
        _ => units / 6.0,
    }
}

/// How wide a gap within a text object is a space, before a glyph `units` wide in a
/// font whose space is `space` wide, all in thousandths of the font size: half the
/// space, or a part of the glyph's width where the font has no space or one over a
/// third of the size (`CalculateSpaceThreshold`).
fn space_threshold(space: f32, units: f32) -> f32 {
    if space > 0.0 && space <= 1000.0 / 3.0 {
        space / 2.0
    } else {
        part_of(units, [300.0, 500.0, 700.0])
    }
}

impl TextObject {
    /// `d` of its text space in PageSpace, and of PageSpace in its text space, the
    /// scales along its line and across it averaged, as PDFium takes a distance
    /// through a matrix (`CFX_Matrix::TransformDistance`).
    fn given_to(&self, d: f32) -> f32 {
        d * (self.along + self.across) / 2.0
    }

    fn taken_from(&self, d: f32) -> f32 {
        d * (self.along.recip() + self.across.recip()) / 2.0
    }

    /// `p` from where its text begins: along its line, and across it.
    fn place(&self, p: Point) -> (f32, f32) {
        let (x, y) = (p.x - self.origin.x, p.y - self.origin.y);
        (
            x * self.dir.x + y * self.dir.y,
            y * self.dir.x - x * self.dir.y,
        )
    }

    /// How far below and above its baseline `room`, `start` its place, reaches.
    fn across_line(&self, start: Matrix, room: Rect) -> (f32, f32) {
        let ends = [(room.x0, room.y0), (room.x1, room.y1)];
        let [a, b] = ends.map(|(x, y)| self.place(start.apply(Point::new(x, y))).1);
        (a.min(b), a.max(b))
    }

    /// Whether it lies on the line `prev` is on, between it and `next`.
    fn fills(&self, prev: &TextObject, next: &TextObject) -> bool {
        let (at, off) = prev.place(self.origin);
        let near = level_within(prev, self);
        prev.runs_with(self)
            && off.abs() <= near
            && at >= prev.place(prev.last.pen).0
            && at <= prev.place(next.origin).0
    }

    /// Whether `other`'s text runs its way.
    fn runs_with(&self, other: &TextObject) -> bool {
        self.dir.x * other.dir.x + self.dir.y * other.dir.y >= 0.98
    }
}

/// The way across the page as `rotation` shows it, or, where that isn't said, the one
/// of its four that most of `objects`' text runs nearest to: a page set sideways is
/// turned to be read.
fn across_page(objects: &[TextObject], rotation: Option<Rotation>) -> Point {
    let ways = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)].map(|(x, y)| Point::new(x, y));
    if let Some(rotation) = rotation {
        return ways[usize::from(rotation.quarter_turns())];
    }
    let mut shown = [0; 4];
    for object in objects {
        let nearest = |way: &Point| way.x * object.dir.x + way.y * object.dir.y > FRAC_1_SQRT_2;
        let way = ways.iter().position(nearest).unwrap_or_default();
        shown[way] += object.clusters.len();
    }
    let most = (1..4).fold(
        0,
        |most, way| if shown[way] > shown[most] { way } else { most },
    );
    ways[most]
}

/// How far apart two baselines may be and be level: half the wider of `prev`'s last
/// glyph and `next`'s first.
fn level_within(prev: &TextObject, next: &TextObject) -> f32 {
    let last = prev.given_to(prev.last.units * prev.size.abs() / 1000.0);
    let first = next.given_to(next.first.units * next.size.abs() / 1000.0);
    last.max(first) / 2.0
}

/// `objects` in PDFium's order (`CPDF_TextPage::ProcessTextObject`): as they're drawn,
/// but that those drawn one after another level on the page, each within half a glyph's
/// width of the furthest across it so far, are put in order across it
/// ([`across_page`]). Text set another way stays as it's drawn, as it does there. A
/// space shown alone is passed over, and put where it lies in what it's drawn among.
fn in_order(mut objects: Vec<TextObject>, rotation: Option<Rotation>) -> Vec<TextObject> {
    let way = across_page(&objects, rotation);
    let along = |o: &TextObject| o.origin.x * way.x + o.origin.y * way.y;
    let across = |o: &TextObject| o.origin.y * way.x - o.origin.x * way.y;
    let mut from = 0;
    // The furthest across the page of what's level so far, but for spaces alone.
    let mut furthest: Option<&TextObject> = None;
    let mut level: Vec<Range<usize>> = Vec::new();
    for (i, next) in objects.iter().enumerate() {
        if next.blank {
            continue;
        }
        if let Some(last) = furthest {
            if (across(next) - across(last)).abs() <= level_within(last, next) {
                if along(next) >= along(last) {
                    furthest = Some(next);
                }
                continue;
            }
            level.push(from..i);
            from = i;
        }
        furthest = Some(next);
    }
    level.push(from..objects.len());
    for level in level {
        objects[level].sort_by(|a, b| along(a).total_cmp(&along(b)));
    }
    objects
}

/// Whether PDFium breaks the line between two text objects, `next` after `prev`
/// (`ProcessInsertObject`, `EndHorizontalLine`): where their boxes, each over 4.5
/// points high, are one above the other, or `next`'s baseline is further from
/// `prev`'s than a part of the wider of the glyphs that meet, unless either begins
/// within the other's height.
fn breaks_line(prev: &TextObject, next: &TextObject) -> bool {
    if !prev.runs_with(next) {
        return true;
    }
    let (x, y) = prev.place(next.origin);
    let (low, high) = prev.reach;
    let (next_low, next_high) = (next.reach.0 + y, next.reach.1 + y);
    if high - low > 4.5 && next_high - next_low > 4.5 && low.max(next_low) >= high.min(next_high) {
        return true;
    }
    // By PDFium's widths, each as it's in its own text space, `prev`'s scale taken
    // from the wider where that's `next`'s.
    let (last, first) = (
        prev.last.units * prev.size.abs(),
        next.first.units * next.size.abs(),
    );
    let part = match last < first {
        true => prev.taken_from(first),
        false => last,
    } / 4000.0;
    let (x, up) = (x / prev.along, y / prev.across);
    let off = up > 2.0 * part || up < -3.0 * part;
    if !off || up.abs() < 1.0 && up.abs() <= x.abs() {
        return false;
    }
    let runs_on = prev.place(prev.last.pen).0 > prev.place(prev.first.pen).0;
    let level = (low..=high).contains(&y) || (next_low..=next_high).contains(&0.0);
    !(runs_on && level)
}

/// Whether PDFium puts a space between two text objects on a line, `next` after
/// `prev` (`ProcessInsertObject`, `GenerateSpace`): where `next` begins further from
/// the end of `prev`'s last glyph, on or back, than a part of the wider of that glyph
/// and its own first.
fn space_between(prev: &TextObject, next: &TextObject) -> bool {
    let (last, first) = (prev.last, next.first);
    if last.space || first.space {
        return false;
    }
    let units = last.units.max(first.units);
    let part = part_of(units, [400.0, 700.0, 800.0]) / 1000.0;
    // Of `prev`'s text space, along the line, then of PageSpace.
    let threshold = match last.units >= first.units {
        true => part * prev.size.abs(),
        false => prev.taken_from(next.given_to(part * next.size.abs())),
    } * prev.along;
    let width = first.units * next.size.abs() / 1000.0 * prev.along;
    let moved = prev.place(next.origin).0 - prev.place(last.pen).0;
    (moved - last.width()).abs() > threshold
        && (moved.abs() > threshold + last.width() || moved > width + last.width())
}

/// `s` as a page's text has it: a space for U+00A0, and the letters of a presentation
/// form, a Latin ligature's (`U+FB01`), a Hebrew letter's or an Arabic one's.
fn plain_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{00A0}' => out.push(' '),
            // A mark's form alone is spaced; what it's drawn over isn't.
            '\u{FB00}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}' => {
                out.extend(c.nfkc().skip_while(|&c| c == ' '));
            }
            _ => out.push(c),
        }
    }
    out
}

fn tight_glyph_box(
    font: &Font,
    code: u32,
    start: Matrix,
    size: f32,
    origin_local: Point,
    width_local: f32,
) -> Option<Rect> {
    let raw = if font.outlined() {
        font.char_box(code)
    } else {
        font.glyph_box(code)
    }?;
    let scale = size / 1000.0;
    let x0 = raw.x0 * scale + origin_local.x;
    let y0 = raw.y0 * scale + origin_local.y;
    let mut x1 = raw.x1 * scale + origin_local.x;
    let mut y1 = raw.y1 * scale + origin_local.y;
    if (y1 - y0).abs() < 0.01 {
        y1 = y0 + size.abs().max(0.01);
    }
    if (x1 - x0).abs() < 0.01 {
        x1 = x0 + width_local;
    }
    Some(start.apply_rect(Rect::new(x0, y0, x1, y1)))
}

/// Lays `objects` out as a page, charging `budget`'s memory what laying it out
/// holds beside it as it's made: each object again in its line, each line,
/// each character in its line (a space that may come before a cluster's among
/// them), and the page's characters, text and lines.
fn assemble_page(
    objects: Vec<TextObject>,
    opts: TextPageOpts,
    summary: Summary,
    budget: &mut Budget,
) -> Result<TextPage, BudgetExhausted> {
    if objects.is_empty() {
        return Ok(TextPage {
            text: String::new(),
            chars: Vec::new(),
            lines: Vec::new(),
            summary,
        });
    }

    // 1. Put the objects in reading order, and break them into lines.
    budget.charge_memory(objects.len().saturating_mul(size_of::<TextObject>()))?;
    let objects = in_order(objects, opts.rotation);
    let mut lines: Vec<Range<usize>> = Vec::new();
    // The last object that gave a character.
    let mut prev: Option<&TextObject> = None;
    for (i, object) in objects.iter().enumerate() {
        if object.blank {
            continue;
        }
        match lines.last_mut() {
            Some(line) if prev.is_none_or(|prev| !breaks_line(prev, object)) => line.end = i + 1,
            _ => {
                budget.charge_memory(size_of::<Range<usize>>())?;
                lines.push(i..i + 1);
            }
        }
        if object.clusters.iter().any(|c| !c.text.is_empty()) {
            prev = Some(object);
        }
    }

    // 2. Expand each line: its objects' characters as they're drawn, adjacent
    //    overlap dedup, synthetic space insertion, and Unicode BiDi
    //    visual-to-logical reorder.
    // Text written right to left: a font says of a bracket either which one its glyph is
    // seen as, as most do, and as PDFium takes all to, or which one it's read as, the
    // other of the pair. The way by which more of a line's brackets open before they
    // close is taken, or where a line's don't say, the way most of the page's lines do.
    let mut turned_lines = [0u32; 2];
    let mut unsaid: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut expanded_lines: Vec<(Point, Point, Vec<PageChar>)> = Vec::with_capacity(lines.len());

    for (line_idx, line) in lines.into_iter().enumerate() {
        let line = &objects[line];
        let mut blank: Option<&TextObject> = None;
        let clusters: usize = line.iter().map(|o| o.clusters.len()).sum();
        let mut line_chars: Vec<PageChar> = Vec::with_capacity(clusters + 4);
        let mut glyphs: Vec<GlyphOf> = Vec::with_capacity(clusters + 4);
        let mut prev: Option<&TextObject> = None;
        let mut prev_end = 0.0f32;

        for (object, op_id) in line.iter().zip(1u32..) {
            if object.blank {
                blank = Some(object);
                continue;
            }
            let between = prev.is_some_and(|prev| space_between(prev, object));
            let blank = (blank.take())
                .filter(|blank| prev.is_some_and(|prev| blank.fills(prev, object)))
                .and_then(|blank| blank.clusters.first());
            for (i, cluster) in object.clusters.iter().enumerate() {
                let made = cluster.text.chars().count().saturating_add(1);
                budget.charge_memory(made.saturating_mul(size_of::<PageChar>()))?;

                let by = cluster.code.map(|code| (code, object.font));
                if opts.dedup_overlaps
                    && by.is_some()
                    && !cluster.text.is_empty()
                    && (line_chars.iter().zip(&glyphs).rev().take(SAME_WITHIN)).any(
                        |(before, glyph)| {
                            glyph.by == by
                                && (before.origin.x - cluster.origin.x).abs() < object.near
                                && (before.origin.y - cluster.origin.y).abs() < object.near
                        },
                    )
                {
                    continue;
                }

                let gap = if i == 0 {
                    between
                } else {
                    cluster.space_before
                };
                let ends_space = line_chars.last().is_none_or(|c| c.ch == ' ');
                if gap && !ends_space && !cluster.text.starts_with(' ') {
                    let back = cluster.proj_start - prev_end;
                    let origin = Point::new(
                        cluster.origin.x - object.dir.x * back,
                        cluster.origin.y - object.dir.y * back,
                    );
                    let made = Rect::new(origin.x, origin.y, cluster.origin.x, cluster.origin.y);
                    let mut space = PageChar {
                        ch: ' ',
                        byte_offset: 0,
                        origin,
                        quad: Quad::from_rect(made),
                        tight_box: made,
                        font_size: object.eff_size,
                        generated: true,
                        soft_hyphen: false,
                        invisible: object.invisible,
                        in_artifact: object.in_artifact,
                        mcid: object.mcid,
                        line: line_idx,
                        op_id: 0,
                        proj_start: prev_end,
                        proj_end: cluster.proj_start,
                        space_page: cluster.space_page,
                    };
                    // The space drawn there, where one is.
                    if let Some(drawn) = blank.filter(|_| i == 0) {
                        space.origin = drawn.origin;
                        space.quad = drawn.quad;
                        space.tight_box = drawn.tight_box;
                        space.generated = false;
                        space.proj_start = drawn.proj_start;
                        space.proj_end = drawn.proj_end;
                    }
                    let nth = glyphs.last().map_or(0, |last| last.nth + 1);
                    glyphs.push(GlyphOf {
                        nth,
                        by: None,
                        rtl: false,
                    });
                    line_chars.push(space);
                }

                let count = cluster.text.chars().count().max(1);
                let span_proj = (cluster.proj_end - cluster.proj_start).max(0.0);
                // Right-to-left text of one glyph begins at its right.
                let nth = glyphs.last().map_or(0, |last| last.nth + 1);
                let from_right = cluster.text.chars().next().is_some_and(is_rtl);
                for (ci, raw_ch) in cluster.text.chars().enumerate() {
                    if raw_ch == ' ' && line_chars.last().is_some_and(|c| c.ch == ' ') {
                        continue;
                    }
                    let at = if from_right { count - 1 - ci } else { ci };
                    let (t0, t1) = (at as f32 / count as f32, (at + 1) as f32 / count as f32);
                    let (sub_quad, sub_tight, sub_p0, sub_p1) = if count == 1 {
                        (
                            cluster.quad,
                            cluster.tight_box,
                            cluster.proj_start,
                            cluster.proj_end,
                        )
                    } else {
                        (
                            part_along(cluster.quad, t0, t1),
                            part_of_box(cluster.tight_box, object.dir, t0, t1),
                            cluster.proj_start + span_proj * t0,
                            cluster.proj_start + span_proj * t1,
                        )
                    };

                    glyphs.push(GlyphOf {
                        nth,
                        by,
                        rtl: false,
                    });
                    line_chars.push(PageChar {
                        ch: raw_ch,
                        byte_offset: 0,
                        origin: cluster.origin,
                        quad: sub_quad,
                        tight_box: sub_tight,
                        font_size: object.eff_size,
                        generated: false,
                        soft_hyphen: false,
                        invisible: object.invisible,
                        in_artifact: object.in_artifact,
                        mcid: object.mcid,
                        line: line_idx,
                        op_id,
                        proj_start: sub_p0,
                        proj_end: sub_p1,
                        space_page: cluster.space_page,
                    });
                }
                prev = Some(object);
                prev_end = cluster.proj_end;
            }
        }

        // Trim trailing generated spaces on the line.
        while line_chars
            .last()
            .is_some_and(|c| c.generated && c.ch == ' ')
        {
            line_chars.pop();
            glyphs.pop();
        }

        if opts.bidi && line_chars.len() > 1 {
            reorder_visual_to_logical(&mut line_chars, &mut glyphs);
            let (at, as_is) = turnable(&line_chars, &glyphs);
            match as_is {
                Ordering::Greater => turned_lines[0] = turned_lines[0].saturating_add(1),
                Ordering::Less => {
                    turned_lines[1] = turned_lines[1].saturating_add(1);
                    turn(&mut line_chars, &at);
                }
                Ordering::Equal if at.is_empty() => {}
                Ordering::Equal => {
                    budget.charge_memory(
                        size_of::<(usize, Vec<usize>)>()
                            .saturating_add(at.len().saturating_mul(size_of::<usize>())),
                    )?;
                    unsaid.push((expanded_lines.len(), at));
                }
            }
        }

        if !line_chars.is_empty() {
            budget.charge_memory(size_of::<(Point, Point, Vec<PageChar>)>())?;
            let line_origin = line_chars[0].origin;
            expanded_lines.push((line_origin, line[0].dir, line_chars));
        }
    }

    if turned_lines[1] >= turned_lines[0] {
        for (line, at) in unsaid {
            turn(&mut expanded_lines[line].2, &at);
        }
    }

    // 3. Detect soft-wrapped line-end hyphens (`'-'` or `U+00AD` preceded by a
    //    letter and followed by a letter on the next line, spaces between them or
    //    not) and flatten into `text`, `chars`, and `lines`.
    for i in 0..expanded_lines.len() {
        // The next line's first character but for spaces.
        let next = (expanded_lines.get(i + 1))
            .and_then(|(_, _, next)| next.iter().find(|c| c.ch != ' '))
            .is_some_and(|c| c.ch.is_alphabetic());
        // This one's last, and whether a letter comes before it.
        let line = &mut expanded_lines[i].2;
        let Some(last) = line.iter().rposition(|c| c.ch != ' ') else {
            continue;
        };
        let after_letter = last > 0 && line[last - 1].ch.is_alphabetic();
        let last = &mut line[last];
        if matches!(last.ch, '-' | '\u{00AD}') {
            last.ch = '-';
            last.soft_hyphen = after_letter && next;
        }
    }

    let total_chars: usize = expanded_lines
        .iter()
        .map(|(_, _, v)| v.len() + 1)
        .sum::<usize>();
    let text_bytes: usize = expanded_lines
        .iter()
        .flat_map(|(_, _, v)| v.iter().map(|c| c.ch.len_utf8()))
        .sum::<usize>()
        .saturating_add(expanded_lines.len());
    let page_bytes = total_chars
        .saturating_mul(size_of::<PageChar>())
        .saturating_add(text_bytes)
        .saturating_add(expanded_lines.len().saturating_mul(size_of::<TextLine>()));
    budget.charge_memory(page_bytes)?;
    let mut text = String::with_capacity(total_chars);
    let mut chars = Vec::with_capacity(total_chars);
    let mut lines = Vec::with_capacity(expanded_lines.len());

    let line_count = expanded_lines.len();
    for (final_line_idx, (origin, direction, line_vec)) in expanded_lines.into_iter().enumerate() {
        let char_start = chars.len();
        let byte_start = text.len();
        let mut bounds: Option<Rect> = None;

        for mut pc in line_vec {
            pc.line = final_line_idx;
            pc.byte_offset = text.len();
            if !pc.generated {
                let qb = pc.quad.bounds();
                bounds = Some(bounds.map_or(qb, |acc| acc.union(qb)));
            }
            text.push(pc.ch);
            chars.push(pc);
        }

        let char_end = chars.len();
        let byte_end = text.len();
        let line_bounds =
            bounds.unwrap_or_else(|| Rect::new(origin.x, origin.y, origin.x, origin.y));
        lines.push(TextLine {
            chars: char_start..char_end,
            bytes: byte_start..byte_end,
            bounds: line_bounds,
            origin,
            direction,
        });

        if final_line_idx + 1 < line_count {
            let last_ref = &chars[char_end - 1];
            let nl_pt = Point::new(last_ref.tight_box.x1, last_ref.origin.y);
            let nl_rect = Rect::new(nl_pt.x, nl_pt.y, nl_pt.x, nl_pt.y);
            let nl_offset = text.len();
            text.push('\n');
            chars.push(PageChar {
                ch: '\n',
                byte_offset: nl_offset,
                origin: nl_pt,
                quad: Quad::from_rect(nl_rect),
                tight_box: nl_rect,
                font_size: last_ref.font_size,
                generated: true,
                soft_hyphen: false,
                invisible: last_ref.invisible,
                in_artifact: last_ref.in_artifact,
                mcid: last_ref.mcid,
                line: final_line_idx,
                op_id: 0,
                proj_start: last_ref.proj_end,
                proj_end: last_ref.proj_end,
                space_page: last_ref.space_page,
            });
        }
    }

    Ok(TextPage {
        text,
        chars,
        lines,
        summary,
    })
}

/// The glyph of its line a character is of.
#[derive(Clone, Copy)]
struct GlyphOf {
    /// Which, counted along the line; a space synthesized is one.
    nth: usize,
    /// The code and font it was drawn by, but for a space synthesized or an
    /// `/ActualText`.
    by: Option<(u32, Option<ObjectId>)>,
    /// Whether it's of text written right to left.
    rtl: bool,
}

/// The part of `quad` from `t0` of the way along its text to `t1`.
fn part_along(quad: Quad, t0: f32, t1: f32) -> Quad {
    let [p0, p1, p2, p3] = quad.0;
    let at = |a: Point, b: Point, t: f32| Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
    Quad([
        at(p0, p1, t0),
        at(p0, p1, t1),
        at(p3, p2, t1),
        at(p3, p2, t0),
    ])
}

/// The part of `b` from `t0` of the way along text that runs along `dir` to `t1`, by
/// the side of it nearest to `dir`.
fn part_of_box(b: Rect, dir: Point, t0: f32, t1: f32) -> Rect {
    let part = |from: f32, to: f32, runs_on: bool| {
        let (t0, t1) = if runs_on {
            (t0, t1)
        } else {
            (1.0 - t1, 1.0 - t0)
        };
        (from + (to - from) * t0, from + (to - from) * t1)
    };
    if dir.x.abs() >= dir.y.abs() {
        let (x0, x1) = part(b.x0, b.x1, dir.x >= 0.0);
        Rect { x0, x1, ..b }
    } else {
        let (y0, y1) = part(b.y0, b.y1, dir.y >= 0.0);
        Rect { y0, y1, ..b }
    }
}

/// Whether `c` is a letter of a script written right to left.
fn is_rtl(c: char) -> bool {
    matches!(
        unicode_bidi::bidi_class(c),
        BidiClass::R | BidiClass::AL | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI
    )
}

/// Brackets that turn about in text written right to left, each with the other of its
/// pair, which it opens (Unicode's `Bidi_Mirroring_Glyph`).
const BRACKETS: [(char, char); 11] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('«', '»'),
    ('‹', '›'),
    ('⁅', '⁆'),
    ('⁽', '⁾'),
    ('₍', '₎'),
    ('〈', '〉'),
    ('⟨', '⟩'),
    ('（', '）'),
];

/// The character `c` is seen as in text written right to left, and the one that's seen
/// as `c`: for a bracket, and a sign that's one of a pair as they are.
fn mirrored(c: char) -> char {
    let other = |&(open, close): &(char, char)| match c {
        _ if c == open => Some(close),
        _ if c == close => Some(open),
        _ => None,
    };
    let pairs = BRACKETS.iter().chain(&[('<', '>'), ('≤', '≥')]);
    pairs.into_iter().find_map(other).unwrap_or(c)
}

/// The way `text`, a line as it's seen, is read: right to left where more of its words
/// are written so than the other way (`CFX_BidiString`), its first word being the last
/// read.
fn base_level(text: &str) -> Level {
    let (mut rtl, mut ltr) = (0u32, 0u32);
    let mut before = None;
    for c in text.chars() {
        let way = match unicode_bidi::bidi_class(c) {
            BidiClass::R | BidiClass::AL => Some(true),
            BidiClass::L => Some(false),
            BidiClass::NSM => before,
            _ => None,
        };
        if way != before {
            match way {
                Some(true) => rtl = rtl.saturating_add(1),
                Some(false) => ltr = ltr.saturating_add(1),
                None => {}
            }
        }
        before = way;
    }
    if rtl > ltr {
        Level::rtl()
    } else {
        Level::ltr()
    }
}

/// Converts a visually ordered left-to-right slice of [`PageChar`]s into
/// logical reading order using UAX #9 level reversal (`unicode-bidi`), `glyphs` the
/// glyph each is of: one glyph's text is in order already. Its brackets
/// are left as they are ([`turnable`]).
fn reorder_visual_to_logical(chars: &mut [PageChar], glyphs: &mut [GlyphOf]) {
    if !chars.iter().any(|c| is_rtl(c.ch)) {
        return;
    }
    let mut line_str = String::with_capacity(chars.len() * 2);
    let mut byte_starts = Vec::with_capacity(chars.len());
    for c in chars.iter() {
        byte_starts.push(line_str.len());
        line_str.push(c.ch);
    }

    let bidi = BidiInfo::new(&line_str, Some(base_level(&line_str)));
    if bidi.paragraphs.is_empty() {
        return;
    }
    let mut levels: Vec<u8> = byte_starts
        .iter()
        .map(|&b| bidi.levels[b].number())
        .collect();
    // A glyph's characters are read together, as its first is.
    for i in 1..levels.len() {
        if glyphs[i].nth == glyphs[i - 1].nth {
            levels[i] = levels[i - 1];
        }
    }

    let max_level = levels.iter().copied().max().unwrap_or(0);
    let min_odd = levels
        .iter()
        .copied()
        .filter(|&lv| lv % 2 == 1)
        .min()
        .unwrap_or(0);
    if max_level == 0 || min_odd == 0 {
        return;
    }
    for (glyph, level) in glyphs.iter_mut().zip(&levels) {
        glyph.rtl = level % 2 == 1 && glyph.by.is_some();
    }

    // UAX #9 Rule L2: reverse every contiguous sequence at `level >= lv` from
    // `max_level` down to `min_odd`. Applying L2 to visual order recovers
    // logical order for both embedded RTL runs in LTR paragraphs and LTR
    // numbers/words inside RTL paragraphs.
    for lv in (min_odd..=max_level).rev() {
        let mut i = 0;
        while i < chars.len() {
            if levels[i] >= lv {
                let mut j = i + 1;
                while j < chars.len() && levels[j] >= lv {
                    j += 1;
                }
                chars[i..j].reverse();
                glyphs[i..j].reverse();
                // Each glyph's own characters stay as they were.
                let mut from = i;
                while from < j {
                    let nth = glyphs[from].nth;
                    let to = (from..j).find(|&k| glyphs[k].nth != nth).unwrap_or(j);
                    chars[from..to].reverse();
                    from = to;
                }
                i = j;
            } else {
                i += 1;
            }
        }
    }
}

/// Turns the characters of `line` at `at` about.
fn turn(line: &mut [PageChar], at: &[usize]) {
    for &i in at {
        line[i].ch = mirrored(line[i].ch);
    }
}

/// The brackets, and signs that are one of a pair as they are, that `chars`, a line in
/// reading order, has in text written right to left, by where they are in it; and
/// whether more of the line's brackets open before they close with those as they are
/// (`Greater`), or each turned about (`Less`).
fn turnable(chars: &[PageChar], glyphs: &[GlyphOf]) -> (Vec<usize>, Ordering) {
    let mut at = Vec::new();
    // The brackets open so far, and those that closed none, each way.
    let mut open = [0u32; 2];
    let mut lone = [0u32; 2];
    for (i, (c, glyph)) in chars.iter().zip(glyphs).enumerate() {
        let turned = if glyph.rtl { mirrored(c.ch) } else { c.ch };
        if turned != c.ch {
            at.push(i);
        }
        for (way, ch) in [c.ch, turned].into_iter().enumerate() {
            if BRACKETS.iter().any(|pair| pair.0 == ch) {
                open[way] = open[way].saturating_add(1);
            } else if BRACKETS.iter().any(|pair| pair.1 == ch) {
                match open[way].checked_sub(1) {
                    Some(left) => open[way] = left,
                    None => lone[way] = lone[way].saturating_add(1),
                }
            }
        }
    }
    let [as_is, turned] = [0, 1].map(|way| open[way].saturating_add(lone[way]));
    (at, turned.cmp(&as_is))
}

fn merge_selection(slice: &[PageChar], lines: &[TextLine]) -> Vec<(Quad, Rect)> {
    let mut out = Vec::new();
    let mut current: Option<(usize, u32, Rect, Rect, f32, f32, bool)> = None;

    for c in slice {
        if c.generated {
            if let Some((_, _, _, _, _, _, ref mut saw_gen_space)) = current
                && c.ch == ' '
            {
                *saw_gen_space = true;
            }
            continue;
        }
        let qb = c.quad.bounds();
        let p_min = c.proj_start.min(c.proj_end);
        let p_max = c.proj_start.max(c.proj_end);

        match current {
            Some((
                line_idx,
                ref mut cur_op,
                ref mut loose_acc,
                ref mut tight_acc,
                ref mut cur_min,
                ref mut cur_max,
                ref mut saw_gen_space,
            )) if line_idx == c.line => {
                let gap = if p_min > *cur_max {
                    p_min - *cur_max
                } else if *cur_min > p_max {
                    *cur_min - p_max
                } else {
                    0.0
                };
                let merge = (*cur_op != 0 && *cur_op == c.op_id)
                    || (!*saw_gen_space && gap <= c.space_page * MERGE_SPACE_FACTOR);
                if merge {
                    *loose_acc = loose_acc.union(qb);
                    *tight_acc = tight_acc.union(c.tight_box);
                    *cur_min = cur_min.min(p_min);
                    *cur_max = cur_max.max(p_max);
                    *cur_op = c.op_id;
                    *saw_gen_space = false;
                } else {
                    let prev_quad = oriented_line_quad(lines.get(line_idx), *loose_acc);
                    out.push((prev_quad, *tight_acc));
                    current = Some((c.line, c.op_id, qb, c.tight_box, p_min, p_max, false));
                }
            }
            Some((prev_line, _, loose_acc, tight_acc, _, _, _)) => {
                let prev_quad = oriented_line_quad(lines.get(prev_line), loose_acc);
                out.push((prev_quad, tight_acc));
                current = Some((c.line, c.op_id, qb, c.tight_box, p_min, p_max, false));
            }
            None => {
                current = Some((c.line, c.op_id, qb, c.tight_box, p_min, p_max, false));
            }
        }
    }

    if let Some((line_idx, _, loose_acc, tight_acc, _, _, _)) = current {
        let quad = oriented_line_quad(lines.get(line_idx), loose_acc);
        out.push((quad, tight_acc));
    }
    out
}

fn oriented_line_quad(line: Option<&TextLine>, bounds: Rect) -> Quad {
    let _ = line;
    Quad::from_rect(bounds)
}

fn normalize_needle(query: &str, match_case: bool) -> Vec<char> {
    let mut out = Vec::with_capacity(query.len());
    for ch in query.chars() {
        if ch.is_whitespace() {
            if out.last() != Some(&' ') {
                out.push(' ');
            }
        } else if match_case {
            out.push(ch);
        } else {
            out.extend(ch.to_lowercase());
        }
    }
    out
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn is_word_boundary_before(chars: &[PageChar], start: usize) -> bool {
    if start == 0 || !is_word_char(chars[start].ch) {
        return true;
    }
    !is_word_char(chars[start - 1].ch)
}

fn is_word_boundary_after(chars: &[PageChar], end: usize) -> bool {
    if end == 0 || end >= chars.len() || !is_word_char(chars[end - 1].ch) {
        return true;
    }
    !is_word_char(chars[end].ch)
}
