//! Image dictionary metadata, codec kinds, mask specifications, and rendering intents.

pub use pdf_color::RenderingIntent;
use pdf_color::{Family, PreparedSpace, Spaces};
use std::borrow::Cow;

use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::HOPS;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable, access};

use crate::error::Error;
use crate::fault::Fault;

/// Codec used to compress the image's sample stream after any leading standard filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageCodec {
    /// Uncompressed or standard-filtered (`FlateDecode`, `LZWDecode`, `ASCII85Decode`,
    /// `ASCIIHexDecode`, `RunLengthDecode`) packed sample bits.
    Raw,
    /// ISO/IEC 10918-1 JPEG (`DCTDecode` / `DCT`).
    Dct,
    /// ITU-T T.4 / T.6 bi-level facsimile (`CCITTFaxDecode` / `CCF`).
    CcittFax,
    /// ITU-T T.88 / ISO/IEC 14492 bi-level (`JBIG2Decode`).
    Jbig2,
    /// ISO/IEC 15444 JPEG 2000 (`JPXDecode`).
    Jpx,
}

/// The codec's name in a message: its filter's name less `Decode` (`DCT`,
/// `CCITTFax`, `JBIG2`, `JPX`), and `raw` for samples no codec compressed.
impl std::fmt::Display for ImageCodec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ImageCodec::Raw => "raw",
            ImageCodec::Dct => "DCT",
            ImageCodec::CcittFax => "CCITTFax",
            ImageCodec::Jbig2 => "JBIG2",
            ImageCodec::Jpx => "JPX",
        })
    }
}

/// Hard-mask specification from `/Mask` on an image dictionary (ISO 32000-2, §8.9.6.3–§8.9.6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MaskSpec {
    /// No `/Mask` entry.
    None,
    /// Explicit 1-bit `/ImageMask true` stream XObject.
    Stencil(ObjectId),
    /// Color-key mask `[min_0 max_0 ... min_{n-1} max_{n-1}]` in raw pre-`/Decode` sample integers.
    ColorKey(Vec<(u32, u32)>),
}

/// Embedded soft-mask mode `/SMaskInData` for `JPXDecode` streams (ISO 32000-2, Table 87).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SMaskInData {
    /// `0` (default): ignore any alpha channel in the image codestream.
    #[default]
    None,
    /// `1`: codestream includes a straight (un-premultiplied) opacity channel.
    Separate,
    /// `2`: codestream includes a premultiplied opacity channel (matte black `[0, ...]`).
    Premultiplied,
}

/// Parsed metadata for an Image XObject or inline image (`BI..ID..EI`).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ImageMeta {
    /// Intrinsic pixel width (`/Width` or `/W`, `>= 1`).
    pub width: u32,
    /// Intrinsic pixel height (`/Height` or `/H`, `>= 1`).
    pub height: u32,
    /// Bits per sample component (`1, 2, 4, 8, 16`).
    pub bits_per_component: u8,
    /// Number of color components per pixel (`1` for `/ImageMask true` stencils).
    pub components: u8,
    /// Resolved color space family (`None` for `/ImageMask true` stencils).
    pub color_space: Option<Family>,
    /// `true` when `/ImageMask` (`/IM`) is `true`.
    pub stencil: bool,
    /// Interpolation hint (`/Interpolate` or `/I`; default `false`).
    pub interpolate: bool,
    /// Resolved `/Decode` intervals `(d_min, d_max)` of length `components`.
    pub decode: Vec<(f64, f64)>,
    /// Optional `/Mask` specification (explicit stencil stream or pre-`/Decode` color-key array).
    pub mask: MaskSpec,
    /// Optional indirect `/SMask` soft-mask stream ID (ignored when `smask_in_data != None` per
    /// ISO 32000-2 Table 87).
    pub smask: Option<ObjectId>,
    /// `/SMaskInData` mode (`0, 1, 2`) for `JPXDecode` images.
    pub smask_in_data: SMaskInData,
    /// Optional `/Intent` rendering intent.
    pub intent: Option<RenderingIntent>,
    /// Optional `/OC` optional-content reference.
    pub oc: Option<ObjectId>,
}

