//! Hard errors and encoding errors returned by `pdf-images`.

use std::fmt;

use pdf_objects::fault::quote;
use pdf_objects::limits::BudgetExhausted;
use pdf_objects::{Name, Unreadable};

use crate::header::ImageCodec;

/// Why an Image XObject or inline image could not be decoded.
///
/// Its `Debug` gives an unsupported filter's name as a [`Name`]'s does, its
/// first 64 bytes.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Underlying object or stream read failed (locked file, reader cap, I/O error, or damaged
    /// leading filter).
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// Target object is absent, is not an Image XObject stream, or lacks positive `/Width` or
    /// `/Height`.
    #[error("not a valid PDF image stream or inline image")]
    NotAnImage,
    /// One of the image's buffers (the stream its standard filters leave, its samples, an
    /// alpha channel, its `RGBA8` pixels, or what a codec makes of it) comes to more than the
    /// budget's [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes): the image is
    /// refused alone.
    #[error("an image's buffer of {bytes} bytes is past the {max} one may come to")]
    TooLarge {
        /// The buffer's bytes, or one more than `max` where a stream stopped there.
        bytes: u64,
        /// The budget's `stream_bytes`.
        max: u64,
    },
    /// The call's budget ran out: what the image's buffers come to is past what's left of its
    /// memory. The caller's budget running out, never the image's fault, so that with more it
    /// may be decoded.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// Non-stencil image has no usable `/ColorSpace` (and is not a `JPXDecode` stream carrying its
    /// own color specification).
    #[error("image lacks a usable /ColorSpace")]
    MissingColorSpace,
    /// `/BitsPerComponent` is missing or not one of `1, 2, 4, 8, 16` (or `1` for `/ImageMask`).
    #[error("unsupported /BitsPerComponent ({bpc})")]
    InvalidBitsPerComponent {
        /// Value found in the image dictionary, or `0` if absent/non-integer.
        bpc: i64,
    },
    /// Unsupported codec filter or trailing filter after an image codec.
    #[error("unsupported image filter /{}", quote(.filter))]
    UnsupportedFilter {
        /// Raw filter name.
        filter: Vec<u8>,
    },
    /// Unrecoverable codec failure while decoding image samples.
    #[error("{codec} decode failed: {detail}")]
    Codec {
        /// Which codec failed.
        codec: ImageCodec,
        /// Diagnostic message (never contains raw stream bytes).
        detail: String,
    },
    /// Under [`Rules::Pdfium`](pdf_objects::Rules::Pdfium), PDFium refuses the image's parameters
    /// or empty stream and draws nothing of it.
    #[error("{codec} image refused under PDFium's rules: {detail}")]
    Refused {
        /// Which codec refused the image.
        codec: ImageCodec,
        /// Diagnostic message (never contains raw stream bytes).
        detail: String,
    },
}

/// The derive's output but for an unsupported filter's name, which prints as
/// a [`Name`]'s `Debug` prints it, bounded: a name a file gives is as long
/// as the file says, and the derive printed each byte as a number.
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(error) => f.debug_tuple("Unreadable").field(error).finish(),
            Self::NotAnImage => f.write_str("NotAnImage"),
            Self::TooLarge { bytes, max } => f
                .debug_struct("TooLarge")
                .field("bytes", bytes)
                .field("max", max)
                .finish(),
            Self::Budget(exhausted) => f.debug_tuple("Budget").field(exhausted).finish(),
            Self::MissingColorSpace => f.write_str("MissingColorSpace"),
            Self::InvalidBitsPerComponent { bpc } => f
                .debug_struct("InvalidBitsPerComponent")
                .field("bpc", bpc)
                .finish(),
            Self::UnsupportedFilter { filter } => f
                .debug_struct("UnsupportedFilter")
                .field("filter", &Name::from(&filter[..]))
                .finish(),
            Self::Codec { codec, detail } => f
                .debug_struct("Codec")
                .field("codec", codec)
                .field("detail", detail)
                .finish(),
            Self::Refused { codec, detail } => f
                .debug_struct("Refused")
                .field("codec", codec)
                .field("detail", detail)
                .finish(),
        }
    }
}

