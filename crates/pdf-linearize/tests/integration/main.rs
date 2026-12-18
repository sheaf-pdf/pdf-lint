//! Integration tests for `pdf-linearize` (outside the ignored `qpdf` suite),
//! consolidated into a single test binary so builds link two executables
//! (`integration` and `qpdf`) instead of seven.

#[path = "../cases/mod.rs"]
mod cases;
#[cfg(feature = "family")]
#[path = "../written/mod.rs"]
mod written;

#[cfg(feature = "family")]
mod check;
#[cfg(feature = "family")]
mod encrypted;
mod engine;
mod facts;
#[cfg(feature = "family")]
mod family;
#[cfg(feature = "family")]
mod pdfium;