impl ImageMeta {
    /// Constructs [`ImageMeta`] with standard defaults (`interpolate = false`,
    /// [`MaskSpec::None`], `smask = None`, [`SMaskInData::None`], `intent = None`, `oc = None`,
    /// and standard Table 90 `/Decode` intervals for `color_space` and `bits_per_component`).
    ///
    /// All fields on [`ImageMeta`] are `pub`, so callers can customize `decode`, `mask`, `smask`,
    /// `interpolate`, `intent`, or `oc` on the returned struct before calling
    /// [`RawImage::from_parts`](crate::RawImage::from_parts).
    #[must_use]
    pub fn new(
        width: u32,
        height: u32,
        bits_per_component: u8,
        components: u8,
        color_space: Option<Family>,
        stencil: bool,
    ) -> Self {
        let decode = if stencil {
            vec![(0.0, 1.0)]
        } else {
            match color_space {
                Some(Family::Indexed) => {
                    let hi = if (1..=32).contains(&bits_per_component) {
                        ((1_u64 << bits_per_component) - 1) as f64
                    } else {
                        255.0
                    };
                    vec![(0.0, hi)]
                }
                Some(Family::Lab) => vec![(0.0, 100.0), (-100.0, 100.0), (-100.0, 100.0)],
                _ => vec![(0.0, 1.0); usize::from(components)],
            }
        };
        Self {
            width,
            height,
            bits_per_component,
            components,
            color_space,
            stencil,
            interpolate: false,
            decode,
            mask: MaskSpec::None,
            smask: None,
            smask_in_data: SMaskInData::None,
            intent: None,
            oc: None,
        }
    }

    /// Whether `/Decode` equals the default intervals for this image's color space and bit depth.
    #[must_use]
    pub fn has_default_decode(&self, space: Option<&PreparedSpace>) -> bool {
        if self.stencil {
            return self.decode == [(0.0, 1.0)];
        }
        match space.and_then(|s| s.default_decode(self.bits_per_component)) {
            Some(def) => self.decode == def,
            None => false,
        }
    }
}

/// `access`' `fault` as the crate tells it, where it tells it: an object the file damaged as
/// [`Fault::Damaged`], at the image's `place`. Every read of an image's dictionary tells
/// `access`' faults through it.
///
/// The rest are told nothing: a reference to a reference, which PDFium's getters read as none,
/// and a loop of references, which names no object, are each read as a reference to no object
/// is; a value of another type than the read's, a number out of range and a stream read as a
/// dictionary are read as the getter reads them, and where that's no value the reader tells its
/// own fault of the entry where it has one ([`Fault::InvalidDecode`], [`Fault::InvalidMask`],
/// [`Fault::InvalidMatte`]).
pub(crate) fn told(place: Place, fault: access::Fault) -> Option<(Place, Fault)> {
    match fault {
        access::Fault::Damaged { id } => Some((place, Fault::Damaged { id })),
        access::Fault::Chained { .. }
        | access::Fault::Loop { .. }
        | access::Fault::WrongType
        | access::Fault::OutOfRange
        | access::Fault::StreamAsDict => None,
        // A kind `access` gains is told nowhere until it's placed above, which the test over
        // every kind asks for.
        _ => None,
    }
}

/// How an image's dictionary is read: its objects, through `pdf_objects::access`' accessors
/// under `rules`, an object the file damaged none and told at the image's `place`
/// ([`told`]), and one that doesn't read for the caller's reason the error it is, as the read
/// triage has it ([`Unreadable::triage`]).
///
/// Under [`Rules::Pdfium`] each entry is read as PDFium's getter for it reads it (`CPDF_Image`,
/// `CPDF_DIB`, its fax and DCT decoders'): through one reference, an integer as
/// `GetIntegerFor` reads it, a number as `GetFloatAt`, a boolean written in place. Under
/// [`Rules::Iso`] each is read as ISO 32000-2 has it, through its chain of references (7.3.10)
/// as far as [`HOPS`], and of the type it gives the key.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reading<R> {
    pub(crate) objects: R,
    pub(crate) rules: Rules,
    pub(crate) place: Place,
}

impl<'o, R: Resolve<'o> + Copy> Reading<R> {
    /// What `read`, a read of `access`', gives, its faults told as the crate's ([`told`]).
    fn read<T, S: Sink<Fault> + ?Sized>(
        &self,
        sink: &mut S,
        read: impl FnOnce(R, &mut dyn Sink<access::Fault>) -> Result<T, Unreadable>,
    ) -> Result<T, Error> {
        let place = self.place;
        let mut telling = map_sink(sink, |_, fault| told(place, fault));
        Ok(read(self.objects, &mut telling)?)
    }