/// Why clean image re-encoding failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// A width or a height of zero, one past the format's maximum where it has one (`65_535`
    /// for baseline JPEG; Group 4 has none), or a size whose bytes a `usize` can't count.
    #[error("invalid image dimensions ({width}x{height}) for encoding")]
    Dimensions {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
    },
    /// Provided sample buffer length does not match the size's: `width * height * components`
    /// bytes of 8-bit samples, or `width.div_ceil(8) * height` of packed 1-bit rows.
    #[error("pixel buffer length ({actual}) does not match expected ({expected})")]
    BufferLength {
        /// Provided byte length.
        actual: usize,
        /// Required byte length.
        expected: usize,
    },
    /// Image uses a non-device `/ColorSpace` (such as `Indexed`, `ICCBased`, `Separation`,
    /// `DeviceN`, or CIE spaces) and no PDF `/ColorSpace` object was supplied to [`encode_raw_flate`](crate::encode_raw_flate).
    #[error("non-device image color space requires an explicit /ColorSpace object")]
    MissingColorSpace,
    /// Flate/predictor encoding rejected the row layout.
    #[error(transparent)]
    Flate(#[from] pdf_filters::Unencodable),
    /// A JPEG file's bytes can't be an Image XObject as they are
    /// ([`wrap_jpeg`](crate::wrap_jpeg),
    /// [`wrap_jpeg_with`](crate::wrap_jpeg_with)): why is its `source()`.
    #[error("the JPEG can't be an image XObject as it is")]
    Jpeg(#[from] JpegRefused),
    /// The Group 4 coder refused the rows ([`ccitt::Unencodable`]).
    /// [`encode_ccitt_g4`](crate::encode_ccitt_g4) checks the size and the
    /// samples' length itself first, and past those checks Group 4 refuses
    /// nothing, so it doesn't return this today; it is here for the codec's
    /// own refusals, which its Group 3 codings have and this crate doesn't
    /// write.
    #[error(transparent)]
    Fax(#[from] ccitt::Unencodable),
}

/// Why [`wrap_jpeg`](crate::wrap_jpeg) refused a file's bytes: they aren't a
/// JPEG, or not one a `/DCTDecode` reader decodes as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum JpegRefused {
    /// The bytes don't start with a JPEG's start-of-image marker (`FF D8`).
    #[error("it doesn't start with a JPEG's start-of-image marker")]
    NoStart,
    /// A header segment before the first scan is cut short, has a length
    /// that can't be, or isn't where a marker should be.
    #[error("its headers don't read")]
    Malformed,
    /// The first scan comes before any frame header.
    #[error("it has no frame header before its first scan")]
    NoFrame,
    /// The image ends before any scan.
    #[error("it has no scan")]
    NoScan,
    /// A process other than baseline, extended sequential or progressive DCT
    /// with Huffman coding: lossless, differential (hierarchical) or
    /// arithmetic-coded, the reserved `JPG` extension, or a second frame.
    /// The marker's code is given (`0xC3` for lossless, `0xC9` for
    /// arithmetic-coded sequential, `0xDE` for a hierarchy).
    #[error("its process (marker 0x{0:02X}) isn't one a /DCTDecode reader decodes")]
    Process(u8),
    /// Samples of a precision other than 8 bits.
    #[error("its samples are {0}-bit, not 8-bit")]
    Precision(u8),
    /// A number of components other than one, three or four.
    #[error("it has {0} components, not 1, 3 or 4")]
    Components(u8),
}

/// Why an in-place raw sample scrub ([`RawImage::fill_rect_raw`](crate::RawImage::fill_rect_raw))
/// was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ScrubError {
    /// `fill.len()` is shorter than the image's component count.
    #[error("fill slice length ({actual}) is shorter than image components ({expected})")]
    InsufficientComponents {
        /// Provided `fill.len()`.
        actual: usize,
        /// Required `self.components()`.
        expected: u8,
    },
    /// `fill` matches the image's `/Mask` color-key range, which would make the scrubbed
    /// rectangle transparent instead of opaque.
    #[error("fill sample values fall inside the image's /Mask color-key transparency range")]
    ColorKeyTransparentFill,
}
