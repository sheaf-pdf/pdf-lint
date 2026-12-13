//! Tier-1 & Tier-2 image decoding, color-space evaluation, and `/ImageMask`, `/Mask`, and
//! `/SMask` + `/Matte` compositing into straight-alpha `RGBA8`.

use std::fmt;

use pdf_color::{EvalOptions, Family, PreparedSpace, Spaces};
use pdf_content_streams::{ImageStream, InlineImage};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::Budget;
use pdf_objects::streams::filter_reading;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Streams, Unreadable, Why};

use crate::codecs::ccitt::decode_ccitt;
use crate::codecs::dct::decode_dct;
use crate::codecs::jbig2::decode_jbig2;
use crate::codecs::jpx::{ColorFaultForwarder, decode_jpx};
use crate::encode::encode_png_rgba8;
use crate::error::{EncodeError, Error};
use crate::fault::Fault;
use crate::header::{
    ImageCodec, ImageMeta, MaskSpec, Reading, RenderingIntent, SMaskInData, check_dimensions,
    lookup_color_space_object, parse_decode, parse_mask,
};
use crate::inline_chain::decode_inline_standard;
use crate::limits::{charge, past, past_stream};
use crate::phases::phase;
use crate::samples::{RawImage, SampleData, decode_raw_samples};

/// Options controlling color-space evaluation, stencil coloring, and mask compositing.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DecodeOptions<'o> {
    /// Color-space evaluation options (`Rules::Iso` or `Rules::Pdfium`, plus optional `/Default*`
    /// and `/OutputIntents` ICC profile).
    pub color: EvalOptions<'o>,
    /// Straight-alpha `[R, G, B, A]` color painted for marked pixels (`0.0` after `/Decode`) of a
    /// 1-bit `/ImageMask true` stencil (`[0, 0, 0, 255]` opaque black by default).
    pub stencil_color: [u8; 4],
    /// Whether to resolve and composite `/Mask` and `/SMask` (`true` by default).
    pub apply_masks: bool,
}

/// [`DecodeOptions::ISO`], ISO 32000-2's rules, as every library crate of the family reads by
/// default; a viewer asks for [`DecodeOptions::PDFIUM`].
impl Default for DecodeOptions<'_> {
    fn default() -> Self {
        Self::ISO
    }
}

impl<'o> DecodeOptions<'o> {
    /// Strict ISO 32000-2 decoding options (`Rules::Iso`, opaque black stencil color, masks on).
    pub const ISO: DecodeOptions<'static> = DecodeOptions {
        color: EvalOptions::ISO,
        stencil_color: [0, 0, 0, 255],
        apply_masks: true,
    };

    /// Viewer-compatible PDFium (`as of chromium/8152`) decoding options.
    pub const PDFIUM: DecodeOptions<'static> = DecodeOptions {
        color: EvalOptions::PDFIUM,
        stencil_color: [0, 0, 0, 255],
        apply_masks: true,
    };

    /// Builds [`DecodeOptions`] for `rules` using `resources` to populate `/DefaultGray`,
    /// `/DefaultRGB`, and `/DefaultCMYK` under `Rules::Iso`.
    ///
    /// # Errors
    ///
    /// Propagates [`pdf_objects::Unreadable`] if reading `/Resources/ColorSpace` fails.
    pub fn from_resources<R: Resolve<'o> + Copy>(
        objects: R,
        rules: Rules,
        resources: Option<&'o Object>,
    ) -> Result<DecodeOptions<'o>, pdf_objects::Unreadable> {
        let spaces = Spaces::read(objects, resources)?;
        Ok(DecodeOptions {
            color: EvalOptions::from_spaces(rules, spaces),
            stencil_color: [0, 0, 0, 255],
            apply_masks: true,
        })
    }
}

/// Tier-2 decoded image in straight-alpha `sRGB` `RGBA8` (`width * height * 4` bytes, top-to-bottom
/// row-major).
///
/// `Debug` prints dimensions and byte length only—never pixel data.
#[derive(Clone, PartialEq, Eq)]
pub struct RgbaImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl fmt::Debug for RgbaImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RgbaImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("byte_len", &self.pixels.len())
            .finish()
    }
}

impl RgbaImage {
    /// Constructs an [`RgbaImage`] from `width`, `height`, and `width * height * 4` `RGBA8` bytes,
    /// the caller's.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotAnImage`] if a side is `0` or `pixels.len() != width * height * 4`.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, Error> {
        let count = check_dimensions(width, height)?;
        if pixels.len() as u64 != count.saturating_mul(4) {
            return Err(Error::NotAnImage);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Allocates a `width × height` [`RgbaImage`] filled uniformly with `rgba`: the size is the
    /// caller's, so nothing bounds it but what allocating needs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotAnImage`] if `width` or `height` is `0`, or [`Error::TooLarge`] if its
    /// bytes are more than an allocation may be (`isize::MAX`) or than the allocator gives.
    pub fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Result<Self, Error> {
        let count = check_dimensions(width, height)?;
        let bytes = count.saturating_mul(4);
        let too_large = || Error::TooLarge {
            bytes,
            max: isize::MAX as u64,
        };
        let expected = usize::try_from(bytes)
            .ok()
            .filter(|&n| n <= isize::MAX as usize)
            .ok_or_else(too_large)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(expected)
            .map_err(|_| too_large())?;
        for _ in 0..(count as usize) {
            pixels.extend_from_slice(&rgba);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Image width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Image height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Row-major `RGBA8` byte slice (`width * height * 4` bytes).
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.pixels
    }

    /// Mutable row-major `RGBA8` byte slice (`width * height * 4` bytes).
    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    /// Consumes the image and returns its underlying `RGBA8` byte vector.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.pixels
    }

    /// Returns `[R, G, B, A]` at `(x, y)`, or `None` if out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        Some([
            self.pixels[idx],
            self.pixels[idx + 1],
            self.pixels[idx + 2],
            self.pixels[idx + 3],
        ])
    }

    /// Sets `[R, G, B, A]` at `(x, y)` if `(x, y)` is within bounds.
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        self.pixels[idx..idx + 4].copy_from_slice(&rgba);
    }

    /// Fills `[x .. x + w) × [y .. y + h)` in-place with `rgba`, clamped to image bounds.
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, rgba: [u8; 4]) {
        if w == 0 || h == 0 {
            return;
        }
        let x0 = x.min(self.width) as usize;
        let y0 = y.min(self.height) as usize;
        let x1 = x.saturating_add(w).min(self.width) as usize;
        let y1 = y.saturating_add(h).min(self.height) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width as usize;
        for ry in y0..y1 {
            let row = &mut self.pixels[(ry * stride + x0) * 4..(ry * stride + x1) * 4];
            for px in row.as_chunks_mut::<4>().0 {
                *px = rgba;
            }
        }
    }

    /// Returns `true` if every pixel has `alpha == 255`.
    #[must_use]
    pub fn is_opaque(&self) -> bool {
        self.pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 255)
    }

    /// Returns `true` if every pixel in the image equals pixel `(0, 0)`.
    #[must_use]
    pub fn is_uniform(&self) -> bool {
        let chunks = self.pixels.as_chunks::<4>().0;
        let Some(&first) = chunks.first() else {
            return true;
        };
        chunks[1..].iter().all(|&px| px == first)
    }

    /// Encodes this [`RgbaImage`] as a standard 8-bit `RGBA` PNG file in memory.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError`] if dimensions are invalid or PNG deflate encoding fails.
    pub fn to_png(&self) -> Result<Vec<u8>, EncodeError> {
        encode_png_rgba8(self.width, self.height, &self.pixels)
    }
}