    /// Object `id`, as a reference to it is read, with the number of the object it is: by ISO
    /// 32000-2's rules through the chain it begins, the last number followed; by PDFium's that
    /// object, `id`.
    pub(crate) fn object<S: Sink<Fault> + ?Sized>(
        &self,
        id: ObjectId,
        sink: &mut S,
    ) -> Result<Option<(ObjectId, &'o Object)>, Error> {
        self.read(sink, |objects, sink| match self.rules {
            Rules::Iso => Ok(access::follow_id_with(objects, id, HOPS, sink)?
                .map(|reached| (reached.owner.unwrap_or(id), reached.object))),
            _ => Ok(
                access::resolve_with(&objects, id, None, None, sink)?.map(|object| (id, object))
            ),
        })
    }

    /// `value` as the rules reach it: by ISO 32000-2's through its chain of references; by
    /// PDFium's as `GetDirectObjectFor` reaches it, through one reference, one to a reference
    /// none. Its object with the number of the object it's in.
    pub(crate) fn reached<S: Sink<Fault> + ?Sized>(
        &self,
        value: &'o Object,
        sink: &mut S,
    ) -> Result<Option<access::Reached<'o>>, Error> {
        self.read(sink, |objects, sink| match self.rules {
            Rules::Iso => access::follow_non_null_with(objects, value, None, HOPS, sink),
            _ => access::direct_with(objects, value, None, sink),
        })
    }

    /// [`Reading::reached`]'s object alone.
    pub(crate) fn value<S: Sink<Fault> + ?Sized>(
        &self,
        value: &'o Object,
        sink: &mut S,
    ) -> Result<Option<&'o Object>, Error> {
        Ok(self.reached(value, sink)?.map(|reached| reached.object))
    }

    /// `dict`'s `key` as an integer, none where it has no such key: by PDFium's rules as
    /// `GetIntegerFor` reads it ([`access::integer_of_with`]), a real cut toward 0 and what's no
    /// number 0; by ISO 32000-2's an integer through its chain, none for anything else.
    pub(crate) fn integer<S: Sink<Fault> + ?Sized>(
        &self,
        dict: &Dict,
        key: &[u8],
        sink: &mut S,
    ) -> Result<Option<i64>, Error> {
        let Some(value) = dict.get(key) else {
            return Ok(None);
        };
        self.read(sink, |objects, sink| {
            access::i64_of_with(objects, value, None, self.rules, HOPS, sink)
        })
    }

    /// `dict`'s `key` as a boolean ([`access::bool_of_with`]): by PDFium's rules as
    /// `GetBooleanFor` reads it, one written in place; by ISO 32000-2's through its chain. None
    /// for anything else, and where it has no such key.
    pub(crate) fn boolean<S: Sink<Fault> + ?Sized>(
        &self,
        dict: &Dict,
        key: &[u8],
        sink: &mut S,
    ) -> Result<Option<bool>, Error> {
        let Some(value) = dict.get(key) else {
            return Ok(None);
        };
        self.read(sink, |objects, sink| {
            access::bool_of_with(objects, value, None, self.rules, HOPS, sink)
        })
    }

    /// `value` as a number: by PDFium's rules as `GetFloatAt` reads an array's element
    /// ([`access::f32_of_with`]), 0 for what's no number; by ISO 32000-2's a number through its
    /// chain ([`access::number_of_with`]), none for anything else.
    pub(crate) fn number<S: Sink<Fault> + ?Sized>(
        &self,
        value: &Object,
        sink: &mut S,
    ) -> Result<Option<f64>, Error> {
        self.read(sink, |objects, sink| match self.rules {
            Rules::Iso => access::number_of_with(objects, value, None, Rules::Iso, HOPS, sink),
            rules => {
                Ok(access::f32_of_with(objects, value, None, rules, HOPS, sink)?.map(f64::from))
            }
        })
    }

    /// `value` as an integer: by PDFium's rules as `GetIntegerAt` reads an array's element
    /// ([`access::i64_of_with`]), what's no number 0; by ISO 32000-2's an integer through its
    /// chain, none for anything else.
    pub(crate) fn integer_of<S: Sink<Fault> + ?Sized>(
        &self,
        value: &Object,
        sink: &mut S,
    ) -> Result<Option<i64>, Error> {
        self.read(sink, |objects, sink| {
            access::i64_of_with(objects, value, None, self.rules, HOPS, sink)
        })
    }

    /// `dict`'s `/Subtype` as the rules read it: by PDFium's as `GetByteStringFor` reads it, a
    /// name's or a string's bytes; by ISO 32000-2's a name through its chain.
    pub(crate) fn subtype<S: Sink<Fault> + ?Sized>(
        &self,
        dict: &'o Dict,
        sink: &mut S,
    ) -> Result<Option<Cow<'o, [u8]>>, Error> {
        self.read(sink, |objects, sink| match self.rules {
            Rules::Iso => {
                Ok(
                    access::name_for_with(objects, dict, None, b"Subtype", Rules::Iso, HOPS, sink)?
                        .map(Cow::Borrowed),
                )
            }
            rules => {
                access::byte_string_for_with(objects, dict, None, b"Subtype", rules, HOPS, sink)
            }
        })
    }

    /// `dict`'s `key` as a name read as ISO 32000-2 reads one, through its chain of references,
    /// by either rules: for a key PDFium never reads (an image's `/Intent`).
    pub(crate) fn unread_name<S: Sink<Fault> + ?Sized>(
        &self,
        dict: &'o Dict,
        key: &[u8],
        sink: &mut S,
    ) -> Result<Option<&'o [u8]>, Error> {
        self.read(sink, |objects, sink| {
            access::name_for_with(objects, dict, None, key, Rules::Iso, HOPS, sink)
        })
    }
}

