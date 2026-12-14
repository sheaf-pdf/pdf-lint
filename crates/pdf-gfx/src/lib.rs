//! PDF 2D geometry, bounded graphics and text state interpreter, content
//! re-encoder, and vector/text canvas (ISO 32000-2, §8–§9, §11, §14.6),
//! matching PDFium's content interpretation rules as of chromium/8152.
//!
//! `pdf-gfx` operates over decoded content streams ([`Concat`](pdf_content_streams::Concat)) and any
//! [`Resolve`](pdf_objects::Resolve) + [`Streams`](pdf_objects::Streams)
//! provider without performing file I/O, image pixel decoding, or rasterization.
//!
//! # Core Concepts
//!
//! - **2D geometry & page coordinate spaces ([`Point`], [`Rect`], [`Quad`], [`Matrix`], [`Rotation`], [`PageGeom`]):**
//!   Exact quarter-turn rotations, affine placement ([`Matrix::onto`]), and
//!   closed-form transforms between PDF PageSpace (`y` up, before `/Rotate`)
//!   and viewer ViewSpace (`(0, 0)` at top-left, `y` down, after `/Rotate`).
//! - **Bounded content & Form XObject interpreter ([`interpret`], [`interpret_with`], [`Event`], [`State`]):**
//!   Steps through content streams and nested Form XObjects (`Do`), tracking
//!   the CTM stack (`q`/`Q`/`cm`), line style, active color spaces & patterns,
//!   `ExtGState` parameters (`gs`), paths & stroked bounds ([`PathDrawn`],
//!   [`Seg`]), path/text/form clipping ([`Clip`]), placed images & effective
//!   DPI ([`ImageDrawn`]), shadings ([`ShadingDrawn`]), marked content
//!   ([`Mark`], [`Marks`]), and placed text glyphs ([`TextShow`], [`Glyph`]),
//!   spending the call's [`Budget`](pdf_objects::limits::Budget) across the
//!   page and every form it draws (its work on operators, glyphs, path
//!   segments and content interpreted, its memory on what's decompressed and
//!   held) and stopping forms at
//!   [`FORM_DEPTH`](pdf_content_streams::FORM_DEPTH), saved states at
//!   [`STATES`] and marked content at [`MARKED`].
//! - **Position-independent content re-encoding ([`encode`], [`encode_with`], [`EncodedPage`]):**
//!   Rewrites relative line-moving text operators (`Td`, `TD`, `T*`, `'`, `"`)
//!   into standalone `Tm` + `Td` pairs so lines no longer depend on `TL` or
//!   earlier lines, while round-tripping every placed glyph, path, clip, and
//!   mark bit-for-bit.
//! - **Vector, XObject & text canvas ([`Canvas`], [`TextPiece`]):**
//!   Builds new content streams with scoped `q`/`Q` state, inset borders in
//!   the five border styles of ISO 32000-2, §12.5.4 ([`Canvas::box_border`]
//!   with [`BoxBorder`] and [`BoxBorderStyle`]: solid, dashed, beveled, inset,
//!   underline), rounded rectangles, ellipses, placed images/Form XObjects, and
//!   `TJ`-kerned text over [`ContentWriter`](pdf_content_streams::ContentWriter).
//! - **Default appearance strings ([`DefaultAppearance`]):**
//!   Parses a `/DA` string (ISO 32000-2, §12.7.4.3), spending a
//!   [`Budget`](pdf_objects::limits::Budget) as content's lexer does, into
//!   its font resource name and size (`Tf`, with a size of exactly `0` kept
//!   as auto-size), device color, and
//!   text-state scalars (`Tc`, `Tw`, `Tz`, `TL`, `Tr`, `Ts`), and writes it
//!   back deterministically,
//!   so annotations and form fields share one reader and writer.
//! - **Positioned text page, search & multiline layout (`text-layout` feature):**
//!   `TextPage` assembles placed glyphs into reading-order lines with synthetic
//!   spaces and line breaks, faux-bold deduplication, `/ActualText` replacement,
//!   `unicode-bidi` visual-to-logical reordering, soft-hyphen detection,
//!   selection quads, hit-testing, and search; `layout_text` and
//!   `Canvas::text_box` wrap, align, justify, auto-size, and comb-place UTF-8
//!   text over `Std14`, `Font`, `FontEncoder`, or, with `embed`, an embedded
//!   TrueType or CFF-outline OpenType program (`pdf_fonts::embed::Program`, or
//!   `ProgramFont`, which records the glyphs it encodes); in one font or a
//!   `FontSet` of several (`WithFallback`), each character, or grapheme cluster
//!   through `unicode-segmentation`, drawn in the first face that has all of it
//!   (`face_for`), and each line's runs in each face drawn under its own
//!   resource (`Canvas::draw_layout_in`, `Canvas::text_box_in`).
//!
//! # Cargo Features
//!
//! - **`programs`** *(default)*: Forwards `pdf-fonts/programs` so embedded
//!   TrueType, Type 1, CFF, and OpenType glyph outlines tighten [`Glyph::quad`]
//!   boxes.
//! - **`text-layout`** *(default)*: Enables `TextPage` reading-order assembly,
//!   `unicode-bidi` reordering, selection quads, search, and multiline/box
//!   `layout_text` / `Canvas::text_box` / `Canvas::text_box_in` drawing, in
//!   one font or several, a character or a `unicode-segmentation` grapheme
//!   cluster at a time.
//! - **`predefined-cmaps`** *(optional)*: Forwards `pdf-fonts/predefined-cmaps`
//!   for bundled Adobe CJK CMaps and UCS-2 collections.
//! - **`embed`** *(optional)*: Forwards `pdf-fonts/embed`; with `text-layout`,
//!   a TrueType or CFF-outline OpenType program embedded in a document
//!   (`pdf_fonts::embed::Program`) is a `LayoutFont`, and `ProgramFont` lays
//!   text out in one, recording each glyph it encodes for the font written of
//!   them.
//! - **`tracing`** *(optional)*: Emits numeric `tracing` spans (byte lengths
//!   only; never file plaintext or names).
//!
//! # Example
//!
//! Draw a clipped banner and positioned text with [`Canvas`], then interpret
//! the resulting content stream and map a glyph box into viewer coordinates:
//!
//! ```
//! use std::collections::BTreeMap;
//! use std::ops::ControlFlow;
//!
//! use pdf_gfx::pdf_content_streams::{Color, Concat, Res, Reserved};
//! use pdf_gfx::pdf_fonts::{Fonts, Std14};
//! use pdf_gfx::pdf_objects::limits::Budget;
//! use pdf_gfx::pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams};
//! use pdf_gfx::{Canvas, Kind, Opts, PageGeom, Point, Rect, Rotation, interpret};
//!
//! // Draw a filled rectangle and a line of Helvetica text onto a Letter page.
//! let mut canvas = Canvas::new();
//! let font = Res::dict(Std14::Helvetica.dict()).unwrap();
//! canvas.with_state(|c| {
//!     c.clip_rect(Rect::from_xywh(36.0, 700.0, 200.0, 60.0));
//!     c.fill_color(Color::rgb8([230, 240, 255]));
//!     c.fill_rect(Rect::from_xywh(36.0, 700.0, 200.0, 60.0));
//! });
//! canvas.text_at(font, 12.0, Point::new(48.0, 720.0), b"Hello");
//! let (bytes, needs) = canvas.finish(&Reserved::default());
//!
//! // Bind the font resource generated by the canvas into `/Resources`.
//! let mut font_res = pdf_gfx::pdf_objects::Dict::new();
//! for need in &needs.0 {
//!     font_res.set(need.name.clone(), Std14::Helvetica.dict());
//! }
//! let mut res_dict = pdf_gfx::pdf_objects::Dict::new();
//! res_dict.set("Font", font_res);
//! let resources = Object::from(res_dict);
//!
//! // Interpret the stream with zero I/O and inspect the placed glyphs.
//! let objects = BTreeMap::<ObjectId, Object>::new();
//! let streams = WithStreams::new(&objects, |id, _| {
//!     Err(Unreadable::new(id, Why::Damaged, "no streams"))
//! });
//! let content = Concat::new(&[&bytes]);
//! let mut glyph_boxes = Vec::new();
//! let mut budget = Budget::default();
//! let summary = interpret(
//!     streams,
//!     &content,
//!     Some(&resources),
//!     &Fonts::default(),
//!     Opts::default(),
//!     &mut budget,
//!     |event| {
//!         if let Kind::Text(show) = event.kind {
//!             glyph_boxes.extend(show.glyphs().map(|g| g.quad.bounds()));
//!         }
//!         ControlFlow::Continue(())
//!     },
//! )
//! .unwrap();
//! assert_eq!(summary.glyphs, 5);
//! assert!(budget.work_used() >= 5);
//!
//! // Convert the first glyph's bounding box from PageSpace (`y` up) to ViewSpace (`y` down).
//! let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
//! let in_view = geom.to_view().apply_rect(glyph_boxes[0]);
//! assert!(in_view.y0 < 80.0);
//! ```

