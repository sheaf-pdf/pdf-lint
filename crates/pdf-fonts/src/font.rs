//! A file's font, as read: the codes a string is in it, the CID and text each code
//! is, how far each advances and how high its glyphs reach, read as PDFium reads
//! them, so a glyph's box is where PDFium draws it. What's known of neither its
//! dictionary nor Adobe's metrics is guessed, and the font says what it guessed
//! ([`FontApprox`]). A predefined CMap is Adobe's, as hayro-cmap bundles it with the
//! `predefined-cmaps` feature, split as PDFium splits it.
//!
//! Every metric is in glyph units: thousandths of text space at a font size of 1,
//! as `/Widths` gives them; a Type 3 font's are its glyph space through its
//! `/FontMatrix`.
//!
//! Under [`Rules::Pdfium`](pdf_objects::Rules::Pdfium), as a viewer and a
//! render read a font, each value of a dictionary is read by what PDFium's accessor
//! for it does, as of chromium/8152, however far that is from ISO 32000-2. A whole
//! number is `true` as 1, what's no number 0, a real cut from its 32-bit float, and
//! past 32 bits 0, and it's held as PDFium holds it: a simple font's widths in 16
//! bits, a CID font's in 32 and its `/DW` and vertical metrics in 16. A reference is
//! followed once, for a number, an array or a stream, and one to a reference is then
//! none; a dictionary has a reference more, and a stream's will do. So what no real
//! writer writes reads as what PDFium lays out, and the font's reading doesn't part
//! from it for what's hostile. Under [`Rules::Iso`](pdf_objects::Rules::Iso), as a
//! checker reads one ([`Font::read`]), each value is read through its chain of
//! references (7.3.10), as far as [`HOPS`](pdf_objects::limits::HOPS), and as the
//! type ISO 32000-2 gives it.
//!
//! Text is where it parts on purpose, where PDFium's is the worse: a name of joined
//! parts is the Adobe Glyph List's text, a Dingbats name is text only in a ZapfDingbats
//! font, WinAnsiEncoding's 0xA0 and 0xAD are Windows-1252's, a Type 3 font's names are
//! read for text as a simple font's are, and a CID's text is Adobe's UCS2 CMap's.
//!
//! The program a font embeds, with the `programs` feature, is read for what only it
//! says, as PDFium's FreeType reads it: each glyph's outline box, its heights where its
//! descriptor lacks them, and the text of the codes PDFium's encoding leaves to it. A
//! program FreeType wouldn't load reads as PDFium reads it, as no program at all, and
//! so does a Type 1 or CFF program whose reading would cost past what's left of the
//! work of the budget it's read within, refused as it's read.
//!
//! Every array is read within its own length: a `/W` range of 2³¹ CIDs is one range,
//! as it's written, not 2³¹ widths. What a font's streams decompress to (its
//! `/ToUnicode`, its CMap's chain, its CharProcs, its program and `/CIDToGIDMap`) is
//! charged to the memory of the budget it's read within, a page's in an interpreter,
//! so a page's fonts are bounded with its content ([`Font::read`],
//! [`FontScope::font`](crate::FontScope::font)), as is what drawing a program's glyphs
//! costs.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::iter::FusedIterator;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::object::Value;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, access};

use crate::cmap::{CMap, CidMap, Ranges, Scheme, number, two_bytes};
use crate::limits::Caps;
use crate::phases::phase;
use crate::predefined::{self, Collection, Split};
use crate::program::{CidGlyphs, Face, FallbackMap, OutlineCache, SimpleGlyphs};
use crate::reader::Reader;
use crate::type1::Refusal;
use crate::{Encoding, Error, Fault, Std14, glyph_text};

/// One contour segment of a glyph outline in glyph units (`1/1000` of text
/// space at font size `1.0`).
///
/// Exhaustive on purpose: an outline is moves, lines, quadratic and cubic curves
/// and closes, which is all TrueType's, CFF's and Type 1's outlines are made of, so a
/// caller that draws one matches every verb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OutlineVerb {
    /// Begins a new contour at `(x, y)`.
    MoveTo(f32, f32),
    /// Straight line from the active point to `(x, y)`.
    LineTo(f32, f32),
    /// Quadratic Bézier curve through `(cx, cy)` to `(x, y)`.
    QuadTo(f32, f32, f32, f32),
    /// Cubic Bézier curve through `(cx0, cy0)` and `(cx1, cy1)` to `(x, y)`.
    CurveTo(f32, f32, f32, f32, f32, f32),
    /// Closes the active contour.
    Close,
}

/// Outcome of extracting a glyph contour via [`Font::outline_status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OutlineOutcome {
    /// Contour extracted from the embedded font program (may append zero verbs
    /// for whitespace or blank `.notdef` glyphs).
    Drawn,
    /// Embedded font program is present, but `code` has no glyph in the program
    /// or its glyph data is missing/malformed.
    NoGlyph,
    /// No readable font program is embedded on this font (`FontProgram::None`,
    /// `Malformed`, or `Capped`), or the `programs` feature is disabled.
    NoProgram,
    /// Embedded font program is present, but evaluating `code`'s glyph exceeded
    /// composite/point or charstring fuel limits.
    BudgetExceeded,
}

/// Glyph stream and coloring mode for a Type 3 font character code
/// (ISO 32000-2, §9.6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Type3Glyph {
    /// Indirect stream [`ObjectId`] of the `/CharProcs` entry.
    pub stream: ObjectId,
    /// `true` when the stream sets `d1` (uncolored stencil painted in the
    /// caller's fill color) rather than `d0` (`false`, colored glyph).
    pub uncolored: bool,
}

/// Style classification extracted from `/Flags` and `/BaseFont` without
/// retaining raw font-name bytes, used for unembedded font fallback selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FontStyle {
    /// `/Flags` bit 1 (`FixedPitch`) or fixed-pitch Standard 14 font.
    pub fixed_pitch: bool,
    /// `/Flags` bit 2 (`Serif`) or serif Standard 14 font.
    pub serif: bool,
    /// `/Flags` bit 3 (`Symbolic`).
    pub symbolic: bool,
    /// `/Flags` bit 7 (`Italic`) or italic/oblique `/BaseFont` name.
    pub italic: bool,
    /// `/Flags` bit 19 (`ForceBold`), `/FontWeight >= 600`, or bold `/BaseFont`.
    pub bold: bool,
}

/// Standalone font program (TrueType, OpenType/CFF, CFF, or Type 1) opened
/// for rendering unembedded fallback glyphs, its glyphs drawn within the crate's
/// constants ([`FONT_FUEL`](crate::FONT_FUEL), [`GLYPH_FUEL`](crate::GLYPH_FUEL),
/// [`COMPOSITE_GLYPHS`](crate::COMPOSITE_GLYPHS),
/// [`COMPOSITE_DEPTH`](crate::COMPOSITE_DEPTH)).
pub struct FallbackProgram {
    face: Face,
    charmap: FallbackMap,
}

impl fmt::Debug for FallbackProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FallbackProgram")
            .field("upem", &self.face.upem())
            .finish()
    }
}

impl FallbackProgram {
    /// Opens `bytes` as a TrueType, OpenType/CFF, CFF, or Type 1 font program,
    /// what scanning a Type 1 program reads charged to `budget`'s work, a unit each
    /// [`WORK_BYTES`](pdf_objects::limits::WORK_BYTES) bytes, and what reading a CFF
    /// program's charset and encoding does to its work and what it keeps to its memory.
    /// Returns `None` if `programs` is disabled, `bytes` is malformed, or it's a Type 1
    /// or CFF program whose reading costs past what's left of `budget`'s work or memory.
    #[must_use]
    pub fn open(bytes: Vec<u8>, budget: &mut Budget) -> Option<FallbackProgram> {
        let face = Face::open(bytes, b"", &Caps::DEFAULT, budget).ok()?;
        let charmap = face.fallback_map();
        Some(FallbackProgram { face, charmap })
    }

    /// Opens a borrowed font-program byte slice, as [`FallbackProgram::open`] does.
    #[must_use]
    pub fn from_slice(bytes: &[u8], budget: &mut Budget) -> Option<FallbackProgram> {
        Self::open(bytes.to_vec(), budget)
    }

    /// Appends the contour of `ch` in glyph units (`1000.0` = 1 em) to `out`
    /// and returns its horizontal advance in glyph units, or `None` if `ch` has
    /// no glyph or no defined advance width in this program (leaving `out`
    /// unchanged).
    ///
    /// Note that passing `hint_ppem: Some(p)` (`p >= 4.0`) grid-fits TrueType
    /// (`glyf`) contours to the device pixel grid at `p.min(512.0)` ppem before
    /// scaling coordinates back to `1000.0`-unit glyph space, so hinted coordinates
    /// depend on the target device resolution (`Some(p)` with `p < 4.0` disables
    /// hinting; `None` leaves contours unhinted except for FreeType's tricky CJK
    /// TrueType families, which are hinted at `16.0` ppem).
    pub fn outline_char(
        &self,
        ch: char,
        hint_ppem: Option<f32>,
        out: &mut Vec<OutlineVerb>,
    ) -> Option<f32> {
        self.face.outline_char(&self.charmap, ch, hint_ppem, out)
    }
}

struct Type3Data {
    matrix: [f32; 6],
    resources_ref: Option<ObjectId>,
    direct_resources: Option<Box<Object>>,
    glyphs: Box<[Option<Type3Glyph>; 256]>,
}

/// A glyph or font bounding box, in glyph units unless it says otherwise:
/// thousandths of text space at a font size of 1. Normalized, `x0 <= x1` and
/// `y0 <= y1`, as this crate gives one and as [`GlyphBox::new`] makes one; one
/// written by its fields is as its maker wrote it. Exhaustive on purpose: a
/// box is its four sides, and a caller may write one.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlyphBox {
    /// Its left.
    pub x0: f32,
    /// Its bottom.
    pub y0: f32,
    /// Its right.
    pub x1: f32,
    /// Its top.
    pub y1: f32,
}

impl GlyphBox {
    /// The box with corners `(a, b)` and `(c, d)`, in either order.
    #[must_use]
    pub const fn new(a: f32, b: f32, c: f32, d: f32) -> GlyphBox {
        GlyphBox {
            x0: a.min(c),
            y0: b.min(d),
            x1: a.max(c),
            y1: b.max(d),
        }
    }
}

/// How far a font's glyphs reach above and below the baseline, and the box all
/// of them fit in, in glyph units: thousandths of text space at a font size
/// of 1. A Type 3 font whose matrix turns glyph space over may have its ascent
/// below its descent, as PDFium keeps them; a glyph's box spans the two either
/// way.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FontMetrics {
    /// Above the baseline.
    pub ascent: f32,
    /// Below the baseline: negative in any real font. What's written is kept as PDFium
    /// keeps it, so a `/Descent` of 10 or less isn't negated.
    pub descent: f32,
    /// The box all its glyphs fit in, where it has one.
    pub bbox: Option<GlyphBox>,
}

impl FontMetrics {
    /// Metrics of these heights and this box, for what gives a font's metrics of its own.
    #[must_use]
    pub const fn new(ascent: f32, descent: f32, bbox: Option<GlyphBox>) -> FontMetrics {
        FontMetrics {
            ascent,
            descent,
            bbox,
        }
    }
}

/// A map of glyph space to text space: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const IDENTITY: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    /// The smallest rectangle that holds the image of `r`: its four corners'
    /// images, bounded.
    fn bounds(self, r: GlyphBox) -> GlyphBox {
        let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)].map(|(x, y)| {
            (
                self.a * x + self.c * y + self.e,
                self.b * x + self.d * y + self.f,
            )
        });
        let low = |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::INFINITY, f32::min);
        let high =
            |f: fn(&(f32, f32)) -> f32| corners.iter().map(f).fold(f32::NEG_INFINITY, f32::max);
        GlyphBox {
            x0: low(|p| p.0),
            y0: low(|p| p.1),
            x1: high(|p| p.0),
            y1: high(|p| p.1),
        }
    }
}

/// What kind of font a font dictionary is: its `/Subtype`, and a Type 0 font's
/// descendant's. A subtype PDFium doesn't know reads as Type 1, as in PDFium.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FontKind {
    /// `/Type1`, or a subtype PDFium doesn't know.
    Type1,
    /// `/MMType1`.
    MMType1,
    /// `/TrueType`. One PDFium reads as GBK, by its name, has its codes by GBK-EUC-H
    /// and no `/Widths` read.
    TrueType,
    /// `/Type3`.
    Type3,
    /// `/Type0`, with its descendant's kind.
    Type0(Descendant),
}

/// A Type 0 font's CIDFont: its glyphs CFF's, or TrueType's. Any other subtype
/// reads as CIDFontType2, as in PDFium, and so does a Type 0 font with no CIDFont, which
/// PDFium doesn't load ([`Font::loaded`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Descendant {
    /// `/CIDFontType0`.
    CidFontType0,
    /// `/CIDFontType2`, or a subtype PDFium doesn't know.
    CidFontType2,
}

/// What of a font's metrics is guessed: each is exact where it's false.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FontApprox {
    /// Its codes' CIDs may not be PDFium's: a predefined CMap that the build hasn't,
    /// its codes split by its `/ToUnicode` codespace and their CIDs unknown; an
    /// `/Encoding` that's neither a name nor a stream, which PDFium doesn't load; or
    /// an embedded CMap that takes anything from one it uses, by `/UseCMap` or
    /// `usecmap`, which this reads and PDFium doesn't, or whose chain can't be read
    /// whole.
    pub codes: bool,
    /// Its widths: a simple font without `/Widths` that isn't one of the standard 14
    /// drawn without a program, whose program's widths aren't read, or a Type 0 font
    /// without a CIDFont.
    pub widths: bool,
    /// Its ascent and descent: PDFium takes them from the face it draws in, one it
    /// substitutes, which may be the system's, as no descriptor gives them with a
    /// `/FontBBox` and no program read gives them (a Type 3 font: no `/FontBBox`, or
    /// an `A` or `g` whose `d1` gives no box).
    pub heights: bool,
    /// Its glyphs' outlines, so a glyph's box may not hold its outline as PDFium's
    /// does: it embeds no program that was read, as for the standard 14, which
    /// PDFium draws in a face of its own or the system's; a program that can't be read
    /// ([`FontProgram::Malformed`]) or that's past a cap ([`FontProgram::Capped`]); or
    /// one that can, whose glyphs' boxes aren't known to be PDFium's. In a Type 3 font,
    /// one of whose glyphs' CharProc's `d1` gives no box, and that has no `/FontBBox`.
    pub boxes: bool,
}

impl FontApprox {
    /// Whether any of them is.
    #[must_use]
    pub const fn any(self) -> bool {
        self.codes || self.widths || self.heights || self.boxes
    }
}

/// What was read of a font's program ([`Font::program`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FontProgram {
    /// None: the font embeds none, it was read for its text alone
    /// ([`Fonts::for_text`](crate::Fonts::for_text)), or the build has no `programs`.
    #[default]
    None,
    /// Read: its glyphs' boxes, where it's known which glyph a code draws, and its
    /// heights where its descriptor lacks them, are the program's. Some of what FreeType
    /// refuses reads here, by parsers less strict, and there PDFium reads no program:
    /// a crafted one's boxes and base encoding part from PDFium's, and nothing says so.
    Read,
    /// One that can't be read: of no format known, or broken, or a stream that doesn't
    /// decode. Its boxes and heights are guessed, and it's read as without one, as PDFium
    /// reads a program FreeType doesn't load. So is a stream whose filters the reader
    /// doesn't decode ([`Why::Filter`](pdf_objects::Why::Filter)), which is the reader's
    /// and not the file's ([`Fault::ProgramMalformed`]).
    Malformed,
    /// A Type 1 or CFF program whose reading would cost past what's left of the work of
    /// the budget it's read within, refused as it's read: the budget's, which says
    /// nothing of the program. It's read as [`FontProgram::Malformed`] is, as without
    /// one.
    Capped,
}