/// Decodes an indirect Image XObject stream `id` into native-sample [`RawImage`] (Tier 1).
///
/// # Errors
///
/// Returns [`Error`] if `id` is unreadable, is not an Image XObject, passes the budget, or fails
/// codec decoding.
pub fn decode_xobject_raw<'o, O>(
    objects: O,
    id: ObjectId,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_xobject_raw_with(objects, id, resources, options, budget, &mut ())
}

/// Decodes an indirect Image XObject stream `id` into native-sample [`RawImage`] (Tier 1),
/// reporting recoverable departures to `sink`.
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_xobject_raw_with<'o, O, S>(
    objects: O,
    id: ObjectId,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    phase!(
        "decode_xobject_raw",
        object = id.number,
        generation = id.generation
    );
    let Some(obj) = objects.resolve(id)? else {
        return Err(Error::NotAnImage);
    };
    let Some(stream) = obj.as_stream() else {
        return Err(Error::NotAnImage);
    };
    let dict = &stream.dict;
    let place = Place::new(Some(id), obj.at());
    let reading = Reading {
        objects,
        rules: options.color.rules,
        place,
    };
    if let Some(subtype) = reading.subtype(dict, sink)?
        && &*subtype != b"Image"
    {
        return Err(Error::NotAnImage);
    }

    let stream_cap = budget.stream_limit();
    let decoded_stream = match objects.decoded_standard(id, stream_cap) {
        Ok(ds) if ds.data.len() > stream_cap => return Err(past_stream(budget)),
        Ok(ds) => ds,
        Err(u) if u.why == pdf_objects::Why::Limit => return Err(past_stream(budget)),
        Err(u) => return Err(Error::Unreadable(u)),
    };
    charge(decoded_stream.data.len() as u64, budget)?;
    decode_from_dict_and_stream(
        objects,
        dict,
        &decoded_stream,
        resources,
        options,
        budget,
        Some(place),
        sink,
    )
}

/// Decodes an in-memory [`Stream`](pdf_objects::Stream) (`Data::Bytes`) into native-sample
/// [`RawImage`] (Tier 1), running any leading standard filters declared on `stream.dict` before the
/// image codec.
///
/// # Errors
///
/// Returns [`Error::NotAnImage`] if `stream.data` is not in-memory bytes, or [`Error`] if filter or
/// codec decoding fails or passes the budget.
pub fn decode_stream_raw<'o, O>(
    objects: O,
    stream: &'o pdf_objects::Stream,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_stream_raw_with(objects, stream, resources, options, budget, &mut ())
}

/// Decodes an in-memory [`Stream`](pdf_objects::Stream) (`Data::Bytes`) into native-sample
/// [`RawImage`] (Tier 1), reporting recoverable departures to `sink`.
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_stream_raw_with<'o, O, S>(
    objects: O,
    stream: &'o pdf_objects::Stream,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw_bytes) = stream.data.bytes() else {
        return Err(Error::NotAnImage);
    };
    let reading = Reading {
        objects,
        rules: options.color.rules,
        place: Place::new(None, None),
    };
    if let Some(subtype) = reading.subtype(&stream.dict, sink)?
        && &*subtype != b"Image"
    {
        return Err(Error::NotAnImage);
    }
    let filter_reading = filter_reading(options.color.rules);
    let decoded_stream = decode_inline_standard(
        objects,
        &stream.dict,
        raw_bytes,
        budget,
        filter_reading,
        None,
        sink,
    )?;
    charge(decoded_stream.data.len() as u64, budget)?;
    decode_from_dict_and_stream(
        objects,
        &stream.dict,
        &decoded_stream,
        resources,
        options,
        budget,
        None,
        sink,
    )
}

/// Decodes an in-memory [`Stream`](pdf_objects::Stream) (`Data::Bytes`) into `RGBA8`
/// ([`RgbaImage`], Tier 2).
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_stream<'o, O>(
    objects: O,
    stream: &'o pdf_objects::Stream,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
) -> Result<RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_stream_with(objects, stream, resources, options, budget, &mut ())
}

/// Decodes an in-memory [`Stream`](pdf_objects::Stream) (`Data::Bytes`) into `RGBA8`
/// ([`RgbaImage`], Tier 2), reporting recoverable departures to `sink`.
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_stream_with<'o, O, S>(
    objects: O,
    stream: &'o pdf_objects::Stream,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let raw = decode_stream_raw_with(objects, stream, resources, options, budget, sink)?;
    raw.to_rgba8_with(objects, options, budget, sink)
}

/// Decodes an inline image (`BI..ID..EI`) from a content stream into native-sample [`RawImage`]
/// (Tier 1).
///
/// # Errors
///
/// Returns [`Error`] if the inline image dictionary or stream is malformed or passes the budget.
pub fn decode_inline_raw<'o, O>(
    objects: O,
    inline: &InlineImage<'_>,
    content: &[u8],
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_inline_raw_with(
        objects,
        inline,
        content,
        resources,
        options,
        budget,
        &mut (),
    )
}

