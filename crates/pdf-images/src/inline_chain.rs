//! Standard filter-chain decoding for inline images (`BI..ID..EI`) and direct streams.
//!
//! Indirect Image XObjects obtain leading standard-filter output via
//! [`Streams::decoded_standard`](pdf_objects::Streams::decoded_standard). Inline images and direct
//! in-memory streams parse their `/Filter` and `/DecodeParms` pipeline through the shared
//! [`pdf_objects::streams::parse_filter_chain`] reader and run [`pdf_filters::decode_as`] up to the
//! first image codec filter, producing an equivalent [`DecodedStream`](pdf_objects::DecodedStream).

use std::borrow::Cow;

use pdf_filters::{Backend, decode_as};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::Budget;
use pdf_objects::streams::{
    DecodedStream, FilterChainError, Unfiltered, filter_reading, parse_filter_chain,
};
use pdf_objects::{Dict, Resolve, Rules, Unreadable, Why};

use crate::error::Error;
use crate::fault::Fault;
use crate::limits::{past, past_stream};

/// Selects `zlib-rs` when the `zlib-rs` Cargo feature is enabled, or `miniz_oxide` otherwise.
#[inline]
pub(crate) const fn flate_backend() -> Backend {
    #[cfg(feature = "zlib-rs")]
    {
        Backend::ZlibRs
    }
    #[cfg(not(feature = "zlib-rs"))]
    {
        Backend::MinizOxide
    }
}

fn map_unfiltered(why: Unfiltered) -> Error {
    // A chain of references past those the reader follows is its cap, not
    // a filter of the file's.
    if let Unfiltered::Chain { id } = why {
        return Error::Unreadable(Unreadable::new(id, Why::Capped, why.to_string()));
    }
    let filter = match why {
        Unfiltered::Unsupported { filter }
        | Unfiltered::Unwanted { filter }
        | Unfiltered::Parameters { filter, .. } => filter,
        Unfiltered::Filters { .. } => b"<too-many-filters>".to_vec(),
        Unfiltered::Entries { .. } | Unfiltered::NotADictionary | Unfiltered::Key { .. } => {
            b"DecodeParms".to_vec()
        }
        Unfiltered::Integer { key } | Unfiltered::Count { key, .. } => key.as_bytes().to_vec(),
        Unfiltered::Predictor { .. } | Unfiltered::Zero | Unfiltered::Bits { .. } => {
            b"Predictor".to_vec()
        }
        Unfiltered::EarlyChange { .. } => b"EarlyChange".to_vec(),
        Unfiltered::Filter | Unfiltered::Names | Unfiltered::Reference => b"<invalid>".to_vec(),
        _ => b"<invalid>".to_vec(),
    };
    Error::UnsupportedFilter { filter }
}

/// Decodes `raw_bytes` through any leading standard filters declared in `dict`, stopping at the
/// first non-standard filter (`DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, `JPXDecode`, etc.),
/// each read, and decoded, by `rules` ([`parse_filter_chain`], [`filter_reading`]).
/// What a fault stopped short is [`StreamStatus::Partial`](pdf_objects::StreamStatus::Partial),
/// each fault told to `sink`, as [`Streams::decoded_standard`](pdf_objects::Streams::decoded_standard)
/// marks an indirect stream's. What it decodes to comes to no more than `budget`'s
/// [`Budget::stream_limit`], past which it's refused as the budget's or the item's.
pub(crate) fn decode_inline_standard<'a, 'o, R, S>(
    objects: R,
    dict: &'o Dict,
    raw_bytes: &'a [u8],
    budget: &Budget,
    rules: Rules,
    place: Option<Place>,
    sink: &mut S,
) -> Result<DecodedStream<'a>, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let (parsed, _) = match parse_filter_chain(objects, dict, rules) {
        Ok(res) => res,
        Err(FilterChainError::Resolve(u)) => return Err(Error::Unreadable(u)),
        Err(FilterChainError::Unfiltered(why)) => return Err(map_unfiltered(why)),
    };

    let limit = budget.stream_limit();
    if parsed.standard.is_empty() {
        if raw_bytes.len() > limit {
            return Err(past(budget, raw_bytes.len() as u64));
        }
        return Ok(DecodedStream::new(Cow::Borrowed(raw_bytes), parsed.tail));
    }

    let standard = parsed.to_filters();
    let fault_place = place.unwrap_or_else(|| Place::new(None, None));
    let reading = filter_reading(rules);
    let decoded = match decode_as(raw_bytes, &standard, limit, flate_backend(), reading) {
        Ok(bytes) => DecodedStream::new(Cow::Owned(bytes), parsed.tail),
        Err(err) => {
            for &(_, f) in &err.faults {
                if f == pdf_filters::Fault::Limit {
                    return Err(past_stream(budget));
                }
            }
            if err.data.is_empty() && !raw_bytes.is_empty() {
                return Err(Error::NotAnImage);
            }
            for (_, f) in err.faults {
                sink.fault(fault_place, Fault::Filter(f));
            }
            DecodedStream::partial(Cow::Owned(err.data), parsed.tail)
        }
    };
    Ok(decoded)
}
