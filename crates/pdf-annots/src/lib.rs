//! PDF annotations, appearance placement, destinations, and actions
//! (ISO 32000-2, §12.3.2, §12.5, §12.6), matching both ISO 32000-2 rules and
//! PDFium's annotation and link resolution rules as of chromium/8152.
//!
//! `pdf-annots` operates over borrowed [`Dict`](pdf_objects::Dict) values and
//! any [`Resolve`](pdf_objects::Resolve) provider without performing file I/O.
//! Standalone annotation dictionaries, direct `/Annots` entries, and merged
//! Field+Widget dictionaries share the same [`Annot`] wrapper.
//!
//! # Core Concepts
//!
//! - **Page `/Annots` & `&Dict` inspection ([`Annot`], [`page_annots`], [`page_annots_with`],
//!   [`page_annots_each`], [`page_tabs`]):**
//!   - Walks page `/Annots` arrays under [`Rules::Iso`](pdf_objects::pdf_tokenizer::Rules::Iso)
//!     or [`Rules::Pdfium`](pdf_objects::pdf_tokenizer::Rules::Pdfium), decoding `/Subtype`
//!     ([`AnnotSubtype`]), `/Rect`, [`AnnotFlags`], [`AnnotColor`] (`/C`, `/IC`), [`Border`]
//!     (`/BS`, legacy `/Border`, `/BE`), [`AppearanceChars`] (`/MK`), [`DefaultAppearance`]
//!     (`/DA`, `pdf-gfx`'s shared parser and serializer, re-exported), and [`MarkupInfo`] (`/Subj`,
//!     `/CA`, `/CreationDate`, `/IRT`, `/Popup`); and, on any subtype, since files put them on
//!     others than the standard does, an author ([`Annot::author`], `/T`) and a review state
//!     ([`Annot::state`], `/StateModel` and `/State`).
//!   - [`page_annots_each`] reads on past an annotation that doesn't read, an [`UnreadAnnot`] in
//!     its place, where the other two fail with it; flattening reads so too
//!     ([`FlattenPlan::unread`]).
//!   - [`Annot::from_dict`] and [`Annot::from_dict_with`] inspect any `&Dict` directly (including
//!     merged Field+Widget dictionaries).
//!   - [`Border::read`] reads an annotation's border (`/BS`, legacy `/Border`, `/BE`) and nothing
//!     else of it, what [`Annot::border`] gives for the same dictionary, so a caller that reads a
//!     widget itself draws its border by the same rules and a cap on the rest of the annotation
//!     can't cost it the border.
//! - **Typed subtype payloads ([`TypedAnnot`]):**
//!   - Structured views for `Text` ([`TextAnnot`]), `Link` ([`LinkAnnot`]), `FreeText`
//!     ([`FreeTextAnnot`]), text markups ([`TextMarkupAnnot`], [`QuadPoints`]), `Line`
//!     ([`LineAnnot`]), `Square`/`Circle` ([`ShapeAnnot`]), `Polygon`/`PolyLine` ([`PolyAnnot`]),
//!     `Ink` ([`InkAnnot`]), `Stamp` ([`StampAnnot`]), `Caret` ([`CaretAnnot`]), `Popup`
//!     ([`PopupAnnot`]), `FileAttachment` ([`FileAttachmentAnnot`]), `Redact` ([`RedactAnnot`]),
//!     and `Widget` ([`WidgetAnnot`]).
//! - **Appearances & §12.5.5 placement ([`Appearances`], [`placement_matrix`], [`stream_placement_matrix`]):**
//!   - Resolves single-stream and state-subdictionary `/AP` (`/N`, `/R`, `/D`) entries against
//!     `/AS` (where there's none, under `Rules::Pdfium`, against `/V` and then `Off`, as PDFium
//!     does), and computes the exact `BBox * FormMatrix -> Rect` placement [`Matrix`](pdf_gfx::Matrix).
//! - **Destinations, actions & reply threads ([`Dest`], [`DestTable`], [`Action`], [`resolve_threads`]):**
//!   - Re-exports [`pdf_semantics::dest`] and [`pdf_semantics::action`] for explicit/named
//!     destinations and bounded `/A`, `/Next`, `/AA`, and `/OpenAction` chains, and resolves
//!     `/IRT` reply/group hierarchies, an `/IRT` that names its annotation by its `/NM`
//!     ([`ReplyTarget`]) as well as by reference, with effective [`MarkedState`] and
//!     [`ReviewState`] tracking.
//! - **Appearance synthesis, builders & zero-I/O flattening ([`SynthesizedAp`], [`BuiltAnnot`], [`AnnotMut`], [`plan_flatten`]):**
//!   - Deterministically synthesizes `/AP /N` (and `/Redact` `/RO`) Form XObjects over
//!     [`pdf_gfx::Canvas`] (FreeText and plain `/Square` borders in all five `/BS` styles: solid,
//!     dashed, beveled, inset, underline), constructs or mutates annotation dictionaries without
//!     file I/O, and plans graphics-state-isolated page flattening with collision-free
//!     `/Resources/XObject` names.
//!   - Writes each plan into an object store (pdf-objects'
//!     [`ObjectStore`](pdf_objects::store::ObjectStore), a document or an overlay of one):
//!     an appearance as a form of its own ([`SynthesizedAp::apply`]), a built annotation with its
//!     appearances onto a page ([`BuiltAnnot::apply`]), and a page's flattening
//!     ([`FlattenPlan::apply`]), what each draws with written once through a cache the caller
//!     keeps. The page is read by the read triage and everything before the first put, so an
//!     apply that fails changes nothing.
//!   - Draws a `/Caret`'s triangle, a `/FileAttachment`'s icon, and cloudy borders as scallops
//!     ([`synth_caret`], [`synth_file_attachment`], [`synth_cloud`], and [`synth_shape`] and
//!     [`synth_poly`] under `/BE /S /C`), their shapes public ([`caret_outline`],
//!     [`attachment_icon_strokes`], [`cloud_outline`], [`cloud_step`]) so a viewer that paints a
//!     mark itself paints the same numbers; and draws in place on request ([`ApRect`]), the
//!     form's `/BBox` the annotation's `/Rect`.
//!   - Binds a widget's appearances whole ([`AnnotMut::set_appearance_chars`] for `/MK`,
//!     [`AnnotMut::set_down_appearance`], [`AnnotMut::set_appearance_states`],
//!     [`AnnotMut::set_state_appearance`]): a check box's or a radio button's normal and down
//!     appearances under its on state's name and `Off`, a state not given left unwritten so an
//!     absent `/Off` stays absent, and `/MK`'s captions and colors set beside its icon.
//!   - Authors `/Redact` marks whole ([`RedactMark`], [`synth_redact`],
//!     [`BuiltAnnot::redact_mark`], [`BuiltAnnot::redact_quads`]): the mark and its `/RO` overlay
//!     drawn over each `/QuadPoints` quadrilateral, the overlay also bound as `/AP /R`, with
//!     [`AnnotMut`] setters for `/RO`, `/OverlayText`, and `/Repeat`.
//!   - Draws FreeText and redaction overlay text in Helvetica by default, or in any
//!     `pdf_gfx::LayoutFont` given (`text-layout` feature: `synth_free_text_with_font`,
//!     `synth_redact_with_font`, `BuiltAnnot::free_text_with_font`,
//!     `BuiltAnnot::redact_with_font`), such as a font embedded in the document for text beyond
//!     Helvetica's characters; a character the font can't draw is an error, with nothing built.
//!   - Flattening keeps `/Redact` marks on the page, undrawn, unless
//!     [`FlattenOpts::with_redactions`] asks for them: it never removes the content under a
//!     mark, so a mark painted onto the page would only look like a redaction.
//!   - Flattening a page of a tagged document marks what it draws as artifacts with
//!     [`FlattenOpts::with_artifact`]; the catalog says whether a document is tagged, so its
//!     caller does.
//!
//! # Quickstart
//!
//! Inspect a page's `/Link` and `/Highlight` annotations and resolve a named destination to its
//! 0-based target page index:
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_annots::pdf_objects::limits::Budget;
//! use pdf_annots::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_annots::pdf_objects::{Object, ObjectId, dict};
//! use pdf_annots::pdf_semantics::pages;
//! use pdf_annots::{AnnotFlags, DestFit, DestTable, TextMarkupKind, TypedAnnot, page_annots};
//!
//! let page1_id = ObjectId::new(3, 0);
//! let page2_id = ObjectId::new(4, 0);
//! let link_id = ObjectId::new(5, 0);
//! let mark_id = ObjectId::new(6, 0);
//!
//! let mut objects = BTreeMap::new();
//! objects.insert(
//!     ObjectId::new(2, 0),
//!     Object::from(dict! {
//!         "Type" => Object::name("Pages"),
//!         "Kids" => vec![Object::from(page1_id), Object::from(page2_id)],
//!         "Count" => 2,
//!         "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)],
//!     }),
//! );
//! let page1 = dict! {
//!     "Type" => Object::name("Page"),
//!     "Parent" => ObjectId::new(2, 0),
//!     "Annots" => vec![Object::from(link_id), Object::from(mark_id)],
//! };
//! objects.insert(page1_id, Object::from(page1.clone()));
//! objects.insert(
//!     page2_id,
//!     Object::from(dict! { "Type" => Object::name("Page"), "Parent" => ObjectId::new(2, 0) }),
//! );
//! objects.insert(
//!     link_id,
//!     Object::from(dict! {
//!         "Subtype" => Object::name("Link"),
//!         "Rect" => vec![Object::from(72), Object::from(700), Object::from(200), Object::from(720)],
//!         "F" => AnnotFlags::PRINT.bits() as i64,
//!         "Dest" => Object::text("intro"),
//!     }),
//! );
//! objects.insert(
//!     mark_id,
//!     Object::from(dict! {
//!         "Subtype" => Object::name("Highlight"),
//!         "Rect" => vec![Object::from(72), Object::from(650), Object::from(180), Object::from(664)],
//!         "QuadPoints" => vec![
//!             Object::from(72), Object::from(664), Object::from(180), Object::from(664),
//!             Object::from(72), Object::from(650), Object::from(180), Object::from(650),
//!         ],
//!         "T" => Object::text("Reviewer"),
//!     }),
//! );
//! let catalog = dict! {
//!     "Type" => Object::name("Catalog"),
//!     "Pages" => ObjectId::new(2, 0),
//!     "Names" => dict! {
//!         "Dests" => dict! {
//!             "Names" => vec![
//!                 Object::text("intro"),
//!                 Object::from(vec![Object::from(page2_id), Object::name("FitH"), Object::from(750)]),
//!             ],
//!         },
//!     },
//! };
//!
//! let mut budget = Budget::default();
//! let annots = page_annots(&objects, &page1, Some(page1_id), Rules::Pdfium, &mut budget).unwrap();
//! assert_eq!(annots.len(), 2);
//! assert!(annots[0].is_printable());
//!
//! // Resolve the Link's named destination ("intro") to page index 1.
//! let table = pages::pages(&objects, &catalog, Rules::Pdfium, &mut ()).unwrap();
//! let dests = DestTable::read(&objects, Some(&catalog), &table, Rules::Pdfium, &mut budget, &mut ()).unwrap();
//! let TypedAnnot::Link(link) = annots[0].typed() else { unreachable!() };
//! let resolved = dests.resolve(link.effective_dest().unwrap(), Rules::Pdfium, &mut ()).unwrap();
//! assert_eq!(resolved.page_index, 1);
//! assert_eq!(resolved.fit, DestFit::FitH { top: Some(750.0) });
//!
//! // Inspect the Highlight annotation's QuadPoints and author.
//! let TypedAnnot::TextMarkup(hl) = annots[1].typed() else { unreachable!() };
//! assert_eq!(hl.kind, TextMarkupKind::Highlight);
//! assert_eq!(hl.quad_points.len(), 1);
//! assert_eq!(annots[1].author(), Some("Reviewer"));
//! ```

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

