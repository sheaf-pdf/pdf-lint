//! Integration tests for `pdfs`, consolidated into a single test binary so
//! feature-matrix builds link one executable instead of eight.

#[cfg(feature = "text-layout")]
mod annots;
#[cfg(feature = "embed")]
mod embed;
#[cfg(feature = "embed")]
mod embed_cff;
#[cfg(feature = "images")]
mod images;
mod invisible_text;
mod read;
#[cfg(feature = "signatures")]
mod signatures;
mod text;
mod write;
#[cfg(feature = "xfa")]
mod xfa;