/// How a code's glyph is placed when the font writes vertically (ISO 32000-2,
/// 9.7.4.3), in glyph units. Exhaustive on purpose: these three are what the clause
/// gives a glyph in vertical writing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VerticalMetrics {
    /// How far it advances down the line: negative in any real font. What's written is
    /// kept as PDFium keeps it.
    pub w1: f32,
    /// How far its vertical origin is along the line from its horizontal one.
    pub vx: f32,
    /// How far its vertical origin is up from its horizontal one.
    pub vy: f32,
}

/// The ascent and descent a font that says nothing of its heights is taken to have:
/// an em above the baseline and a quarter below, where most fonts' glyphs fit.
const GUESSED: FontMetrics = FontMetrics {
    ascent: 1000.0,
    descent: -250.0,
    bbox: None,
};

/// A file's font, as read. It owns all it holds, so it can be kept and shared
/// across threads. Its `Debug` says what it is and how much it holds, never what a
/// mapping's text or an encoding's names are, which are a file's.
pub struct Font {
    /// The object it's read from; None for one written in the resources as a
    /// dictionary.
    id: Option<ObjectId>,
    /// Whether PDFium loads it ([`Font::loaded`]).
    loaded: bool,
    kind: FontKind,
    coding: Coding,
    widths: Widths,
    /// Where it writes vertically: `/W2` by CID, and `/DW2`.
    vertical: Option<VerticalWidths>,
    metrics: FontMetrics,
    /// Its descriptor's ascent and descent as given, where PDFium takes them so
    /// ([`Font::descriptor_heights`]).
    descriptor_heights: Option<(f32, f32)>,
    /// A simple font's glyphs' outline boxes by code, where they're known: a Type 3
    /// font's, and a standard 14 font's drawn without a program.
    boxes: Option<Box<[Option<GlyphBox>; 256]>>,
    /// What was read of its program.
    program: FontProgram,
    /// The boxes its program gives its glyphs, as PDFium has them.
    outlines: Outlines,
    /// Matched Standard 14 font, if any.
    std14: Option<Std14>,
    /// Extracted style flags for unembedded font fallback selection.
    style: FontStyle,
    /// Raw `/BaseFont` name bytes (omitted from `Debug`).
    base_font: Option<Box<[u8]>>,
    /// CIDSystemInfo `/Ordering` bytes on composite/GBK fonts (omitted from `Debug`).
    cid_ordering: Option<Box<[u8]>>,
    /// Type 3 `/FontMatrix`, `/Resources`, and per-code `/CharProcs` streams.
    type3: Option<Box<Type3Data>>,
    /// The codes whose widths are guessed where its others' aren't
    /// ([`Font::width_guessed`]), a bit each.
    guessed: [u64; 4],
    /// The codes that draw no glyph for want of a name ([`Font::draws_none`]), a bit each.
    unnamed: [u64; 4],
    /// The most any of its metrics is from 0, in glyph units: widths, vertical
    /// advances and origins, ascent and descent; infinite where one isn't finite
    /// ([`Font::extent`]).
    extent: f32,
    /// What reading it charged to its budget's memory, in bytes: what its streams
    /// decompressed, its `/ToUnicode`, its CMap's chain, its CharProcs and its program,
    /// each once, and what drawing its glyphs cost as it was read.
    cost: usize,
    /// What reading it charged to its budget's work.
    work: u64,
    /// Whether its budget ran out before what it read was read whole
    /// ([`Reader::cut`]).
    cut: bool,
    decoder: Decoder,
    /// A Type 0 font's codes' text where its `/ToUnicode` has none.
    cid_text: Option<CidText>,
    /// What [`Font::space_code`] gives, once it's asked.
    space: OnceLock<Option<u32>>,
    approx: FontApprox,
}

/// The boxes a font's program gives its glyphs, as PDFium has them.
#[derive(Debug)]
enum Outlines {
    /// It has no program that was read.
    None,
    /// A simple font's, by code.
    Codes {
        boxes: Box<[Option<GlyphBox>; 256]>,
        glyphs: Option<Box<SimpleGlyphs>>,
    },
    /// A CIDFont's, drawn as they're asked for.
    Glyphs(Box<CidGlyphs>),
}

/// A simple font's base encoding, as PDFium names them (`FontEncoding`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Base {
    Builtin,
    Standard,
    WinAnsi,
    MacRoman,
    MacExpert,
    PdfDoc,
    AdobeSymbol,
    ZapfDingbats,
    MsSymbol,
}

impl Base {
    /// The table of it there is here.
    #[cfg_attr(not(feature = "programs"), allow(dead_code))]
    pub(crate) fn table(self) -> Option<Encoding> {
        match self {
            Base::Standard => Some(Encoding::Standard),
            Base::WinAnsi => Some(Encoding::WinAnsi),
            Base::MacRoman => Some(Encoding::MacRoman),
            Base::AdobeSymbol => Some(Encoding::Symbol),
            Base::ZapfDingbats => Some(Encoding::ZapfDingbats),
            Base::Builtin | Base::MacExpert | Base::PdfDoc | Base::MsSymbol => None,
        }
    }
}

/// What of a simple font's reading says how PDFium maps its codes to its program's
/// glyphs (`CPDF_SimpleFont::LoadCommon`).
#[cfg_attr(not(feature = "programs"), allow(dead_code))]
pub(crate) struct Simple<'a> {
    /// Whether PDFium reads it as a TrueType font (`CPDF_TrueTypeFont`), else as a
    /// Type 1 one.
    pub(crate) truetype: bool,
    /// Its `/Flags`, as PDFium has them.
    pub(crate) flags: i32,
    /// Its base encoding, as PDFium has it.
    pub(crate) base: Base,
    /// The names its `/Differences` give, where it has one.
    pub(crate) differences: Option<&'a [Option<&'a [u8]>; 256]>,
    /// Its `/FirstChar`.
    pub(crate) first_char: i32,
    /// Whether it has a `/ToUnicode`, and the first character that maps a code to.
    pub(crate) has_to_unicode: bool,
    pub(crate) to_unicode: &'a dyn Fn(u32) -> Option<char>,
}

/// What a code's text is by a program, where it's that and not its name's: its text, or
/// none.
pub(crate) type OwnText = Vec<Option<Option<String>>>;

/// What PDFium has of a simple font once it's mapped its codes to its program's glyphs.
pub(crate) struct SimpleMap {
    /// Each code's box, where that can be said.
    pub(crate) boxes: Box<[Option<GlyphBox>; 256]>,
    /// Mapped glyph ID per code in the embedded program, when known.
    pub(crate) gids: Box<[Option<u16>; 256]>,
    /// What drawing them cost.
    pub(crate) cost: usize,
    /// The lower case of a font of capitals that takes its capital's glyph, having
    /// none, and so its width.
    pub(crate) capitals: Box<[bool; 256]>,
    /// The codes' text that's the program's.
    pub(crate) text: OwnText,
}

impl SimpleMap {
    /// Nothing of any code.
    pub(crate) fn none() -> SimpleMap {
        SimpleMap {
            boxes: Box::new([None; 256]),
            gids: Box::new([None; 256]),
            cost: 0,
            capitals: Box::new([false; 256]),
            text: vec![None; 256],
        }
    }
}

/// How a font's strings are its codes, and its codes CIDs.
#[derive(Debug)]
enum Coding {
    /// A byte each: a simple font.
    One,
    /// Two bytes each, each its CID: Identity-H or Identity-V.
    Identity,
    /// By an embedded CMap's codespace, to its CIDs.
    Embedded(CidMap),
    /// By a predefined CMap's scheme, as PDFium reads it, to the CIDs of Adobe's CMap
    /// of its name.
    Predefined {
        map: &'static predefined::CMap,
        scheme: predefined::Scheme,
    },
    /// As the decoder splits them, CIDs unknown.
    Unknown,
}

impl Coding {
    /// The fewest and the most bytes a code takes of a string, `decoder` its font's,
    /// but the last, which may be shorter: each a byte at least, four at most. Inlined
    /// with [`Codes::size_hint`], whose body it is.
    #[inline]
    fn bytes(&self, decoder: &Decoder) -> (usize, usize) {
        match self {
            Coding::One => (1, 1),
            Coding::Identity => (2, 2),
            Coding::Embedded(map) => match map.scheme {
                Scheme::OneByte => (1, 1),
                Scheme::TwoBytes => (2, 2),
                Scheme::Mixed => (1, 4),
            },
            Coding::Predefined { scheme, .. } => match scheme.split {
                Split::TwoBytes => (2, 2),
                Split::Lead(_) => (1, 2),
            },
            Coding::Unknown if decoder.ranged => (1, 4),
            Coding::Unknown => (decoder.width, decoder.width),
        }
    }
}