/// Decodes an inline image (`BI..ID..EI`) into native-sample [`RawImage`] (Tier 1), reporting
/// recoverable departures to `sink`.
///
/// The image's bytes are the stream PDFium keeps of it ([`InlineImage::stream`]), under either
/// rule set but for fax data under `Rules::Iso`: where `CCITTFaxDecode` is the image's only or
/// first filter, its data is read on to the white-space before `EI`, where ISO 32000-2 ends an
/// inline image's data (8.9.7). PDFium keeps fax data to where its decoder stops, then on to the
/// last token before `EI`, which cuts an end-of-block pattern wherever one of its bytes is
/// white-space to PDFium; read to there, a conforming image would be said to lack its pattern
/// ([`Fault::Fax`]).
///
/// What's told is placed where the image is in `content`, which is decoded data, not the
/// file's bytes ([`Place::in_decoded`], read by [`Place::decoded`]; [`Place::at`] is none).
/// Which stream `content` is isn't given, so the place names none: a caller that knows it
/// places it.
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_inline_raw_with<'o, O, S>(
    objects: O,
    inline: &InlineImage<'_>,
    content: &[u8],
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let at = inline.at();
    phase!("decode_inline_raw", start = at.start, end = at.end);
    let Some(dict) = inline.to_dict() else {
        return Err(Error::NotAnImage);
    };
    let raw_slice: &[u8] = match inline.stream() {
        ImageStream::Data(mut kept) => {
            if matches!(options.color.rules, Rules::Iso) && fax_comes_first(&dict) {
                kept.end = iso_data_end(content, kept.end, at.end);
            }
            content.get(kept).ok_or(Error::NotAnImage)?
        }
        ImageStream::Empty => &[],
        ImageStream::Missing => return Err(Error::NotAnImage),
        _ => return Err(Error::NotAnImage),
    };
    let filter_reading = filter_reading(options.color.rules);
    let narrowed = NarrowResolve {
        inner: objects,
        _marker: core::marker::PhantomData,
    };
    // Where the image is in the content it's read from, its decoded data, which
    // isn't the file's, nor any one stream's this is told of.
    let place = Place::in_decoded(None, at.start, at.end);
    let decoded_stream = decode_inline_standard(
        narrowed,
        &dict,
        raw_slice,
        budget,
        filter_reading,
        Some(place),
        sink,
    )?;
    charge(decoded_stream.data.len() as u64, budget)?;
    let local_opts = *options;
    decode_from_dict_and_stream(
        narrowed,
        &dict,
        &decoded_stream,
        resources,
        &local_opts,
        budget,
        Some(place),
        sink,
    )
}

#[derive(Clone, Copy)]
struct NarrowResolve<'o, O> {
    inner: O,
    _marker: core::marker::PhantomData<fn() -> &'o ()>,
}

impl<'d, 'o: 'd, O: Resolve<'o>> Resolve<'d> for NarrowResolve<'o, O> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'d Object>, pdf_objects::Unreadable> {
        self.inner.resolve(id)
    }
}

impl<'o, O: Streams> Streams for NarrowResolve<'o, O> {
    fn decoded(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<std::borrow::Cow<'_, [u8]>, pdf_objects::Unreadable> {
        self.inner.decoded(id, limit)
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<pdf_objects::DecodedStream<'_>, pdf_objects::Unreadable> {
        self.inner.decoded_standard(id, limit)
    }
}

/// Decodes an indirect Image XObject stream `id` into color-evaluated, mask-composited `RGBA8`
/// ([`RgbaImage`], Tier 2).
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_xobject<'o, O>(
    objects: O,
    id: ObjectId,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
) -> Result<RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_xobject_with(objects, id, resources, options, budget, &mut ())
}

/// Decodes an indirect Image XObject stream `id` into `RGBA8` ([`RgbaImage`], Tier 2), reporting
/// recoverable departures to `sink`.
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_xobject_with<'o, O, S>(
    objects: O,
    id: ObjectId,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let raw = decode_xobject_raw_with(objects, id, resources, options, budget, sink)?;
    raw.to_rgba8_with(objects, options, budget, sink)
}

/// Decodes an inline image (`BI..ID..EI`) into color-evaluated, mask-composited `RGBA8`
/// ([`RgbaImage`], Tier 2).
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_inline<'o, O>(
    objects: O,
    inline: &InlineImage<'_>,
    content: &[u8],
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
) -> Result<RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
{
    decode_inline_with(
        objects,
        inline,
        content,
        resources,
        options,
        budget,
        &mut (),
    )
}

/// Decodes an inline image (`BI..ID..EI`) into `RGBA8` ([`RgbaImage`], Tier 2), reporting
/// recoverable departures to `sink`.
///
/// # Errors
///
/// Returns [`Error`] on hard failures, a buffer past the budget's `stream_bytes`
/// ([`Error::TooLarge`]), or the budget running out ([`Error::Budget`]).
pub fn decode_inline_with<'o, O, S>(
    objects: O,
    inline: &InlineImage<'_>,
    content: &[u8],
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<RgbaImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let raw = decode_inline_raw_with(objects, inline, content, resources, options, budget, sink)?;
    raw.to_rgba8_with(objects, options, budget, sink)
}