/// The pixels of a `width × height` image, refusing a side of `0`: what its buffers come to is
/// the budget's to bound, as each is made.
pub(crate) fn check_dimensions(width: u32, height: u32) -> Result<u64, Error> {
    if width == 0 || height == 0 {
        return Err(Error::NotAnImage);
    }
    Ok(u64::from(width) * u64::from(height))
}

/// Resolves a `/ColorSpace` entry from an image dictionary or `/Resources/ColorSpace`, each
/// reached as `reading` reaches a value.
pub(crate) fn lookup_color_space_object<'o, R: Resolve<'o> + Copy, S: Sink<Fault> + ?Sized>(
    reading: &Reading<R>,
    dict: &'o Dict,
    spaces: Option<Spaces<'o>>,
    sink: &mut S,
) -> Result<Option<&'o Object>, Error> {
    let Some(raw) = dict.get(b"ColorSpace") else {
        return Ok(None);
    };
    let Some(cs_obj) = reading.value(raw, sink)? else {
        return Ok(None);
    };
    if let Some(name) = cs_obj.as_name()
        && !matches!(
            name,
            b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"G" | b"RGB" | b"CMYK" | b"Pattern"
        )
        && let Some(named) = spaces.and_then(|s| s.get(name))
    {
        return reading.value(named.value, sink);
    }
    Ok(Some(cs_obj))
}

/// Where a fault in the image's `value` is told: at the value where it has a span of its own,
/// in the image's object; otherwise at the image's `place`, whether that's in the file or in
/// decoded content (an inline image's), or nowhere where none is given.
fn value_place(place: Option<Place>, value: &Object) -> Place {
    let place = place.unwrap_or(Place::new(None, None));
    match value.at() {
        Some(at) => place.with_at(at),
        None => place,
    }
}

/// Parses `/Decode` into `components` `(d_min, d_max)` pairs, falling back to `default_decode` and
/// reporting [`Fault::InvalidDecode`] if `/Decode` is present and malformed: no array as `reading`
/// reaches one, one of another length than `2 * components`, or an element that's no finite
/// number as it reads one ([`Reading::number`]).
pub(crate) fn parse_decode<'o, R, S>(
    reading: &Reading<R>,
    dict: &'o Dict,
    components: u8,
    default_decode: Vec<(f64, f64)>,
    place: Option<Place>,
    sink: &mut S,
) -> Result<Vec<(f64, f64)>, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(b"Decode") else {
        return Ok(default_decode);
    };
    let fault_place = value_place(place, raw);
    let emit_fault = |sink: &mut S| {
        sink.fault(fault_place, Fault::InvalidDecode);
    };
    let Some(obj) = reading.value(raw, sink)? else {
        emit_fault(sink);
        return Ok(default_decode);
    };
    let Some(arr) = obj.as_array() else {
        emit_fault(sink);
        return Ok(default_decode);
    };
    let needed = usize::from(components) * 2;
    if arr.len() != needed {
        emit_fault(sink);
        return Ok(default_decode);
    }
    let mut pairs = Vec::with_capacity(usize::from(components));
    for [lo_obj, hi_obj] in arr.as_chunks::<2>().0 {
        let lo = reading.number(lo_obj, sink)?;
        let hi = reading.number(hi_obj, sink)?;
        match (lo, hi) {
            (Some(a), Some(b)) if a.is_finite() && b.is_finite() => pairs.push((a, b)),
            _ => {
                emit_fault(sink);
                return Ok(default_decode);
            }
        }
    }
    Ok(pairs)
}

