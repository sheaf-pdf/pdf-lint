//! A form's XFA copy, read and never written (`xfa`): the packets of the
//! form's `/XFA` (ISO 32000-1, §12.7.8; ISO 32000-2, §12.7.3, Table 224, and
//! Annex K, which deprecates it).
//!
//! A hybrid form holds each field twice: in `/AcroForm /Fields`, which
//! [`Form`](crate::Form) reads, and in XFA's own XML, a template and its data.
//! [`Packets::read`] finds the packets, each an XML document or a piece of
//! one, by name, and decodes none until its [`data`](Packet::data) is asked
//! for. Which there are goes by the [`Rules`](pdf_objects::pdf_tokenizer::Rules)
//! given: by PDFium's, those `FPDF_GetXFAPacketCount` counts as of
//! chromium/8152.

#[cfg(any(test, fuzzing))]
pub(crate) mod fuzz;
mod packets;
#[cfg(test)]
mod tests;

pub use packets::{Packet, Packets};

/// The most bytes of a name a `Debug` prints.
const SHOWN: usize = 64;
