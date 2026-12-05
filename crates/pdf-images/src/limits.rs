//! Resource caps bounding untrusted PDF image decoding.

/// Resource limits enforced before and during image decoding.
///
/// Every dimension, pixel count, and buffer size is checked **before** allocating pixel buffers or
/// running image codecs so adversarial headers cannot exhaust memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum allowed image `/Width` in pixels (`32_768` by default).
    pub max_width: u32,
    /// Maximum allowed image `/Height` in pixels (`32_768` by default).
    pub max_height: u32,
    /// Maximum total pixel count `width * height` (`134_217_728`, i.e., 128 megapixels by default).
    pub max_pixels: u64,
    /// Maximum unpacked sample, RGBA8, or transient `JPXDecode` `f32` wavelet working-plane buffer
    /// size (`width * height * channels * 4` bytes) (`256 MiB` by default).
    ///
    /// Of a `CCITTFaxDecode` image it counts, with the image's bytes, what the decode holds
    /// beside them: the decoder's own row where `/Columns` isn't the width, and the most its
    /// working rows can come to, 8 bytes for each of its columns, or 12 where
    /// `/DamagedRowsBeforeError` applies, under [`Rules::Iso`](pdf_objects::Rules::Iso) in
    /// Group 3 with `/EndOfLine` (256 KiB or 384 KiB at 32,768 columns). So a
    /// [`LimitKind::SampleBytes`] error's value can be more than the image's own bytes.
    pub max_sample_bytes: usize,
    /// Maximum byte length read from `Streams::decoded_standard` or subsidiary streams such as
    /// `/JBIG2Globals` (`64 MiB` by default).
    pub max_encoded_bytes: usize,
    /// Resource limits forwarded to [`pdf_color`] when parsing and evaluating `/ColorSpace`.
    pub color: pdf_color::Limits,
    /// Resource limits forwarded to [`pdf_content_streams`] when expanding inline image parameters.
    pub content: pdf_content_streams::Limits,
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Limits {
    /// Default resource caps suitable for untrusted PDF documents.
    pub const DEFAULT: Limits = Limits {
        max_width: 32_768,
        max_height: 32_768,
        max_pixels: 128 * 1024 * 1024,
        max_sample_bytes: 256 * 1024 * 1024,
        max_encoded_bytes: 64 * 1024 * 1024,
        color: pdf_color::Limits::DEFAULT,
        content: pdf_content_streams::Limits::DEFAULT,
    };
}

/// Which cap of [`Limits`] refused an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LimitKind {
    /// `/Width` exceeded [`Limits::max_width`].
    Width,
    /// `/Height` exceeded [`Limits::max_height`].
    Height,
    /// `width * height` exceeded [`Limits::max_pixels`].
    Pixels,
    /// Decoded sample or RGBA buffer size, with what a fax decode holds beside the image's
    /// bytes, exceeded [`Limits::max_sample_bytes`].
    SampleBytes,
    /// Encoded or standard-filtered stream size exceeded [`Limits::max_encoded_bytes`].
    EncodedBytes,
}