/// A Type 0 font's codes' text where its `/ToUnicode` has none, as PDFium reads it
/// (`CPDF_CIDFont::GetUnicodeFromCharCode`): a UCS2 or UTF16 CMap's codes are their
/// own; Identity's and another predefined CMap's CIDs, of a collection of Adobe's,
/// are what that collection's UCS2 CMap maps them to, the collection the predefined
/// CMap's or, for Identity, what its CIDFont's `/CIDSystemInfo` orders; an embedded
/// CMap's have none, as PDFium's on Linux haven't.
#[derive(Debug, Clone, Copy)]
enum CidText {
    Code,
    Cid(&'static predefined::CMap),
}

#[derive(Debug)]
enum Widths {
    /// A simple font's, by code.
    Simple(Box<[f32; 256]>),
    /// A CID font's `/W`, by CID, and `/DW` for the CIDs it doesn't give.
    Cid { w: Ranges<[f32; 1]>, dw: f32 },
    /// A TrueType font PDFium reads as GBK.
    Gbk,
}

#[derive(Debug)]
struct VerticalWidths {
    /// Each range's `w1`, `vx` and `vy`.
    w2: Ranges<[f32; 3]>,
    /// `/DW2`: the vertical origin's height and the advance, for the CIDs `/W2`
    /// doesn't give.
    vy: f32,
    w1: f32,
}

impl Font {
    /// The font `font`, a font dictionary, reads as by `rules`, spending `budget`:
    /// what its streams decompress to, what drawing its program's glyphs costs as
    /// it's read, and what a CFF program's keys keep, of its memory; what scanning a
    /// Type 1 program reads, what reading a CFF program's keys does, and what lexing
    /// its CMaps and CharProcs spends, of its work. What it
    /// can't read it guesses, and says so, and where it isn't as ISO 32000-2 says
    /// it's told to `sink`, what's read being the same whatever the sink.
    ///
    /// `rules` are how each entry of the font and of what it holds is read: under
    /// [`Rules::Pdfium`], as the getter PDFium reads it with reads it, as of
    /// chromium/8152, a reference to a reference followed only where that getter
    /// follows one ([`Fault::Chained`]), and what's no number read as PDFium reads it;
    /// under [`Rules::Iso`], each value through its chain of references (ISO 32000-2,
    /// 7.3.10), as far as [`HOPS`](pdf_objects::limits::HOPS), a loop told
    /// ([`Fault::ReferenceLoop`]) and read as none, and each value of the type ISO
    /// 32000-2 gives it, a number held as PDFium holds it. What the font is made of,
    /// once read, is PDFium's either way.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where its streams decompress past what's left of `budget`'s
    /// memory, drawing its glyphs costs past it, or a CFF program's keys keep past it.
    /// [`Error::Unreadable`] where an object or a stream it reads doesn't read for a
    /// reason that's the caller's, the first that didn't: any [`Why`](pdf_objects::Why)
    /// but `Damaged`, which reads as none, and a stream's data through a filter the
    /// reader doesn't take, `Filter`, which does too; so an object in an object stream
    /// through one ([`Why::Filter`](pdf_objects::Why::Filter)), past a cap of what
    /// gives it, its reading's bounds ([`Why::Bounds`](pdf_objects::Why::Bounds)) or a
    /// constant ([`Why::Capped`](pdf_objects::Why::Capped)), a stream past `budget`'s
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes)
    /// ([`Why::Limit`](pdf_objects::Why::Limit)), in a locked file
    /// ([`Why::Locked`](pdf_objects::Why::Locked)), from a source that failed
    /// ([`Why::Source`](pdf_objects::Why::Source)), or a stream whose data its reader
    /// doesn't hold ([`Why::Detached`](pdf_objects::Why::Detached)), and under
    /// [`Rules::Iso`] a chain of references longer than
    /// [`HOPS`](pdf_objects::limits::HOPS) ([`Why::Capped`](pdf_objects::Why::Capped)).
    /// Nothing is told to `sink` after it. Either way `budget` is as it was.
    pub fn read<'o, O, S>(
        objects: O,
        font: &'o Dict,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Font, Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        Font::read_as(objects, font, rules, &Caps::DEFAULT, budget, sink, true)
    }

    /// [`Font::read`], no program read: what fonts made for text read
    /// ([`Fonts::for_text`](crate::Fonts::for_text)), for who wants its faults too. It's
    /// the same whatever `programs` says, which another crate's turning it on can change,
    /// so what wants no program asks here. What's left to a program is as in a build
    /// without the feature: a glyph's box from one is none, its heights guessed, and that
    /// text guessed by the font's name. `predefined-cmaps` still changes how a predefined
    /// CMap reads, as in [`Font::read`].
    ///
    /// # Errors
    ///
    /// As [`Font::read`]'s: [`Error::Budget`] past `budget`'s memory,
    /// [`Error::Unreadable`] for what doesn't read for a reason that's the caller's,
    /// `budget` as it was.
    pub fn read_for_text<'o, O, S>(
        objects: O,
        font: &'o Dict,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Font, Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        Font::read_as(objects, font, rules, &Caps::DEFAULT, budget, sink, false)
    }

    /// [`Font::read`] under `caps`, its program read where `programs` says.
    pub(crate) fn read_as<'o, O, S>(
        objects: O,
        font: &'o Dict,
        rules: Rules,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
        programs: bool,
    ) -> Result<Font, Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        Font::read_full(
            objects, font, None, rules, caps, budget, sink, programs, programs,
        )
    }

    /// [`Font::read`] of the font `font_id` is, by `rules`, under `caps`: what it
    /// spends of `budget` spent where it reads, and none of it where it doesn't.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read_full<'o, O, S>(
        objects: O,
        font: &'o Dict,
        font_id: Option<ObjectId>,
        rules: Rules,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
        programs: bool,
        keep_simple_face: bool,
    ) -> Result<Font, Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        phase!(DEBUG, "read", programs = programs);
        let reader = Reader::new(objects, rules, caps, sink);
        let mut left = budget.clone();
        let read = read_kind(
            &reader,
            font,
            font_id,
            &mut left,
            programs,
            keep_simple_face,
        );
        if let Some(unreadable) = reader.failure() {
            return Err(unreadable.into());
        }
        let mut read = read?;
        read.id = font_id;
        read.cost = left.memory_used() - budget.memory_used();
        read.work = left.work_used() - budget.work_used();
        read.cut = reader.cut();
        read.extent = read.extent_of_metrics();
        *budget = left;
        Ok(read)
    }

    /// The object it's read from, where it's one ([`Fonts::get`](crate::Fonts::get)).
    #[must_use]
    pub const fn id(&self) -> Option<ObjectId> {
        self.id
    }

    /// Whether PDFium loads it. It doesn't load a Type 0 font without one CIDFont
    /// ([`Fault::DescendantFonts`]) or without an `/Encoding` of a name or a stream
    /// ([`Fault::CMap`]), and draws nothing in it, keeping the font before it where there
    /// was one. It's read here as far as it reads all the same, and this is how who has
    /// it from [`Fonts`](crate::Fonts), which tells no fault, knows.
    #[must_use]
    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    /// What kind of font it is.
    #[must_use]
    pub const fn kind(&self) -> FontKind {
        self.kind
    }

    /// Whether it writes vertically: a Type 0 font whose CMap does.
    #[must_use]
    pub const fn is_vertical(&self) -> bool {
        self.vertical.is_some()
    }

    /// What of its metrics is guessed.
    #[must_use]
    pub const fn approx(&self) -> FontApprox {
        self.approx
    }

    /// What was read of the program it embeds.
    #[must_use]
    pub const fn program(&self) -> FontProgram {
        self.program
    }

    /// What reading it charged to the memory of the budget it was read within, in
    /// bytes, what its streams decompressed among it: for who keeps a font and charges
    /// it again at each use, as [`Fonts::get`](crate::Fonts::get) does.
    #[must_use]
    pub const fn cost(&self) -> usize {
        self.cost
    }

    /// What reading it charged to the work of the budget it was read within, which
    /// [`Fonts::get`](crate::Fonts::get) charges again at each use.
    pub(crate) const fn work(&self) -> u64 {
        self.work
    }

    /// Whether the budget it was read within ran out before what it read was read
    /// whole, so it's what that budget allowed and not the font's own: kept by no
    /// [`Fonts`](crate::Fonts).
    pub(crate) const fn cut(&self) -> bool {
        self.cut
    }

    /// The codes `s`, a string shown in it, is, in order, each with where it is in
    /// `s`, as PDFium splits them (`CPDF_CMap::GetNextChar`):
    /// - a simple font's are a byte each;
    /// - Identity-H's and Identity-V's two;
    /// - an embedded CMap's as its codespace says;
    /// - a predefined CMap's two bytes each, or a byte but where it leads two, as
    ///   PDFium's scheme for it says;
    /// - one the build hasn't as its `/ToUnicode`'s codespace says, as text is read,
    ///   else two bytes; a code that would run past the end is what's left.
    ///
    /// A code of two bytes that runs past the end has a 0 for the byte it hasn't, as
    /// PDFium reads it, and is where its one byte is.
    pub const fn codes<'a>(&'a self, s: &'a [u8]) -> Codes<'a> {
        Codes {
            font: self,
            s,
            at: 0,
        }
    }

    /// The code `rest`, what's left of a string, starts with, and how many bytes it
    /// takes of it: one at least, and four at most ([`Coding::bytes`]). Inlined with
    /// [`Codes::next`], whose body it is.
    #[inline]
    fn split(&self, rest: &[u8]) -> (usize, u32) {
        match &self.coding {
            Coding::One => (1, u32::from(rest[0])),
            Coding::Identity => two_bytes(rest),
            Coding::Embedded(map) => map.next(rest),
            Coding::Predefined { scheme, .. } if scheme.split.leads(rest[0]) => two_bytes(rest),
            Coding::Predefined { .. } => (1, u32::from(rest[0])),
            Coding::Unknown => {
                let len = self.decoder.code_len(rest).clamp(1, rest.len());
                (len, number(&rest[..len]))
            }
        }
    }

    /// Whether `Tw` is added after `code`, `len` bytes of its string, as PDFium adds
    /// it: a code 32 in a simple font, or in a Type 0 font whose CMap sizes it a byte
    /// (`CPDF_CMap::GetCharSize`), by its value where its codes are mixed, and by
    /// `len` where its CMap isn't known.
    #[must_use]
    pub fn word_spaced(&self, code: u32, len: usize) -> bool {
        code == 32
            && match &self.coding {
                Coding::One => true,
                Coding::Identity => false,
                Coding::Embedded(map) => map.scheme != Scheme::TwoBytes,
                Coding::Predefined { scheme, .. } => scheme.split != Split::TwoBytes,
                Coding::Unknown => len == 1,
            }
    }

    /// The CID `code` selects in a Type 0 font, in 16 bits, as PDFium holds one: itself
    /// in Identity, or what the CMap maps it to, 0 where it maps it to none: an embedded
    /// one, over a predefined one it uses; a predefined one by the code's length as
    /// PDFium sizes it (`CPDF_CMap::GetCharSize`), two bytes in one of two bytes each,
    /// else by its value. None for a simple font, or where the CMap is unknown.
    #[must_use]
    pub fn cid(&self, code: u32) -> Option<u32> {
        match &self.coding {
            Coding::Identity => Some(code),
            Coding::Embedded(map) => Some(match map.range_of(code) {
                Some((lo, cid)) => cid.wrapping_add(code - lo) & 0xffff,
                None => map.base_cid(code).unwrap_or(0),
            }),
            // Below the space, what Adobe's CMaps call `.notdef`, which PDFium's own
            // tables don't hold, so its CID is 0.
            Coding::Predefined { .. } if code < 0x20 => Some(0),
            Coding::Predefined { map, scheme } => {
                let len = match scheme.split {
                    Split::Lead(_) if code < 0x100 => 1,
                    _ => 2,
                };
                Some(map.lookup_cid_code(code, len).unwrap_or(0))
            }
            Coding::One | Coding::Unknown => None,
        }
    }

    /// How far `code` advances in horizontal writing, before character and word
    /// spacing: its `/Widths` entry, as the 16 bits PDFium holds it in, 0xFFFF being
    /// none, or its CID's `/W` or `/DW`.
    #[must_use]
    pub fn width(&self, code: u32) -> f32 {
        match &self.widths {
            Widths::Simple(widths) => widths.get(code as usize).copied().unwrap_or(0.0),
            Widths::Cid { w, dw } => match self.cid(code).and_then(|c| w.get(c)) {
                Some([width]) => width,
                None => *dw,
            },
            // PDFium's fixed widths for a font it reads as GBK (`ansi_widths_fixed_`).
            Widths::Gbk if code < 0x80 => match (32..127).contains(&code) {
                true => 500.0,
                false => 0.0,
            },
            Widths::Gbk => 1000.0,
        }
    }

    /// Whether `code`'s width is guessed where its font's others aren't
    /// ([`FontApprox::widths`]): in a standard 14 font drawn without a program or
    /// `/Widths`, a code whose glyph Adobe's metrics haven't, which PDFium draws as
    /// the face it draws in has it, or as the space where that hasn't either; give a
    /// width for and no box (the Euro, which Adobe's fonts haven't); or give a width
    /// PDFium's own face doesn't ([`Std14::drawn_otherwise`]): the face PDFium draws
    /// in, its own or the system's, says how wide. No box is known for it
    /// ([`Font::glyph_box`]).
    #[must_use]
    pub const fn width_guessed(&self, code: u32) -> bool {
        code < 256 && self.guessed[code as usize / 64] >> (code % 64) & 1 == 1
    }

    /// Whether `code` draws no glyph, by its encoding alone: in a Type 1 or TrueType font
    /// that embeds no program, or one that doesn't read ([`FontProgram::Malformed`]), a
    /// code neither its `/Differences` nor its base encoding names, as none below 32 is in
    /// the encodings PDF defines. PDFium (chromium/8152) gives it the space's box, which
    /// is empty. False for any other font, whose glyphs
    /// its program, CMap or CharProcs say.
    #[must_use]
    pub const fn draws_none(&self, code: u32) -> bool {
        code < 256 && self.unnamed[code as usize / 64] >> (code % 64) & 1 == 1
    }

    /// Whether a code of `s`, a string shown in it, has its width guessed
    /// ([`Font::width_guessed`]): in a simple font, a byte of it.
    #[must_use]
    pub fn width_guessed_in(&self, s: &[u8]) -> bool {
        match self.coding {
            _ if self.guessed == [0; 4] => false,
            Coding::One => s.iter().any(|&b| self.width_guessed(u32::from(b))),
            _ => self.codes(s).any(|(_, code)| self.width_guessed(code)),
        }
    }

    /// A simple font's widths by code, where each of its codes is a byte: what
    /// [`Font::width`] gives each, for who reads many.
    #[must_use]
    pub fn byte_widths(&self) -> Option<&[f32; 256]> {
        match (&self.coding, &self.widths, &self.vertical) {
            (Coding::One, Widths::Simple(widths), None) => Some(widths),
            _ => None,
        }
    }

    /// Where it writes vertically, how `code`'s glyph is placed, each number in 16 bits
    /// as PDFium holds it: its CID's `/W2`, else `/DW2`'s advance and height, centred on
    /// its width as PDFium centres it. None where it writes horizontally.
    #[must_use]
    pub fn vertical(&self, code: u32) -> Option<VerticalMetrics> {
        let vertical = self.vertical.as_ref()?;
        let given = self.cid(code).and_then(|c| vertical.w2.get(c));
        Some(match given {
            Some([w1, vx, vy]) => VerticalMetrics { w1, vx, vy },
            None => VerticalMetrics {
                w1: vertical.w1,
                vx: f32::from((self.width(code) / 2.0).trunc() as i32 as i16),
                vy: vertical.vy,
            },
        })
    }

    /// How far above and below the baseline its glyphs reach, and its box.
    #[must_use]
    pub const fn metrics(&self) -> FontMetrics {
        self.metrics
    }

    /// Its ascent and descent as its descriptor gives them, in glyph units, where
    /// PDFium takes them as given: a descriptor whose `/FontBBox` isn't all 0 and that
    /// gives either of them, its `Descent` over 10 read as below the baseline. They
    /// aren't held within the box, as [`Font::metrics`] holds them to bound a
    /// character: they're the font's own ascent and descent as PDFium reads them as of
    /// chromium/8152 (`CPDF_Font::GetTypeAscent` and `GetTypeDescent`), which it sets
    /// a form field's lines by. None where PDFium takes them from the face it draws in
    /// (a descriptor with no box, or neither height), and for a Type 3 font.
    #[must_use]
    pub const fn descriptor_heights(&self) -> Option<(f32, f32)> {
        self.descriptor_heights
    }

    /// The box `code`'s glyph's outline fits in, from its origin, where it's known: a
    /// Type 3 glyph's from its CharProc's `d1`, or else its font's `/FontBBox`, empty
    /// for a code with no CharProc, which draws nothing; a standard 14 glyph's from
    /// Adobe's AFM, but one whose width is guessed ([`Font::width_guessed`]). None
    /// where only a font program says.
    #[must_use]
    pub fn glyph_box(&self, code: u32) -> Option<GlyphBox> {
        *self.boxes.as_ref()?.get(code as usize)?
    }

    /// The box PDFium gives `code`'s glyph from the font's program
    /// (`CPDF_Font::GetCharBBox`), in glyph units, from its origin, as PDFium's text page
    /// takes it (`cpdf_textpage.cpp`'s `GetLooseBounds`): its outline's points' box, `-1`
    /// on every side for a simple font's code with no glyph, and all 0 for a CIDFont's; a
    /// CIDFont's top raised by a 64th of itself, as PDFium raises it. None where it
    /// embeds no program that was read, or which glyph the code draws or what its outline
    /// is can't be said.
    #[inline]
    #[must_use]
    pub fn char_box(&self, code: u32) -> Option<GlyphBox> {
        match &self.outlines {
            Outlines::None => None,
            Outlines::Codes { boxes, .. } => *boxes.get(code as usize)?,
            Outlines::Glyphs(glyphs) => glyphs.char_box(self.cid(code)?),
        }
    }

    /// Matched Standard 14 font, if any.
    #[must_use]
    pub const fn std14(&self) -> Option<Std14> {
        self.std14
    }

    /// Style classification extracted from `/Flags` and `/BaseFont` for
    /// fallback font selection.
    #[must_use]
    pub const fn style(&self) -> FontStyle {
        self.style
    }

    /// Raw `/BaseFont` bytes declared on this font (or its descendant CIDFont),
    /// if present.
    #[must_use]
    pub fn base_font(&self) -> Option<&[u8]> {
        self.base_font.as_deref()
    }

    /// `/CIDSystemInfo` `/Ordering` bytes (such as `b"Japan1"`, `b"GB1"`,
    /// `b"CNS1"`, `b"Korea1"`, or `b"Identity"`) on a composite or GBK font, if
    /// known.
    #[must_use]
    pub fn cid_ordering(&self) -> Option<&[u8]> {
        self.cid_ordering.as_deref()
    }

    /// Type 3 `/FontMatrix` (`[a, b, c, d, e, f]`) mapping glyph space to text
    /// space, or `None` when this font is not [`FontKind::Type3`].
    #[must_use]
    pub fn type3_matrix(&self) -> Option<[f32; 6]> {
        self.type3.as_ref().map(|t| t.matrix)
    }

    /// Direct Type 3 `/Resources` entry when this font was read from a standalone
    /// dictionary (`self.id().is_none()`), or `None` when indirect (use
    /// [`Self::type3_resources_in`] to borrow `/Resources` from indirect Type 3
    /// fonts without copying).
    #[must_use]
    pub fn type3_resources(&self) -> Option<&Object> {
        self.type3
            .as_ref()
            .and_then(|t| t.direct_resources.as_deref())
    }

    /// Resolves or borrows the Type 3 font's `/Resources` entry without copying
    /// direct dictionaries on indirect font objects: none where the font has none, or
    /// isn't a Type 3 font, and where the object it's in, or the font's own, is damaged
    /// ([`Why::Damaged`](pdf_objects::Why::Damaged)), as PDFium reads a font's
    /// resources that don't load as none.
    ///
    /// # Errors
    ///
    /// Where that object doesn't read for a reason that's the caller's, as the read
    /// triage has it ([`Unreadable::triage`]): resources that couldn't be read aren't
    /// read as none.
    pub fn type3_resources_in<'o, R: Resolve<'o>>(
        &'o self,
        objects: R,
    ) -> Result<Option<&'o Object>, Unreadable> {
        let Some(t3) = self.type3.as_ref() else {
            return Ok(None);
        };
        // By the read triage, the file's damage none, and told nowhere: the font's
        // reading told it.
        let read = |id: ObjectId| access::resolve_with(&objects, id, None, None, &mut ());
        if let Some(res_id) = t3.resources_ref {
            return read(res_id);
        }
        if let Some(font_id) = self.id {
            let font = read(font_id)?.and_then(Object::as_dict);
            return Ok(font.and_then(|font| font.get(b"Resources")));
        }
        Ok(t3.direct_resources.as_deref())
    }

    /// Type 3 `/CharProcs` stream and coloring mode (`d0` vs `d1`) for `code`.
    #[must_use]
    pub fn type3_glyph(&self, code: u32) -> Option<Type3Glyph> {
        *self.type3.as_ref()?.glyphs.get(code as usize)?
    }

    /// Appends the unhinted contour of `code`'s glyph in glyph units (`1000.0` =
    /// 1 em) to `out` (tricky CJK TrueType families still run their required
    /// `16.0` ppem assembly).
    pub fn outline_unhinted(&self, code: u32, out: &mut Vec<OutlineVerb>) -> OutlineOutcome {
        self.outline_status(code, None, out)
    }

    /// Appends the contour of `code`'s glyph to `out`, grid-fitting TrueType
    /// (`glyf`) outlines at `ppem` device pixels per em (`>= 4.0`, clamped to
    /// `512.0`) before scaling coordinates back into `1000.0`-unit glyph space.
    pub fn outline_hinted(
        &self,
        code: u32,
        ppem: f32,
        out: &mut Vec<OutlineVerb>,
    ) -> OutlineOutcome {
        self.outline_status(code, Some(ppem), out)
    }

    /// Appends the contour of `code`'s glyph in glyph units (`1000.0` = 1 em)
    /// to `out` when this font embeds a readable program.
    ///
    /// Note that passing `hint_ppem: Some(p)` (`p >= 4.0`) grid-fits TrueType
    /// (`glyf`) contours to the device pixel grid at `p.min(512.0)` ppem before
    /// scaling back to `1000.0`-unit glyph space, so coordinates depend on the
    /// target device resolution (`Some(p)` with `p < 4.0` disables hinting;
    /// `None` leaves contours unhinted except for FreeType's tricky CJK TrueType
    /// families, which are hinted at `16.0` ppem). Note that fonts cached in
    /// [`Fonts::default()`](crate::Fonts) drop embedded simple-font faces after
    /// computing bounding boxes; use [`Fonts::for_rendering()`](crate::Fonts::for_rendering)
    /// or [`Font::read`] when extracting contours from simple fonts.
    ///
    /// Returns `true` when `code` resolved to a valid glyph in the embedded
    /// program (including whitespace glyphs that emit zero contour verbs), and
    /// `false` when no program was read, `code` has no glyph, or evaluation
    /// exceeded resource bounds (leaving `out` unchanged).
    pub fn outline(&self, code: u32, hint_ppem: Option<f32>, out: &mut Vec<OutlineVerb>) -> bool {
        self.outline_status(code, hint_ppem, out) == OutlineOutcome::Drawn
    }

    /// Its glyphs' outlines kept in `cache` from here on, with those of the fonts that
    /// share it.
    pub(crate) fn keep_outlines_in(&mut self, cache: &Arc<OutlineCache>) {
        match &mut self.outlines {
            Outlines::Codes {
                glyphs: Some(glyphs),
                ..
            } => glyphs.keep_outlines_in(cache),
            Outlines::Glyphs(glyphs) => glyphs.keep_outlines_in(cache),
            Outlines::Codes { glyphs: None, .. } | Outlines::None => {}
        }
    }

    /// Appends the contour of `code`'s glyph in glyph units (`1000.0` = 1 em)
    /// to `out` and reports why no contour was produced when unsuccessful
    /// ([`OutlineOutcome`]), distinguishing fonts without a retained program
    /// ([`OutlineOutcome::NoProgram`]) from missing glyphs
    /// ([`OutlineOutcome::NoGlyph`]) and per-glyph resource caps
    /// ([`OutlineOutcome::BudgetExceeded`]).
    ///
    /// See [`Self::outline`], [`Self::outline_unhinted`], and [`Self::outline_hinted`]
    /// for `hint_ppem` grid-fitting semantics and [`Fonts::for_rendering`](crate::Fonts::for_rendering).
    pub fn outline_status(
        &self,
        code: u32,
        hint_ppem: Option<f32>,
        out: &mut Vec<OutlineVerb>,
    ) -> OutlineOutcome {
        match &self.outlines {
            Outlines::None => OutlineOutcome::NoProgram,
            Outlines::Codes {
                glyphs: Some(glyphs),
                ..
            } => glyphs.outline_status(code, hint_ppem, out),
            Outlines::Codes { glyphs: None, .. } => OutlineOutcome::NoProgram,
            Outlines::Glyphs(glyphs) => match self.cid(code) {
                Some(cid) => glyphs.outline_status(cid, hint_ppem, out),
                None => OutlineOutcome::NoGlyph,
            },
        }
    }

    /// Each glyph `s` shows drawn, where it's a CIDFont whose program's outlines are read
    /// as they're asked for ([`Font::char_box`]); and what drawing each cost, and what the
    /// font keeps of it so as not to draw it again, charged to `budget` where `first`,
    /// given the glyph, says it's its first charge, so what shows them pays for the
    /// glyphs it shows whichever drew them first. The glyph is one of
    /// the font's program, `u32::MAX` where a CID maps to none, so a caller that shares
    /// a font across pages, as [`Fonts`](crate::Fonts) does, keeps its record of what's
    /// charged by font and glyph.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where a glyph's cost is past what's left of `budget`'s memory,
    /// which keeps what the glyphs before it were charged. Nothing's read, so it's never
    /// [`Error::Unreadable`].
    pub fn charge_outlines(
        &self,
        s: &[u8],
        mut first: impl FnMut(u32) -> bool,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        let Outlines::Glyphs(glyphs) = &self.outlines else {
            return Ok(());
        };
        for (_, code) in self.codes(s) {
            let Some(cid) = self.cid(code) else {
                continue;
            };
            let (glyph, _, cost) = glyphs.drawn(cid);
            if first(glyph) {
                budget.charge_memory(cost.saturating_add(DRAWN))?;
            }
        }
        Ok(())
    }

    /// Whether its program's outlines were read, so [`Font::char_box`] says its codes'
    /// boxes, but where it can't say of one.
    #[must_use]
    pub const fn outlined(&self) -> bool {
        !matches!(self.outlines, Outlines::None)
    }

    /// The text `code` is: its `/ToUnicode` mapping, or a simple font's encoding's; in
    /// a Type 0 font, failing a mapping, the code's, or its CID's in its collection,
    /// as PDFium reads them. What a simple font's encoding leaves to its program is the
    /// program's, as PDFium reads it: where that wasn't read
    /// ([`Fonts::for_text`](crate::Fonts::for_text)), it's guessed by the font's name.
    #[must_use]
    pub fn code_text(&self, code: u32) -> Option<Cow<'_, str>> {
        (self.decoder.code_text(code)).or_else(|| self.cid_text(self.cid_text?, code))
    }

    /// Whether `code` is WinAnsiEncoding's second hyphen, 0xAD, by that encoding's names
    /// alone, no `/ToUnicode`, `/Differences` or program saying its text: its
    /// [`Font::code_text`] is the soft hyphen it means, and its glyph the hyphen (ISO
    /// 32000-2, D.2), which PDFium (chromium/8152) reads.
    #[must_use]
    pub fn draws_hyphen(&self, code: u32) -> bool {
        code == 0xAD && self.decoder.hyphen && self.decoder.mapped_text(code).is_none()
    }

    /// The text `s`, a string shown in it, is: each code's ([`Font::code_text`]), its
    /// codes split as text is read, by its `/ToUnicode`'s codespace ranges where a
    /// composite font has one and its encoding isn't Identity, or as they're drawn
    /// ([`Font::codes`]) where a Type 0 font's text is only its codes' or CIDs'. None
    /// where it doesn't say the text of one of them.
    ///
    /// CID 0, `.notdef`, which a code the CMap maps no CID takes, has none here, though
    /// PDFium reads Adobe's U+FFFD for it ([`Font::code_text`]): a string of such codes
    /// is told from another by its bytes, not taken for the same text.
    #[must_use]
    pub fn text(&self, s: &[u8]) -> Option<String> {
        let Some(cid_text) = self.cid_text else {
            return self.decoder.text(s, |_| None);
        };
        if self.decoder.to_unicode {
            return (self.decoder).text(s, |code| self.string_cid_text(cid_text, code));
        }
        let mut text = String::new();
        for (_, code) in self.codes(s) {
            text.push_str(&self.string_cid_text(cid_text, code)?);
        }
        Some(text)
    }

    /// The text `code` is in a string by `cid_text`: what [`Font::cid_text`] says, but
    /// none for CID 0.
    fn string_cid_text(&self, cid_text: CidText, code: u32) -> Option<String> {
        match cid_text {
            CidText::Code => Some(String::from(char::from_u32(code).filter(|&c| c != '\0')?)),
            CidText::Cid(to_unicode) => {
                let cid = self.cid(code).filter(|&cid| cid != 0)?;
                predefined::cid_text(to_unicode, cid).filter(|text| text != "\0")
            }
        }
    }

    /// The code PDFium takes for a space in it (`CharCodeFromUnicode`, as of
    /// chromium/8152), whose width it tells a gap between words by: the last code its
    /// `/ToUnicode` maps to U+0020 alone; failing one, or where that's code 0, a simple
    /// font's first code whose encoding is the space, None where none is, or a Type 0
    /// font's by its CMap, and 0 where that doesn't say. Found once, as it's first
    /// asked.
    #[must_use]
    pub fn space_code(&self) -> Option<u32> {
        *self.space.get_or_init(|| self.find_space())
    }

    fn find_space(&self) -> Option<u32> {
        let mapped = self.decoder.cmap.code_of(' ').filter(|&code| code != 0);
        if mapped.is_some() {
            return mapped;
        }
        if let Some(encoded) = &self.decoder.encoded {
            let at = encoded
                .iter()
                .position(|text| text.as_deref() == Some(" "))?;
            return u32::try_from(at).ok();
        }
        match (&self.coding, self.cid_text) {
            // Identity's codes are CIDs, looked for by their text.
            (Coding::Identity, Some(by @ CidText::Cid(_))) => {
                let space = |&cid: &u32| self.cid_text(by, cid).as_deref() == Some(" ");
                Some((0..=0xffff).find(space).unwrap_or(u32::from(b' ')))
            }
            (Coding::Predefined { .. }, _) => Some(u32::from(b' ')),
            _ => Some(0),
        }
    }

    /// The text `code` is by `cid_text`: the code, or its CID's mapping; none for the
    /// code or the character 0, as PDFium has none.
    fn cid_text(&self, cid_text: CidText, code: u32) -> Option<Cow<'_, str>> {
        let text = match cid_text {
            CidText::Code => String::from(char::from_u32(code)?),
            CidText::Cid(to_unicode) => predefined::cid_text(to_unicode, self.cid(code)?)?,
        };
        (text != "\0").then_some(Cow::Owned(text))
    }

    /// The most any of its metrics is from 0, in glyph units: its widths, vertical
    /// advances and origins, ascent and descent, and its glyphs' outline boxes (for a
    /// CIDFont's, drawn as they're asked for, the most an `int` holds); infinite where
    /// one isn't finite. A glyph's outline box is that far from its origin at most, at a
    /// font size of 1000. What [`Font::glyph_box`] gives isn't counted: a Type 3 glyph's
    /// box, from its CharProc, may be further, and so may a standard 14 glyph's, from
    /// Adobe's metrics.
    #[must_use]
    pub const fn extent(&self) -> f32 {
        self.extent
    }

    fn extent_of_metrics(&self) -> f32 {
        let widths: Vec<f32> = match &self.widths {
            Widths::Simple(widths) => widths.to_vec(),
            Widths::Cid { w, dw } => w.values().map(|value| value[0]).chain([*dw]).collect(),
            Widths::Gbk => vec![1000.0],
        };
        let vertical = self.vertical.iter().flat_map(|v| {
            let w2 = v.w2.values().flat_map(|value| *value);
            w2.chain([v.vy, v.w1])
        });
        let heights = [self.metrics.ascent, self.metrics.descent];
        let outlines: Vec<f32> = match &self.outlines {
            Outlines::None => Vec::new(),
            Outlines::Codes { boxes, .. } => (boxes.iter().flatten())
                .flat_map(|r| [r.x0, r.y0, r.x1, r.y1])
                .collect(),
            Outlines::Glyphs(_) => vec![OUTLINE_REACH],
        };
        (widths
            .into_iter()
            .chain(vertical)
            .chain(heights)
            .chain(outlines))
        .fold(0.0, |most, v| match v.is_nan() {
            true => f32::INFINITY,
            false => most.max(v.abs()),
        })
    }
}

