//! PDF font reader, text extractor, Standard 14 metrics, CMap interpreter, and glyph bounding-box
//! reader (ISO 32000-2, §9), matching PDFium's behavior as of chromium/8152; and, with `embed`, a
//! TrueType and CFF-outline OpenType font subsetter and embedder.
//!
//! `pdf-fonts` operates over any [`Resolve`](pdf_objects::Resolve) and
//! [`Streams`](pdf_objects::Streams) provider (such as a `pdf-structure` `&Reading` or
//! [`WithStreams`](pdf_objects::WithStreams)) without performing file I/O directly.
//!
//! # Core Concepts
//!
//! - **Font parsing & metrics ([`Font::read`]):** Splits strings into character codes
//!   ([`Font::codes`]) and resolves CIDs, widths, vertical metrics, glyph bounding boxes, and
//!   Unicode text across Type 1, MMType1, TrueType, Type 3, and Type 0 fonts, tracking estimated
//!   values in [`FontApprox`]. Each entry is read by the [`Rules`](pdf_objects::Rules) a read
//!   is given: ISO 32000-2's, each value through its chain of references and of the type the
//!   standard gives it, or PDFium's, as the getter PDFium reads it with reads it.
//! - **Caching ([`Fonts`], [`FontScope`]):** Shares parsed fonts across pages while charging
//!   what each cost to each page's budget, and keeps none its budget cut short. A font's
//!   faults are kept for a caller whose sink wants them, and told again at each use
//!   ([`Fonts::get_with`]). It reads every font by PDFium's rules, for the callers that draw
//!   text as PDFium does.
//! - **Page text extraction ([`shown`]):** Walks page content streams and nested Form XObjects
//!   (up to [`FORM_DEPTH`](pdf_content_streams::FORM_DEPTH) deep, a unit of the budget's work
//!   each draw) in content order, reporting skipped or undecodable streams in [`Unread`].
//! - **Encodings & Standard 14 fonts ([`Encoding`], [`Std14`]):** Maps codes and glyph names to
//!   Unicode ([`glyph_text`], [`name_code_point`], [`cp1252`]), resolves Standard 14 fonts and
//!   PDFium aliases ([`Std14::named`]) with Adobe metrics, and builds Standard 14 font
//!   dictionaries ([`Std14::dict`]) and encoded strings ([`Std14::codes`], [`Encoding::code`],
//!   refusing unmapped characters via [`Unencodable`]).
//! - **Font embedding (the `embed` module, with the `embed` feature):** Opens a TrueType
//!   program, or an OpenType one whose outlines are CFF's, for embedding, encodes strings as
//!   two-byte codes for a Type 0 font over `/Identity-H` (each the glyph's number in the
//!   program, unshaped), records the glyphs a document draws with their text, and writes the
//!   font: its program subset to those glyphs as `/FontFile2` (ISO 32000-2, 9.9), with `/W`
//!   and `/CIDToGIDMap`, or a CFF program's as `/FontFile3` keyed by those numbers, with `/W`;
//!   a descriptor and a `/ToUnicode` CMap; as `pdf-objects` values.
//!
//! Spec departures emit [`Fault`]s to a [`Sink`](pdf_objects::fault::Sink) (skipped when `()` is
//! passed). Reads spend the caller's [`Budget`](pdf_objects::limits::Budget), from pdf-objects'
//! [`Bounds`](pdf_objects::limits::Bounds), and stop at the crate's constants ([`CMAPS`],
//! [`FONT_FUEL`], [`GLYPH_FUEL`], [`COMPOSITE_GLYPHS`], [`COMPOSITE_DEPTH`], [`OUTLINE_COMMANDS`])
//! without panicking: a
//! font's streams, what drawing its glyphs costs and what a CFF program's charset and encoding
//! keep are charged to its memory, a Type 1 program's scan, a CFF program's reading and its CMaps'
//! and CharProcs' lexing to its work. They fail only when the budget's memory
//! runs out ([`Error::Budget`]) or the underlying provider fails, a stream past the budget's
//! `stream_bytes` among it ([`Error::Unreadable`]); a Type 1 or CFF program past its work is
//! read as none ([`FontProgram::Capped`]). `pdf-objects` and `pdf-content-streams` are
//! re-exported at [`pdf_objects`] and [`pdf_content_streams`].
//!
//! # Cargo Features
//!
//! - **`programs`** *(default)*: Parses embedded TrueType and Type 1 font programs via
//!   `skrifa`, and a CFF program via `cff-font` as PDFium reads it, its charset, encoding
//!   and CIDs and its glyphs' Type 2 charstrings, drawn as PDFium draws them, for
//!   [`Font::char_box`], vector glyph contours ([`Font::outline`], [`Font::outline_status`],
//!   [`FallbackProgram`]), fallback heights, and program character mappings ([`FontProgram`]).
//!   [`Font::read_for_text`] and [`Fonts::for_text`] skip program parsing, while
//!   [`Fonts::for_rendering`] retains simple-font faces for contour extraction.
//! - **`predefined-cmaps`** *(optional)*: Bundles Adobe's predefined CJK CMaps via `hayro-cmap`
//!   (otherwise reporting [`Fault::PredefinedNotBuilt`]).
//! - **`tracing`** *(optional)*: Emits numeric `tracing` spans over font reads, program/CMap/CharProc
//!   parsing, [`shown`] walks, and (with `embed`) font writes.
//! - **`embed`** *(optional)*: Opens a TrueType program, or an OpenType one whose outlines are
//!   CFF's, for embedding (the `embed` module): the codes text is drawn in, the glyphs a
//!   document draws, and the font written as a Type 0 font over `/Identity-H`, its program cut
//!   to them, a TrueType one's via `subsetter` and a CFF one's via `cff-font` within the call's
//!   budget, read through `skrifa`. CFF2 and bitmap-only programs are refused. Independent of
//!   `programs`, which is the reading's.
//!
//! # Example
//!
//! Read `Arial,Bold` (mapped to `Helvetica-Bold`) with a `/ToUnicode` CMap stream and verify
//! budget accounting on capped streams:
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_fonts::pdf_objects::limits::Bounds;
//! use pdf_fonts::pdf_objects::{
//!     Object, ObjectId, Rules, Stream, Unreadable, Why, WithStreams, dict,
//! };
//! use pdf_fonts::{Error, Font};
//!
//! // Helvetica-Bold, by a name PDFium takes for it, its /ToUnicode object 1.
//! let font = dict! {
//!     "Subtype" => Object::name("Type1"), "BaseFont" => Object::name("Arial,Bold"),
//!     "Encoding" => Object::name("WinAnsiEncoding"), "ToUnicode" => Object::reference(1),
//! };
//! let cmap = b"1 begincodespacerange <00> <FF> endcodespacerange\n\
//!     1 beginbfchar <01> <FB01> endbfchar";
//! let stream = Stream::new(dict! {}, cmap.to_vec());
//! let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(stream))]);
//!
//! // Its objects, and its streams' data as they hold it.
//! let streams = WithStreams::new(&objects, |id, _| {
//!     let data = objects.get(&id).and_then(Object::as_stream);
//!     let data = data.and_then(|stream| stream.data.bytes()).map(<[u8]>::to_vec);
//!     data.ok_or_else(|| Unreadable::new(id, Why::Damaged, "no such stream"))
//! });
//! let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
//! let mut faults = Vec::new();
//! let read = Font::read(streams, &font, Rules::Iso, &mut budget, &mut faults).unwrap();
//! assert!(faults.is_empty());
//! assert_eq!(budget.memory_used(), cmap.len());
//!
//! // Adobe's widths; the /ToUnicode's text, then WinAnsiEncoding's; heights guessed.
//! assert_eq!(read.width(u32::from(b'A')), 722.0);
//! assert_eq!(read.codes(b"\x01A\x80").count(), 3);
//! assert_eq!(read.text(b"\x01A\x80").as_deref(), Some("\u{FB01}A€"));
//! assert!(read.approx().heights);
//!
//! // A stream past the reading's bounds is the caller's to know, the budget kept.
//! let capped = WithStreams::new(&objects, |id, _| {
//!     Err(Unreadable::new(id, Why::Bounds, "past the reading's bounds"))
//! });
//! let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
//! let error = Font::read(capped, &font, Rules::Iso, &mut budget, &mut ()).unwrap_err();
//! assert!(matches!(error, Error::Unreadable(u) if u.why == Why::Bounds));
//! assert_eq!(budget.memory_used(), 0);
//! ```
//!
//! The metrics and the glyph lists are Adobe's, each under its own terms, in the file
//! itself. [`Std14::NOTICE`] is the metrics' notice, for a binary's list of notices.
//! What's taken from FreeType (its `cmap` format 2 and 4 readings and its tricky fonts' and
//! extra glyph names' tables, in `src/program.rs`) is under `FTL.TXT`. The README says what
//! that is, and what a binary must carry of it and of what the features pull in.

