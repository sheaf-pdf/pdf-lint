//! Zero-I/O PDF Image XObject and inline image (`BI..ID..EI`) decoder, mask
//! compositor, native-space pixel scrubber, and clean stream re-encoder
//! (ISO 32000-2, §7.4.6–§7.4.9, §8.9, §11.6.5), supporting both strict
//! ISO 32000-2 (`Rules::Iso`) and PDFium (`Rules::Pdfium`, as of
//! chromium/8152) policies.
//!
//! `pdf-images` operates over any [`Resolve`](pdf_objects::Resolve) +
//! [`Streams`](pdf_objects::Streams) provider without performing file I/O.
//! It re-exports [`pdf_objects`], [`pdf_color`], [`pdf_filters`],
//! [`pdf_content_streams`] and [`ccitt`] (also as [`pdf_ccitt`]) at the crate
//! root, so the types its API takes and gives can be named through it.
//!
//! # Core Concepts
//!
//! - **Two-tier decoding ([`RawImage`] and [`RgbaImage`]):**
//!   - **Tier 1 ([`RawImage`], [`SampleData`], [`decode_xobject_raw`], [`decode_inline_raw`], [`decode_stream_raw`]):**
//!     Extracts image samples in their native color space and bit depth
//!     (`1, 2, 4, 8, 16` bpc)—keeping bi-level `CCITTFaxDecode`, `JBIG2Decode`,
//!     and `/ImageMask` streams bit-packed—before `/Decode` mapping or color
//!     conversion.
//!   - **Tier 2 ([`RgbaImage`], [`decode_xobject`], [`decode_inline`], [`decode_stream`], [`RawImage::to_rgba8`]):**
//!     Applies `/Decode` intervals, evaluates colors through [`pdf_color`]'s
//!     [`PreparedSpace`](pdf_color::PreparedSpace), colors `/ImageMask`
//!     stencils, and composites explicit `/Mask` stencils, pre-`/Decode`
//!     color-key `/Mask` arrays, `/SMask` soft-mask streams with `/Matte`
//!     un-premultiplication, and `JPXDecode` `/SMaskInData` opacity channels
//!     into straight-alpha `RGBA8`.
//! - **All PDF image codecs ([`ImageCodec`]):**
//!   Supports raw/standard-filtered packed bitstreams, `DCTDecode` (`zune-jpeg`),
//!   `CCITTFaxDecode` ([`ccitt`]: its strict reading under `Rules::Iso`,
//!   and under `Rules::Pdfium` its reading of PDFium's, the image made of
//!   its rows as PDFium makes it, as of chromium/8152; each fault it meets a
//!   [`Fault::Fax`]), `JBIG2Decode` (`hayro-jbig2` with `/JBIG2Globals`), and
//!   `JPXDecode` (`hayro-jpeg2000` with `/SMaskInData` and embedded JP2
//!   color specifications). A fax image wider or taller than 65,535, or a
//!   `/Columns` past it, is decoded under `Rules::Iso` where the budget
//!   allows, the decoder's working rows charged to its memory; under
//!   `Rules::Pdfium` the limit is on the columns and rows PDFium's fax
//!   decoder is made with, no more than 65,535 of each, not on the image's
//!   own size, and an image PDFium draws nothing of is refused with
//!   [`Error::Refused`].
//! - **Redaction pixel scrubbing & clean re-encoding ([`RawImage::fill_rect_raw`], [`encode_raw_flate`], [`encode_rgba_flate`], [`encode_jpeg`]):**
//!   Scrubs rectangular regions directly in native sample space and re-encodes
//!   cleanly via `FlateDecode` + PNG `Sub` prediction (preserving `/Mask`,
//!   `/SMask`, and `/OC`) or pure-Rust baseline `DCTDecode` (`jpeg-encoder`)
//!   with no EXIF, XMP, IPTC, comment, or JBIG2 dictionary leakage.
//! - **Bilevel images as Group 4 ([`encode_ccitt_g4`], [`Bilevel`]):**
//!   Packed 1-bit rows become a `CCITTFaxDecode` Image XObject in Group 4
//!   (ITU-T T.6), coded by [`ccitt`], as a `/DeviceGray` image or an
//!   `/ImageMask` stencil, with the `/DecodeParms` that read it back. A
//!   [`Polarity`](ccitt::Polarity) says which bit value is black, and
//!   the image shows it black. Any `u32` width and height is written, but
//!   PDFium, and so Chrome, draws nothing of such an image wider or taller
//!   than 65,535 (as of chromium/8152).
//! - **A JPEG file passed through unchanged ([`wrap_jpeg`], [`wrap_jpeg_with`]):**
//!   A baseline or progressive JPEG's bytes become a `/DCTDecode` Image
//!   XObject as they are, nothing decoded and nothing encoded again, with
//!   `/Width`, `/Height`, `/ColorSpace` and `/BitsPerComponent` read from the
//!   frame header; a CMYK file's polarity is guessed from its Adobe segment
//!   or said by the caller ([`JpegCmyk`]). A JPEG a PDF reader won't decode
//!   (lossless, hierarchical, arithmetic-coded, 12-bit, two components) is
//!   refused with a typed [`JpegRefused`].
//! - **Bounded resources & third-party codec isolation ([`Budget`](pdf_objects::limits::Budget), [`Fault`]):**
//!   A decode spends the call's budget: every buffer it makes, the stream's
//!   decoded bytes, the samples, a codec's working planes and the `RGBA8`
//!   pixels, is charged to its memory before it's allocated, and a decode
//!   past it is refused with [`Error::Budget`]; one buffer past the
//!   budget's `stream_bytes` is refused with [`Error::TooLarge`], the
//!   budget left as it was. A codec's own format keeps its own limit (a
//!   JPEG's sides of 65,535; `JBIG2Decode`'s bitmaps, checked before
//!   `hayro-jbig2` allocates them). Internal panics in third-party decoders (`zune-jpeg`,
//!   `hayro-jpeg2000`, `hayro-jbig2`) are converted into
//!   [`Error::Codec`] via `std::panic::catch_unwind` under default
//!   `panic = "unwind"` builds (note that `panic = "abort"` binaries bypass
//!   unwind guards).
//!
//! # Example
//!
//! Encode a 4×4 RGB JPEG Image XObject, scrub a 2×2 redaction block in native
//! sample space, re-encode cleanly with `FlateDecode`, and evaluate to `RGBA8`:
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_images::pdf_filters::Level;
//! use pdf_images::pdf_objects::limits::Budget;
//! use pdf_images::pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams};
//! use pdf_images::{
//!     DecodeOptions, JpegColorSpace, decode_stream, decode_stream_raw, encode_jpeg,
//!     encode_raw_flate,
//! };
//!
//! // Build a clean 4x4 RGB JPEG Image XObject stream (solid red `[220, 40, 30]`).
//! let mut pixels = Vec::with_capacity(4 * 4 * 3);
//! for _ in 0..16 {
//!     pixels.extend_from_slice(&[220, 40, 30]);
//! }
//! let jpeg_xobj = encode_jpeg(&pixels, 4, 4, JpegColorSpace::Rgb, 95).unwrap();
//!
//! // Zero-I/O resolver with no indirect subsidiary streams.
//! let objects = BTreeMap::<ObjectId, Object>::new();
//! let provider = WithStreams::new(&objects, |id, _| {
//!     Err(Unreadable::new(id, Why::Damaged, "no indirect streams"))
//! });
//!
//! // Tier 1: decode native 8-bit RGB samples, scrub top-left 2x2 to black, and re-encode as Flate.
//! // The samples' 48 bytes are charged to the call's budget.
//! let mut budget = Budget::default();
//! let mut raw = decode_stream_raw(
//!     provider,
//!     &jpeg_xobj,
//!     None,
//!     &DecodeOptions::PDFIUM,
//!     &mut budget,
//! )
//! .unwrap();
//! assert!(budget.memory_used() >= 48);
//! raw.fill_rect_raw(0, 0, 2, 2, &[0, 0, 0]).unwrap();
//! let clean_flate = encode_raw_flate(&raw, None, Level::DEFAULT).unwrap();
//!
//! // Tier 2: evaluate the scrubbed Flate Image XObject to straight-alpha RGBA8.
//! let rgba = decode_stream(
//!     provider,
//!     &clean_flate.stream,
//!     None,
//!     &DecodeOptions::PDFIUM,
//!     &mut Budget::default(),
//! )
//! .unwrap();
//! assert_eq!(rgba.pixel(0, 0), Some([0, 0, 0, 255]));
//! assert!(rgba.pixel(3, 3).unwrap()[0] > 200);
//! ```

