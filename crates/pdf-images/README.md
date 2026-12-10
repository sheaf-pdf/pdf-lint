# pdf-images

Zero-I/O PDF Image XObject and inline image (`BI..ID..EI`) decoder, mask compositor, native-space pixel scrubber, and clean stream re-encoder (ISO 32000-2, §7.4.6–§7.4.9, §8.9, §11.6.5), supporting both strict ISO 32000-2 (`Rules::Iso`) and PDFium (`Rules::Pdfium`, as of chromium/8152) policies.

`pdf-images` operates over any [pdf-objects](https://crates.io/crates/pdf-objects) `Resolve` + `Streams` provider without performing file I/O. It re-exports [pdf-objects](https://crates.io/crates/pdf-objects), [pdf-color](https://crates.io/crates/pdf-color), [pdf-filters](https://crates.io/crates/pdf-filters), [pdf-content-streams](https://crates.io/crates/pdf-content-streams), and [ccitt](https://crates.io/crates/ccitt) (also as `pdf_ccitt`) at the crate root.

## Core Concepts

- **Two-tier decoding (`RawImage` and `RgbaImage`):**
  - **Tier 1 (`RawImage`, `SampleData`, `decode_xobject_raw`, `decode_inline_raw`, `decode_stream_raw`):** Extracts image samples in their native color space and bit depth (`1, 2, 4, 8, 16` bpc)—keeping bi-level `CCITTFaxDecode`, `JBIG2Decode`, and `/ImageMask` streams bit-packed—before `/Decode` mapping or color conversion.
  - **Tier 2 (`RgbaImage`, `decode_xobject`, `decode_inline`, `decode_stream`, `RawImage::to_rgba8`):** Applies `/Decode` intervals, evaluates colors through `pdf-color`'s `PreparedSpace` (`Rules::Iso` or `Rules::Pdfium`), colors `/ImageMask` stencils, and composites explicit stencil `/Mask`s, pre-`/Decode` integer color-key `/Mask` arrays, `/SMask` soft-mask streams with `/Matte` un-premultiplication, and `JPXDecode` `/SMaskInData` opacity channels into straight-alpha `RGBA8`.
- **All PDF image codecs (`ImageCodec`):**
  - Uncompressed and standard-filtered (`FlateDecode`, `LZWDecode`, `ASCII85Decode`, `ASCIIHexDecode`, `RunLengthDecode`) packed bitstreams (`1, 2, 4, 8, 16` bpc).
  - `DCTDecode` (`zune-jpeg`): 8-bit grayscale, RGB, YCbCr, CMYK, and Adobe `APP14` YCCK with `/ColorTransform` support.
  - `CCITTFaxDecode`: Group 4 (`K < 0`), Group 3 one-dimensional (`K == 0`) and mixed (`K > 0`), with `/BlackIs1`, `/EncodedByteAlign`, `/EndOfLine`, `/EndOfBlock`, `/Rows` and `/DamagedRowsBeforeError`. Under `Rules::Iso`, by [ccitt](https://crates.io/crates/ccitt)'s strict reading (ISO 32000-2, 7.4.6), which corrects nothing: a row that can't be read ends the image's rows, those before it standing and the rest white (`Fault::TruncatedFax`), but in Group 3 with end-of-line codes, where `/DamagedRowsBeforeError` lets the decoder replace that many damaged rows; a fault before any row is `Error::Codec`. Each fault the decoder meets, of damage or of data that says less than its dictionary promises (no end-of-block pattern, data after the rows, fewer rows than `/Rows`), is reported as `Fault::Fax` with its row and bit, the first 64 of an image. A `/Rows` above 0 is the rows the data is said to hold, the image taking its height of them at the most; a `/Columns` other than the width is cut to it or made white past its end; and an image wider or taller than 65,535, or a `/Columns` past it, is decoded where the budget allows: its memory is charged, with the image's bytes, the decoder's own row where `/Columns` isn't the width and the most its working rows can come to, 8 bytes a column, or 12 where `/DamagedRowsBeforeError` applies, in Group 3 with `/EndOfLine`, all of it one buffer held to the budget's `stream_bytes`, so a row of any number of changes is read where the budget holds them. An inline image's fax data, where `CCITTFaxDecode` is its only or first filter, is read to the white-space before `EI` (ISO 32000-2, 8.9.7), not to the end of the stream PDFium keeps of it, which can cut its end-of-block pattern. Under `Rules::Pdfium`, by `ccitt`'s reading of PDFium's fax decoder, the image made of its rows as PDFium makes it (as of chromium/8152): each value of the dictionary read as PDFium reads it, as an integer (a real cut toward 0, `true` 1, an integer held in 32 bits, a flag true where it isn't 0); no image (`Error::Refused`) of no data, of columns or rows PDFium makes no decoder of, or of a decoder's row of fewer bytes than the image's; the image's height of rows decoded whatever `/Rows` says, each cut to the width or white past its end; no fault ending the rows, so damaged rows are drawn as PDFium draws them, each fault reported as under `Rules::Iso`; and rows that never came, where the data ends first, sample 0, as PDFium leaves them (`Fault::TruncatedFax`), so black in a gray image with no `/Decode`. PDFium holds to 65,535 the columns and rows its fax decoder is made with, `/Columns` (the width where it's 0) and `/Rows` (the height where it's 0 or past 65,535), not the image's own size, so an image past 65,535 a side is drawn where those are within it. A value written with a plus sign past 2,147,483,647 is 0 to PDFium; a `pdf_objects::Object` holds what its parser read, which is that only where the dictionary was parsed under `Rules::Pdfium`, by pdf-objects' parser or in a file pdf-structure reads by them (its `Options::rules`). One known difference: of a stencil's rows that never came PDFium paints nothing, where this crate paints them as sample 0 and the stencil's `/Decode` say.
  - `JBIG2Decode` (`hayro-jbig2`): Embedded and sequential/random-access segments with indirect `/JBIG2Globals` resolution via `Streams::decoded`.
  - `JPXDecode` (`hayro-jpeg2000`): Codestream and JP2 container decoding across `1..=16` bit depths (rescaling intermediate non-PDF depths to PDF `1, 2, 4, 8, 16` bpc), embedded JP2 color specifications (including `colr` ICC profiles with `icc`), and `/SMaskInData` (`0, 1, 2`).
- **Redaction pixel scrubbing & clean re-encoding (`RawImage::fill_rect_raw`, `RawImage::fill_rect_decoded`, `encode_raw_flate`, `encode_rgba_flate`, `encode_jpeg`):**
  - Burn rectangular redaction regions directly in an image's native sample space and bit depth (`RawImage::fill_rect_raw` for pre-`/Decode` integer samples or `RawImage::fill_rect_decoded` to invert `/Decode` automatically; both reject short slices and color-key-transparent fills via `ScrubError`) without touching surrounding pixels, then re-encode cleanly via lossless `FlateDecode` + PNG `Sub` prediction (preserving `/Mask`, `/SMask`, and `/OC`) or pure-Rust baseline `DCTDecode` ([jpeg-encoder](https://crates.io/crates/jpeg-encoder))—stripping EXIF, XMP, IPTC, comment metadata, and JBIG2 symbol dictionaries (writing only a minimal JFIF or Adobe `APP14` header on JPEG output). Note that separate indirect `/SMask` and explicit stencil `/Mask` streams are preserved by reference and not modified by `fill_rect_raw` / `fill_rect_decoded` alone (re-attach scrubbed companion streams via `EncodedImage::attach_mask` / `EncodedImage::attach_smask`).
- **Bilevel images as Group 4 (`encode_ccitt_g4`, `Bilevel`):** Packed 1-bit rows become a `CCITTFaxDecode` Image XObject in Group 4 (ITU-T T.6), coded by [ccitt](https://crates.io/crates/ccitt), as a `/DeviceGray` image or an `/ImageMask` stencil, with the `/DecodeParms` (`/K -1`, `/Columns`, `/Rows`, `/BlackIs1`) written from the parameters the encoder gives back. A `ccitt::Polarity` says which bit value is black, and the image shows it black: for `Polarity::BlackIs1`, a scanner's sense, the stream says `/BlackIs1 true` and the image `/Decode [1 0]`, so no page is inverted first. The image decodes to the samples given, bit for bit but the pad bits, and shows what their Flate encoding shows. Any `u32` width and height is written, but PDFium, and so Chrome, draws nothing of such an image wider or taller than 65,535 (`ccitt::pdf::PDFIUM_MAX_DIMENSION`, as of chromium/8152), the most columns and rows its fax decoder takes; this crate reads back what it writes where the budget allows, and past 65,535 a side under `Rules::Iso` alone.
- **A JPEG file passed through unchanged (`wrap_jpeg`):** A baseline or progressive JPEG's bytes become a `/DCTDecode` Image XObject as they are, nothing decoded and nothing encoded again, with `/Width`, `/Height`, `/ColorSpace` and `/BitsPerComponent` read from the frame header. A CMYK file's polarity, which the file doesn't say, is guessed from its Adobe segment (`/Decode [1 0 1 0 1 0 1 0]` for Adobe's inverted CMYK) or said by the caller (`wrap_jpeg_with`, `JpegCmyk`): what `encode_jpeg_bytes` writes is `JpegCmyk::AsStored`. A JPEG a PDF reader won't decode (lossless, hierarchical, arithmetic-coded, 12-bit, two components) is refused with a typed `JpegRefused`.
- **Bounded resources, codec isolation & fault sinks (`pdf_objects::limits::Budget`, `Fault`):**
  - A decode spends the call's `Budget`: each buffer it makes (the stream's decoded bytes, the samples, a codec's working planes, a mask's, the `RGBA8` pixels) is charged to its memory before it's allocated, and a decode past it is refused with `Error::Budget`; one buffer past the budget's `stream_bytes` is refused with `Error::TooLarge`, nothing charged for it. No side or pixel count is capped for its own sake; a codec's format keeps its own limits (a JPEG's 65,535 a side, the bitmaps `JBIG2Decode` would have `hayro-jbig2` allocate, checked before it does). Recoverable departures (`Fault`) are reported to any `pdf-objects` `fault::Sink<Fault>` at zero cost when `()` is passed, and internal panics in third-party decoders are converted to `Error::Codec` via `std::panic::catch_unwind` under default `panic = "unwind"` builds (`panic = "abort"` binaries bypass unwind guards).