impl RawImage {
    /// Evaluates this [`RawImage`] into straight-alpha `sRGB` `RGBA8` ([`RgbaImage`]), applying
    /// `/Decode`, color-space conversion, `/ImageMask` stencil coloring, `/Mask`, and `/SMask` +
    /// `/Matte`.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the RGBA buffer passes the budget or a subsidiary stream fails
    /// with a hard reader error.
    pub fn to_rgba8<'o, O>(
        &self,
        objects: O,
        options: &DecodeOptions<'o>,
        budget: &mut Budget,
    ) -> Result<RgbaImage, Error>
    where
        O: Resolve<'o> + Streams + Copy,
    {
        self.to_rgba8_with(objects, options, budget, &mut ())
    }

    /// Evaluates this [`RawImage`] into `RGBA8` ([`RgbaImage`]), reporting recoverable mask
    /// departures to `sink`.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the RGBA buffer passes the budget or a subsidiary stream fails
    /// with a hard reader error.
    pub fn to_rgba8_with<'o, O, S>(
        &self,
        objects: O,
        options: &DecodeOptions<'o>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<RgbaImage, Error>
    where
        O: Resolve<'o> + Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        let width = self.meta.width;
        let height = self.meta.height;
        phase!(
            "to_rgba8",
            width = width,
            height = height,
            components = self.meta.components
        );
        let pixels = check_dimensions(width, height)?;
        let rgba_len = charge(pixels.saturating_mul(4), budget)?;

        // 1. Stencil mask (`/ImageMask true`).
        if self.meta.stencil {
            let mut out = vec![0_u8; rgba_len];
            let (d0, d1) = self.meta.decode[0];
            let zero_marks = d0 < 0.5;
            let one_marks = d1 < 0.5;
            if let SampleData::Packed {
                bpc: 1,
                stride,
                data,
            } = &self.samples
            {
                let w_usize = width as usize;
                for y in 0..(height as usize) {
                    let row = &data[y * stride..(y + 1) * stride];
                    let out_row = &mut out[y * w_usize * 4..(y + 1) * w_usize * 4];
                    for x in 0..w_usize {
                        let bit = (row[x >> 3] >> (7 - (x & 7))) & 1;
                        let marks = if bit == 0 { zero_marks } else { one_marks };
                        if marks {
                            out_row[x * 4..x * 4 + 4].copy_from_slice(&options.stencil_color);
                        }
                    }
                }
            } else {
                let mut comp = [0.0_f32; 1];
                for y in 0..height {
                    for x in 0..width {
                        let _ = self.pixel_decoded(x, y, &mut comp);
                        if comp[0] < 0.5 {
                            let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
                            out[idx..idx + 4].copy_from_slice(&options.stencil_color);
                        }
                    }
                }
            }
            return Ok(RgbaImage {
                width,
                height,
                pixels: out,
            });
        }

        let Some(space) = self.prepared_space.as_ref() else {
            return Err(Error::MissingColorSpace);
        };

        // 2. Resolve optional `/SMask` + `/Matte` and explicit `/Mask` when `apply_masks` is on.
        //    Per ISO 32000-2 §8.9.5.1 (Table 87) and §11.6.5.2 (Table 144):
        //    - `/Matte` has as many components as the parent image's `/ColorSpace`—or, when the
        //      parent space is `Indexed`, its underlying base color space.
        //    - When `/SMask` (or embedded `/SMaskInData` alpha) is present, `/Mask` is ignored.
        let matte_space = space.base_space().unwrap_or(space);
        let matte_comps = u8::try_from(matte_space.components()).unwrap_or(self.meta.components);
        let resolved_smask = if options.apply_masks {
            match self.meta.smask {
                Some(smask_id) => {
                    load_smask(objects, smask_id, matte_comps, options, budget, sink)?
                }
                None => None,
            }
        } else {
            None
        };

        let has_soft_alpha = resolved_smask.is_some() || self.embedded_alpha.is_some();

        let resolved_stencil_mask = if options.apply_masks && !has_soft_alpha {
            match &self.meta.mask {
                MaskSpec::Stencil(mask_id) => {
                    load_stencil_mask(objects, *mask_id, options, budget, sink)?
                }
                _ => None,
            }
        } else {
            None
        };

        let color_key = if options.apply_masks && !has_soft_alpha {
            match &self.meta.mask {
                MaskSpec::ColorKey(ranges) => Some(ranges.as_slice()),
                _ => None,
            }
        } else {
            None
        };

        let comps = usize::from(self.meta.components);
        let bpc = self.meta.bits_per_component;
        let denom = ((1_u32 << bpc) - 1) as f64;
        let decode_factors: Vec<(f32, f32)> = self
            .meta
            .decode
            .iter()
            .map(|&(d_min, d_max)| (d_min as f32, ((d_max - d_min) / denom) as f32))
            .collect();

        // Fast path A: Unmasked images (`color_key`, `stencil_mask`, `smask`, and `embedded_alpha`
        // all inactive).
        if color_key.is_none() && resolved_stencil_mask.is_none() && !has_soft_alpha {
            // A1: 1-component `<= 8`-bit images (`Indexed`, `DeviceGray`, `CalGray`, `Separation`,
            // 1-ch `ICCBased`): evaluate a `<= 256`-entry RGBA table once!
            if comps == 1 && bpc <= 8 {
                let table_len = 1_usize << bpc;
                let (base, step) = decode_factors[0];
                let mut lut = [[0_u8; 4]; 256];
                for (raw_val, slot) in lut[..table_len].iter_mut().enumerate() {
                    let mapped = [base + (raw_val as f32) * step];
                    if let Some(rgb) = space
                        .eval_with_rules(&mapped, options.color.rules)
                        .and_then(|p| p.srgb())
                    {
                        *slot = [
                            quantize_u8(rgb[0]),
                            quantize_u8(rgb[1]),
                            quantize_u8(rgb[2]),
                            255,
                        ];
                    }
                }
                let mut out = vec![0_u8; rgba_len];
                match &self.samples {
                    SampleData::U8(data) => {
                        for (px, &s) in out.as_chunks_mut::<4>().0.iter_mut().zip(data) {
                            *px = lut[usize::from(s)];
                        }
                    }
                    SampleData::Packed { bpc, stride, data } => {
                        let w_usize = width as usize;
                        let bpc_usize = usize::from(*bpc);
                        let mask = (1_usize << bpc_usize) - 1;
                        for y in 0..(height as usize) {
                            let row = &data[y * stride..(y + 1) * stride];
                            let out_row = out[y * w_usize * 4..(y + 1) * w_usize * 4]
                                .as_chunks_mut::<4>()
                                .0;
                            for (x, px) in out_row.iter_mut().enumerate() {
                                let bit_idx = x * bpc_usize;
                                let v = (usize::from(row[bit_idx >> 3])
                                    >> (8 - bpc_usize - (bit_idx & 7)))
                                    & mask;
                                *px = lut[v];
                            }
                        }
                    }
                    SampleData::U16(_) => unreachable!(),
                }
                return Ok(RgbaImage {
                    width,
                    height,
                    pixels: out,
                });
            }

            // A2: Multi-component unmasked images with `comps <= 4` and no `Separation /None`:
            // evaluate in 64-pixel chunks via `eval_pixels_srgb8_with_rules` (hitting `DeviceRGB`
            // direct/chunked paths, `DeviceCMYK` LUT, and 64-pixel `moxcms` ICC transforms!).
            if (1..=4).contains(&comps) && space.family() != Family::Separation {
                let total_px = pixels as usize;
                // Direct 8-bit default-decode unprofiled `DeviceRGB` copy (`Rules::Pdfium` or no
                // `/DefaultRGB`/`/OutputIntents`).
                if comps == 3
                    && bpc == 8
                    && space.family() == Family::DeviceRGB
                    && self.meta.decode == [(0.0, 1.0), (0.0, 1.0), (0.0, 1.0)]
                    && (options.color.rules != Rules::Iso
                        || (options.color.default_rgb.is_none()
                            && options.color.output_intent_profile.is_none()))
                    && let SampleData::U8(src) = &self.samples
                {
                    let mut out = Vec::with_capacity(rgba_len);
                    for &[r, g, b] in src.as_chunks::<3>().0 {
                        out.extend_from_slice(&[r, g, b, 255]);
                    }
                    return Ok(RgbaImage {
                        width,
                        height,
                        pixels: out,
                    });
                }

                let mut out = vec![0_u8; rgba_len];
                const CHUNK: usize = 64;
                let mut f32_chunk = [0.0_f32; CHUNK * 4];
                let mut rgb8_chunk = [[0_u8; 3]; CHUNK];
                let mut raw_px = [0_u16; 4];
                let w_usize = width as usize;

                let mut px_idx = 0_usize;
                while px_idx < total_px {
                    let batch = (total_px - px_idx).min(CHUNK);
                    if let SampleData::U8(src) = &self.samples {
                        for i in 0..batch {
                            let s_off = (px_idx + i) * comps;
                            let d_off = i * comps;
                            for c in 0..comps {
                                let (base, step) = decode_factors[c];
                                f32_chunk[d_off + c] = base + f32::from(src[s_off + c]) * step;
                            }
                        }
                    } else {
                        for i in 0..batch {
                            let p = px_idx + i;
                            let x = (p % w_usize) as u32;
                            let y = (p / w_usize) as u32;
                            let _ = self.pixel_raw(x, y, &mut raw_px[..comps]);
                            let d_off = i * comps;
                            for c in 0..comps {
                                let (base, step) = decode_factors[c];
                                f32_chunk[d_off + c] = base + f32::from(raw_px[c]) * step;
                            }
                        }
                    }
                    let _ = space.eval_pixels_srgb8_with_rules(
                        &f32_chunk[..batch * comps],
                        &mut rgb8_chunk[..batch],
                        [0, 0, 0],
                        options.color.rules,
                    );
                    let out_slice =
                        &mut out[px_idx * 4..(px_idx + batch) * 4].as_chunks_mut::<4>().0;
                    for (dst, &[r, g, b]) in out_slice.iter_mut().zip(&rgb8_chunk[..batch]) {
                        *dst = [r, g, b, 255];
                    }
                    px_idx += batch;
                }
                return Ok(RgbaImage {
                    width,
                    height,
                    pixels: out,
                });
            }
        }

        // Pre-evaluate `/Matte` into sRGB using `matte_space` (the base space for `Indexed`).
        let matte_srgb: Option<[f32; 3]> = resolved_smask
            .as_ref()
            .and_then(|sm| sm.matte.as_deref())
            .and_then(|m| matte_space.eval_with_rules(m, options.color.rules))
            .and_then(|p| p.srgb());

        let use_iso_matte =
            matches!(options.color.rules, Rules::Iso) && space.family() != Family::Indexed;

        // Precompute a 256-entry sRGB LUT for 1-component `<= 8`-bit masked images whenever
        // component-domain ISO `/Matte` is inactive (for example `Indexed` + `/SMask` + `/Matte`).
        let masked_lut: Option<[Option<[f32; 3]>; 256]> = if comps == 1
            && bpc <= 8
            && !(use_iso_matte
                && resolved_smask
                    .as_ref()
                    .and_then(|sm| sm.matte.as_ref())
                    .is_some())
        {
            let mut table = [None; 256];
            let (base, step) = decode_factors[0];
            for (raw_val, slot) in table[..(1_usize << bpc)].iter_mut().enumerate() {
                let mapped = [base + (raw_val as f32) * step];
                *slot = space
                    .eval_with_rules(&mapped, options.color.rules)
                    .and_then(|p| p.srgb());
            }
            Some(table)
        } else {
            None
        };

        let mut out = vec![0_u8; rgba_len];
        let mut raw_buf = vec![0_u16; comps];
        let mut dec_buf = vec![0.0_f32; comps];

        for y in 0..height {
            for x in 0..width {
                let px_offset = ((y as usize) * (width as usize) + (x as usize)) * 4;

                // Read raw integer samples once for both color-key check and `/Decode` mapping.
                let _ = self.pixel_raw(x, y, &mut raw_buf[..comps]);

                if let Some(ranges) = color_key {
                    let all_match =
                        ranges
                            .iter()
                            .zip(&raw_buf[..comps])
                            .all(|(&(lo, hi), &sample)| {
                                let s = u32::from(sample);
                                lo <= s && s <= hi
                            });
                    if all_match {
                        continue;
                    }
                }

                if let Some(mask_img) = &resolved_stencil_mask {
                    let mx = sample_coord(x, width, mask_img.width());
                    let my = sample_coord(y, height, mask_img.height());
                    let mut m_val = [0.0_f32; 1];
                    let _ = mask_img.pixel_decoded(mx, my, &mut m_val);
                    // In an explicit `/Mask` stencil, `1` leaves backdrop unchanged (masked out).
                    if m_val[0] >= 0.5 {
                        continue;
                    }
                }

                // Determine alpha from `/SMask` or JPX `/SMaskInData`.
                let alpha_u8 = if let Some(sm) = &resolved_smask {
                    let sx = sample_coord(x, width, sm.image.width());
                    let sy = sample_coord(y, height, sm.image.height());
                    let mut a_val = [0.0_f32; 1];
                    let _ = sm.image.pixel_decoded(sx, sy, &mut a_val);
                    (a_val[0].clamp(0.0, 1.0) * 255.0).round() as u8
                } else if let Some(emb_a) = &self.embedded_alpha {
                    emb_a[(y as usize) * (width as usize) + (x as usize)]
                } else {
                    255
                };

                if alpha_u8 == 0 {
                    continue;
                }

                let mut rgb = if let Some(table) = &masked_lut {
                    let Some(c) = table[usize::from(raw_buf[0])] else {
                        continue;
                    };
                    c
                } else {
                    for c in 0..comps {
                        let (base, step) = decode_factors[c];
                        dec_buf[c] = base + f32::from(raw_buf[c]) * step;
                    }

                    // Apply ISO §11.6.5.3 component-domain `/Matte` un-premultiplication when in
                    // ISO mode and not Indexed.
                    if use_iso_matte
                        && let Some(sm) = &resolved_smask
                        && let Some(matte) = &sm.matte
                        && alpha_u8 < 255
                    {
                        let a = f32::from(alpha_u8) / 255.0;
                        for c in 0..comps {
                            let (lo, hi) = sorted_pair(
                                self.meta.decode[c].0 as f32,
                                self.meta.decode[c].1 as f32,
                            );
                            dec_buf[c] = (matte[c] + (dec_buf[c] - matte[c]) / a).clamp(lo, hi);
                        }
                    }

                    let Some(paint) = space.eval_with_rules(&dec_buf[..comps], options.color.rules)
                    else {
                        continue;
                    };
                    let Some(c) = paint.srgb() else {
                        continue;
                    };
                    c
                };

                if !use_iso_matte
                    && let Some(mr) = matte_srgb
                    && alpha_u8 < 255
                {
                    let a = f32::from(alpha_u8) / 255.0;
                    rgb[0] = (mr[0] + (rgb[0] - mr[0]) / a).clamp(0.0, 1.0);
                    rgb[1] = (mr[1] + (rgb[1] - mr[1]) / a).clamp(0.0, 1.0);
                    rgb[2] = (mr[2] + (rgb[2] - mr[2]) / a).clamp(0.0, 1.0);
                }

                out[px_offset] = quantize_u8(rgb[0]);
                out[px_offset + 1] = quantize_u8(rgb[1]);
                out[px_offset + 2] = quantize_u8(rgb[2]);
                out[px_offset + 3] = alpha_u8;
            }
        }

        Ok(RgbaImage {
            width,
            height,
            pixels: out,
        })
    }
}