pub use ccitt;
/// [`ccitt`] under its compatibility alias: the same crate, so either path
/// names the same items.
pub use ccitt as pdf_ccitt;
pub use pdf_color;
pub use pdf_content_streams;
pub use pdf_filters;
pub use pdf_objects;

mod codecs;
mod encode;
mod error;
mod fault;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
mod header;
#[cfg(test)]
mod hygiene;
mod inline_chain;
mod limits;
mod phases;
mod rgba;
mod samples;
mod wrap;

pub use encode::{
    Bilevel, EncodedImage, JpegColorSpace, encode_ccitt_g4, encode_jpeg, encode_jpeg_bytes,
    encode_png_rgba8, encode_raw_flate, encode_rgba_flate,
};
pub use error::{EncodeError, Error, JpegRefused, ScrubError};
pub use fault::Fault;
pub use header::{ImageCodec, ImageMeta, MaskSpec, RenderingIntent, SMaskInData};
pub use rgba::{
    DecodeOptions, RgbaImage, decode_inline, decode_inline_raw, decode_inline_raw_with,
    decode_inline_with, decode_stream, decode_stream_raw, decode_stream_raw_with,
    decode_stream_with, decode_xobject, decode_xobject_raw, decode_xobject_raw_with,
    decode_xobject_with,
};
pub use samples::{RawImage, SampleData};
pub use wrap::{JpegCmyk, wrap_jpeg, wrap_jpeg_with};