## Quickstart

Encode a 4×4 RGB JPEG Image XObject, scrub a 2×2 redaction block in native sample space, re-encode cleanly with `FlateDecode`, and evaluate to `RGBA8`:

```rust
use std::collections::BTreeMap;

use pdf_images::pdf_filters::Level;
use pdf_images::pdf_objects::limits::Budget;
use pdf_images::pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams};
use pdf_images::{
    DecodeOptions, JpegColorSpace, decode_stream, decode_stream_raw, encode_jpeg,
    encode_raw_flate,
};

// Build a clean 4x4 RGB JPEG Image XObject stream (solid red `[220, 40, 30]`).
let mut pixels = Vec::with_capacity(4 * 4 * 3);
for _ in 0..16 {
    pixels.extend_from_slice(&[220, 40, 30]);
}
let jpeg_xobj = encode_jpeg(&pixels, 4, 4, JpegColorSpace::Rgb, 95).unwrap();

// Zero-I/O resolver with no indirect subsidiary streams.
let objects = BTreeMap::<ObjectId, Object>::new();
let provider = WithStreams::new(&objects, |id, _| {
    Err(Unreadable::new(id, Why::Damaged, "no indirect streams"))
});

// Tier 1: decode native 8-bit RGB samples, scrub top-left 2x2 to black, and re-encode as Flate.
// The samples' 48 bytes are charged to the call's budget.
let mut budget = Budget::default();
let mut raw = decode_stream_raw(
    provider,
    &jpeg_xobj,
    None,
    &DecodeOptions::PDFIUM,
    &mut budget,
)
.unwrap();
assert!(budget.memory_used() >= 48);
raw.fill_rect_raw(0, 0, 2, 2, &[0, 0, 0]).unwrap();
let clean_flate = encode_raw_flate(&raw, None, Level::DEFAULT).unwrap();

// Tier 2: evaluate the scrubbed Flate Image XObject to straight-alpha RGBA8.
let rgba = decode_stream(
    provider,
    &clean_flate.stream,
    None,
    &DecodeOptions::PDFIUM,
    &mut Budget::default(),
)
.unwrap();
assert_eq!(rgba.pixel(0, 0), Some([0, 0, 0, 255]));
assert!(rgba.pixel(3, 3).unwrap()[0] > 200);
```