impl fmt::Debug for Font {
    /// What it is and how much it holds, by count: no mapping's text, encoding's
    /// names or glyph's box, which are a file's.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let widths = match &self.widths {
            Widths::Simple(widths) => widths.len(),
            Widths::Cid { w, .. } => w.len(),
            Widths::Gbk => 0,
        };
        let cmap_ranges = match &self.coding {
            Coding::Embedded(map) => map.ranges(),
            _ => 0,
        };
        f.debug_struct("Font")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("loaded", &self.loaded)
            .field("vertical", &self.is_vertical())
            .field("program", &self.program)
            .field("approx", &self.approx)
            .field("cost", &self.cost)
            .field("metrics", &self.metrics)
            .field("extent", &self.extent)
            .field("widths", &widths)
            .field("cmap_ranges", &cmap_ranges)
            .field("to_unicode_ranges", &self.decoder.cmap.ranges())
            .finish_non_exhaustive()
    }
}

/// The codes a string shown in a font is, in order, each with where it is in the
/// string: what [`Font::codes`] gives. A code takes a byte of it at least and four at
/// most, so it knows how many are left within those, and exactly where each takes as
/// many as the next, as a simple font's do. Its `Debug` says where it is and how much
/// is left, never the string, which is a file's.
#[must_use = "an iterator is lazy: it gives nothing until asked"]
#[derive(Clone)]
pub struct Codes<'a> {
    font: &'a Font,
    s: &'a [u8],
    /// Where the next code begins.
    at: usize,
}

// Its `next` is the walk, not an adapter over another iterator: it splits the string
// itself, so `fold`'s default, a loop over `next`, is the one pass there is, and none
// is written.
impl Iterator for Codes<'_> {
    type Item = (Range<usize>, u32);

    #[inline]
    fn next(&mut self) -> Option<(Range<usize>, u32)> {
        let rest = self.s.get(self.at..).filter(|r| !r.is_empty())?;
        let (len, code) = self.font.split(rest);
        let start = self.at;
        self.at += len;
        Some((start..self.at, code))
    }

    /// By the bytes left and how many a code takes: exact where each takes as many.
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.s.len().saturating_sub(self.at);
        let (fewest, most) = self.font.coding.bytes(&self.font.decoder);
        (left.div_ceil(most), Some(left.div_ceil(fewest)))
    }
}

impl FusedIterator for Codes<'_> {}

impl fmt::Debug for Codes<'_> {
    /// Where it is in the string and how much is left; not the string, which is a
    /// file's.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Codes")
            .field("at", &self.at)
            .field("left", &self.s.len().saturating_sub(self.at))
            .finish()
    }
}

/// What a CIDFont keeps of each glyph drawn, so as not to draw it again
/// ([`Font::charge_outlines`]): the glyph, its box and what drawing it cost.
pub(crate) const DRAWN: usize = size_of::<(u32, (Option<GlyphBox>, usize))>();

/// How far a CIDFont's glyph's outline box may be from its origin, in glyph units: an
/// `int`'s most, which PDFium's normalized boxes are held within.
const OUTLINE_REACH: f32 = 2_147_483_648.0;

/// `font` by its `/Subtype`, as PDFium's `CPDF_Font::Create` takes it, its
/// `/ToUnicode` read first.
#[allow(clippy::too_many_arguments)]
fn read_kind<'o, O, S>(
    reader: &Reader<'_, O, S>,
    font: &'o Dict,
    font_id: Option<ObjectId>,
    budget: &mut Budget,
    programs: bool,
    keep_simple_face: bool,
) -> Result<Font, Error>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let subtype = reader.name(font, b"Subtype");
    let subtype = subtype.as_deref();
    let gbk = subtype == Some(b"TrueType") && reads_as_gbk(reader, font);
    let by_cid = gbk || subtype == Some(b"Type0");
    let name = reader.name(font, b"BaseFont");
    // A simple font's program comes first, as PDFium loads it first: its encoding is by
    // whether it loaded and what format it is.
    let simple_font = !by_cid && subtype != Some(b"Type3");
    let descriptor = simple_font
        .then(|| reader.dict(font, b"FontDescriptor"))
        .flatten();
    let program = match simple_font {
        true => read_program(
            reader,
            descriptor,
            name.as_deref().unwrap_or_default(),
            budget,
            programs,
        )?,
        false => Embedded::default(),
    };
    let encoded =
        (!by_cid).then(|| Encoded::read(reader, font, subtype, name, descriptor, &program));
    let decoder = Decoder::read(reader, font, encoded.as_ref(), budget)?;
    let simple_as = |kind, decoder, encoded, budget: &mut Budget, program| {
        simple(
            reader,
            font,
            kind,
            decoder,
            encoded,
            budget,
            program,
            keep_simple_face,
        )
    };
    Ok(match (subtype, encoded) {
        (Some(b"Type0"), _) => type0(reader, font, decoder, budget, programs)?,
        (_, None) => gbk_font(reader, font, decoder),
        (Some(b"Type3"), Some(encoded)) => type3(reader, font, font_id, decoder, &encoded, budget)?,
        (Some(b"MMType1"), Some(encoded)) => {
            simple_as(FontKind::MMType1, decoder, &encoded, budget, program)?
        }
        (Some(b"TrueType"), Some(encoded)) => {
            simple_as(FontKind::TrueType, decoder, &encoded, budget, program)?
        }
        (_, Some(encoded)) => {
            if subtype != Some(b"Type1") {
                reader.tell(None, font.get(b"Subtype"), Fault::Subtype);
            }
            simple_as(FontKind::Type1, decoder, &encoded, budget, program)?
        }
    })
}

