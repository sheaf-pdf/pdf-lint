//! Shared bounded indirect-reference chain walking and stream byte extraction for
//! `space` and `function`.

use std::borrow::Cow;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{self, Budget, Refused, WORK_BYTES};
use pdf_objects::{Object, ObjectId, Resolve, Rules, Span, Stream, Streams, Unreadable, Why};

use crate::fault::Fault;

/// What a fault of `pdf_objects::access` is told as here: a damaged object as
/// [`Fault::Damaged`], a loop of references as [`Fault::Loop`], a reference to
/// a reference as [`Fault::Chained`], and a value that is no value of the type
/// read (another type, a number out of range, a stream read as a dictionary)
/// as nothing, the reader telling its own fault for it. Every read of the crate
/// that tells `access`' faults tells them through it.
pub(crate) fn told(fault: access::Fault) -> Option<Fault> {
    match fault {
        access::Fault::Damaged { id } => Some(Fault::Damaged { id }),
        access::Fault::Loop { .. } => Some(Fault::Loop),
        access::Fault::Chained { .. } => Some(Fault::Chained),
        access::Fault::WrongType | access::Fault::OutOfRange | access::Fault::StreamAsDict => None,
        // A kind `access` gains is told nowhere until it's placed above,
        // which the test over every kind asks for.
        _ => None,
    }
}

/// A sink as `access` tells it, its faults the crate's ([`told`]), each at the
/// place `access` gives it, that keeps whether an object on the way was lost:
/// damaged, or on a loop of references. It wants every fault, to know that,
/// whatever its own sink wants, and gives its own sink those it wants.
struct Lost<'s, S: ?Sized> {
    sink: &'s mut S,
    lost: bool,
}

impl<S: Sink<Fault> + ?Sized> Sink<access::Fault> for Lost<'_, S> {
    fn fault(&mut self, at: Place, fault: access::Fault) {
        self.lost |= matches!(
            fault,
            access::Fault::Damaged { .. } | access::Fault::Loop { .. }
        );
        if self.sink.wants()
            && let Some(fault) = told(fault)
        {
            self.sink.fault(at, fault);
        }
    }

    fn wants(&self) -> bool {
        true
    }
}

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
/// each lookup a visit spent from `purse` and each reference taken by the read triage
/// ([`access::resolve_with`]), a damaged object told and stopped at. Under [`Rules::Iso`] a chain
/// of references is followed (7.3.10), as far as `path` and `max_depth` let it be; under PDFium's,
/// its second reference is told as [`Fault::Chained`] and leads to nothing, as a function's
/// reading stops at one.
#[allow(clippy::too_many_arguments)]
pub(crate) fn through_refs<'o, R, S>(
    objects: &R,
    written: &'o Object,
    rules: Rules,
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
        if followed == 2 && rules != Rules::Iso {
            say(sink, path, object.at(), Fault::Chained);
            return Ok(Reached::Nothing);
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
        let mut lost = Lost { sink, lost: false };
        let next = access::resolve_with(objects, id, path.last().copied(), object.at(), &mut lost)?;
        match next {
            Some(next) => {
                path.push(id);
                object = next;
            }
            None if lost.lost => return Ok(Reached::Stopped),
            None => return Ok(Reached::Nothing),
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

/// The decoded bytes of `stream`, up to what one stream may come to under `budget`
/// ([`Budget::stream_limit`]): through `streams` where `id` is `Some`, more than that limit
/// distrusted and what a failed decode wrote charged to the work ([`limits::decoded`]), or its
/// raw bytes, borrowed, where it's `None` and unfiltered. Past the budget's `stream_bytes`, what's
/// left of its memory or its work, [`StreamDecodeErr::Limit`].
pub(crate) fn decode_stream_or_inline<'a, S: Streams + ?Sized>(
    streams: &'a S,
    stream: &'a Stream,
    id: Option<ObjectId>,
    budget: &mut Budget,
) -> Result<Cow<'a, [u8]>, StreamDecodeErr> {
    if let Some(id) = id {
        match limits::decoded(streams, id, budget) {
            Ok(bytes) => Ok(bytes),
            // pdf-color goes without what any of the budget's limits refuses.
            Err(Refused::Budget(_)) => Err(StreamDecodeErr::Limit),
            Err(Refused::Unreadable(e)) if e.why == Why::Limit => Err(StreamDecodeErr::Limit),
            Err(Refused::Unreadable(e)) if e.goes_without() => Err(StreamDecodeErr::Corrupt),
            Err(Refused::Unreadable(e)) => Err(StreamDecodeErr::Unreadable(e)),
        }
    } else {
        if stream.dict.has(b"Filter") {
            return Err(StreamDecodeErr::Corrupt);
        }
        let Some(bytes) = stream.data.bytes() else {
            return Err(StreamDecodeErr::Corrupt);
        };
        if bytes.len() > budget.stream_limit() {
            return Err(StreamDecodeErr::Limit);
        }
        Ok(Cow::Borrowed(bytes))
    }
}