/// Parses `/Mask` on an image dictionary into [`MaskSpec`], reached as `reading` reaches a
/// value: a stream the mask's, by its own number; an array a color key.
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_mask<'o, R, S>(
    reading: &Reading<R>,
    dict: &'o Dict,
    components: u8,
    bpc: u8,
    stencil: bool,
    place: Option<Place>,
    sink: &mut S,
) -> Result<MaskSpec, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(b"Mask") else {
        return Ok(MaskSpec::None);
    };
    let fault_place = value_place(place, raw);
    if stencil {
        sink.fault(fault_place, Fault::InvalidMask);
        return Ok(MaskSpec::None);
    }
    let Some(reached) = reading.reached(raw, sink)? else {
        sink.fault(fault_place, Fault::InvalidMask);
        return Ok(MaskSpec::None);
    };
    if reached.object.as_stream().is_some()
        && reached.hops > 0
        && let Some(id) = reached.owner
    {
        return Ok(MaskSpec::Stencil(id));
    }
    if let Some(arr) = reached.object.as_array() {
        return parse_color_key(reading, arr, components, bpc, fault_place, sink);
    }
    sink.fault(fault_place, Fault::InvalidMask);
    Ok(MaskSpec::None)
}

/// A color-key mask's ranges, each element an integer as `reading` reads one
/// ([`Reading::integer_of`]).
fn parse_color_key<'o, R, S>(
    reading: &Reading<R>,
    arr: &'o [Object],
    components: u8,
    bpc: u8,
    place: Place,
    sink: &mut S,
) -> Result<MaskSpec, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let needed = usize::from(components) * 2;
    if needed == 0 || arr.len() < needed || !arr.len().is_multiple_of(2) {
        sink.fault(place, Fault::InvalidMask);
        return Ok(MaskSpec::None);
    }
    let max_sample = if bpc >= 32 {
        u32::MAX
    } else {
        (1_u32 << bpc) - 1
    };
    let mut ranges = Vec::with_capacity(usize::from(components));
    for [lo_obj, hi_obj] in arr[..needed].as_chunks::<2>().0 {
        let lo = reading.integer_of(lo_obj, sink)?;
        let hi = reading.integer_of(hi_obj, sink)?;
        let (Some(lo), Some(hi)) = (lo, hi) else {
            sink.fault(place, Fault::InvalidMask);
            return Ok(MaskSpec::None);
        };
        let lo_clamped = lo.clamp(0, i64::from(max_sample)) as u32;
        let hi_clamped = if hi < 0 {
            // A negative upper bound can never match a non-negative sample; store an inverted range
            // `(1, 0)` so `lo <= sample <= hi` evaluates false.
            ranges.push((1, 0));
            continue;
        } else {
            hi.min(i64::from(max_sample)) as u32
        };
        ranges.push((lo_clamped, hi_clamped));
    }
    Ok(MaskSpec::ColorKey(ranges))
}

#[cfg(test)]
mod tests {
    use pdf_objects::ObjectId;
    use pdf_objects::access::{self, FaultKind};
    use pdf_objects::fault::Place;

    use super::told;
    use crate::Fault;

    /// Of `access`' faults only an object the file damaged is told, as the crate's own, at the
    /// image; each kind is placed.
    #[test]
    fn every_kind_of_access_fault_is_told_as_the_crates() {
        let (id, place) = (
            ObjectId::new(7, 0),
            Place::new(Some(ObjectId::new(4, 0)), None),
        );
        for &kind in FaultKind::ALL {
            let (fault, said) = match kind {
                FaultKind::Damaged => (
                    access::Fault::Damaged { id },
                    Some((place, Fault::Damaged { id })),
                ),
                FaultKind::Chained => (access::Fault::Chained { id }, None),
                FaultKind::Loop => (access::Fault::Loop { id }, None),
                FaultKind::WrongType => (access::Fault::WrongType, None),
                FaultKind::OutOfRange => (access::Fault::OutOfRange, None),
                FaultKind::StreamAsDict => (access::Fault::StreamAsDict, None),
                _ => panic!("{kind:?}: a kind of access' faults placed nowhere"),
            };
            assert_eq!(fault.kind(), kind);
            assert_eq!(told(place, fault), said, "{kind:?}");
        }
    }
}