/// What a font's descriptor embeds, as far as it's read.
#[derive(Default)]
struct Embedded {
    /// One of its three keys is a stream.
    stream: bool,
    /// What was read of it.
    program: FontProgram,
    /// It, open.
    face: Option<Face>,
}

impl Embedded {
    /// Whether it reads as embedded, as PDFium's `font_file_` is there: the stream, but
    /// where it was read and FreeType wouldn't have loaded it, or it was refused past a
    /// cap, which reads as one FreeType wouldn't load.
    fn embedded(&self) -> bool {
        self.stream && !matches!(self.program, FontProgram::Malformed | FontProgram::Capped)
    }
}

/// The program `descriptor` embeds, as PDFium's `LoadFontDescriptor` looks: the first of
/// its three keys that's a stream ([`Reader::stream_of`]), which where `programs` says is read
/// within `budget`, charged to it, and opened ([`Face::open`]); `named` is the font's
/// `/BaseFont`. A stream that doesn't decode is one that doesn't open.
fn read_program<'o, O, S>(
    reader: &Reader<'_, O, S>,
    descriptor: Option<&'o Dict>,
    named: &[u8],
    budget: &mut Budget,
    programs: bool,
) -> Result<Embedded, Error>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let file = descriptor.and_then(|d| {
        [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
            .iter()
            .find_map(|key| {
                let (object, _) = reader.stream_of(d.get(key)?)?;
                Some(object)
            })
    });
    let Some(id) = file else {
        return Ok(Embedded::default());
    };
    if !programs || !cfg!(feature = "programs") {
        return Ok(Embedded {
            stream: true,
            ..Embedded::default()
        });
    }
    let data = reader.charged(id, budget)?.unwrap_or_default();
    phase!(DEBUG, "program", bytes = data.len());
    let face = Face::open(data, named, reader.caps, budget);
    let program = match &face {
        Ok(face) => {
            if face.departs() {
                reader.tell(Some(id), None, Fault::ProgramDeparture);
            }
            FontProgram::Read
        }
        Err(Refusal::Malformed) => {
            reader.tell(Some(id), None, Fault::ProgramMalformed);
            FontProgram::Malformed
        }
        Err(Refusal::Capped) => {
            reader.tell(Some(id), None, Fault::ProgramCapped);
            reader.cut_by_budget();
            FontProgram::Capped
        }
        // What it would keep is past the memory: the read fails, as a stream past it does.
        Err(Refusal::Budget(exhausted)) => return Err(Error::Budget(*exhausted)),
    };
    Ok(Embedded {
        stream: true,
        program,
        face: face.ok(),
    })
}

/// What a font's program says of its heights, as PDFium takes them
/// (`CPDF_Font::CheckFontMetrics`), in glyph units: its face's box's left, bottom, right
/// and top, ascender and descender, and the boxes PDFium gives the codes `A` and `g`
/// ([`Font::char_box`]), None where that can't be said.
struct ProgramHeights {
    sides: [f32; 4],
    ascent: f32,
    descent: f32,
    a: Option<GlyphBox>,
    g: Option<GlyphBox>,
}

impl ProgramHeights {
    /// `face`'s, the codes `A` and `g` boxed as `a` and `g`; None where its glyph space
    /// is scaled otherwise than is modelled here.
    fn of(face: &Face, a: Option<GlyphBox>, g: Option<GlyphBox>) -> Option<ProgramHeights> {
        let (sides, ascent, descent) = face.heights()?;
        Some(ProgramHeights {
            sides,
            ascent,
            descent,
            a,
            g,
        })
    }
}

/// The number of the object `dict`'s `key` refers to, for a fault's place.
fn referred(dict: &Dict, key: &[u8]) -> Option<ObjectId> {
    dict.get(key)?.as_reference()
}

/// A `/Flags` bit: a symbolic font (ISO 32000-2, 9.8.2).
const SYMBOLIC: i32 = 1 << 2;
/// A `/Flags` bit: a nonsymbolic font (ISO 32000-2, 9.8.2).
const NONSYMBOLIC: i32 = 1 << 5;
/// A `/Flags` bit: a font of capitals only (ISO 32000-2, 9.8.2).
const ALL_CAP: i32 = 1 << 16;

/// The standard 14 font `name` is, as what's read as Type 1 takes it
/// (`CFX_StandardFont::GetStandardFontIndex`), which, as a face is chosen and
/// [`Std14::named`] isn't, doesn't read past a subset's tag.
fn standard_named(name: &[u8]) -> Option<Std14> {
    Std14::named(name).filter(|_| name.get(6) != Some(&b'+'))
}

/// Extracts [`FontStyle`] classification from descriptor `/Flags`,
/// `/FontWeight`, `/BaseFont` name substrings (past any `ABCDEF+` subset tag),
/// and [`Std14`], without emitting faults for auxiliary entries.
fn classify_style<'o, O, S>(
    reader: &Reader<'_, O, S>,
    descriptor: Option<&'o Dict>,
    name: Option<&[u8]>,
    std14: Option<Std14>,
    flags: i32,
) -> FontStyle
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let has_ci = |haystack: &[u8], needle: &[u8]| {
        haystack
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
    };
    let name_bytes = name.unwrap_or_default();
    let bare = match name_bytes {
        [a, b, c, d, e, f, b'+', rest @ ..]
            if [a, b, c, d, e, f].into_iter().all(u8::is_ascii_uppercase) =>
        {
            rest
        }
        _ => name_bytes,
    };
    let has_mono = bare.windows(4).enumerate().any(|(i, w)| {
        w.eq_ignore_ascii_case(b"Mono")
            && !bare[i + 4..]
                .get(..4)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(b"type"))
    });
    let weight = descriptor.map_or(0, |d| reader.quiet_integer_for(d, b"FontWeight", 0));
    let std_fixed = std14.is_some_and(fixed_pitch);
    let std_serif = matches!(
        std14,
        Some(Std14::TimesRoman | Std14::TimesBold | Std14::TimesItalic | Std14::TimesBoldItalic)
    );
    let std_italic = matches!(
        std14,
        Some(
            Std14::HelveticaOblique
                | Std14::HelveticaBoldOblique
                | Std14::TimesItalic
                | Std14::TimesBoldItalic
                | Std14::CourierOblique
                | Std14::CourierBoldOblique
        )
    );
    let std_bold = matches!(
        std14,
        Some(
            Std14::HelveticaBold
                | Std14::HelveticaBoldOblique
                | Std14::TimesBold
                | Std14::TimesBoldItalic
                | Std14::CourierBold
                | Std14::CourierBoldOblique
        )
    );
    FontStyle {
        fixed_pitch: flags & 1 != 0 || std_fixed || has_mono || has_ci(bare, b"Courier"),
        serif: flags & 2 != 0
            || std_serif
            || (!has_ci(bare, b"Sans")
                && (has_ci(bare, b"Times") || has_ci(bare, b"Serif") || has_ci(bare, b"Mincho"))),
        symbolic: flags & SYMBOLIC != 0
            || matches!(std14, Some(Std14::Symbol | Std14::ZapfDingbats)),
        italic: flags & (1 << 6) != 0
            || std_italic
            || has_ci(bare, b"Italic")
            || has_ci(bare, b"Oblique"),
        bold: flags & (1 << 18) != 0
            || weight >= 600
            || std_bold
            || has_ci(bare, b"Bold")
            || has_ci(bare, b"Black")
            || has_ci(bare, b"Heavy"),
    }
}

/// Whether it's one of PDFium's fixed-pitch standard fonts.
fn fixed_pitch(font: Std14) -> bool {
    matches!(
        font,
        Std14::Courier | Std14::CourierBold | Std14::CourierOblique | Std14::CourierBoldOblique
    )
}

/// What PDFium holds where a simple font has no width: `/Widths` read as 16 bits may
/// come to the same, and it's 0 then too.
const NO_WIDTH: u16 = 0xffff;

/// The codes a font of capitals only draws as the code 32 before them, as PDFium's
/// `LoadCommon` has it.
const LOWER_CASE: [std::ops::RangeInclusive<usize>; 3] = [0x61..=0x7a, 0xe0..=0xf6, 0xf8..=0xfd];

/// A simple font's `/Widths`, as PDFium's `LoadCharWidths` reads them into a table of
/// 16 bits: from `/FirstChar` as far as `/LastChar` or its end, or as far as its end
/// where `/LastChar` is 0 or past it, `start`, or `/MissingWidth` where it has one, at
/// every other code. Each number is read as PDFium's accessors read it, and what comes
/// to [`NO_WIDTH`] is none.
fn given_widths<'o, O, S>(
    reader: &Reader<'_, O, S>,
    font: &'o Dict,
    widths: &'o [Object],
    (first, first_given): (i32, bool),
    start: u16,
    descriptor: Option<&'o Dict>,
    descriptor_id: Option<ObjectId>,
) -> [u16; 256]
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let missing = descriptor
        .and_then(|d| d.get(b"MissingWidth"))
        .map(|value| reader.integer(value, descriptor_id) as u16);
    let mut table = [missing.unwrap_or(start); 256];
    let not_a_number = |key: &[u8]| reader.tell(None, font.get(key), Fault::NotANumber);
    if !first_given && font.has(b"FirstChar") {
        not_a_number(b"FirstChar");
    }
    let (last, last_given) = match font.get(b"LastChar") {
        Some(value) => reader.integer_and_whether_a_number(value),
        None => (0, false),
    };
    if !last_given && font.has(b"LastChar") {
        not_a_number(b"LastChar");
    }
    if !first_given || !(0..256).contains(&first) {
        reader.tell(None, font.get(b"FirstChar"), Fault::FirstChar);
    }
    if first_given && last_given && widths.len() as i64 != i64::from(last) - i64::from(first) + 1 {
        reader.tell(None, font.get(b"Widths"), Fault::WidthsLength);
    }
    // Each goes into a `size_t`, so one below 0 is past any code.
    let (first, last) = (first as usize, last as usize);
    if first < 256 {
        let end = first + widths.len();
        let last = match last {
            0 => end.wrapping_sub(1),
            last if last >= end => end.wrapping_sub(1),
            last => last,
        };
        let count = (last.min(255) + 1).saturating_sub(first);
        for (i, slot) in table[first..].iter_mut().take(count).enumerate() {
            *slot = reader.integer_at(widths, i, referred(font, b"Widths")) as u16;
        }
    }
    table
}

/// A Type 1, MMType1 or TrueType font (`CPDF_FaceBasedSimpleFont::LoadCommon`), `read`
/// what's read of its program, what drawing its glyphs costs charged to `budget`. A font
/// of capitals only has its lower case drawn as those, and advance as those, but where it
/// embeds a program: there, what has no glyph of its own in it does, and in one that
/// isn't read none is taken not to.
#[allow(clippy::too_many_arguments)]
fn simple<'o, O, S>(
    reader: &Reader<'_, O, S>,
    font: &'o Dict,
    kind: FontKind,
    mut decoder: Decoder,
    encoded: &Encoded<'o>,
    budget: &mut Budget,
    read: Embedded,
    keep_simple_face: bool,
) -> Result<Font, Error>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let descriptor = encoded.descriptor;
    let descriptor_id = referred(font, b"FontDescriptor");
    let embedded = encoded.embedded;
    // What PDFium draws it in (`CFX_FontMapper::FindSubstFace`): Symbol, as TrueType,
    // only where its `/Flags` say it's symbolic.
    let std14 = encoded
        .base_font
        .as_deref()
        .and_then(Std14::named)
        .filter(|&std14| {
            std14 != Std14::Symbol || kind != FontKind::TrueType || encoded.flags & SYMBOLIC != 0
        });
    let lower_cased = encoded.flags & ALL_CAP != 0 && !embedded;
    let mut approx = FontApprox::default();
    let first_char = font.get(b"FirstChar").map_or((0, false), |value| {
        reader.integer_and_whether_a_number(value)
    });
    // Its codes mapped to its program's glyphs, and its boxes drawn, as PDFium has them.
    let map = read.face.as_ref().map(|face| {
        let to_unicode = |code| {
            decoder
                .to_unicode
                .then(|| decoder.cmap.get(code)?.chars().next())
                .flatten()
        };
        face.simple_map(&Simple {
            truetype: kind == FontKind::TrueType,
            flags: encoded.flags,
            base: encoded.pdfium_base(),
            differences: encoded.differences_given.then_some(&encoded.differences),
            first_char: first_char.0,
            has_to_unicode: font.has(b"ToUnicode"),
            to_unicode: &to_unicode,
        })
    });
    // A standard 14 glyph's metrics where no program is embedded, by the name its
    // encoding gives it. A glyph Adobe's metrics give no box (but the space's) or
    // haven't, or whose width PDFium's face gives otherwise, is guessed, and has none.
    let mut afm = std14.map(|std14| {
        let own = std14.own();
        // A code whose glyph the font hasn't draws as the space does, as in PDFium.
        let glyph = |code: u8| {
            let name = encoded.glyph_in(code, own)?;
            let bbox = std14.glyph_box(name)?;
            let drawn =
                (name == "space" || bbox != GlyphBox::default()) && !std14.drawn_otherwise(name);
            Some((std14.glyph_width(name)?, drawn.then_some(bbox)))
        };
        let space = glyph(b' ').map_or((0.0, None), |(width, _)| (width, None));
        Box::new(std::array::from_fn::<_, 256, _>(|code| {
            glyph(code as u8).unwrap_or(space)
        }))
    });
    if let (Some(afm), true) = (&mut afm, lower_cased) {
        for code in LOWER_CASE.into_iter().flatten() {
            afm[code] = afm[code - 32];
        }
    }
    let given = reader.array_for(font, b"Widths");
    let has_widths = given.is_some();
    let widths = match given {
        Some(widths) => {
            // What PDFium reads as Type 1 of the fixed-pitch standard fonts starts at
            // their pitch.
            let fixed = kind != FontKind::TrueType
                && encoded
                    .base_font
                    .as_deref()
                    .and_then(standard_named)
                    .is_some_and(fixed_pitch);
            let start = if fixed { 600 } else { NO_WIDTH };
            let mut table = given_widths(
                reader,
                font,
                widths,
                first_char,
                start,
                descriptor,
                descriptor_id,
            );
            for code in LOWER_CASE.into_iter().flatten() {
                let capital = lower_cased || map.as_ref().is_some_and(|map| map.capitals[code]);
                if capital && table[code - 32] != 0 {
                    table[code] = table[code - 32];
                }
            }
            Box::new(table.map(|width| match width {
                NO_WIDTH => 0.0,
                width => f32::from(width),
            }))
        }
        None => match &afm {
            Some(afm) => {
                approx.widths = embedded;
                Box::new(afm.map(|(width, _)| width))
            }
            None => {
                reader.tell(None, font.get(b"Widths"), Fault::NoWidths);
                approx.widths = true;
                Box::new([0.0; 256])
            }
        },
    };
    let Embedded {
        program,
        face: read_face,
        ..
    } = read;
    let approx_boxes = read_face.as_ref().is_none_or(|face| !face.exact());
    let program_heights = match (&read_face, &map) {
        (Some(face), Some(map)) => ProgramHeights::of(
            face,
            map.boxes[usize::from(b'A')],
            map.boxes[usize::from(b'g')],
        ),
        _ => None,
    };
    let outlines = match map {
        Some(map) => {
            budget.charge_memory(map.cost)?;
            decoder.take_own_text(map.text);
            let glyphs = if keep_simple_face {
                read_face.map(|face| Box::new(SimpleGlyphs::new(face, map.gids)))
            } else {
                None
            };
            Outlines::Codes {
                boxes: map.boxes,
                glyphs,
            }
        }
        None => Outlines::None,
    };
    approx.boxes = approx_boxes;
    let (metrics, guessed, descriptor_heights) =
        heights(reader, descriptor, descriptor_id, std14, program_heights);
    approx.heights = guessed;
    let style = classify_style(
        reader,
        descriptor,
        encoded.base_font.as_deref(),
        std14,
        encoded.flags,
    );
    Ok(Font {
        id: None,
        loaded: true,
        kind,
        coding: Coding::One,
        widths: Widths::Simple(widths),
        vertical: None,
        metrics,
        descriptor_heights,
        guessed: match (&afm, embedded || has_widths) {
            (Some(afm), false) => bits(afm.iter().map(|(_, bbox)| bbox.is_none())),
            _ => [0; 4],
        },
        unnamed: match embedded {
            true => [0; 4],
            false => bits((0..=255).map(|code| encoded.unnamed(code))),
        },
        boxes: afm
            .filter(|_| !embedded)
            .map(|afm| Box::new(afm.map(|(_, bbox)| bbox))),
        program,
        outlines,
        std14,
        style,
        base_font: encoded.base_font.as_deref().map(Box::<[u8]>::from),
        cid_ordering: None,
        type3: None,
        extent: 0.0,
        cost: 0,
        work: 0,
        cut: false,
        decoder,
        cid_text: None,
        space: OnceLock::new(),
        approx,
    })
}