/// [`decode_stream_or_inline`], its bytes charged to the budget's memory while they're held,
/// and to its work, a unit each [`WORK_BYTES`]. The caller gives the memory back
/// ([`Budget::release_memory`]) once it has made of them what it keeps (an ICC profile's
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
    let bytes = decode_stream_or_inline(streams, stream, id, budget)?;
    budget
        .charge_memory(bytes.len())
        .map_err(|_| StreamDecodeErr::Limit)?;
    if budget
        .charge_work((bytes.len() as u64).div_ceil(WORK_BYTES))
        .is_err()
    {
        budget.release_memory(bytes.len());
        return Err(StreamDecodeErr::Limit);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::access::FaultKind;
    use pdf_objects::limits::Budget;

    use super::*;

    /// Every kind of `access`' faults is told as the crate's, or as nothing
    /// where the reader tells its own.
    #[test]
    fn every_kind_of_access_fault_is_told_as_the_crates() {
        let id = ObjectId::new(7, 0);
        for &kind in FaultKind::ALL {
            let (fault, crates) = match kind {
                FaultKind::Damaged => (access::Fault::Damaged { id }, Some(Fault::Damaged { id })),
                FaultKind::Chained => (access::Fault::Chained { id }, Some(Fault::Chained)),
                FaultKind::Loop => (access::Fault::Loop { id }, Some(Fault::Loop)),
                FaultKind::WrongType => (access::Fault::WrongType, None),
                FaultKind::OutOfRange => (access::Fault::OutOfRange, None),
                FaultKind::StreamAsDict => (access::Fault::StreamAsDict, None),
                _ => panic!("{kind:?}: a kind of access' faults placed nowhere"),
            };
            assert_eq!(fault.kind(), kind);
            assert_eq!(told(fault), crates, "{kind:?}");
        }
    }

    /// Objects held in memory, object 9 damaged.
    struct Held(BTreeMap<ObjectId, Object>);

    impl<'o> Resolve<'o> for &'o Held {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
            if id.number == 9 {
                return Err(Unreadable::new(id, Why::Damaged, "damaged"));
            }
            Ok(self.0.get(&id))
        }
    }

    /// What a walk led to, whether it stopped, the faults told and its path.
    type Walked<'o> = (Option<&'o Object>, bool, Vec<(Place, Fault)>, Vec<ObjectId>);

    /// What `written` leads to under `rules`, the faults told and the path.
    fn through<'o>(objects: &'o Held, written: &'o Object, rules: Rules) -> Walked<'o> {
        let (mut budget, mut told, mut path) = (Budget::default(), false, Vec::new());
        let mut faults = Vec::new();
        let read = through_refs(
            &objects,
            written,
            rules,
            8,
            &mut Purse::Work(&mut budget),
            &mut told,
            &mut path,
            &mut faults,
        )
        .unwrap();
        let (reached, stopped) = match read {
            Reached::At(object) => (Some(object), false),
            Reached::Nothing => (None, false),
            Reached::Stopped => (None, true),
        };
        (reached, stopped, faults, path)
    }

    /// A chain of references is followed under ISO 32000-2's rules (7.3.10),
    /// telling nothing; under PDFium's, its second reference is told as one to
    /// a reference and leads to nothing, as a function's reading stops at one.
    /// A damaged object is told where the reference to it is written, and
    /// stops the walk; a reference to nothing leads to nothing, untold.
    #[test]
    fn a_chain_is_followed_by_iso_s_rules_and_stopped_at_by_pdfium_s() {
        let id = |number| ObjectId::new(number, 0);
        let objects = Held(
            [
                (id(5), Object::reference(6)),
                (id(6), Object::reference(7)),
                (id(7), Object::name("DeviceGray")),
                (id(8), Object::reference(9)),
            ]
            .into_iter()
            .collect(),
        );
        let chain = Object::reference(5);
        let (reached, _, faults, path) = through(&objects, &chain, Rules::Iso);
        assert_eq!(reached, Some(&Object::name("DeviceGray")));
        assert_eq!((faults, path), (Vec::new(), vec![id(5), id(6), id(7)]));
        let (reached, stopped, faults, path) = through(&objects, &chain, Rules::Pdfium);
        assert_eq!((reached, stopped), (None, false));
        assert_eq!(faults, [(Place::new(Some(id(5)), None), Fault::Chained)]);
        assert_eq!(path, [id(5)]);
        let (one, to_damaged, to_nothing) = (
            Object::reference(7),
            Object::reference(9),
            Object::reference(99),
        );
        for rules in [Rules::Iso, Rules::Pdfium] {
            let (reached, _, faults, _) = through(&objects, &one, rules);
            assert_eq!(
                (reached, faults),
                (Some(&Object::name("DeviceGray")), Vec::new())
            );
            let damaged = through(&objects, &to_damaged, rules);
            let at = Place::new(None, None);
            assert_eq!((damaged.0, damaged.1), (None, true), "{rules:?}");
            assert_eq!(damaged.2, [(at, Fault::Damaged { id: id(9) })], "{rules:?}");
            let nothing = through(&objects, &to_nothing, rules);
            assert_eq!((nothing.0, nothing.1, nothing.2), (None, false, Vec::new()));
        }
        // Damage at a chain's end is told in the object that names it.
        let to_chained_damage = Object::reference(8);
        let damaged = through(&objects, &to_chained_damage, Rules::Iso);
        let at = Place::new(Some(id(8)), None);
        assert_eq!((damaged.0, damaged.1), (None, true));
        assert_eq!(damaged.2, [(at, Fault::Damaged { id: id(9) })]);
    }

    /// A stream's data is asked for within the budget's stream limit, more
    /// than that distrusted: what gives it giving more is past the limit,
    /// whatever it says, and nothing is charged; within it, its bytes are
    /// charged to the memory and the work.
    #[test]
    fn a_held_decode_distrusts_more_than_it_asked_for() {
        use pdf_objects::limits::Bounds;

        /// Stream 4's data, 100 bytes; any other's, a byte more than asked.
        struct Over;
        impl Streams for Over {
            fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
                match id.number {
                    4 => Ok(Cow::Owned(vec![7; 100])),
                    _ => Ok(Cow::Owned(vec![0; limit + 1])),
                }
            }
        }
        let streams = Over;
        let stream = Stream::new(pdf_objects::Dict::new(), Vec::new());
        let mut budget = Bounds::DEFAULT.with_stream_bytes(128).budget();
        let held = decode_held(&streams, &stream, Some(ObjectId::new(4, 0)), &mut budget);
        assert_eq!(held.ok().as_deref(), Some(&[7; 100][..]));
        assert_eq!((budget.memory_used(), budget.work_used()), (100, 2));
        let past = decode_held(&streams, &stream, Some(ObjectId::new(5, 0)), &mut budget);
        assert!(matches!(past, Err(StreamDecodeErr::Limit)));
        assert_eq!((budget.memory_used(), budget.work_used()), (100, 2));
    }
}
