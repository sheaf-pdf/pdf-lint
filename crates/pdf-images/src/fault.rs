//! Recoverable ISO 32000-2 departures reported during image decoding.

use pdf_objects::ObjectId;

/// A recoverable specification departure reported to a [`Sink`](pdf_objects::fault::Sink) while
/// decoding an image.
///
/// Passing `&mut ()` skips fault collection at zero cost while returning the exact same decoded
/// [`RawImage`](crate::RawImage) or [`RgbaImage`](crate::RgbaImage) as an active sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// Uncompressed or standard-filtered sample stream ended before `row_bytes * height` and was
    /// zero-padded.
    #[error("image sample stream ended short of expected row bytes")]
    ShortStream,
    /// Uncompressed or standard-filtered sample stream contained trailing bytes past
    /// `row_bytes * height`.
    #[error("image sample stream has trailing bytes past expected row bytes")]
    TrailingBytes,
    /// Codec header dimensions (JPEG SOF, JBIG2 page info, or JPX SIZ) differed from dictionary
    /// `/Width` or `/Height`.
    #[error("codec dimensions differ from image dictionary /Width or /Height")]
    DimensionMismatch,
    /// Codec channel count differed from the `/ColorSpace` component count.
    #[error("codec component count differs from /ColorSpace component count")]
    ComponentMismatch,
    /// `/Decode` array was not an array of `2 * N` finite numbers; default `/Decode` intervals were
    /// substituted.
    #[error("malformed /Decode array; default decode range used")]
    InvalidDecode,
    /// `/ImageMask true` dictionary also specified `/ColorSpace` (ignored per §8.9.6.2).
    #[error("/ImageMask dictionary specifies /ColorSpace")]
    StencilHasColorSpace,
    /// `/Mask` stream or color-key array was malformed or unreadable and was ignored (leaving
    /// pixels opaque).
    #[error("invalid or unreadable /Mask; ignored")]
    InvalidMask,
    /// `/SMask` stream was malformed or unreadable and was ignored (leaving pixels opaque).
    #[error("invalid or unreadable /SMask; ignored")]
    InvalidSMask,
    /// `/Matte` array on `/SMask` was not `N` finite numbers for the parent color space and was
    /// ignored.
    #[error("invalid /Matte array on /SMask; ignored")]
    InvalidMatte,
    /// `CCITTFaxDecode` stream gave fewer rows than the image's `/Height`. Under `Rules::Iso` its
    /// data ended, or `/Rows` said so, or a row that can't be read ended it (ISO 32000-2, 7.4.6)
    /// after the rows before it, and the rows that never came are white. Under `Rules::Pdfium`
    /// its data ended, as nothing else ends the rows there, and the rows that never came are
    /// sample 0, as PDFium leaves them (black in a gray image with no `/Decode`).
    #[error("CCITTFaxDecode stream gave fewer rows than the image's height")]
    TruncatedFax,
    /// The image's `/BitsPerComponent` isn't one its kind allows, and was set aside under
    /// `Rules::Pdfium` as PDFium sets it aside: a `CCITTFaxDecode` or `JBIG2Decode` image's and
    /// a stencil mask's bits are taken as `1`, a `DCTDecode` image's as `8`.
    #[error("invalid /BitsPerComponent for the image's filter or mask; set aside")]
    InvalidBitsPerComponent,
    /// An object the image's dictionary reads that the file damaged (`Why::Damaged`), read as
    /// absent, told at the image.
    #[error("object {id} is damaged, and read as absent")]
    Damaged {
        /// The damaged object.
        id: ObjectId,
    },
    /// Recoverable departure while parsing or preparing `/ColorSpace`.
    #[error(transparent)]
    Color(#[from] pdf_color::Fault),
    /// Recoverable departure while running leading standard filters on an inline image.
    #[error(transparent)]
    Filter(#[from] pdf_filters::Fault),
    /// What the fax decoder found wrong in a `CCITTFaxDecode` stream: its kind, its row and the
    /// bit it begins at ([`ccitt::Fault`]). Under `Rules::Iso`, damage that ends the image's
    /// rows, a damaged row replaced under `/DamagedRowsBeforeError`, and data that says less
    /// than its dictionary promises (no end-of-block pattern, data after the rows, fewer rows
    /// than `/Rows`) are each said; under `Rules::Pdfium`, damage that PDFium's decoder reads
    /// past, and data that ends before the image's rows. No more than 64 are given for an image.
    ///
    /// Its message is the decoder's, after the filter's name, so that a list of an image's or a
    /// page's faults says what the row and the bit are of.
    #[error("CCITTFaxDecode data: {0}")]
    Fax(ccitt::Fault),
}

impl From<ccitt::Fault> for Fault {
    /// [`Fault::Fax`].
    fn from(fault: ccitt::Fault) -> Fault {
        Fault::Fax(fault)
    }
}
