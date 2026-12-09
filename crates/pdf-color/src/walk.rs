//! Shared bounded indirect-reference chain walking and stream byte extraction for
//! `space` and `function`.

use std::borrow::Cow;

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, WORK_BYTES};
use pdf_objects::{Object, ObjectId, Resolve, Span, Stream, Streams, Triage, Unreadable, Why};

use crate::fault::Fault;

/// Outcome of following a chain of indirect object references.
pub(crate) enum Reached<'o> {
    /// Non-reference target object.
    At(&'o Object),
    /// Reference to a missing object (or chained reference rejected under PDFium function rules).
    Nothing,
    /// Reference loop, depth/visit cap, or damaged object (already reported to sink if wanted).
    Stopped,
}

/// What a reading spends a visit from: the call's work, a unit a visit, or, for
/// what only a check reads, an allowance of the check's own, so that what a
/// sink wants can't use up what a space holds.
pub(crate) enum Purse<'a> {
    /// The call's budget.
    Work(&'a mut Budget),
    /// A check's own: what it's spent, and the most it may.
    Own { spent: &'a mut usize, most: usize },
}

impl Purse<'_> {
    /// One visit spent, or none left to spend.
    pub(crate) fn spend(&mut self) -> bool {
        match self {
            Purse::Work(budget) => budget.charge_work(1).is_ok(),
            Purse::Own { spent, most } => {
                if **spent < *most {
                    **spent += 1;
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// Follows indirect references starting from `written`, pushing resolved `ObjectId`s onto `path`,
/// each lookup a visit spent from `purse`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn through_refs<'o, R, S>(
    objects: &R,
    written: &'o Object,
    stop_on_chain: bool,
    max_depth: usize,
    purse: &mut Purse<'_>,
    visits_told: &mut bool,
    path: &mut Vec<ObjectId>,
    sink: &mut S,
) -> Result<Reached<'o>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let say = |sink: &mut S, path: &[ObjectId], at: Option<Span>, fault: Fault| {
        if sink.wants() {
            sink.fault(Place::new(path.last().copied(), at), fault);
        }
    };

    let mut object = written;
    let mut followed = 0_usize;
    while let Some(id) = object.as_reference() {
        followed += 1;
        if followed == 2 {
            say(sink, path, object.at(), Fault::Chained);
            if stop_on_chain {
                return Ok(Reached::Nothing);
            }
        }
        if path.contains(&id) {
            say(sink, path, object.at(), Fault::Loop);
            return Ok(Reached::Stopped);
        }
        if path.len() > max_depth {
            say(sink, path, object.at(), Fault::TooDeep);
            return Ok(Reached::Stopped);
        }
        if !purse.spend() {
            if !std::mem::replace(visits_told, true) {
                say(sink, path, object.at(), Fault::TooManyVisits);
            }
            return Ok(Reached::Stopped);
        }
        match objects.try_resolve(id).map_err(Unreadable::triage) {
            Ok(Some(next)) => {
                path.push(id);
                object = next;
            }
            Ok(None) => return Ok(Reached::Nothing),
            Err(Triage::Damaged(_)) => {
                say(sink, path, object.at(), Fault::Damaged { id });
                return Ok(Reached::Stopped);
            }
            Err(Triage::Limit(e) | Triage::Propagate(e)) => return Err(e),
        }
    }
    Ok(Reached::At(object))
}

/// Failure category when decoding a numbered or direct in-memory [`Stream`].
pub(crate) enum StreamDecodeErr {
    /// Decoded data exceeded `limit` bytes.
    Limit,
    /// Stream was damaged, through a filter the reader doesn't take
    /// ([`Unreadable::goes_without`]), unfilterable without an `ObjectId`, or
    /// detached.
    Corrupt,
    /// Non-recoverable reader failure (`Bounds`, `Capped`, `Locked`, `Source`,
    /// `Detached`).
    Unreadable(Unreadable),
}

/// Extracts up to `limit` decoded bytes from `stream` (using `streams.decoded` when `id` is
/// `Some`, or borrowing raw unfiltered bytes when `id` is `None`).
pub(crate) fn decode_stream_or_inline<'a, S: Streams + ?Sized>(
    streams: &'a S,
    stream: &'a Stream,
    id: Option<ObjectId>,
    limit: usize,
) -> Result<Cow<'a, [u8]>, StreamDecodeErr> {
    if let Some(id) = id {
        match streams.decoded(id, limit) {
            Ok(bytes) => Ok(bytes),
            Err(e) if e.why == Why::Limit => Err(StreamDecodeErr::Limit),
            Err(e) if e.goes_without() => Err(StreamDecodeErr::Corrupt),
            Err(e) => Err(StreamDecodeErr::Unreadable(e)),
        }
    } else {
        if stream.dict.has(b"Filter") {
            return Err(StreamDecodeErr::Corrupt);
        }
        let Some(bytes) = stream.data.bytes() else {
            return Err(StreamDecodeErr::Corrupt);
        };
        if bytes.len() > limit {
            return Err(StreamDecodeErr::Limit);
        }
        Ok(Cow::Borrowed(bytes))
    }
}

/// [`decode_stream_or_inline`], up to what one stream may come to under `budget`
/// ([`Budget::stream_limit`]), its bytes charged to the budget's memory while they're held,
/// and to its work, a unit each [`WORK_BYTES`]. The caller gives the memory back
/// ([`Budget::release_bytes`]) once it has made of them what it keeps (an ICC profile's
/// transform, a sampled function's values, a PostScript program), which is charged apart: so
/// a space prepared again and again holds no more each time, and the work bounds how much a
/// call decodes in all. Past what's left of either, [`StreamDecodeErr::Limit`], with nothing
/// charged.
pub(crate) fn decode_held<'a, S: Streams + ?Sized>(
    streams: &'a S,
    stream: &'a Stream,
    id: Option<ObjectId>,
    budget: &mut Budget,
) -> Result<Cow<'a, [u8]>, StreamDecodeErr> {
    let bytes = decode_stream_or_inline(streams, stream, id, budget.stream_limit())?;
    budget
        .charge_bytes(bytes.len())
        .map_err(|_| StreamDecodeErr::Limit)?;
    if budget
        .charge_work((bytes.len() as u64).div_ceil(WORK_BYTES))
        .is_err()
    {
        budget.release_bytes(bytes.len());
        return Err(StreamDecodeErr::Limit);
    }
    Ok(bytes)
}