pub use pdf_content_streams;
pub use pdf_objects;

pub use encoding::{Encoding, cp1252, glyph_text, name_code_point};
pub use error::Error;
pub use fault::{Fault, FaultKind};
pub use font::{
    Codes, Descendant, FallbackProgram, Font, FontApprox, FontKind, FontMetrics, FontProgram,
    FontStyle, GlyphBox, OutlineOutcome, OutlineVerb, Type3Glyph, VerticalMetrics,
};
pub use fonts::{FontId, FontScope, Fonts};
pub use glyphless::GlyphlessFont;
pub use limits::{
    CMAPS, COMPOSITE_DEPTH, COMPOSITE_GLYPHS, FONT_FUEL, GLYPH_FUEL, OUTLINE_COMMANDS,
};
pub use shown::{Shown, ShownString, Unread, shown};
pub use std14::{Std14, Unencodable};

mod afm;
#[cfg(any(feature = "programs", feature = "embed"))]
mod cff;
mod cmap;
#[cfg(feature = "embed")]
pub mod embed;
mod encoding;
mod error;
mod fault;
#[cfg(any(test, fuzzing))]
mod fixture;
mod font;
mod fonts;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
pub mod glyphless;
#[cfg(test)]
mod hygiene;
mod kinds;
mod limits;
mod phases;
mod predefined;
#[cfg_attr(not(feature = "programs"), path = "no_program.rs")]
mod program;
mod reader;
mod shown;
mod std14;
#[cfg(test)]
mod tests;
#[cfg_attr(not(feature = "programs"), allow(dead_code))]
mod type1;

/// The README's example, run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