/// Whether fax data is what an inline image's bytes are: `CCITTFaxDecode` its only filter, or
/// the first of them, in `dict`, the image's dictionary with its names in full
/// ([`InlineImage::to_dict`]).
fn fax_comes_first(dict: &Dict) -> bool {
    let first = dict
        .get(b"Filter")
        .and_then(|filter| match filter.as_array() {
            Some(filters) => filters.first(),
            None => Some(filter),
        });
    first.and_then(Object::as_name) == Some(b"CCITTFaxDecode")
}

/// Where the data of an inline image that ends at `image_end`, after its `EI`, ends as ISO
/// 32000-2 has it (8.9.7): before the white-space that comes before `EI`, a byte of it, as the
/// image's length counts it. `kept` where that's no further, where no white-space (7.2.3) is
/// there, or where `content` doesn't end the image so.
fn iso_data_end(content: &[u8], kept: usize, image_end: usize) -> usize {
    let Some(before) = image_end.checked_sub(3) else {
        return kept;
    };
    match content.get(before..image_end) {
        Some([b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ', b'E', b'I']) => kept.max(before),
        _ => kept,
    }
}

#[inline]
fn sample_coord(coord: u32, src_extent: u32, mask_extent: u32) -> u32 {
    if src_extent == mask_extent {
        return coord;
    }
    let mapped =
        ((u64::from(coord) * 2 + 1) * u64::from(mask_extent)) / (u64::from(src_extent) * 2);
    (mapped as u32).min(mask_extent.saturating_sub(1))
}

#[inline]
fn sorted_pair(a: f32, b: f32) -> (f32, f32) {
    if a <= b { (a, b) } else { (b, a) }
}

#[inline]
fn quantize_u8(v: f32) -> u8 {
    if v.is_finite() {
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    } else {
        0
    }
}

struct LoadedSMask {
    image: RawImage,
    matte: Option<Vec<f32>>,
}

/// Whether an image's mask or soft mask that doesn't read is gone without,
/// told as a fault, as PDFium draws the image without it: where the file broke
/// its data ([`Unreadable::goes_without`]), or it's one item past what an item
/// may decode to (`Why::Limit`), refused alone. Every other reason is the
/// caller's, and the image's error.
fn goes_without(unreadable: &Unreadable) -> bool {
    unreadable.goes_without() || unreadable.why == Why::Limit
}

fn load_smask<'o, O, S>(
    objects: O,
    smask_id: ObjectId,
    parent_components: u8,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<LoadedSMask>, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let place = Place::new(Some(smask_id), None);
    let reading = Reading {
        objects,
        rules: options.color.rules,
        place,
    };
    // The soft mask's stream as a reference to it is read: by ISO 32000-2's rules through its
    // chain, by PDFium's as `GetStreamFor` reads it. What the file damaged is gone without, told.
    let Some((smask_id, smask_obj)) = reading.object(smask_id, sink)? else {
        sink.fault(place, Fault::InvalidSMask);
        return Ok(None);
    };
    let Some(smask_stream) = smask_obj.as_stream() else {
        sink.fault(place, Fault::InvalidSMask);
        return Ok(None);
    };

    let matte = parse_matte(&reading, &smask_stream.dict, parent_components, place, sink)?;

    let sub_opts = DecodeOptions {
        color: EvalOptions::from_spaces(options.color.rules, None),
        stencil_color: [0, 0, 0, 255],
        apply_masks: false,
    };
    match decode_xobject_raw_with(objects, smask_id, None, &sub_opts, budget, sink) {
        Ok(raw) if !raw.meta.stencil && raw.meta.components == 1 => {
            Ok(Some(LoadedSMask { image: raw, matte }))
        }
        Ok(_) => {
            sink.fault(place, Fault::InvalidSMask);
            Ok(None)
        }
        Err(Error::Unreadable(u)) if !goes_without(&u) => Err(Error::Unreadable(u)),
        Err(_) => {
            sink.fault(place, Fault::InvalidSMask);
            Ok(None)
        }
    }
}

/// The soft mask's `/Matte`: an array of a number for each of the parent's components, reached
/// as `reading` reaches a value and each element a number as it reads one
/// ([`Reading::number`]), finite; none and [`Fault::InvalidMatte`] for anything else.
fn parse_matte<'o, R, S>(
    reading: &Reading<R>,
    dict: &'o Dict,
    parent_components: u8,
    place: Place,
    sink: &mut S,
) -> Result<Option<Vec<f32>>, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(b"Matte") else {
        return Ok(None);
    };
    let Some(obj) = reading.value(raw, sink)? else {
        sink.fault(place, Fault::InvalidMatte);
        return Ok(None);
    };
    let Some(arr) = obj.as_array() else {
        sink.fault(place, Fault::InvalidMatte);
        return Ok(None);
    };
    if arr.len() != usize::from(parent_components) {
        sink.fault(place, Fault::InvalidMatte);
        return Ok(None);
    }
    let mut vals = Vec::with_capacity(arr.len());
    for item in arr {
        match reading.number(item, sink)? {
            Some(v) if v.is_finite() => vals.push(v as f32),
            _ => {
                sink.fault(place, Fault::InvalidMatte);
                return Ok(None);
            }
        }
    }
    Ok(Some(vals))
}