pub use pdf_color;
pub use pdf_content_streams;
pub use pdf_fonts;
pub use pdf_objects;
pub use pdf_semantics;

mod canvas;
mod clip;
mod da;
mod encode;
mod error;
mod fault;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
mod geom;
#[cfg(test)]
mod hygiene;
mod interp;
mod invisible_text;
#[cfg(feature = "text-layout")]
mod layout;
mod limits;
mod marked;
mod path;
mod phases;
#[cfg(all(feature = "embed", feature = "text-layout"))]
mod program;
mod reader;
mod state;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_bands;
mod text;
#[cfg(feature = "text-layout")]
mod wrap;
mod xobject;

pub use canvas::{BoxBorder, BoxBorderStyle, Canvas, TextPiece};
pub use clip::{Clip, ClipPart, ClipParts};
pub use da::DefaultAppearance;
pub use encode::{EncodedPage, encode, encode_with};
pub use error::{Error, Unwritable};
pub use fault::Fault;
pub use geom::{Matrix, PageGeom, PageSize, Point, Quad, Rect, Rotation};
pub use interp::{At, Event, Forms, Kind, Opts, Summary, Wants, interpret, interpret_with};
pub use invisible_text::{
    CoordSpace, InvisibleTextLayer, InvisibleTextOpts, InvisibleTextReport, MarkedLayer,
    PlacedLine, PlacedWord, StripOpts, StripTarget, StrippedPage, StrippedStreams, TextOrder,
    detect_invisible_text, detect_invisible_text_with, emit_invisible_text,
    emit_invisible_text_lines, group_words_into_lines, strip_invisible_text,
    strip_invisible_text_with, write_invisible_text, write_invisible_text_lines,
};
#[cfg(feature = "text-layout")]
pub use layout::{PageChar, SearchOpts, TextLine, TextMatch, TextPage, TextPageOpts};
pub use limits::{Cap, MARKED, STATES};
pub use marked::{Mark, MarkProps, Marks, MarksIter};
pub use path::{PathDrawn, Seg};
#[cfg(all(feature = "embed", feature = "text-layout"))]
pub use program::ProgramFont;
pub use state::{
    ActiveColorSpace, BlendState, ColorValues, DashPattern, RenderingIntent, SoftMask,
    SoftMaskKind, SoftMaskParams, State, TextState,
};
pub use text::{Glyph, Glyphs, TextShow};
#[cfg(feature = "text-layout")]
pub use wrap::{
    FontEncoder, FontSet, LaidOutCell, LaidOutLine, LaidOutRun, LaidOutText, LayoutFont, TextAlign,
    TextBoxError, TextBoxStyle, UnencodableChar, VerticalAlign, WithFallback, WrapMode, face_for,
    layout_text,
};
pub use xobject::{
    FormHeader, FormUse, ImageDrawn, ImageOf, Refused, ShadingDrawn, TransparencyGroup, UseId,
};

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
