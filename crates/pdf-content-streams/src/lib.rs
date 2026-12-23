//! PDF content stream lexer, operator parser, page analyzer, writer, and byte-preserving splicer
//! (ISO 32000-2, §7.8.2), matching PDFium's parsing rules as of chromium/8152.
//!
//! `pdf-content-streams` operates on decoded stream bytes and resource dictionaries (or any
//! `Streams` / `Resolve` provider) without performing file I/O directly.
//!
//! # Core Concepts
//!
//! - **Tokens & operations ([`tokens`](fn@tokens), [`operations`](fn@operations), [`Operand`]):**
//!   Lexes tokens and operator/operand sequences with byte spans, deferring operand decoding until
//!   requested ([`name`], [`object`]). [`Operator`] and [`State`] type ISO 32000-2 Annex A
//!   operators and graphics-object state transitions, while [`fault`] reports ISO 32000-2
//!   departures to a caller-supplied sink.
//! - **Inline images ([`InlineImage`], [`ResCx`]):** Sizes unfiltered inline images via resource
//!   color space component counts ([`ResCx::read`]), decodes Flate and LZW inline images via
//!   `pdf-filters` to PDFium's stop point, optionally decodes DCT and CCITTFax ends with the
//!   `image-ends` feature ([`CodedEnds`]), and expands inline key/value abbreviations into
//!   a standard dictionary ([`InlineImage::to_dict`], [`expand_inline_key`],
//!   [`expand_inline_value`]).
//! - **Multi-stream pages ([`Join`], [`Concat`], [`contents`](fn@contents)):** Joins a page's
//!   `/Contents` streams ([`Join::push_from`], [`Join::push_contents`]) while mapping spans back
//!   to individual streams ([`Pos`], [`SpanAcross`]) and recording undecodable streams
//!   ([`Concat::undecoded`]); [`contents`](fn@contents) lists the streams a `/Contents` names,
//!   decoding none, for a reader that joins them itself or wants their numbers alone.
//! - **Page analysis ([`balance`](fn@balance), [`marked`](fn@marked), [`names_used`], [`kept`]):**
//!   Analyzes `q`/`Q` balance, marked-content sequences, and referenced resource names.
//! - **Writing & splicing ([`ContentWriter`], [`splice`](fn@splice), [`splice_each`], [`without_keys`]):**
//!   Writes content streams with collision-free deferred resource naming ([`Res`], [`Reserved`]),
//!   writes each resource into a pdf-objects object store once a file ([`Res::object_in`]) and
//!   binds what content draws with into its `/Resources` ([`ResourceNeeds::bound`],
//!   [`ResourceNeeds::bind`]), and removes byte ranges from existing streams only when downstream
//!   graphics state is unaffected.
//!
//! Every pass spends the call's [`Budget`](pdf_objects::limits::Budget), from pdf-objects'
//! [`Bounds`](pdf_objects::limits::Bounds), and stops at the crate's constants ([`OPERANDS`],
//! [`DEPTH`], [`VALUES`], [`SPACE_VALUES`]) without panicking; an iterator owns the budget it's
//! handed and gives it back ([`Operations::into_budget`]). `Debug` output is bounded, strings,
//! operands and image data by their length, and a fault's words quote content escaped and cut
//! at 40 bytes, one line whatever it holds. `pdf-objects` and `pdf-color` are re-exported at
//! [`pdf_objects`] and [`pdf_color`].
//!
//! # Cargo Features
//!
//! All optional and disabled by default:
//!
//! - **`image-ends`**: Decodes DCT (`zune-jpeg`) and CCITTFax (`ccitt`) inline images when
//!   requested via [`CodedEnds`].
//! - **`simd`**: Enables runtime SIMD acceleration in `memchr`, `twox-hash`, and `zune-jpeg`.
//! - **`tracing`**: Emits numeric `tracing` spans over page passes ([`balance`],
//!   [`marked`](fn@marked), [`names_used`], [`kept`]), splices ([`splice`](fn@splice),
//!   [`splice_each`], [`without_keys`], [`Spliced::streams`]), [`ContentWriter::named`], and
//!   resource reads ([`ResCx::read`], [`Reserved::read`]).
//!
//! # Example
//!
//! Join two page content streams from a reader and inspect operations, balance, and marked content:
//!
//! ```
//! use pdf_content_streams::pdf_objects::limits::{Bounds, Budget};
//! use pdf_content_streams::pdf_objects::{
//!     Object, ObjectId, Unreadable, Why, WithStreams, resolve_fn,
//! };
//! use pdf_content_streams::{
//!     CodedEnds, Join, Operator, Pos, Properties, ResCx, balance, marked,
//! };
//!
//! // A reader that gives streams 4 and 5, decoded.
//! let nothing = resolve_fn(|_: ObjectId| None::<&Object>);
//! let streams = WithStreams::new(nothing, |id: ObjectId, _limit: usize| match id.number {
//!     4 => Ok(b"q /Span <</MCID 0>> BDC BT (Hel".to_vec()),
//!     5 => Ok(b"lo) Tj ET EMC Q".to_vec()),
//!     _ => Err(Unreadable::new(id, Why::Damaged, "no such stream")),
//! });
//! // The call's budget, which a stream that fails to decode spends.
//! let (mut join, mut budget) = (Join::new(&Bounds::DEFAULT), Budget::default());
//! join.push_from(&streams, ObjectId::new(4, 0), &mut budget).unwrap();
//! join.push_from(&streams, ObjectId::new(5, 0), &mut budget).unwrap();
//! let page = join.finish();
//!
//! // Each operation, with the operands before it, spending the budget.
//! let res = ResCx::none();
//! let mut read = page.operations(&res, budget.take());
//! let ops: Vec<_> = read.by_ref().collect::<Result<_, _>>().unwrap();
//! budget = read.into_budget();
//! let names: Vec<_> = ops.iter().map(|op| op.name()).collect();
//! assert_eq!(names, [&b"q"[..], b"BDC", b"BT", b"Tj", b"ET", b"EMC", b"Q"]);
//! assert_eq!(ops[3].operator(), Operator::Show);
//!
//! // Operands are read when asked. Operand 0 is the last, as PDFium takes them.
//! assert_eq!(ops[1].arg(1).unwrap().name().as_deref(), Some(&b"Span"[..]));
//! let props = ops[1].arg(0).unwrap().object().unwrap();
//! let mcid = props.as_dict().and_then(|d| d.get(b"MCID"));
//! assert_eq!(mcid.and_then(Object::as_integer), Some(0));
//!
//! // The string runs from the first stream into the second, as in PDFium.
//! let shown = page.span(ops[3].range());
//! assert_eq!(shown.start, Pos { stream: 0, at: 27 });
//! assert_eq!(shown.end, Pos { stream: 1, at: 6 });
//!
//! // The page's `q`/`Q` balance, and its marked content.
//! let ends = CodedEnds::StandIn;
//! assert_eq!(balance(&page, &res, ends, &mut budget).unwrap().net, 0);
//! let lists = Properties::default();
//! let found = marked(&page, &lists, &res, ends, &mut budget).unwrap();
//! assert_eq!(found[0].tag, b"Span");
//! assert_eq!(found[0].span.to_string(), "stream 0 byte 2 to stream 1 byte 13");
//! ```