fn load_stencil_mask<'o, O, S>(
    objects: O,
    mask_id: ObjectId,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<RawImage>, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let place = Place::new(Some(mask_id), None);
    let sub_opts = DecodeOptions {
        color: options.color,
        stencil_color: [0, 0, 0, 255],
        apply_masks: false,
    };
    match decode_xobject_raw_with(objects, mask_id, None, &sub_opts, budget, sink) {
        Ok(raw) if raw.meta.stencil => Ok(Some(raw)),
        Ok(_) => {
            sink.fault(place, Fault::InvalidMask);
            Ok(None)
        }
        Err(Error::Unreadable(u)) if !goes_without(&u) => Err(Error::Unreadable(u)),
        Err(_) => {
            sink.fault(place, Fault::InvalidMask);
            Ok(None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_from_dict_and_stream<'o, O, S>(
    objects: O,
    dict: &'o Dict,
    decoded_stream: &pdf_objects::DecodedStream<'_>,
    resources: Option<&'o Object>,
    options: &DecodeOptions<'o>,
    budget: &mut Budget,
    place: Option<Place>,
    sink: &mut S,
) -> Result<RawImage, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let place_or_nowhere = place.unwrap_or_else(|| Place::new(None, None));
    // Each entry of the header read by the image's rules, through `access`.
    let reading = Reading {
        objects,
        rules: options.color.rules,
        place: place_or_nowhere,
    };

    let width_i64 = reading
        .integer(dict, b"Width", sink)?
        .ok_or(Error::NotAnImage)?;
    let height_i64 = reading
        .integer(dict, b"Height", sink)?
        .ok_or(Error::NotAnImage)?;
    if width_i64 <= 0 || height_i64 <= 0 {
        return Err(Error::NotAnImage);
    }
    // A side past what a `u32` holds comes to more than any buffer of the image may: a bit a
    // pixel, its rows are past the most `stream_bytes` can be for it.
    let (Ok(width), Ok(height)) = (u32::try_from(width_i64), u32::try_from(height_i64)) else {
        let least = (width_i64 as u64)
            .div_ceil(8)
            .saturating_mul(height_i64 as u64);
        return Err(past(budget, least.max(budget.stream_bytes() as u64 + 1)));
    };
    let _ = check_dimensions(width, height)?;

    // Determine trailing codec filter (if any) and reject unsupported post-codec chains.
    let (codec, codec_parms) = match &decoded_stream.tail {
        None => (ImageCodec::Raw, None),
        Some(tail) => {
            if !tail.after.is_empty() {
                return Err(Error::UnsupportedFilter {
                    filter: tail.after[0].name.to_vec(),
                });
            }
            let c = match &tail.first.name[..] {
                b"DCTDecode" | b"DCT" => ImageCodec::Dct,
                b"CCITTFaxDecode" | b"CCF" => ImageCodec::CcittFax,
                b"JBIG2Decode" => ImageCodec::Jbig2,
                b"JPXDecode" => ImageCodec::Jpx,
                other => {
                    return Err(Error::UnsupportedFilter {
                        filter: other.to_vec(),
                    });
                }
            };
            (c, tail.first.parms.as_ref())
        }
    };

    // By PDFium's rules an image whose dictionary has no `/ColorSpace` is a mask too, but a
    // JPEG 2000 one (`CPDF_DIB::LoadColorInfo`): so one whose `/ImageMask` `GetBooleanFor` reads
    // as false, a `true` by reference among them, is a mask where it names no color space.
    let stencil = reading.boolean(dict, b"ImageMask", sink)?.unwrap_or(false)
        || (options.color.rules != Rules::Iso
            && codec != ImageCodec::Jpx
            && dict.get(b"ColorSpace").is_none());
    // By PDFium's rules an integer other than 0, as `CPDF_Image` reads it (`GetIntegerFor`).
    let interpolate = match options.color.rules {
        Rules::Iso => reading
            .boolean(dict, b"Interpolate", sink)?
            .unwrap_or(false),
        _ => reading
            .integer(dict, b"Interpolate", sink)?
            .is_some_and(|n| n != 0),
    };

    let smask_in_data = if codec == ImageCodec::Jpx {
        match reading.integer(dict, b"SMaskInData", sink)?.unwrap_or(0) {
            1 => SMaskInData::Separate,
            2 => SMaskInData::Premultiplied,
            _ => SMaskInData::None,
        }
    } else {
        SMaskInData::None
    };

    // Per ISO 32000-2 Table 87, `/SMask` shall not be specified when `/SMaskInData` is non-zero;
    // when `/SMaskInData` is non-zero, embedded JPX alpha takes precedence.
    let smask = if smask_in_data != SMaskInData::None {
        None
    } else {
        dict.get(b"SMask").and_then(Object::as_reference)
    };

    // A key PDFium never reads, read as ISO 32000-2 reads it by either rules.
    let intent = reading
        .unread_name(dict, b"Intent", sink)?
        .map(RenderingIntent::from_name);

    let oc = dict.get(b"OC").and_then(Object::as_reference);

    let dict_bpc = reading.integer(dict, b"BitsPerComponent", sink)?;

    // Resolve `/ColorSpace` when not a stencil.
    let spaces = Spaces::read(objects, resources)?;
    let mut eval_opts = options.color;
    if eval_opts.rules == Rules::Iso {
        if eval_opts.default_gray.is_none() {
            eval_opts.default_gray = spaces.and_then(|s| s.get(b"DefaultGray")).map(|n| n.value);
        }
        if eval_opts.default_rgb.is_none() {
            eval_opts.default_rgb = spaces.and_then(|s| s.get(b"DefaultRGB")).map(|n| n.value);
        }
        if eval_opts.default_cmyk.is_none() {
            eval_opts.default_cmyk = spaces.and_then(|s| s.get(b"DefaultCMYK")).map(|n| n.value);
        }
    }

    let (prepared_space, had_pdf_color_space) = if stencil {
        if dict.get(b"ColorSpace").is_some() {
            sink.fault(place_or_nowhere, Fault::StencilHasColorSpace);
        }
        (None, false)
    } else if let Some(cs_obj) = lookup_color_space_object(&reading, dict, spaces, sink)? {
        let mut forwarder = ColorFaultForwarder { inner: sink };
        let Some(prep) =
            PreparedSpace::prepare(objects, cs_obj, &eval_opts, budget, &mut forwarder)?
        else {
            return Err(Error::MissingColorSpace);
        };
        (Some(prep), true)
    } else if codec == ImageCodec::Jpx {
        // JPXDecode allows omitting `/ColorSpace`; `decode_jpx` supplies the JP2 container's space.
        (None, false)
    } else {
        return Err(Error::MissingColorSpace);
    };

    // Validate initial `/BitsPerComponent` before running codecs.
    // Per ISO 32000-2 §7.4.9, `/BitsPerComponent` is optional and ignored for `JPXDecode`.
    // Under `Rules::Pdfium`, the value is `GetIntegerFor`'s (0 for what's no number), and PDFium
    // takes no image whose value is past 0 to 16, whatever its filter (`CPDF_DIB::LoadColorInfo`).
    // Within that, it takes a stencil mask's bits as 1 (`LoadColorInfo`), and a
    // `CCITTFaxDecode` or `JBIG2Decode` image's as 1 and a `DCTDecode` image's as 8
    // (`ValidateDictParam`), whatever `/BitsPerComponent` says; a value it sets aside that the
    // image's kind doesn't allow is told.
    let pdfium = eval_opts.rules != Rules::Iso;
    if pdfium
        && let Some(bpc) = dict_bpc
        && !(0..=16).contains(&bpc)
    {
        return Err(Error::InvalidBitsPerComponent { bpc });
    }
    let initial_bpc: u8 = if codec == ImageCodec::Jpx {
        if stencil { 1 } else { 8 }
    } else if stencil || matches!(codec, ImageCodec::CcittFax | ImageCodec::Jbig2) {
        match dict_bpc {
            None | Some(1) => 1,
            Some(other) if !pdfium => {
                return Err(Error::InvalidBitsPerComponent { bpc: other });
            }
            Some(_) => {
                sink.fault(place_or_nowhere, Fault::InvalidBitsPerComponent);
                1
            }
        }
    } else {
        match (codec, dict_bpc) {
            (ImageCodec::Dct, None) => 8,
            (_, Some(v @ (1 | 2 | 4 | 8 | 16))) => v as u8,
            (ImageCodec::Dct, Some(_)) if pdfium => {
                sink.fault(place_or_nowhere, Fault::InvalidBitsPerComponent);
                8
            }
            (_, Some(other)) => return Err(Error::InvalidBitsPerComponent { bpc: other }),
            (_, None) => return Err(Error::InvalidBitsPerComponent { bpc: 0 }),
        }
    };

    // Run codec or unpack raw stream bytes.
    let (final_w, final_h, final_bpc, final_comps, samples, embedded_alpha, final_space) =
        match codec {
            ImageCodec::Raw => {
                let comps = if stencil {
                    1_u8
                } else {
                    u8::try_from(prepared_space.as_ref().unwrap().components())
                        .map_err(|_| Error::MissingColorSpace)?
                };
                let s = decode_raw_samples(
                    &decoded_stream.data,
                    width,
                    height,
                    comps,
                    initial_bpc,
                    budget,
                    place_or_nowhere,
                    sink,
                )?;
                (width, height, initial_bpc, comps, s, None, prepared_space)
            }
            ImageCodec::CcittFax => {
                let comps = if stencil {
                    1_u8
                } else {
                    let c = prepared_space.as_ref().unwrap().components();
                    if c != 1 {
                        return Err(Error::Codec {
                            codec: ImageCodec::CcittFax,
                            detail: format!("CCITTFaxDecode requires 1-component space, got {c}"),
                        });
                    }
                    1_u8
                };
                if initial_bpc != 1 {
                    return Err(Error::InvalidBitsPerComponent {
                        bpc: i64::from(initial_bpc),
                    });
                }
                let s = decode_ccitt(
                    objects,
                    &decoded_stream.data,
                    codec_parms,
                    width,
                    height,
                    eval_opts.rules,
                    budget,
                    place_or_nowhere,
                    sink,
                )?;
                (width, height, 1, comps, s, None, prepared_space)
            }
            ImageCodec::Jbig2 => {
                let comps = if stencil {
                    1_u8
                } else {
                    let c = prepared_space.as_ref().unwrap().components();
                    if c != 1 {
                        return Err(Error::Codec {
                            codec: ImageCodec::Jbig2,
                            detail: format!("JBIG2Decode requires 1-component space, got {c}"),
                        });
                    }
                    1_u8
                };
                if initial_bpc != 1 {
                    return Err(Error::InvalidBitsPerComponent {
                        bpc: i64::from(initial_bpc),
                    });
                }
                let jb = decode_jbig2(
                    objects,
                    &decoded_stream.data,
                    codec_parms,
                    width,
                    height,
                    eval_opts.rules,
                    budget,
                    place_or_nowhere,
                    sink,
                )?;
                (
                    jb.width,
                    jb.height,
                    1,
                    comps,
                    jb.samples,
                    None,
                    prepared_space,
                )
            }
            ImageCodec::Dct => {
                if stencil {
                    return Err(Error::Codec {
                        codec: ImageCodec::Dct,
                        detail: "DCTDecode cannot be used with /ImageMask true".to_string(),
                    });
                }
                let expected_comps = u8::try_from(prepared_space.as_ref().unwrap().components())
                    .map_err(|_| Error::MissingColorSpace)?;
                let dct = decode_dct(
                    objects,
                    &decoded_stream.data,
                    codec_parms,
                    width,
                    height,
                    expected_comps,
                    eval_opts.rules,
                    budget,
                    place_or_nowhere,
                    sink,
                )?;
                if dct.components != expected_comps {
                    return Err(Error::Codec {
                        codec: ImageCodec::Dct,
                        detail: format!(
                            "JPEG component count ({}) does not match /ColorSpace ({expected_comps})",
                            dct.components
                        ),
                    });
                }
                (
                    dct.width,
                    dct.height,
                    8,
                    dct.components,
                    dct.samples,
                    None,
                    prepared_space,
                )
            }
            ImageCodec::Jpx => {
                let jpx = decode_jpx(
                    &decoded_stream.data,
                    width,
                    height,
                    prepared_space.as_ref(),
                    stencil,
                    smask_in_data,
                    &eval_opts,
                    budget,
                    place_or_nowhere,
                    sink,
                )?;
                if stencil {
                    if jpx.components != 1 || jpx.raw_depth != 1 {
                        return Err(Error::Codec {
                            codec: ImageCodec::Jpx,
                            detail: format!(
                                "JPXDecode with /ImageMask true requires a single 1-bit channel, got {} channels at {} bpc",
                                jpx.components, jpx.raw_depth
                            ),
                        });
                    }
                    (jpx.width, jpx.height, 1, 1, jpx.samples, None, None)
                } else {
                    let space = prepared_space.or(jpx.embedded_space);
                    let Some(sp) = space else {
                        return Err(Error::MissingColorSpace);
                    };
                    if u32::from(jpx.components) != sp.components() {
                        return Err(Error::Codec {
                            codec: ImageCodec::Jpx,
                            detail: format!(
                                "JPX component count ({}) does not match /ColorSpace ({})",
                                jpx.components,
                                sp.components()
                            ),
                        });
                    }
                    (
                        jpx.width,
                        jpx.height,
                        jpx.bpc,
                        jpx.components,
                        jpx.samples,
                        jpx.embedded_alpha,
                        Some(sp),
                    )
                }
            }
        };

    let default_decode = if stencil {
        vec![(0.0, 1.0)]
    } else {
        final_space
            .as_ref()
            .and_then(|s| s.default_decode(final_bpc))
            .unwrap_or_else(|| vec![(0.0, 1.0); usize::from(final_comps)])
    };

    // Per ISO 32000-2 §7.4.9 / Table 87, `/Decode` is ignored on `JPXDecode` streams that omit
    // `/ColorSpace` unless `/ImageMask` is `true`.
    let decode = if codec == ImageCodec::Jpx && !stencil && !had_pdf_color_space {
        default_decode
    } else {
        parse_decode(&reading, dict, final_comps, default_decode, place, sink)?
    };

    let mask = parse_mask(&reading, dict, final_comps, final_bpc, stencil, place, sink)?;

    let meta = ImageMeta {
        width: final_w,
        height: final_h,
        bits_per_component: final_bpc,
        components: final_comps,
        color_space: final_space.as_ref().map(PreparedSpace::family),
        stencil,
        interpolate,
        decode,
        mask,
        smask,
        smask_in_data,
        intent,
        oc,
    };

    Ok(RawImage {
        meta,
        codec,
        samples,
        embedded_alpha,
        prepared_space: final_space,
    })
}