/// The first four bytes of a `/BaseFont` that PDFium reads as GBK in a TrueType font
/// with no TrueType program (`kChineseFontNames`): 宋体, 楷体, 黑体, 仿宋 and 新宋,
/// themselves in GBK.
const GBK_NAMES: [&[u8]; 5] = [
    b"\xCB\xCE\xCC\xE5",
    b"\xBF\xAC\xCC\xE5",
    b"\xBA\xDA\xCC\xE5",
    b"\xB7\xC2\xCB\xCE",
    b"\xD0\xC2\xCB\xCE",
];

/// Whether a TrueType font is one PDFium reads as GBK (`CPDF_Font::Create`).
fn reads_as_gbk<'o, O, S>(reader: &Reader<'_, O, S>, font: &'o Dict) -> bool
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let tagged = reader
        .name(font, b"BaseFont")
        .is_some_and(|name| name.get(..4).is_some_and(|tag| GBK_NAMES.contains(&tag)));
    let programmed = || {
        reader
            .dict(font, b"FontDescriptor")
            .is_some_and(|d| d.has(b"FontFile2"))
    };
    tagged && !programmed()
}

/// A TrueType font PDFium reads as GBK (`CPDF_CIDFont::LoadGB2312`): its codes by
/// GBK-EUC-H, its `/Widths` not read. Where the build hasn't that CMap, its codes are
/// guessed. It has no `/FontFile2`, and a program under another key isn't read.
fn gbk_font<'o, O, S>(reader: &Reader<'_, O, S>, font: &'o Dict, decoder: Decoder) -> Font
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let mut approx = FontApprox {
        boxes: true,
        ..FontApprox::default()
    };
    let name = b"GBK-EUC-H";
    let known = predefined::scheme(name).zip(predefined::bundled(name));
    let (coding, cid_text) = match known {
        Some((scheme, map)) => (
            Coding::Predefined { map, scheme },
            scheme.collection.to_unicode().map(CidText::Cid),
        ),
        None => {
            reader.tell_with(None, font.get(b"BaseFont"), || predefined::missing(name));
            approx.codes = true;
            (Coding::Unknown, None)
        }
    };
    let descriptor = reader.dict(font, b"FontDescriptor");
    let descriptor_id = referred(font, b"FontDescriptor");
    let (metrics, guessed, descriptor_heights) =
        heights(reader, descriptor, descriptor_id, None, None);
    approx.heights = guessed;
    let raw_base = reader.name(font, b"BaseFont");
    let style = classify_style(
        reader,
        descriptor,
        raw_base.as_deref(),
        None,
        descriptor.map_or(0, |d| reader.quiet_integer_for(d, b"Flags", 0)),
    );
    Font {
        id: None,
        loaded: true,
        kind: FontKind::TrueType,
        cid_text,
        space: OnceLock::new(),
        coding,
        widths: Widths::Gbk,
        vertical: None,
        metrics,
        descriptor_heights,
        boxes: None,
        program: FontProgram::None,
        outlines: Outlines::None,
        std14: None,
        style,
        base_font: raw_base.as_deref().map(Box::<[u8]>::from),
        cid_ordering: Some(Box::from(&b"GB1"[..])),
        type3: None,
        guessed: [0; 4],
        unnamed: [0; 4],
        extent: 0.0,
        cost: 0,
        work: 0,
        cut: false,
        decoder,
        approx,
    }
}

/// 256 bits, a code each, those `set` says set.
fn bits(set: impl Iterator<Item = bool>) -> [u64; 4] {
    let mut bits = [0; 4];
    for (code, _) in set.enumerate().filter(|(_, set)| *set) {
        bits[code / 64] |= 1 << (code % 64);
    }
    bits
}

/// A Type 3 font (`CPDF_Type3Font::Load`): its glyphs drawn by its CharProcs, in glyph
/// space its `/FontMatrix` maps to text space, the identity where it has none or one
/// not of six numbers, as in PDFium. Its CharProcs decompress within `budget`.
fn type3<'o, O, S>(
    reader: &Reader<'_, O, S>,
    font: &'o Dict,
    font_id: Option<ObjectId>,
    decoder: Decoder,
    encoded: &Encoded<'o>,
    budget: &mut Budget,
) -> Result<Font, Error>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let in_matrix = referred(font, b"FontMatrix");
    let matrix = reader
        .array_for(font, b"FontMatrix")
        .filter(|m| m.len() == 6)
        .map_or(Affine::IDENTITY, |m| Affine {
            a: reader.float_at(m, 0, in_matrix),
            b: reader.float_at(m, 1, in_matrix),
            c: reader.float_at(m, 2, in_matrix),
            d: reader.float_at(m, 3, in_matrix),
            e: reader.float_at(m, 4, in_matrix),
            f: reader.float_at(m, 5, in_matrix),
        });
    // The box in glyph units as PDFium keeps it (`CPDF_Type3Font::Load`): its left,
    // bottom, right and top as given, scaled by the matrix's `a` and `d` only, in
    // thousandths, each cut to a whole number, so a matrix that turns glyph space over
    // leaves the top below the bottom; none where that leaves all four 0.
    let given = reader
        .array_for(font, b"FontBBox")
        .map(|b| {
            [(0, matrix.a), (1, matrix.d), (2, matrix.a), (3, matrix.d)].map(|(i, scale)| {
                let at = reader.float_at(b, i, referred(font, b"FontBBox"));
                (at * scale * 1000.0) as i32 as f32
            })
        })
        .filter(|sides| *sides != [0.0; 4]);
    let bbox = given.map(|[l, b, r, t]| GlyphBox::new(l, b, r, t));
    let mut approx = FontApprox::default();
    // Each code's CharProc, None where it has none: each stream read once however many
    // codes and names draw it.
    let char_procs = reader.dict(font, b"CharProcs");
    phase!(
        DEBUG,
        "char_procs",
        glyphs = char_procs.map_or(0, Dict::len)
    );
    // By the reference to it, which a CharProc is written as, being a stream: the
    // stream it reaches, with what's read of it.
    let mut read: HashMap<ObjectId, Option<(ObjectId, Option<CharProc>)>> = HashMap::new();
    let mut procs: [Option<Option<CharProc>>; 256] = [None; 256];
    let mut proc_streams: [Option<ObjectId>; 256] = [None; 256];
    for (code, slot) in procs.iter_mut().enumerate() {
        let written = encoded
            .glyph_name(code as u8)
            .and_then(|name| char_procs?.get(name));
        let Some((written, id)) = written.and_then(|w| Some((w, w.as_reference()?))) else {
            continue;
        };
        let drawn = match read.get(&id) {
            Some(drawn) => *drawn,
            None => {
                let drawn = match reader.stream_of(written) {
                    Some((stream, _)) => Some((stream, char_proc(reader, stream, budget)?)),
                    None => None,
                };
                read.insert(id, drawn);
                drawn
            }
        };
        if let Some((stream, proc)) = drawn {
            *slot = Some(proc);
            proc_streams[code] = Some(stream);
        }
    }
    // PDFium's `CFX_Matrix::GetXUnit`.
    let xunit = match (matrix.a, matrix.b) {
        (a, 0.0) => a.abs(),
        (0.0, b) => b.abs(),
        (a, b) => a.hypot(b),
    };
    let mut widths = Box::new([0.0; 256]);
    let first = reader.integer_for(font, b"FirstChar", 0, None);
    if (0..256).contains(&first) {
        if let Some(given) = reader.array_for(font, b"Widths") {
            for (slot, w) in widths[first as usize..].iter_mut().zip(given) {
                let width = reader.float(w, referred(font, b"Widths"));
                *slot = (width * matrix.a * 1000.0).round() as i32 as f32;
            }
        }
    } else {
        reader.tell(None, font.get(b"FirstChar"), Fault::FirstChar);
    }
    // A code `/Widths` gives no width advances as its CharProc says, in thousandths
    // rounded, then through the matrix, rounded on by a half and cut, as PDFium has it
    // (`CPDF_Type3Char`).
    for (width, proc) in widths.iter_mut().zip(&procs) {
        if *width == 0.0
            && let Some(Some(proc)) = proc
        {
            let thousandths = (proc.wx * 1000.0).round() as i32;
            *width = (thousandths as f32 * xunit + 0.5) as i32 as f32;
        }
    }
    // PDFium's ascent is `A`'s top and its descent `g`'s bottom
    // (`CPDF_Font::CheckFontMetrics`), the box's top and bottom where the font has no
    // such glyph, held within the box where its top is above its bottom
    // (`GetLooseBounds`); a glyph whose `d1` gives no box has the box of what it draws,
    // which isn't read. Where the ascent is below the descent, a glyph's box still spans
    // the two.
    let metrics = match given {
        Some([_, bottom, _, top]) => {
            let mut edge = |code: usize, side: fn(GlyphBox) -> f32, of_box: f32| match procs[code] {
                None => of_box,
                Some(proc) => match proc.and_then(|p| glyph_units(matrix, p.bbox)) {
                    Some(r) => side(r),
                    None => {
                        approx.heights = true;
                        of_box
                    }
                },
            };
            let (ascent, descent) = (edge(65, |r| r.y1, top), edge(103, |r| r.y0, bottom));
            let (ascent, descent) = match top > bottom {
                true => (ascent.min(top), descent.max(bottom)),
                false => (ascent, descent),
            };
            // Where they're one, PDFium bounds a glyph by its outline.
            approx.heights |= ascent == descent;
            FontMetrics {
                ascent,
                descent,
                bbox,
            }
        }
        None => {
            approx.heights = true;
            GUESSED
        }
    };
    let boxes = procs.map(|proc| match proc {
        None => Some(GlyphBox::default()),
        Some(proc) => match proc.and_then(|p| glyph_units(matrix, p.bbox)) {
            Some(b) => Some(b),
            None => {
                approx.boxes |= bbox.is_none();
                bbox
            }
        },
    });
    let type3_glyphs: [Option<Type3Glyph>; 256] = std::array::from_fn(|code| {
        let stream = proc_streams[code]?;
        let uncolored = procs[code].flatten().is_some_and(|p| p.uncolored);
        Some(Type3Glyph { stream, uncolored })
    });
    let raw_res = font.get(b"Resources");
    let resources_ref = raw_res.and_then(Object::as_reference);
    let direct_resources = if resources_ref.is_none() && font_id.is_none() {
        raw_res.map(|r| Box::new(r.clone()))
    } else {
        None
    };
    let type3 = Some(Box::new(Type3Data {
        matrix: [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f],
        resources_ref,
        direct_resources,
        glyphs: Box::new(type3_glyphs),
    }));
    let base_font = reader
        .name(font, b"BaseFont")
        .as_deref()
        .map(Box::<[u8]>::from);
    Ok(Font {
        id: None,
        loaded: true,
        kind: FontKind::Type3,
        coding: Coding::One,
        widths: Widths::Simple(widths),
        vertical: None,
        metrics,
        descriptor_heights: None,
        boxes: Some(Box::new(boxes)),
        program: FontProgram::None,
        outlines: Outlines::None,
        std14: None,
        style: FontStyle::default(),
        base_font,
        cid_ordering: None,
        type3,
        guessed: [0; 4],
        unnamed: [0; 4],
        extent: 0.0,
        cost: 0,
        work: 0,
        cut: false,
        decoder,
        cid_text: None,
        space: OnceLock::new(),
        approx,
    })
}

/// What a Type 3 glyph's CharProc says of it: `wx wy d0`, or `wx wy llx lly urx ury
/// d1`, with its box's numbers in that order, all 0 where it says none.
#[derive(Debug, Clone, Copy)]
struct CharProc {
    wx: f32,
    bbox: [f32; 4],
    uncolored: bool,
}

/// A `d1` box, `[llx, lly, urx, ury]`, in glyph units as PDFium keeps it
/// (`CPDF_Type3Char`): its numbers in thousandths, rounded, through `matrix`, the
/// font's, its translation as it is, and rounded again. None where the numbers rounded
/// have no area between them, as PDFium takes such a box for none.
fn glyph_units(matrix: Affine, d1: [f32; 4]) -> Option<GlyphBox> {
    let [l, b, r, t] = d1.map(|v| (v * 1000.0).round());
    if r <= l || b >= t {
        return None;
    }
    let to = matrix.bounds(GlyphBox::new(l, b, r, t));
    Some(GlyphBox::new(
        to.x0.round(),
        to.y0.round(),
        to.x1.round(),
        to.y1.round(),
    ))
}

/// What CharProc `id`, its own number, says of its glyph, from its content decompressed
/// within `budget`, which it takes its size from. None where it can't be read.
fn char_proc<'o, O, S>(
    reader: &Reader<'_, O, S>,
    id: ObjectId,
    budget: &mut Budget,
) -> Result<Option<CharProc>, Error>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let Some(data) = reader.charged(id, budget)? else {
        return Ok(None);
    };
    Ok(Some(said_of_glyph(reader, &data, budget)))
}

/// What `data`, a CharProc's content, says of its glyph ([`CharProc`]), as PDFium
/// takes it (`Handle_SetCharWidth`, `Handle_SetCachedDevice`): wherever in it a `d0` or
/// a `d1` is, each over what one before it said, a `d0` leaving a box that was said;
/// a number by `GetNumber`, so what's no number or isn't there is 0.
fn said_of_glyph<O, S: ?Sized>(
    reader: &Reader<'_, O, S>,
    data: &[u8],
    budget: &mut Budget,
) -> CharProc {
    let mut said = [0.0; 6];
    let mut uncolored = false;
    reader.lex(data, budget, |operation| {
        let n = |i: usize| operation.arg(i).map_or(0.0, |operand| operand.number());
        match operation.name() {
            b"d0" => {
                (said[0], said[1]) = (n(1), n(0));
                uncolored = false;
            }
            b"d1" => {
                said = std::array::from_fn(|i| n(5 - i));
                uncolored = true;
            }
            _ => {}
        }
    });
    let [wx, _, llx, lly, urx, ury] = said;
    CharProc {
        wx,
        bbox: [llx, lly, urx, ury],
        uncolored,
    }
}