pub use pdf_content_streams;
pub use pdf_fonts;
pub use pdf_gfx;
pub use pdf_objects;
pub use pdf_semantics;

mod annot;
mod ap;
mod apply;
mod build;
mod error;
mod fault;
mod flags;
mod flatten;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
mod geometry;
#[cfg(test)]
mod hygiene;
mod limits;
mod phases;
mod replies;
mod resolve;
mod style;
mod subtypes;
mod synth;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_apply;
#[cfg(test)]
mod tests_border;
#[cfg(test)]
mod tests_reading;
#[cfg(test)]
mod tests_setters;
#[cfg(test)]
mod tests_unread;

pub use annot::{
    Annot, AnnotState, MarkupInfo, TabOrder, UnreadAnnot, page_annots, page_annots_each,
    page_annots_with, page_tabs,
};
pub use ap::{
    AppearanceEntry, AppearanceMode, Appearances, placement_matrix, stream_placement_matrix,
};
pub use build::{AnnotMut, BuiltAnnot, push_page_annot};
pub use error::Error;
pub use fault::Fault;
pub use flags::AnnotFlags;
pub use flatten::{FlattenOpts, FlattenPlan, FlattenTarget, plan_flatten, plan_flatten_filtered};
pub use geometry::{attachment_icon_strokes, caret_outline, cloud_outline, cloud_step};
pub use limits::{Cap, REPLY_DEPTH};
pub use pdf_semantics::action::{Action, AdditionalActions, NamedAction, OpenAction};
pub use pdf_semantics::dest::{
    Dest, DestFit, DestNameKind, DestTable, ExplicitDest, PageTarget, ResolvedDest, resolve_dest,
};
pub use replies::{AnnotThread, MarkedState, ReplyKind, ReplyTarget, ReviewState, resolve_threads};
pub use resolve::QuadPoints;
#[doc(inline)]
pub use style::DefaultAppearance;
pub use style::{
    AnnotColor, AppearanceChars, Border, BorderStyle, LineEnding, PaintStyle, Quadding,
};
pub use subtypes::{
    AnnotSubtype, AttachmentIcon, CaretAnnot, CaretSymbol, FileAttachmentAnnot, FreeTextAnnot,
    FreeTextIntent, HighlightMode, InkAnnot, LineAnnot, LineIntent, LinkAnnot, PolyAnnot,
    PolyIntent, PolyKind, PopupAnnot, RedactAnnot, ShapeAnnot, ShapeKind, StampAnnot, StampName,
    TextAnnot, TextIcon, TextMarkupAnnot, TextMarkupKind, TypedAnnot, WidgetAnnot,
};
pub use synth::{
    ApRect, RedactMark, SynthesizedAp, synth_annot, synth_caret, synth_cloud,
    synth_file_attachment, synth_free_text, synth_ink, synth_line, synth_poly, synth_redact,
    synth_shape, synth_stamp, synth_text_markup, synth_text_note,
};
#[cfg(feature = "text-layout")]
pub use synth::{synth_free_text_with_font, synth_redact_with_font};
