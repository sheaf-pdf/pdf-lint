//! Convenience re-exports for common PDF reading, rendering, and writing
//! workflows (`use pdfs::prelude::*;`).
//!
//! Includes `pdfs`'s primary entry points (`Pdf`, `Document`, `Page`, `Options`,
//! `open`, `from_bytes`, `standard_font`, `EmbeddedFont` with `embed`,
//! `RenderBackend` / `RenderedDoc` / `BackendError` / `Refusal` / `RustBackend`
//! with `raster`, and `PdfiumBackend` with `pdfium`) alongside
//! frequently used types from the re-exported crate family (`Rect`, `Std14`,
//! `Color`, `Paint`, `Password`, `Protection`, `Permissions`, `Encryption`,
//! `Object`, `Dict`, the `Bounds` a file is read under and the `Budget` a call
//! spends, `ImageDrawn`, `ImageOf`, `RawImage` / `RgbaImage` with
//! `images`, `Pixmap` / `RenderOpts` / `RenderSummary` / `Renderer` / `Viewport`
//! with `raster`, `ByteSource` / `Segments`, etc.), annotation builder
//! types (`BuiltAnnot`, `RedactMark`, `DefaultAppearance`, `Quadding`,
//! `QuadPoints`, `PaintStyle`), and what `Pdf::form` gives (`Form`, `Field`,
//! `FieldKind`, `FieldValue`).

#[cfg(feature = "embed")]
pub use crate::EmbeddedFont;
#[cfg(feature = "pdfium")]
pub use crate::PdfiumBackend;
#[cfg(any(unix, windows))]
pub use crate::open;
pub use crate::{
    AddedInvisibleText, Content, Document, Error, NamedFont, Options, Page, Pages, Pdf, Rect,
    ReplaceSummary, StripSummary, from_bytes, glyphless_font, standard_font,
};
#[cfg(feature = "raster")]
pub use crate::{BackendError, Refusal, RenderBackend, RenderedDoc, RustBackend};

pub use pdf_annots::{
    Annot, AnnotColor, AnnotFlags, AnnotMut, AnnotSubtype, BuiltAnnot, DefaultAppearance,
    FlattenOpts, FlattenTarget, PaintStyle, QuadPoints, Quadding, RedactMark, TextMarkupKind,
    TypedAnnot,
};
pub use pdf_content_streams::{Color, ContentWriter, Paint, Res};
pub use pdf_crypt::{Encoded, Password, Permissions, Protection};
pub use pdf_fonts::{Font, GlyphlessFont, Shown, ShownString, Std14, Unread};
pub use pdf_forms::{Field, FieldKind, FieldValue, Form};
pub use pdf_gfx::{
    Canvas, CoordSpace, EncodedPage, ImageDrawn, ImageOf, InvisibleTextLayer, InvisibleTextOpts,
    InvisibleTextReport, MarkedLayer, Matrix, PageGeom, PlacedLine, PlacedWord, Point, Quad,
    Rotation, StripOpts, StripTarget, StrippedPage, StrippedStreams, TextOrder,
};
#[cfg(feature = "text-layout")]
pub use pdf_gfx::{
    SearchOpts, TextAlign, TextBoxStyle, TextPage, TextPageOpts, VerticalAlign, WrapMode,
};
#[cfg(feature = "images")]
pub use pdf_images::{RawImage, RgbaImage};
pub use pdf_linearize::check::Verdict;
pub use pdf_objects::pdf_tokenizer::Rules;
pub use pdf_objects::version::Version;
pub use pdf_objects::{Bounds, Budget, Dict, Object, ObjectId, Why};
#[cfg(feature = "raster")]
pub use pdf_raster::{PixelFormat, Pixmap, RenderOpts, RenderSummary, Renderer, Viewport};
pub use pdf_semantics::action::{Action, OpenAction};
pub use pdf_semantics::dest::{Dest, DestFit, DestTable, ResolvedDest};
pub use pdf_semantics::files::{AfRelationship, EmbeddedFile, FileSpec, NewEmbeddedFile};
pub use pdf_semantics::info::Info;
pub use pdf_semantics::labels::{LabelRange, LabelStyle, PageLabels};
pub use pdf_semantics::ocg::{OcConfig, OcProperties, OcState, Ocg};
pub use pdf_semantics::outlines::{OutlineFlags, OutlineItem, OutlineNode};
pub use pdf_semantics::pages::PdfBox;
pub use pdf_semantics::viewer::{
    CatalogView, Direction, Duplex, PageLayout, PageMode, PrintScaling, ViewerPrefs,
};
pub use pdf_semantics::xmp::{Claims, Metadata};
pub use pdf_structure::Encryption;
pub use pdf_structure::read::{ByteSource, Segments};