A scanner's black and white page, its 1 bits black, as a Group 4 Image XObject:

```rust
use pdf_images::ccitt::Polarity;
use pdf_images::pdf_objects::Object;
use pdf_images::{Bilevel, encode_ccitt_g4};

// Three rows of 16 pixels, two bytes a row.
let rows = [
    0b0000_0000, 0b0000_0000,
    0b0011_1100, 0b0000_1111,
    0b0011_1100, 0b0000_1111,
];
let image = encode_ccitt_g4(&rows, 16, 3, Bilevel::Gray, Polarity::BlackIs1).unwrap();
assert_eq!(image.data.bytes(), Some(&[0x97, 0x67, 0x9f, 0x80, 0x08, 0x00, 0x80][..]));
let parms = image.dict.get("DecodeParms").and_then(Object::as_dict).unwrap();
assert_eq!(parms.get("BlackIs1").and_then(Object::as_bool), Some(true));
assert!(image.dict.get("Decode").is_some());
```

## Cargo Features

- **`icc`** *(optional)*: Forwards `pdf-color/icc` (`moxcms`) to evaluate `ICCBased` color spaces, `/OutputIntents`, and embedded JP2 `colr` ICC profiles rather than their `/Alternate` spaces.
- **`simd`** *(optional)*: Enables runtime SIMD dispatch in `zune-jpeg`, `hayro-jbig2`, and `hayro-jpeg2000` (`pdf-images` itself remains `#![forbid(unsafe_code)]`).
- **`zlib-rs`** *(optional)*: Enables `pdf-filters/zlib-rs` alongside `miniz_oxide`.
- **`tracing`** *(optional)*: Emits numeric [tracing](https://crates.io/crates/tracing) spans with dimensions and byte counts (never pixel bytes or file plaintext).

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.

Baseline JPEG re-encoding (`encode_jpeg`, `encode_jpeg_bytes`) uses [jpeg-encoder](https://crates.io/crates/jpeg-encoder), licensed under `(MIT OR Apache-2.0) AND IJG`. Under the Independent JPEG Group license terms, distributions of executable code must state in accompanying documentation that *"this software is based in part on the work of the Independent JPEG Group."*