#[cfg(test)]
mod doc_tests {
    use super::*;

    #[test]
    fn public_types_are_send_and_sync() {
        fn check<T: Send + Sync>() {}
        check::<Error>();
        check::<EncodeError>();
        check::<ScrubError>();
        check::<Fault>();
        check::<ImageCodec>();
        check::<ImageMeta>();
        check::<MaskSpec>();
        check::<SMaskInData>();
        check::<RenderingIntent>();
        check::<SampleData>();
        check::<RawImage>();
        check::<RgbaImage>();
        check::<DecodeOptions<'static>>();
        check::<EncodedImage>();
        check::<JpegColorSpace>();
        check::<Bilevel>();
        check::<JpegRefused>();
        check::<JpegCmyk>();
    }

    #[test]
    fn ccitt_and_pdf_ccitt_reexports_name_the_same_crate() {
        fn same<T>(_: fn(T) -> T, _: fn(T) -> T) {}
        fn id<T>(value: T) -> T {
            value
        }
        same(
            id::<crate::ccitt::Polarity>,
            id::<crate::pdf_ccitt::Polarity>,
        );
        same(
            id::<crate::ccitt::pdf::DecodeParms>,
            id::<crate::pdf_ccitt::pdf::DecodeParms>,
        );
    }

    #[test]
    fn readme_links_and_first_code_block_match_lib_rs() {
        let readme = include_str!("../README.md");
        let lib_rs = include_str!("lib.rs");
        let repository = env!("CARGO_PKG_REPOSITORY");
        for file in ["LICENSE-APACHE", "LICENSE-MIT"] {
            let link = format!("[{file}]({repository}/blob/main/{file})");
            assert!(
                readme.contains(&link),
                "{file}'s link isn't the repository's URL"
            );
        }
        assert!(!readme.contains("](../"), "a link climbs out of the crate");

        let readme_block = readme
            .split_once("```rust\n")
            .and_then(|(_, rest)| rest.split_once("\n```"))
            .map(|(code, _)| code)
            .expect("first ```rust block in README.md");

        let mut lib_lines = Vec::new();
        let mut inside = false;
        for line in lib_rs.lines() {
            let Some(doc) = line.strip_prefix("//!") else {
                if inside {
                    break;
                }
                continue;
            };
            let trimmed = doc.strip_prefix(' ').unwrap_or(doc);
            if !inside {
                if trimmed.starts_with("```") {
                    inside = true;
                }
            } else if trimmed == "```" {
                break;
            } else {
                lib_lines.push(trimmed);
            }
        }
        assert_eq!(lib_lines.join("\n"), readme_block);
    }

    #[test]
    fn debug_redacts_pixel_samples_and_buffers() {
        let secret_rgb = vec![
            0xDE_u8, 0xAD, 0xBE, 0xEF, 0xCA, 0xFE, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
        ];
        let stream = encode_jpeg(&secret_rgb, 2, 2, JpegColorSpace::Rgb, 90).unwrap();
        let objects =
            std::collections::BTreeMap::<pdf_objects::ObjectId, pdf_objects::Object>::new();
        let provider = pdf_objects::WithStreams::new(&objects, |id, _| {
            Err(pdf_objects::Unreadable::new(
                id,
                pdf_objects::Why::Damaged,
                "none",
            ))
        });
        let mut budget = pdf_objects::limits::Budget::default();
        let raw = decode_stream_raw(provider, &stream, None, &DecodeOptions::PDFIUM, &mut budget)
            .unwrap();
        let rgba = raw
            .to_rgba8(provider, &DecodeOptions::PDFIUM, &mut budget)
            .unwrap();

        let raw_dbg = format!("{raw:?}");
        let rgba_dbg = format!("{rgba:?}");
        assert!(raw_dbg.contains("sample_count: 12"), "{raw_dbg}");
        assert!(!raw_dbg.contains("222"), "{raw_dbg}");
        assert!(rgba_dbg.contains("byte_len: 16"), "{rgba_dbg}");
        assert!(!rgba_dbg.contains("255"), "{rgba_dbg}");
    }
}

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