mod balance;
mod data;
#[cfg(feature = "image-ends")]
mod decoders;
mod error;
pub mod fault;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(test)]
mod hygiene;
mod inline;
pub mod iter;
mod kinds;
#[cfg(any(test, fuzzing))]
mod lim;
mod limits;
mod marked;
mod names;
mod operand;
mod operations;
mod operator;
mod page;
mod phases;
mod res;
mod scan;
mod splice;
mod state;
mod store;
mod tokens;
mod unprinted;
mod write;

/// pdf-objects, whose values operands are read as and property lists are
/// given in: named through it, they're the version this crate is built
/// with.
pub use pdf_objects;

/// pdf-color, which counts an inline image's color space's components:
/// named through it, it's the version this crate is built with.
pub use pdf_color;

pub use balance::{Balance, Isolation, balance};
pub use error::{Error, ErrorKind};
pub use inline::{ImageStream, InlineImage, ResCx, expand_inline_key, expand_inline_value};
pub use limits::{CodedEnds, DEPTH, FORM_DEPTH, OPERANDS, SPACE_VALUES, VALUES};
pub use marked::{Marked, MarkedEvent, MarkedNest, Properties, Props, marked};
pub use names::{Kept, NameSet, ResKind, kept, names_used};
pub use operand::{Elements, Operand, name, object};
pub use operations::{Operation, Operations, operations};
pub use operator::{Category, FillRule, Operands, Operator, Operators, Paint, Type};
pub use page::{Concat, Contents, Join, Pos, Pushed, SpanAcross, TooLarge, contents};
pub use res::{Res, ResBody, ResError, ResId, Unheld};
pub use splice::{Rewrite, SpliceError, Spliced, splice, splice_each, without_keys};
pub use state::State;
pub use store::renumber_placeholders;
pub use tokens::{Tok, Tokens, tokens};
pub use write::{
    Blend, Color, ContentWriter, GState, LineCap, LineJoin, Need, Reserved, ResourceNeeds,
    TextMode, write_number, write_string,
};

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests;