/// A Type 0 font: its codes by its `/Encoding` CMap, its CIDs' widths by its CIDFont, and
/// its CIDFont's program, and its `/CIDToGIDMap`, where `programs` says. An embedded
/// CMap's chain decompresses within `budget`; a predefined CMap is read where the build
/// has it and PDFium knows it. A name it doesn't know is read as PDFium reads it, two
/// bytes each, each its CID.
///
/// PDFium doesn't load a font with no `/Encoding` of a name or a stream, or with other
/// than one CIDFont, and draws nothing in it. Each is told ([`Fault::CMap`],
/// [`Fault::DescendantFonts`]), and read as far as it reads.
fn type0<'o, O, S>(
    reader: &Reader<'_, O, S>,
    font: &'o Dict,
    decoder: Decoder,
    budget: &mut Budget,
    programs: bool,
) -> Result<Font, Error>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let mut approx = FontApprox::default();
    let fonts = reader.array_for(font, b"DescendantFonts");
    let cid_font = fonts
        .filter(|fonts| fonts.len() == 1)
        .and_then(|fonts| reader.dict_at(&fonts[0]));
    let cid_font_id = fonts.and_then(|fonts| fonts.first()?.as_reference());
    let mut loaded = cid_font.is_some();
    if !loaded {
        reader.tell(None, font.get(b"DescendantFonts"), Fault::DescendantFonts);
    }
    let subtype = cid_font.and_then(|f| reader.name(f, b"Subtype"));
    let descendant = match subtype.as_deref() {
        Some(b"CIDFontType0") => Descendant::CidFontType0,
        Some(b"CIDFontType2") => Descendant::CidFontType2,
        _ => {
            if let Some(f) = cid_font {
                reader.tell(cid_font_id, f.get(b"Subtype"), Fault::Subtype);
            }
            Descendant::CidFontType2
        }
    };
    let encoding = font.get(b"Encoding");
    let written = encoding.map(|e| (e, reader.hop(e).map(Object::value)));
    // A name PDFium doesn't know is read as Identity for its codes, and has no text of
    // its CIDs, its CMap not being one PDFium loaded (`GetUnicodeFromCharCode`).
    let mut named_unknown = false;
    let (coding, vertical) = match written {
        Some((_, Some(Value::Name(n)))) if n == b"Identity-H" => (Coding::Identity, false),
        Some((_, Some(Value::Name(n)))) if n == b"Identity-V" => (Coding::Identity, true),
        Some((e, Some(Value::Stream(_)))) if e.as_reference().is_some() => {
            let map = CidMap::read(reader, e, &mut approx.codes, budget)?;
            let vertical = map.vertical;
            (Coding::Embedded(map), vertical)
        }
        // A predefined CMap writes vertically where its name ends in V, as PDFium
        // reads it.
        Some((_, Some(Value::Name(n)))) => {
            let coding = match predefined::scheme(n) {
                Some(scheme) => match predefined::bundled(n) {
                    Some(map) => Coding::Predefined { map, scheme },
                    None => {
                        reader.tell_with(None, encoding, || predefined::missing(n));
                        approx.codes = true;
                        Coding::Unknown
                    }
                },
                None => {
                    reader.tell(None, encoding, Fault::PredefinedUnknown);
                    named_unknown = true;
                    Coding::Identity
                }
            };
            (coding, n.ends_with(b"V"))
        }
        _ => {
            reader.tell(None, encoding, Fault::CMap);
            loaded = false;
            approx.codes = true;
            (Coding::Unknown, false)
        }
    };
    let widths = match cid_font {
        Some(f) => Widths::Cid {
            w: cid_ranges(reader, f, b"W", cid_font_id, |n| n as f32),
            dw: f32::from(reader.integer_for(f, b"DW", 1000, cid_font_id) as i16),
        },
        None => {
            approx.widths = true;
            Widths::Cid {
                w: Ranges::default(),
                dw: 1000.0,
            }
        }
    };
    let vertical = vertical.then(|| {
        let dw2 = cid_font.and_then(|f| reader.array_for(f, b"DW2"));
        let in_dw2 = cid_font.and_then(|f| referred(f, b"DW2")).or(cid_font_id);
        let at = |i: usize, default: i32| dw2.map_or(default, |d| reader.integer_at(d, i, in_dw2));
        VerticalWidths {
            w2: cid_font
                .map(|f| cid_ranges(reader, f, b"W2", cid_font_id, |n| f32::from(n as i16)))
                .unwrap_or_default(),
            vy: f32::from(at(0, 880) as i16),
            w1: f32::from(at(1, -1000) as i16),
        }
    });
    let descriptor = cid_font.and_then(|f| reader.dict(f, b"FontDescriptor"));
    let descriptor_id = cid_font.and_then(|f| referred(f, b"FontDescriptor"));
    let named = cid_font.and_then(|f| reader.name(f, b"BaseFont"));
    let read = read_program(
        reader,
        descriptor,
        named.as_deref().unwrap_or_default(),
        budget,
        programs,
    )?;
    let program = read.program;
    let outlines = match read.face {
        Some(face) => {
            approx.boxes = !face.exact();
            // By `GetDirectObjectFor`, then a stream; none past what it holds.
            let map = cid_font.and_then(|f| reader.stream_of(f.get(b"CIDToGIDMap")?));
            let to_gid = match map {
                Some((id, _)) => Some(reader.charged(id, budget)?.unwrap_or_default()),
                None => None,
            };
            Outlines::Glyphs(Box::new(CidGlyphs::new(face, to_gid)))
        }
        None => {
            approx.boxes = true;
            Outlines::None
        }
    };
    // Identity's collection is the one its CIDFont orders.
    let raw_ordering = cid_font
        .and_then(|f| reader.dict(f, b"CIDSystemInfo"))
        .and_then(|info| reader.string(info, b"Ordering"));
    let ordered = || Collection::ordered(raw_ordering.as_deref()?);
    let cid_text = match &coding {
        Coding::Predefined { scheme, .. } if scheme.unicode => Some(CidText::Code),
        Coding::Predefined { scheme, .. } => scheme.collection.to_unicode().map(CidText::Cid),
        Coding::Identity if named_unknown => None,
        Coding::Identity => ordered().and_then(Collection::to_unicode).map(CidText::Cid),
        Coding::One | Coding::Embedded(_) | Coding::Unknown => None,
    };
    let cid_ordering: Option<Box<[u8]>> =
        raw_ordering.as_deref().map(Box::<[u8]>::from).or_else(|| {
            let Coding::Predefined { scheme, .. } = &coding else {
                return None;
            };
            let ord: &[u8] = match scheme.collection {
                Collection::Cns1 => b"CNS1",
                Collection::Gb1 => b"GB1",
                Collection::Japan1 => b"Japan1",
                Collection::Korea1 => b"Korea1",
            };
            Some(Box::from(ord))
        });
    let top_base = reader.name(font, b"BaseFont").or(named);
    let style = classify_style(
        reader,
        descriptor,
        top_base.as_deref(),
        None,
        descriptor.map_or(0, |d| reader.quiet_integer_for(d, b"Flags", 0)),
    );
    let mut read = Font {
        id: None,
        loaded,
        kind: FontKind::Type0(descendant),
        coding,
        widths,
        vertical,
        metrics: GUESSED,
        descriptor_heights: None,
        boxes: None,
        program,
        outlines,
        std14: None,
        style,
        base_font: top_base.as_deref().map(Box::<[u8]>::from),
        cid_ordering,
        type3: None,
        guessed: [0; 4],
        unnamed: [0; 4],
        extent: 0.0,
        cost: 0,
        work: 0,
        cut: false,
        decoder,
        cid_text,
        space: OnceLock::new(),
        approx,
    };
    // The program's heights, PDFium's `A` and `g` as the CMap maps them, drawn now and
    // charged.
    let program_heights = match &read.outlines {
        Outlines::Glyphs(glyphs) => {
            let drawn = |code: u8| {
                let (_, found, cost) = glyphs.drawn(read.cid(code.into())?);
                Some((found, cost))
            };
            let (a, g) = (drawn(b'A'), drawn(b'g'));
            let cost = [a, g].iter().flatten().map(|&(_, cost)| cost).sum();
            budget.charge_memory(cost)?;
            let found = |d: Option<(Option<GlyphBox>, usize)>| d.and_then(|(found, _)| found);
            ProgramHeights::of(glyphs.face(), found(a), found(g))
        }
        _ => None,
    };
    (read.metrics, read.approx.heights, read.descriptor_heights) =
        heights(reader, descriptor, descriptor_id, None, program_heights);
    Ok(read)
}

/// A font's heights, as PDFium bounds a character (`cpdf_textpage.cpp`'s
/// `GetLooseBounds`, from `CPDF_Font::LoadFontDescriptor` and `CheckFontMetrics`), and
/// whether they're guessed: with a descriptor whose `/FontBBox` isn't all 0, its
/// `Ascent` and `Descent`, a `Descent` over 10 read as below the baseline, within the
/// box where its top is above its bottom. Else PDFium takes them from the face it draws
/// in: its box, ascender and descender where the descriptor has no box, and `A`'s top
/// and `g`'s bottom where neither height is given. Where the font embeds a program that
/// was read, that's the face. Else the face is one PDFium substitutes, its own for the
/// standard 14 or the system's, which varies by OS, and they're guessed: the
/// descriptor's, else the standard 14 font's AFM's, else the box's top and bottom, else
/// an em above and a quarter below. Third, the descriptor's ascent and descent as
/// given, where PDFium takes them so ([`Font::descriptor_heights`]): with a box that
/// isn't all 0, and either height given.
fn heights<'o, O, S>(
    reader: &Reader<'_, O, S>,
    descriptor: Option<&'o Dict>,
    descriptor_id: Option<ObjectId>,
    std14: Option<Std14>,
    program: Option<ProgramHeights>,
) -> (FontMetrics, bool, Option<(f32, f32)>)
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let get = |key: &[u8]| descriptor.map_or(0, |d| reader.integer_for(d, key, 0, descriptor_id));
    let own = descriptor
        .and_then(|d| reader.array_for(d, b"FontBBox"))
        .map(|b| {
            let object = descriptor.and_then(|d| referred(d, b"FontBBox"));
            let object = object.or(descriptor_id);
            [0, 1, 2, 3].map(|i| reader.integer_at(b, i, object) as f32)
        })
        .filter(|sides| *sides != [0.0; 4]);
    let ascent = get(b"Ascent");
    let descent = match get(b"Descent") {
        descent if descent > 10 => -descent,
        descent => descent,
    };
    let given = ascent != 0 || descent != 0;
    let (ascent, descent) = (ascent as f32, descent as f32);
    let as_given = (own.is_some() && given).then_some((ascent, descent));
    if let Some(program) = program {
        let (sides, mut ascent, mut descent) = match own {
            Some(sides) => (sides, ascent, descent),
            None => (program.sides, program.ascent, program.descent),
        };
        let [left, bottom, right, top] = sides;
        let mut guessed = false;
        if ascent == 0.0 && descent == 0.0 {
            match (program.a, program.g) {
                (Some(a), Some(g)) => {
                    ascent = if a.y0 == a.y1 { top } else { a.y1 };
                    descent = if g.y0 == g.y1 { bottom } else { g.y0 };
                }
                _ => {
                    guessed = true;
                    (ascent, descent) = (top, bottom);
                }
            }
        }
        if top > bottom {
            (ascent, descent) = (ascent.min(top), descent.max(bottom));
        }
        // Where they're one, PDFium bounds a glyph by its outline alone
        // (`GetLooseBounds`).
        let metrics = FontMetrics {
            ascent,
            descent,
            bbox: Some(GlyphBox::new(left, bottom, right, top)),
        };
        return (metrics, guessed || ascent == descent, as_given);
    }
    let within = |(ascent, descent): (f32, f32)| match own {
        Some([_, bottom, _, top]) if top > bottom => (ascent.min(top), descent.max(bottom)),
        _ => (ascent, descent),
    };
    let own_box = own.map(|[l, b, r, t]| GlyphBox::new(l, b, r, t));
    let bbox = own_box.or(std14.and_then(|f| f.metrics().bbox));
    let (ascent, descent) = match (own_box, given, std14) {
        (Some(_), true, _) => within((ascent, descent)),
        (_, true, _) => (ascent, descent),
        (_, false, Some(std14)) => {
            let m = std14.metrics();
            within((m.ascent, m.descent))
        }
        (Some(b), false, None) => (b.y1, b.y0),
        (None, false, None) => (GUESSED.ascent, GUESSED.descent),
    };
    let exact = own_box.is_some() && given;
    let metrics = FontMetrics {
        ascent,
        descent,
        bbox,
    };
    (metrics, !exact || ascent == descent, as_given)
}

/// A CIDFont's `/W` or `/W2`, the first range given for a CID winning, as in PDFium,
/// each number as `hold` holds it.
fn cid_ranges<'o, O, S, const N: usize>(
    reader: &Reader<'_, O, S>,
    cid_font: &'o Dict,
    key: &[u8],
    cid_font_id: Option<ObjectId>,
    hold: fn(i32) -> f32,
) -> Ranges<[f32; N]>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let array = reader.array_for(cid_font, key).unwrap_or_default();
    let cut = match key {
        b"W" => Fault::W,
        _ => Fault::W2,
    };
    let object = referred(cid_font, key).or(cid_font_id);
    let cut = |at: &Object| reader.tell(object, Some(at), cut);
    Ranges::new(&metrics_array(reader, array, object, cut, hold), false)
}

/// A `/W` or `/W2` array's entries, read as PDFium's `LoadMetricsArray` reads them:
/// `c [v …]` gives `c` and the CIDs after it values in turn, and `first last v` gives
/// the range one; `N` numbers a value. An array where a range's last CID should be ends
/// it, `cut` told; an element that's a reference to nothing is passed over; a CID below
/// 0 is none, one before an array's values included, so what follows it is still the
/// CID it would be.
fn metrics_array<'o, O, S, const N: usize>(
    reader: &Reader<'_, O, S>,
    array: &'o [Object],
    object: Option<ObjectId>,
    cut: impl Fn(&Object),
    hold: fn(i32) -> f32,
) -> Vec<(u32, u32, [f32; N])>
where
    O: Resolve<'o> + Streams,
    S: Sink<Fault> + ?Sized,
{
    let cid = |n: i32| n.max(0) as u32;
    let mut out = Vec::new();
    let mut first = None;
    let mut last = None;
    let mut values = Vec::with_capacity(N);
    for item in array {
        let Some(item) = reader.hop(item) else {
            continue;
        };
        if let Some(list) = item.as_array() {
            let (Some(start), None) = (first.take(), last) else {
                cut(item);
                return out;
            };
            // Past what an `int` holds, PDFium passes it over.
            if i64::from(start) + list.len() as i64 > i64::from(i32::MAX) {
                continue;
            }
            for (at, chunk) in (start..).zip(list.chunks(N)) {
                let value = std::array::from_fn(|k| match chunk.get(k) {
                    Some(v) => hold(reader.integer(v, object)),
                    None => hold(0),
                });
                if at >= 0 {
                    out.push((cid(at), cid(at), value));
                }
            }
            continue;
        }
        let n = reader.integer(item, object);
        match (first, last) {
            (None, _) => first = Some(n),
            (Some(_), None) => last = Some(n),
            (Some(lo), Some(hi)) => {
                values.push(hold(n));
                if values.len() == N {
                    if hi >= 0 {
                        let value = std::array::from_fn(|k| values[k]);
                        out.push((cid(lo), cid(hi), value));
                    }
                    (first, last) = (None, None);
                    values.clear();
                }
            }
        }
    }
    out
}

/// A simple font's encoding as written: its base encoding, and the glyphs its
/// `/Differences` name over it; and of its descriptor what that rests on.
struct Encoded<'a> {
    /// PDFium's base encoding, none where that's the font program's own.
    base: Option<Encoding>,
    /// PDFium's base encoding, where that's one there's no table of here, which a
    /// program's glyphs are mapped by: `base` is then what's read for text.
    untabled: Option<Base>,
    differences: [Option<&'a [u8]>; 256],
    /// Whether it has a `/Differences` at all, as PDFium's `char_names_` isn't empty.
    differences_given: bool,
    /// Its descriptor, where it's read one.
    descriptor: Option<&'a Dict>,
    /// Its `/BaseFont`.
    base_font: Option<Cow<'a, [u8]>>,
    /// Its descriptor's `/Flags`, PDFium's default where it has none.
    flags: i32,
    /// Whether its descriptor embeds a program.
    embedded: bool,
}

