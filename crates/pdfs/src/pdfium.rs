//! Thin `#![forbid(unsafe_code)]` [`RenderBackend`](crate::RenderBackend)
//! adapter over [`pdfium_render`] (`=0.9.6`, `thread_safe`, `pdfium_8125`),
//! enabled by the additive `pdfium` Cargo feature.
//!
//! Lets callers share one [`pdfium_render::prelude::Pdfium`] instance across
//! the process and swap between [`Pdf`](crate::Pdf) /
//! [`RustBackend`](crate::RustBackend) and [`PdfiumBackend`] behind
//! `&dyn RenderBackend`, each opened from the same
//! [`ByteSource`](pdf_structure::read::ByteSource). The adapter holds one
//! process-wide lock over PDFium across each of its operations, which a host
//! making PDFium calls of its own holds too ([`PdfiumBackend::lock`]). A
//! document it opens is a [`PdfiumDoc`] ([`PdfiumBackend::open_doc`]), whose
//! PDFium document a host asks itself ([`PdfiumDoc::document`]), so a
//! document drawn and asked about is opened once.
//!
//! PDFium reads the file itself: nothing of the family's reader, its rules,
//! its fault sinks or its bounds beyond a pixmap's size applies to a document
//! opened here.
//!
//! # Dynamic Linking & Semver Notes
//!
//! - `pdfs/pdfium` binds `libpdfium` dynamically at runtime (it is not
//!   compatible with `pdfium-render/static`).
//! - `pdfium-render` `=0.9.6` binds PDFium's `8125` C ABI (`pdfium_8125`, the
//!   latest ABI feature shipped in `0.9.6`), which is ABI-compatible with the
//!   workspace's pinned `chromium/8152` `libpdfium` build; pinning `=0.9.6` and
//!   naming `pdfium_8125` explicitly prevents a patch upgrade from advancing
//!   eager symbol bindings past `8152`.
//! - This module re-exports [`pdfium_render`], so upgrades to `pdfium_render`
//!   are semver-significant when the `pdfium` feature is enabled.

mod backend;

pub use backend::{Error, LoadFailure, PdfiumBackend, PdfiumDoc, PdfiumLock};
pub use pdfium_render;