impl<'a> Encoded<'a> {
    /// The encoding of `font`, of `subtype`, as PDFium's `CPDF_Type1Font::Load` and
    /// `LoadCommon` come to it for what's read as Type 1 or TrueType, and
    /// `CPDF_Type3Font::Load` for Type 3, what's at fault in it told.
    fn read<O, S>(
        reader: &Reader<'_, O, S>,
        font: &'a Dict,
        subtype: Option<&[u8]>,
        name: Option<Cow<'a, [u8]>>,
        descriptor: Option<&'a Dict>,
        program: &Embedded,
    ) -> Encoded<'a>
    where
        O: Resolve<'a> + Streams,
        S: Sink<Fault> + ?Sized,
    {
        if subtype == Some(b"Type3") {
            let start = Encoded {
                base: None,
                untabled: None,
                differences: [None; 256],
                differences_given: false,
                descriptor: None,
                base_font: None,
                flags: 0,
                embedded: false,
            };
            return start.load(reader, font, false, false, false);
        }
        let embedded = program.embedded();
        let true_type = subtype == Some(b"TrueType");
        let std14 = name
            .as_deref()
            .and_then(standard_named)
            .filter(|_| !true_type);
        let symbol_font = matches!(std14, Some(Std14::Symbol | Std14::ZapfDingbats));
        let flags = match (descriptor, std14) {
            (Some(d), _) => {
                let id = referred(font, b"FontDescriptor");
                reader.integer_for(d, b"Flags", NONSYMBOLIC, id)
            }
            (None, Some(_)) if symbol_font => SYMBOLIC,
            (None, Some(_)) => NONSYMBOLIC,
            (None, None) => 0,
        };
        let base = match std14 {
            Some(Std14::Symbol) => Some(Encoding::Symbol),
            Some(Std14::ZapfDingbats) => Some(Encoding::ZapfDingbats),
            Some(_) if flags & NONSYMBOLIC != 0 => Some(Encoding::Standard),
            _ => None,
        };
        let base = match flags & SYMBOLIC {
            0 => Some(Encoding::Standard),
            _ => base,
        };
        // PDFium's name for the font takes off a subset's tag where it embeds a program.
        let bare = name.as_deref().map(|name| match (embedded, name.get(6)) {
            (true, Some(b'+')) => &name[7..],
            _ => name,
        });
        let symbol_named = std14 == Some(Std14::Symbol) || bare == Some(b"Symbol");
        let start = Encoded {
            base,
            untabled: None,
            differences: [None; 256],
            differences_given: false,
            descriptor,
            base_font: name,
            flags,
            embedded,
        };
        // PDFium asks the face (`CFX_Font::IsTTFont`). With none read here, a font it
        // embeds is taken to be as its `/Subtype` says.
        let drawn_in_sfnt = match &program.face {
            Some(face) => face.is_sfnt(),
            None => true_type && embedded,
        };
        start.load(reader, font, true, symbol_named, drawn_in_sfnt)
    }

    /// PDFium's `LoadPDFEncoding` on what it starts from, `simple` for a font that's
    /// read as Type 1 or TrueType; `true_type` is whether it's drawn in a TrueType
    /// program. `MacExpertEncoding` and `PDFDocEncoding` in a dictionary, which PDFium
    /// has tables of, leave the base as it was for text.
    fn load<O, S>(
        mut self,
        reader: &Reader<'_, O, S>,
        font: &'a Dict,
        simple: bool,
        symbol_named: bool,
        true_type: bool,
    ) -> Encoded<'a>
    where
        O: Resolve<'a> + Streams,
        S: Sink<Fault> + ?Sized,
    {
        let written = font.get(b"Encoding");
        let encoding = written.and_then(|e| reader.hop(e));
        let object = written.and_then(Object::as_reference);
        let own = matches!(self.base, Some(Encoding::Symbol | Encoding::ZapfDingbats));
        let symbolic = self.flags & SYMBOLIC != 0;
        let mut differences = None;
        let mut in_list = None;
        match encoding.map(|e| (e, e.value())) {
            None => {
                if simple && symbol_named {
                    self.base = Some(Encoding::Symbol);
                    self.untabled = true_type.then_some(Base::MsSymbol);
                } else if simple && !self.embedded && self.base.is_none() {
                    self.base = Some(Encoding::WinAnsi);
                }
            }
            Some((e, Value::Name(name))) => {
                if !own && !(symbolic && symbol_named) {
                    match &name[..] {
                        b"MacExpertEncoding" => self.base = Some(Encoding::WinAnsi),
                        name => self.named_base(reader, name, Some(e), object),
                    }
                } else if !own && !true_type {
                    self.base = Some(Encoding::Symbol);
                }
            }
            Some((_, Value::Dict(d))) => {
                if !own {
                    match reader.name(d, b"BaseEncoding").as_deref() {
                        Some(b"MacExpertEncoding") if true_type => {
                            self.base = Some(Encoding::WinAnsi);
                        }
                        Some(b"MacExpertEncoding") => self.untabled = Some(Base::MacExpert),
                        Some(name) => {
                            self.named_base(reader, name, d.get(b"BaseEncoding"), object);
                        }
                        None if d.has(b"BaseEncoding") => {
                            reader.tell(object, d.get(b"BaseEncoding"), Fault::Encoding);
                        }
                        None => {}
                    }
                }
                if (!self.embedded || true_type) && self.base.is_none() {
                    self.base = Some(Encoding::Standard);
                }
                let list = d.get(b"Differences");
                differences = list.and_then(|v| reader.array(v));
                in_list = list.and_then(Object::as_reference).or(object);
                self.differences_given = differences.is_some();
            }
            Some(_) => reader.tell(None, written, Fault::Encoding),
        }
        // PDFium's code is 32 bits unsigned, so a negative number comes back round to 0
        // after as many names as it's below it.
        let mut code = 0u32;
        for item in differences.into_iter().flatten() {
            let Some(element) = reader.hop(item) else {
                continue;
            };
            match element.as_name() {
                Some(name) => {
                    match self.differences.get_mut(code as usize) {
                        // An empty name leaves the code to its base encoding.
                        Some(slot) => *slot = Some(name).filter(|name| !name.is_empty()),
                        None => reader.tell(in_list, Some(item), Fault::Differences),
                    }
                    code = code.wrapping_add(1);
                }
                None => {
                    code = reader.integer_telling(element, in_list, Fault::Differences) as u32;
                }
            }
        }
        self
    }

    /// `name`'s base encoding where PDFium's `GetPredefinedEncoding` knows it, told
    /// where it's no encoding's at all, leaving the base as it is otherwise.
    fn named_base<O, S>(
        &mut self,
        reader: &Reader<'_, O, S>,
        name: &[u8],
        at: Option<&'a Object>,
        object: Option<ObjectId>,
    ) where
        O: Resolve<'a> + Streams,
        S: Sink<Fault> + ?Sized,
    {
        match name {
            b"WinAnsiEncoding" => self.base = Some(Encoding::WinAnsi),
            b"MacRomanEncoding" => self.base = Some(Encoding::MacRoman),
            b"StandardEncoding" => {}
            _ => {
                if name == b"PDFDocEncoding" {
                    self.untabled = Some(Base::PdfDoc);
                }
                reader.tell(object, at, Fault::Encoding);
            }
        }
    }

    /// Its base encoding, as PDFium has it.
    fn pdfium_base(&self) -> Base {
        self.untabled.unwrap_or(match self.base {
            None => Base::Builtin,
            Some(Encoding::Standard) => Base::Standard,
            Some(Encoding::WinAnsi) => Base::WinAnsi,
            Some(Encoding::MacRoman) => Base::MacRoman,
            Some(Encoding::Symbol) => Base::AdobeSymbol,
            Some(Encoding::ZapfDingbats) => Base::ZapfDingbats,
        })
    }

    /// The name of the glyph `code` draws: the one `/Differences` gives it, or its base
    /// encoding's.
    fn glyph_name(&self, code: u8) -> Option<&'a [u8]> {
        match self.differences[code as usize] {
            Some(name) => Some(name),
            None => Some(self.base?.glyph(code)?.as_bytes()),
        }
    }

    /// Whether nothing names `code`'s glyph in a font that embeds no program, whose base
    /// PDFium takes for a table where it has none, as for WinAnsiEncoding. Not said where
    /// the base is one there's no table of here.
    fn unnamed(&self, code: u8) -> bool {
        self.untabled.is_none()
            && self.differences[code as usize].is_none()
            && self.base.unwrap_or(Encoding::WinAnsi).glyph(code).is_none()
    }

    /// [`Encoded::glyph_name`], where it's text, `own` the base where it has none.
    fn glyph_in(&self, code: u8, own: Encoding) -> Option<&'a str> {
        match self.differences[code as usize] {
            Some(name) => std::str::from_utf8(name).ok(),
            None => self.base.unwrap_or(own).glyph(code),
        }
    }
}

/// Where PDFium's table of a Symbol font's codes differs from its glyphs' names by the
/// Adobe Glyph List: it has the Greek letters, the list the increment, ohm and micro.
fn symbol_table_greek(code: u8) -> Option<char> {
    match code {
        0x44 => Some('\u{394}'),
        0x57 => Some('\u{3a9}'),
        0x6d => Some('\u{3bc}'),
        _ => None,
    }
}

/// How one font's strings read as text.
#[derive(Debug)]
struct Decoder {
    /// Bytes a code takes where the codespace ranges don't say.
    width: usize,
    /// Whether the codespace ranges say how long a code is.
    ranged: bool,
    /// Whether its font's `/ToUnicode` is a stream it read, whatever that maps.
    to_unicode: bool,
    /// What its `/ToUnicode` maps: a CMap of nothing where none was read.
    cmap: CMap,
    /// A simple font's codes, by its encoding.
    encoded: Option<Box<[Option<String>]>>,
    /// Whether code 0xAD's text is WinAnsiEncoding's by its name.
    hyphen: bool,
}

impl Decoder {
    /// `font`'s, its `/ToUnicode` decompressed within `budget`, charged to it; `encoded`
    /// its encoding where it's a simple font.
    fn read<'o, O, S>(
        reader: &Reader<'_, O, S>,
        font: &'o Dict,
        encoded: Option<&Encoded<'o>>,
        budget: &mut Budget,
    ) -> Result<Decoder, Error>
    where
        O: Resolve<'o> + Streams,
        S: Sink<Fault> + ?Sized,
    {
        let written = font.get(b"ToUnicode");
        let cmap = match written {
            Some(written) => {
                let read = reader.decompressed(written, budget)?;
                read.map(|bytes| {
                    phase!(DEBUG, "to_unicode", bytes = bytes.len());
                    CMap::parse(&bytes, reader, budget)
                })
            }
            None => None,
        };
        if written.is_some() && cmap.is_none() {
            reader.tell(None, written, Fault::ToUnicode);
        }
        Ok(Decoder {
            to_unicode: cmap.is_some(),
            ..Decoder::new(reader, font, encoded, cmap.unwrap_or_default())
        })
    }

    fn new<'o, O, S>(
        reader: &Reader<'_, O, S>,
        font: &'o Dict,
        encoded: Option<&Encoded<'o>>,
        cmap: CMap,
    ) -> Decoder
    where
        O: Resolve<'o> + Streams,
        S: Sink<Fault> + ?Sized,
    {
        let Some(encoded) = encoded else {
            let name = font.get(b"Encoding").and_then(|e| reader.hop(e)?.as_name());
            let identity = matches!(name, Some(b"Identity-H" | b"Identity-V"));
            return Decoder {
                width: 2,
                ranged: !identity && cmap.has_codespace(),
                to_unicode: false,
                cmap,
                encoded: None,
                hyphen: false,
            };
        };
        let subtype = reader.name(font, b"Subtype");
        let type1 = !matches!(subtype.as_deref(), Some(b"TrueType" | b"Type3"));
        // PDFium reads `.notdef` as the space in what it reads as Type 1 of no symbols,
        // as it draws it (`CPDF_Type1Font::LoadGlyphMap`).
        let notdef_is_space = type1 && encoded.flags & SYMBOLIC == 0;
        // What PDFium leaves to a program is taken, where that isn't read, for what's
        // like most programs' own encodings by the font's name.
        let bare = encoded.base_font.as_deref().map(|name| match name.get(6) {
            Some(b'+') => &name[7..],
            _ => name,
        });
        let by_name = match bare {
            Some(name) if name.starts_with(b"Symbol") => Some(Encoding::Symbol),
            // A foundry's says whose it is after (`ZapfDingbatsITC`).
            Some(name) if name.starts_with(b"ZapfDingbats") || name == b"Dingbats" => {
                Some(Encoding::ZapfDingbats)
            }
            _ => type1.then_some(Encoding::Standard),
        };
        let base = encoded.base.or(by_name);
        let dingbats =
            Some(Encoding::ZapfDingbats) == by_name || Some(Encoding::ZapfDingbats) == encoded.base;
        // A TrueType font named Symbol with no program, not said to be of no symbols,
        // reads by PDFium's table of codes, where others read by glyph names
        // (`CPDF_TrueTypeFont::LoadGlyphMap`).
        let by_table = !type1
            && subtype.as_deref() == Some(b"TrueType")
            && encoded.base == Some(Encoding::Symbol)
            && !encoded.embedded
            && encoded.flags & NONSYMBOLIC == 0;
        let hyphen = base == Some(Encoding::WinAnsi) && encoded.differences[0xAD].is_none();
        let encoded = (0..=255u8)
            .map(|code| match encoded.differences[code as usize] {
                Some(b".notdef") if notdef_is_space => Some(String::from(" ")),
                Some(n) => glyph_text(std::str::from_utf8(n).ok()?, dingbats),
                None => (by_table.then(|| symbol_table_greek(code)).flatten())
                    .map(String::from)
                    .or_else(|| base?.text(code)),
            })
            .collect();
        Decoder {
            width: 1,
            ranged: false,
            to_unicode: false,
            cmap,
            encoded: Some(encoded),
            hyphen,
        }
    }

    /// What of a simple font's codes' text is its program's, over what's by its name.
    fn take_own_text(&mut self, own: OwnText) {
        self.hyphen &= own.get(0xAD).is_none_or(Option::is_none);
        if let Some(encoded) = &mut self.encoded {
            for (slot, text) in encoded.iter_mut().zip(own) {
                if let Some(text) = text {
                    *slot = text;
                }
            }
        }
    }

    /// `s`'s codes as text, `missed` saying a code's it has none for: None when the font
    /// doesn't say the text of one of them.
    fn text(&self, s: &[u8], missed: impl Fn(u32) -> Option<String>) -> Option<String> {
        let mut out = String::new();
        let mut at = 0;
        while at < s.len() {
            let rest = &s[at..];
            let len = self.code_len(rest).clamp(1, rest.len());
            let code = number(&rest[..len]);
            at += len;
            match self.code_text(code) {
                Some(text) => out.push_str(&text),
                None => out.push_str(&missed(code)?),
            }
        }
        Some(out)
    }

    /// The text `code` is by its `/ToUnicode`.
    fn mapped_text(&self, code: u32) -> Option<Cow<'_, str>> {
        // With no `/ToUnicode` read, its CMap is one of nothing, which maps no code.
        self.to_unicode.then(|| self.cmap.get(code)).flatten()
    }

    /// The text `code` is: its `/ToUnicode` mapping, or its encoding's.
    fn code_text(&self, code: u32) -> Option<Cow<'_, str>> {
        if let Some(text) = self.mapped_text(code) {
            return Some(text);
        }
        Some(Cow::Borrowed(
            self.encoded.as_ref()?.get(code as usize)?.as_deref()?,
        ))
    }

    /// How many bytes the code `rest` starts with takes: the codespace range it's in, or
    /// the shortest one's, or the font's width.
    fn code_len(&self, rest: &[u8]) -> usize {
        if !self.ranged {
            return self.width;
        }
        self.cmap.code_len(rest).unwrap_or(self.width)
    }
}
