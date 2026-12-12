//! Dual-mode ISO 32000-2 and PDFium (`as of chromium/8152`) object-access primitives over
//! [`Resolve`].
//!
//! [`Object`] and [`Dict`] preserve raw file fidelity (source byte spans, key order, shadowed
//! duplicates, and raw bytes). This module owns the canonical interpretation rules when reading
//! values through indirect references under [`Rules::Iso`] versus [`Rules::Pdfium`]:
//!
//! - **Canonical [`Why`] triage:** every indirect lookup uses [`Resolve::resolve`] and
//!   [`Unreadable::triage`], treating [`Why::Damaged`] as recoverable (absent + [`Fault::Damaged`])
//!   while propagating [`Why::Limit`], [`Why::Bounds`], [`Why::Capped`], [`Why::Locked`],
//!   [`Why::Source`], [`Why::Filter`], and [`Why::Detached`]. [`resolve_with`] is one reference
//!   read so, for a walk that keeps its own path, depth or charge a reference at a time.
//! - **Bounded reference following:** [`follow`]/[`follow_with`], [`follow_non_null`], and
//!   [`follow_id`] follow a chain of references, as ISO 32000-2 reads a value (7.3.10), through
//!   `hops` of them at most: a reference met again on the chain is a loop, the file's damage,
//!   none and told ([`Fault::Loop`]); a chain of more is past the cap ([`Why::Capped`]). [`direct`]
//!   follows one (`CPDF_Object::GetDirect`), and [`entry_for_with`] gives a dictionary's entry as
//!   the rules reach it, a `null` kept, for a reader that tells an entry held from one absent.
//! - **Dual-mode typed extraction,** of a dictionary's entry by its key (`*_for`) and of a value
//!   (`*_of`): [`integer_for`] (`GetIntegerFor`), [`i64_for`], [`number_for`], [`f32_for`]
//!   (`GetFloatFor`), [`bool_for`] (`GetBooleanFor`), [`name_for`] (`GetNameFor`),
//!   [`byte_string_for`] (`GetByteStringFor`), a text string [`string_for_with`]
//!   (`GetUnicodeTextFor`), [`dict_of`]/[`dict_for`] (`GetDict`/`GetDictFor`),
//!   [`array_of`]/[`array_for`] (`GetArrayFor`), [`stream_of`], and an array of `N` numbers,
//!   [`numbers_for_with`] (`GetRectFor`, `GetMatrixFor`), with every coercion and spec departure
//!   reported to a [`fault::Sink<Fault>`](crate::fault::Sink).
//!
//! A value form reads a value as its dictionary form reads an entry's, under PDFium's rules as
//! PDFium's getter of a dictionary's entry does. Its getters of an array's element (`Get*At`)
//! read alike but for two: `GetUnicodeTextAt` follows no reference, and `GetDictAt` one, where
//! `GetDictFor` follows two; a reader of those reads the element through [`direct_with`].

use std::borrow::Cow;
use std::fmt;

use pdf_tokenizer::Rules;

use crate::fault::{Place, Sink, quote};
use crate::limits::HOPS;
use crate::object::{Dict, Object, ObjectId, Span, Str, Stream, Value};
use crate::{Resolve, Triage, Unreadable, Why};

/// A dictionary resolved from a direct or indirect value, paired with its owning [`ObjectId`].
pub type DictAt<'o> = (&'o Dict, Option<ObjectId>);

/// An array resolved from a direct or indirect value, paired with its owning [`ObjectId`] and its
/// own [`Span`] there: the place of the array as a whole, where a fault about it (its length, say)
/// is told.
pub type ArrayAt<'o> = (&'o [Object], Option<ObjectId>, Option<Span>);

/// Result of resolving an [`Object`] through zero or more indirect references ([`follow`]).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Reached<'o> {
    /// The object reached (may be [`Value::Null`] unless filtered via [`follow_non_null`]). Never
    /// a reference, but where [`entry_for_with`] gives PDFium's reading of a reference to a
    /// reference: the second reference, as `GetDirectObjectFor` holds it.
    pub object: &'o Object,
    /// Indirect object containing [`Self::object`]: the last followed [`ObjectId`], or the
    /// caller's enclosing `within` when the value was direct.
    pub owner: Option<ObjectId>,
    /// Number of indirect references followed (`0` when direct).
    pub hops: usize,
}

/// Recoverable spec departure or PDFium coercion observed during object access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// Indirect object `id` could not be parsed or read (`Why::Damaged`), treated as absent.
    #[error("object {id} R is damaged")]
    Damaged {
        /// Identifier of the damaged indirect object.
        id: ObjectId,
    },
    /// An indirect reference pointed to another indirect reference (`id`), which PDFium's
    /// getters don't follow.
    #[error("chained indirect reference through {id} R")]
    Chained {
        /// Identifier of the chained indirect reference target.
        id: ObjectId,
    },
    /// A chain of references met `id` again: a loop, which names no object, read as absent.
    #[error("a chain of references meets {id} R again")]
    Loop {
        /// The reference met again.
        id: ObjectId,
    },
    /// Resolved value had an unexpected PDF type for the requested accessor, an array of numbers
    /// another length than asked among them.
    #[error("value has wrong PDF object type")]
    WrongType,
    /// Numeric value fell outside the target integer representation.
    #[error("numeric value is out of range")]
    OutOfRange,
    /// A stream object was accepted via its dictionary under [`Rules::Pdfium`] (`GetDict`).
    #[error("stream accepted as dictionary")]
    StreamAsDict,
}

crate::kinds::kinds! {
    /// Which of [`Fault`]'s variants a fault is, without what the variant holds
    /// ([`Fault::kind`]): what a reader that maps each of `access`' faults to one of its own keys
    /// on, and holds every one to, through [`ALL`](FaultKind::ALL). Each has a
    /// [`name`](FaultKind::name).
    ///
    /// `#[non_exhaustive]`, as [`Fault`] is: a kind joins it with its fault.
    Fault => FaultKind {
        Damaged => "damaged",
        Chained => "chained",
        Loop => "loop",
        WrongType => "wrong-type",
        OutOfRange => "out-of-range",
        StreamAsDict => "stream-as-dict",
    }
}

#[inline]
fn tell<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    owner: Option<ObjectId>,
    at: Option<Span>,
    fault: Fault,
) {
    if sink.wants() {
        sink.fault(Place::new(owner, at), fault);
    }
}

/// Returns the dictionary belonging to `object`: either a plain [`Value::Dict`] or a
/// [`Value::Stream`]'s dictionary, matching PDFium's `CPDF_Object::GetDict` (`as of chromium/8152`).
#[must_use]
#[inline]
pub fn own_dict(object: &Object) -> Option<&Dict> {
    match object.value() {
        Value::Dict(dict) => Some(dict),
        Value::Stream(stream) => Some(&stream.dict),
        _ => None,
    }
}

/// Converts a parsed PDF integer `n` to the 32-bit signed integer PDFium's parser and
/// `GetInteger` accessor produce (`as of chromium/8152`): values in `0..=u32::MAX` wrap into
/// `i32` (`u as i32`), negative values in `i32::MIN..0` stay intact, and values outside both
/// ranges read as `0`.
#[must_use]
#[inline]
pub const fn pdfium_i32(n: i64) -> i32 {
    if n >= 0 && n <= u32::MAX as i64 {
        (n as u32) as i32
    } else if n >= i32::MIN as i64 && n < 0 {
        n as i32
    } else {
        0
    }
}

/// Converts a parsed PDF integer `n` to the 32-bit float PDFium's `GetNumber` accessor produces
/// (`as of chromium/8152`): `0..=u32::MAX` converts from `u32`, `i32::MIN..0` from `i32`, and
/// out-of-range values read as `0.0`.
#[must_use]
#[inline]
pub const fn pdfium_f32(n: i64) -> f32 {
    if n >= 0 && n <= u32::MAX as i64 {
        (n as u32) as f32
    } else if n >= i32::MIN as i64 && n < 0 {
        (n as i32) as f32
    } else {
        0.0
    }
}

/// Reads a direct (non-reference) [`Object`] as PDFium's `CPDF_Object::GetInteger` does
/// (`as of chromium/8152`): integers via [`pdfium_i32`], reals truncated toward zero from `f32`
/// (saturating), `true` as `1`, and anything else as `0`.
#[must_use]
#[inline]
pub fn pdfium_integer_of(object: &Object) -> i32 {
    match object.value() {
        Value::Integer(n) => pdfium_i32(*n),
        Value::Real(r) => *r as f32 as i32,
        Value::Bool(true) => 1,
        _ => 0,
    }
}

/// Reads a direct (non-reference) [`Object`] as PDFium's `CPDF_Object::GetNumber` does
/// (`as of chromium/8152`): integers via [`pdfium_f32`], reals as `f32`, and anything else as
/// `0.0`.
#[must_use]
#[inline]
pub fn pdfium_float_of(object: &Object) -> f32 {
    match object.value() {
        Value::Integer(n) => pdfium_f32(*n),
        Value::Real(r) => *r as f32,
        _ => 0.0,
    }
}

/// Formats an `f32` as PDFium's `WriteFloat` writes it (`as of chromium/8152`): shortest decimal
/// with no exponent and no leading `0` before `.` (`.5`), `"0"` for zero or NaN, and `f32::MAX`
/// with sign for infinities.
#[must_use]
pub fn pdfium_real_text(value: f32) -> String {
    if value.is_nan() || value == 0.0 {
        return String::from("0");
    }
    let value = if value.is_infinite() {
        f32::MAX.copysign(value)
    } else {
        value
    };
    let text = value.abs().to_string();
    let digits = text.strip_prefix('0').unwrap_or(&text);
    if value < 0.0 {
        format!("-{digits}")
    } else {
        String::from(digits)
    }
}

/// Resolves `id` via `objects.resolve` and triages [`Unreadable`] canonically:
/// `Damaged` emits [`Fault::Damaged`] and yields `Ok(None)`, while all other [`Why`] categories
/// propagate as `Err`.
fn resolve_triaged<'o, R, S>(
    objects: &R,
    id: ObjectId,
    owner: Option<ObjectId>,
    at: Option<Span>,
    sink: &mut S,
) -> Result<Option<&'o Object>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    match objects.resolve(id) {
        Ok(found) => Ok(found),
        Err(unreadable) => match unreadable.triage() {
            Triage::Damaged(u) => {
                tell(sink, owner, at, Fault::Damaged { id: u.id });
                Ok(None)
            }
            Triage::Limit(u) | Triage::Propagate(u) => Err(u),
        },
    }
}

/// Reads object `id`, one reference, by the read triage ([`Unreadable::triage`]): the object, or
/// none where there's none or where the file damaged it, told as [`Fault::Damaged`] at `at` in
/// `within`, the object that holds the reference. For a walk that follows a reference at a time,
/// keeping its own path, depth or charge, and that tells a reference to nothing (`Ok(None)` with
/// no fault) from one that doesn't read.
///
/// # Errors
///
/// Propagates every other reason the object doesn't read ([`Why::Limit`], [`Why::Bounds`],
/// [`Why::Capped`], [`Why::Locked`], [`Why::Source`], [`Why::Filter`], [`Why::Detached`]).
pub fn resolve_with<'o, R, S>(
    objects: &R,
    id: ObjectId,
    within: Option<ObjectId>,
    at: Option<Span>,
    sink: &mut S,
) -> Result<Option<&'o Object>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    resolve_triaged(objects, id, within, at, sink)
}

/// The references a chain has passed: as many as a caller lets it pass, on the stack up to
/// [`HOPS`].
struct Passed {
    first: [ObjectId; HOPS],
    len: usize,
    more: Vec<ObjectId>,
}

impl Passed {
    const fn new() -> Passed {
        Passed {
            first: [ObjectId::new(0, 0); HOPS],
            len: 0,
            more: Vec::new(),
        }
    }

    fn holds(&self, id: ObjectId) -> bool {
        self.first[..self.len.min(HOPS)].contains(&id) || self.more.contains(&id)
    }

    fn push(&mut self, id: ObjectId) {
        match self.first.get_mut(self.len) {
            Some(slot) => *slot = id,
            None => self.more.push(id),
        }
        self.len += 1;
    }
}

/// The error of a chain of references past `hops`, at `id`, the first it can't follow.
fn past(id: ObjectId, hops: usize) -> Unreadable {
    let message = format!("{id} R is past a chain of {hops} references");
    Unreadable::new(id, Why::Capped, message)
}

/// Follows reference `id`, written at `at` in `owner`, and what it names on through its
/// references: a chain, as ISO 32000-2 reads one (7.3.10), through `hops` references at most.
fn chase<'d, 'o: 'd, R, S>(
    objects: &R,
    mut id: ObjectId,
    mut owner: Option<ObjectId>,
    mut at: Option<Span>,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'d>>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let mut passed = Passed::new();
    loop {
        if passed.holds(id) {
            tell(sink, owner, at, Fault::Loop { id });
            return Ok(None);
        }
        if passed.len >= hops {
            return Err(past(id, hops));
        }
        passed.push(id);
        let Some(next) = resolve_triaged(objects, id, owner, at, sink)? else {
            return Ok(None);
        };
        owner = Some(id);
        match next.as_reference() {
            Some(further) => {
                id = further;
                at = next.at();
            }
            None => {
                return Ok(Some(Reached {
                    object: next,
                    owner,
                    hops: passed.len,
                }));
            }
        }
    }
}

/// `value`, in `within`, followed through its chain of references ([`chase`]); itself where it's
/// no reference.
fn chased<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'d>>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    match value.as_reference() {
        None => Ok(Some(Reached {
            object: value,
            owner: within,
            hops: 0,
        })),
        Some(id) => chase(objects, id, within, value.at(), hops, sink),
    }
}

/// `value`, in `within`, followed through one reference, as PDFium's `GetDirect` and its scalar
/// getters do: none where the reference names a reference ([`Fault::Chained`]).
fn hopped<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    sink: &mut S,
) -> Result<Option<Reached<'d>>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let Some(id) = value.as_reference() else {
        return Ok(Some(Reached {
            object: value,
            owner: within,
            hops: 0,
        }));
    };
    let Some(target) = resolve_triaged(objects, id, within, value.at(), sink)? else {
        return Ok(None);
    };
    if let Some(chained) = target.as_reference() {
        tell(sink, Some(id), target.at(), Fault::Chained { id: chained });
        return Ok(None);
    }
    Ok(Some(Reached {
        object: target,
        owner: Some(id),
        hops: 1,
    }))
}

/// `value` reached by `rules`, a `null` it comes to as none: ISO's chain ([`chased`]), or PDFium's
/// one reference ([`hopped`]).
fn reached<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'d>>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let reached = if rules == Rules::Iso {
        chased(objects, value, within, hops, sink)?
    } else {
        hopped(objects, value, within, sink)?
    };
    Ok(reached.filter(|r| !r.object.is_null()))
}

/// Tells [`Fault::WrongType`] of what `reached` holds, and gives none.
fn wrong<T, S: Sink<Fault> + ?Sized>(sink: &mut S, reached: &Reached<'_>) -> Option<T> {
    tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
    None
}

/// Follows indirect references starting from `value` up to `hops` times, without collecting
/// faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures ([`Why::Limit`], [`Why::Bounds`],
/// [`Why::Capped`], [`Why::Locked`], [`Why::Source`], [`Why::Filter`], [`Why::Detached`]), and
/// gives [`Why::Capped`] for a chain past `hops` references.
pub fn follow<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    hops: usize,
) -> Result<Option<Reached<'o>>, Unreadable> {
    follow_with(objects, value, None, hops, &mut ())
}

/// Follows `value` (inside `within`) through its chain of references, as ISO 32000-2 reads a
/// value (7.3.10), through `hops` references at most, reporting [`Fault::Damaged`] and
/// [`Fault::Loop`] to `sink`.
///
/// Returns `Ok(None)` for a reference to no object, a damaged one, or a loop: a reference met
/// again on the chain, which names no object, told at the reference met again in the object
/// that holds it. A resolved [`Value::Null`] is returned as `Ok(Some(_))`; use
/// [`follow_non_null_with`] to treat `null` as absent.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures via [`Unreadable::triage`], and gives
/// [`Why::Capped`] for a chain of more than `hops` distinct references, which ISO 32000-2
/// allows and the cap doesn't read, naming the first reference past it.
pub fn follow_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    chased(&objects, value, within, hops, sink)
}

/// Like [`follow`], treating a resolved [`Value::Null`] as absent (`Ok(None)`).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures, and [`Why::Capped`] past `hops`.
pub fn follow_non_null<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    hops: usize,
) -> Result<Option<Reached<'o>>, Unreadable> {
    follow_non_null_with(objects, value, None, hops, &mut ())
}

/// Like [`follow_with`], treating a resolved [`Value::Null`] as absent (`Ok(None)`).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures, and [`Why::Capped`] past `hops`.
pub fn follow_non_null_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    Ok(follow_with(objects, value, within, hops, sink)?.filter(|r| !r.object.is_null()))
}

/// Follows indirect references starting from `id` up to `hops` times, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures, and [`Why::Capped`] past `hops`.
pub fn follow_id<'o, R: Resolve<'o>>(
    objects: R,
    id: ObjectId,
    hops: usize,
) -> Result<Option<Reached<'o>>, Unreadable> {
    follow_id_with(objects, id, hops, &mut ())
}

/// Follows the chain of references starting from `id` through `hops` references at most (`id`
/// the first), reporting [`Fault::Damaged`] and [`Fault::Loop`] to `sink`, as [`follow_with`]
/// does.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures, and gives [`Why::Capped`] for a chain past
/// `hops`: with `hops` `0`, `id` itself.
pub fn follow_id_with<'o, R, S>(
    objects: R,
    id: ObjectId,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    chase(&objects, id, Some(id), None, hops, sink)
}

/// Follows at most one indirect reference (`CPDF_Object::GetDirect`), returning `Ok(None)` if the
/// target is absent, damaged, or another indirect reference.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn direct<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
) -> Result<Option<Reached<'o>>, Unreadable> {
    direct_with(objects, value, None, &mut ())
}

/// Follows at most one indirect reference (`CPDF_Object::GetDirect`), reporting [`Fault::Damaged`]
/// or [`Fault::Chained`] to `sink`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn direct_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    sink: &mut S,
) -> Result<Option<Reached<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    hopped(&objects, value, within, sink)
}

/// `dict`'s entry under `key` as `rules` reach it, a `null` kept as the object it is: for a
/// reader that tells an entry held from one absent, as a rule that turns on a key being held
/// does (an inheritance a `null` stops), and for one that reads what it reached as a structure.
///
/// - [`Rules::Iso`]: the chain of references, as [`follow_with`] follows it (7.3.10).
/// - [`Rules::Pdfium`]: PDFium's `GetDirectObjectFor` (`as of chromium/8152`): one reference,
///   and where that names another reference, the second reference, held, told as
///   [`Fault::Chained`], as PDFium holds it: the entry is there, though no getter reads it.
///
/// None where `key` isn't in `dict`, for a reference to no object, a damaged one
/// ([`Fault::Damaged`]), and under ISO's rules a loop ([`Fault::Loop`]).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures, and under [`Rules::Iso`] [`Why::Capped`]
/// for a chain past `hops`.
pub fn entry_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Reached<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    if rules == Rules::Iso {
        return chased(&objects, raw, within, hops, sink);
    }
    let Some(id) = raw.as_reference() else {
        return Ok(Some(Reached {
            object: raw,
            owner: within,
            hops: 0,
        }));
    };
    let Some(target) = resolve_triaged(&objects, id, within, raw.at(), sink)? else {
        return Ok(None);
    };
    if let Some(chained) = target.as_reference() {
        tell(sink, Some(id), target.at(), Fault::Chained { id: chained });
    }
    Ok(Some(Reached {
        object: target,
        owner: Some(id),
        hops: 1,
    }))
}

/// Reads `dict`'s `key` as a 32-bit integer under `rules` (`absent` if missing), without
/// collecting faults.
///
/// Under [`Rules::Pdfium`], matches PDFium's `CPDF_Dictionary::GetIntegerFor`
/// (`as of chromium/8152`). Under [`Rules::Iso`], follows up to `hops` references, treats `null`
/// and dangling references as `absent`, and accepts only in-range PDF integers.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn integer_for<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    absent: i32,
    rules: Rules,
    hops: usize,
) -> Result<i32, Unreadable> {
    integer_for_with(objects, dict, None, key, absent, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a 32-bit integer under `rules` (`absent` if missing), reporting
/// coercions and access faults to `sink`: [`integer_of_with`] of the entry.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
#[allow(clippy::too_many_arguments)]
pub fn integer_for_with<'d, 'o: 'd, R, S>(
    objects: R,
    dict: &'d Dict,
    within: Option<ObjectId>,
    key: &[u8],
    absent: i32,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<i32, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(absent);
    };
    Ok(integer_value(&objects, raw, within, rules, hops, sink)?.unwrap_or(absent))
}

/// Reads `value` (inside `within`) as a 32-bit integer under `rules`, reporting coercions and
/// access faults to `sink`.
///
/// - [`Rules::Pdfium`]: PDFium's `GetInteger` of an entry's value (`as of chromium/8152`), which
///   is always some number: follows one reference, a dangling, damaged or chained one `0`;
///   integers convert via [`pdfium_i32`] ([`Fault::OutOfRange`] outside `i32`); reals truncate
///   toward zero via `f32` ([`Fault::WrongType`]); `true` is `1` and `false` and every other type
///   `0` ([`Fault::WrongType`]).
/// - [`Rules::Iso`]: follows the chain through up to `hops` references; `null`, a reference to no
///   object, a damaged one and a non-integer are none ([`Fault::WrongType`] or
///   [`Fault::OutOfRange`] where a value is there that isn't one).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures, and under [`Rules::Iso`] [`Why::Capped`]
/// past `hops`.
pub fn integer_of_with<'d, 'o: 'd, R, S>(
    objects: R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<i32>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    integer_value(&objects, value, within, rules, hops, sink)
}

fn integer_value<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<i32>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    if rules == Rules::Iso {
        let Some(reached) = reached(objects, value, within, rules, hops, sink)? else {
            return Ok(None);
        };
        return Ok(match reached.object.value() {
            Value::Integer(n) => match i32::try_from(*n) {
                Ok(v) => Some(v),
                Err(_) => {
                    tell(sink, reached.owner, reached.object.at(), Fault::OutOfRange);
                    None
                }
            },
            _ => wrong(sink, &reached),
        });
    }

    let Some(reached) = hopped(objects, value, within, sink)? else {
        return Ok(Some(0));
    };
    let at = (reached.owner, reached.object.at());
    Ok(Some(match reached.object.value() {
        Value::Integer(n) => {
            if i32::try_from(*n).is_err() {
                tell(sink, at.0, at.1, Fault::OutOfRange);
            }
            pdfium_i32(*n)
        }
        Value::Real(r) => {
            tell(sink, at.0, at.1, Fault::WrongType);
            *r as f32 as i32
        }
        Value::Bool(b) => {
            tell(sink, at.0, at.1, Fault::WrongType);
            i32::from(*b)
        }
        _ => {
            tell(sink, at.0, at.1, Fault::WrongType);
            0
        }
    }))
}

/// Reads `dict`'s `key` as an optional 64-bit integer under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn i64_for<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<i64>, Unreadable> {
    i64_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an optional 64-bit integer under `rules`, reporting coercions and access
/// faults to `sink`: [`i64_of_with`] of the entry, none where it's missing.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn i64_for_with<'d, 'o: 'd, R, S>(
    objects: R,
    dict: &'d Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<i64>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    i64_value(&objects, raw, within, rules, hops, sink)
}

/// Reads `value` as an optional 64-bit integer under `rules`, reporting coercions and access
/// faults to `sink`.
///
/// Under [`Rules::Iso`], `Some(n)` only where `value` reaches a [`Value::Integer`], any of 64
/// bits. Under [`Rules::Pdfium`], always some: PDFium's `GetInteger` coercion
/// ([`integer_of_with`]), widened.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn i64_of_with<'d, 'o: 'd, R, S>(
    objects: R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<i64>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    i64_value(&objects, value, within, rules, hops, sink)
}

fn i64_value<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<i64>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    if rules != Rules::Iso {
        return Ok(integer_value(objects, value, within, rules, hops, sink)?.map(i64::from));
    }
    let Some(reached) = reached(objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    Ok(match reached.object.value() {
        Value::Integer(n) => Some(*n),
        _ => wrong(sink, &reached),
    })
}

/// Reads `dict`'s `key` as an optional PDF number (`f64`) under `rules`, without collecting
/// faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn number_for<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<f64>, Unreadable> {
    number_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an optional PDF number (`f64`) under `rules`, reporting access faults
/// to `sink`: [`number_of_with`] of the entry, none where it's missing.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn number_for_with<'d, 'o: 'd, R, S>(
    objects: R,
    dict: &'d Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<f64>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    number_value(&objects, raw, within, rules, hops, sink)
}

/// Reads `value` as an optional PDF number (`f64`) under `rules`, reporting access faults to
/// `sink`.
///
/// Under [`Rules::Iso`], follows up to `hops` references and returns `Some(n)` for integers or
/// reals (`None` for a reference to nothing, `null`, or wrong type). Under [`Rules::Pdfium`],
/// follows at most one reference and narrows numbers through PDFium's 32-bit float conversion
/// ([`pdfium_float_of`]); returns `None` for `null`, dangling/chained refs, or non-numbers (use
/// [`f32_of_with`] when PDFium's `0.0` default for non-numbers is desired).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn number_of_with<'d, 'o: 'd, R, S>(
    objects: R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<f64>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    number_value(&objects, value, within, rules, hops, sink)
}

fn number_value<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<f64>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let Some(reached) = reached(objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    Ok(match (reached.object.value(), rules) {
        (Value::Integer(n), Rules::Iso) => Some(*n as f64),
        (Value::Real(r), Rules::Iso) => Some(*r),
        (Value::Integer(n), _) => Some(f64::from(pdfium_f32(*n))),
        (Value::Real(r), _) => Some(f64::from(*r as f32)),
        _ => wrong(sink, &reached),
    })
}

/// Reads `dict`'s `key` as a 32-bit float under `rules` (`absent` if missing), without collecting
/// faults.
///
/// Under [`Rules::Pdfium`], matches PDFium's `CPDF_Dictionary::GetFloatFor`
/// (`as of chromium/8152`): `absent` if missing, `0.0` for present non-numbers or dangling/chained
/// references.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn f32_for<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    absent: f32,
    rules: Rules,
    hops: usize,
) -> Result<f32, Unreadable> {
    f32_for_with(objects, dict, None, key, absent, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a 32-bit float under `rules` (`absent` if missing), reporting coercions
/// and access faults to `sink`: [`f32_of_with`] of the entry.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
#[allow(clippy::too_many_arguments)]
pub fn f32_for_with<'d, 'o: 'd, R, S>(
    objects: R,
    dict: &'d Dict,
    within: Option<ObjectId>,
    key: &[u8],
    absent: f32,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<f32, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(absent);
    };
    Ok(f32_value(&objects, raw, within, rules, hops, sink)?.unwrap_or(absent))
}

/// Reads `value` as a 32-bit float under `rules`, reporting coercions and access faults to `sink`.
///
/// Under [`Rules::Pdfium`], PDFium's `GetNumber` of an entry's value, as `GetFloatFor` and
/// `GetFloatAt` read it (`as of chromium/8152`), which is always some number: one reference
/// followed, and `0.0` for a dangling, damaged or chained one, and for a value that's no number
/// ([`Fault::WrongType`]). Under [`Rules::Iso`], the chain through up to `hops` references, and
/// none for `null`, a reference to nothing, or a non-number.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn f32_of_with<'d, 'o: 'd, R, S>(
    objects: R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<f32>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    f32_value(&objects, value, within, rules, hops, sink)
}

fn f32_value<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<f32>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    if rules == Rules::Iso {
        let Some(reached) = reached(objects, value, within, rules, hops, sink)? else {
            return Ok(None);
        };
        return Ok(match reached.object.value() {
            Value::Integer(n) => Some(*n as f32),
            Value::Real(r) => Some(*r as f32),
            _ => wrong(sink, &reached),
        });
    }

    let Some(reached) = hopped(objects, value, within, sink)? else {
        return Ok(Some(0.0));
    };
    Ok(Some(match reached.object.value() {
        Value::Integer(n) => pdfium_f32(*n),
        Value::Real(r) => *r as f32,
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            0.0
        }
    }))
}

/// Reads `dict`'s `key` as an optional PDF boolean under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn bool_for<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<bool>, Unreadable> {
    bool_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an optional PDF boolean under `rules`, reporting access faults to
/// `sink`: [`bool_of_with`] of the entry, none where it's missing.
///
/// For PDFium dictionary keys that coerce arbitrary values via `GetIntegerFor != 0` (such as
/// `CCITTFaxDecode` `/DecodeParms` flags), call [`integer_for_with`] and compare `!= 0`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn bool_for_with<'d, 'o: 'd, R, S>(
    objects: R,
    dict: &'d Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<bool>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    bool_value(&objects, raw, within, rules, hops, sink)
}

/// Reads `value` as an optional PDF boolean under `rules`, reporting access faults to `sink`.
///
/// Under [`Rules::Iso`], the chain through up to `hops` references to a [`Value::Bool`]. Under
/// [`Rules::Pdfium`], PDFium's `GetBooleanFor` (`as of chromium/8152`), which takes a boolean
/// written in place alone: a reference, even to a boolean, is none ([`Fault::WrongType`]), as is
/// every other type.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn bool_of_with<'d, 'o: 'd, R, S>(
    objects: R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<bool>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    bool_value(&objects, value, within, rules, hops, sink)
}

fn bool_value<'d, 'o: 'd, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<bool>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let reached = if rules == Rules::Iso {
        reached(objects, value, within, rules, hops, sink)?
    } else {
        (!value.is_null()).then_some(Reached {
            object: value,
            owner: within,
            hops: 0,
        })
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    Ok(match reached.object.value() {
        Value::Bool(b) => Some(*b),
        _ => wrong(sink, &reached),
    })
}

/// Resolves `value` as a dictionary under `rules`, without collecting faults.
///
/// Under [`Rules::Iso`], follows up to `hops` references and accepts only [`Value::Dict`].
/// Under [`Rules::Pdfium`], matches PDFium's `GetDict` on a value's direct object
/// (`as of chromium/8152`): follows up to two references and accepts both plain dictionaries and
/// stream dictionaries ([`own_dict`]).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn dict_of<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    rules: Rules,
    hops: usize,
) -> Result<Option<DictAt<'o>>, Unreadable> {
    dict_of_with(objects, value, None, rules, hops, &mut ())
}

/// Resolves `value` (inside `within`) as a dictionary under `rules`, reporting access faults and
/// stream-as-dict coercions to `sink`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn dict_of_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<DictAt<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    if rules == Rules::Iso {
        let Some(reached) = reached(&objects, value, within, rules, hops, sink)? else {
            return Ok(None);
        };
        return Ok(match reached.object.value() {
            Value::Dict(dict) => Some((dict, reached.owner)),
            _ => wrong(sink, &reached),
        });
    }

    // PDFium `GetDict` on a value's direct object (`as of chromium/8152`): follow 1 hop, and if
    // that resolves to a second reference, follow 1 more hop (emitting `Fault::Chained`) while
    // refusing a 3rd reference.
    let (target, owner) = match value.as_reference() {
        None => (value, within),
        Some(id1) => {
            let Some(o1) = resolve_triaged(&objects, id1, within, value.at(), sink)? else {
                return Ok(None);
            };
            match o1.as_reference() {
                None => (o1, Some(id1)),
                Some(id2) => {
                    tell(sink, Some(id1), o1.at(), Fault::Chained { id: id2 });
                    let Some(o2) = resolve_triaged(&objects, id2, Some(id1), o1.at(), sink)? else {
                        return Ok(None);
                    };
                    if let Some(id3) = o2.as_reference() {
                        tell(sink, Some(id2), o2.at(), Fault::Chained { id: id3 });
                        return Ok(None);
                    }
                    (o2, Some(id2))
                }
            }
        }
    };

    match target.value() {
        Value::Dict(dict) => Ok(Some((dict, owner))),
        Value::Stream(stream) => {
            tell(sink, owner, target.at(), Fault::StreamAsDict);
            Ok(Some((&stream.dict, owner)))
        }
        Value::Null => Ok(None),
        _ => {
            tell(sink, owner, target.at(), Fault::WrongType);
            Ok(None)
        }
    }
}

/// Reads `dict`'s `key` as a dictionary under `rules` (`GetDictFor`), without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn dict_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<DictAt<'o>>, Unreadable> {
    dict_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a dictionary under `rules` (`GetDictFor`), reporting access faults to
/// `sink`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn dict_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<DictAt<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    dict_of_with(objects, raw, within, rules, hops, sink)
}

/// Resolves `value` as an array under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn array_of<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    rules: Rules,
    hops: usize,
) -> Result<Option<ArrayAt<'o>>, Unreadable> {
    array_of_with(objects, value, None, rules, hops, &mut ())
}

/// Resolves `value` (inside `within`) as an array under `rules`, reporting access faults to
/// `sink`: under [`Rules::Iso`] through the chain, under [`Rules::Pdfium`] one reference, as
/// `GetArrayFor` and `GetArrayAt` read one (`as of chromium/8152`). The array is given with the
/// object it was reached in and its span there ([`ArrayAt`]).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn array_of_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<ArrayAt<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(reached) = reached(&objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    Ok(match reached.object.as_array() {
        Some(items) => Some((items, reached.owner, reached.object.at())),
        None => wrong(sink, &reached),
    })
}

/// Reads `dict`'s `key` as an array under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn array_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<ArrayAt<'o>>, Unreadable> {
    array_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an array under `rules`, reporting access faults to `sink`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn array_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<ArrayAt<'o>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    array_of_with(objects, raw, within, rules, hops, sink)
}

/// Reads `dict`'s `key` as an array of exactly `N` numbers under `rules`, reporting access faults
/// to `sink`: [`numbers_of_with`] of the entry, none where it's missing.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn numbers_for_with<'d, 'o: 'd, const N: usize, R, S>(
    objects: R,
    dict: &'d Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<[f64; N]>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    numbers_value(&objects, raw, within, rules, hops, sink)
}

/// Reads `value` as an array of exactly `N` numbers under `rules` (a rectangle, ISO 32000-2
/// 7.9.5, is four; a matrix six), reporting access faults to `sink`. An array of another length
/// is none ([`Fault::WrongType`], at the array), under both rules; a box put in order is the
/// caller's.
///
/// - [`Rules::Iso`]: the array through its chain of references, and each element a number through
///   its own, as written; where one isn't, none, told [`Fault::WrongType`] at the element.
/// - [`Rules::Pdfium`]: PDFium's `GetRectFor` and `GetMatrixFor` (`as of chromium/8152`): the
///   array through one reference, each element as `GetFloatAt` reads it ([`f32_of_with`]): one
///   reference followed, `0` for what's no number, held as an `f32`, then widened.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn numbers_of_with<'d, 'o: 'd, const N: usize, R, S>(
    objects: R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<[f64; N]>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    numbers_value(&objects, value, within, rules, hops, sink)
}

fn numbers_value<'d, 'o: 'd, const N: usize, R, S>(
    objects: &R,
    value: &'d Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<[f64; N]>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let Some(array) = reached(objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    let Some(items) = array.object.as_array() else {
        return Ok(wrong(sink, &array));
    };
    if items.len() != N {
        return Ok(wrong(sink, &array));
    }
    let mut numbers = [0.0; N];
    for (number, item) in numbers.iter_mut().zip(items) {
        if rules != Rules::Iso {
            let read = f32_value(objects, item, array.owner, rules, hops, sink)?;
            *number = f64::from(read.unwrap_or(0.0));
            continue;
        }
        let Some(element) = chased(objects, item, array.owner, hops, sink)? else {
            if item.as_reference().is_some() {
                // A reference to no object, a damaged one or a loop names no number.
                tell(sink, array.owner, item.at(), Fault::WrongType);
            }
            return Ok(None);
        };
        match element.object.value() {
            Value::Integer(n) => *number = *n as f64,
            Value::Real(r) => *number = *r,
            _ => return Ok(wrong(sink, &element)),
        }
    }
    Ok(Some(numbers))
}

/// Reads `dict`'s `key` as a PDF name's decoded bytes under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn name_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<&'o [u8]>, Unreadable> {
    name_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a PDF name's decoded bytes under `rules`, reporting access faults to
/// `sink`: [`name_of_with`] of the entry, none where it's missing.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn name_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<&'o [u8]>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    name_value(&objects, raw, within, rules, hops, sink)
}

/// Reads `value` as a PDF name's decoded bytes under `rules`, reporting access faults to `sink`.
///
/// Under [`Rules::Iso`], the chain through up to `hops` references to a [`Value::Name`]. Under
/// [`Rules::Pdfium`], PDFium's `GetNameFor` (`as of chromium/8152`), which takes a name written
/// in place alone: a reference, even to a name, is none, as a string is ([`Fault::WrongType`]).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn name_of_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<&'o [u8]>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    name_value(&objects, value, within, rules, hops, sink)
}

fn name_value<'o, R, S>(
    objects: &R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<&'o [u8]>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let reached = if rules == Rules::Iso {
        reached(objects, value, within, rules, hops, sink)?
    } else {
        (!value.is_null()).then_some(Reached {
            object: value,
            owner: within,
            hops: 0,
        })
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    Ok(match reached.object.as_name() {
        Some(name) => Some(name),
        None => wrong(sink, &reached),
    })
}

/// The error of a string a reader can't read without its password: `key`'s, where it's one, in
/// the object `owner`, as the family's readers say it.
fn locked(owner: Option<ObjectId>, key: Option<&[u8]>) -> Unreadable {
    let id = owner.unwrap_or(ObjectId::new(0, 0));
    let message = match key {
        Some(key) => format!(
            "{id} R holds /{} as ciphertext: it takes a password",
            quote(key)
        ),
        None => format!("{id} R holds a string as ciphertext: it takes a password"),
    };
    Unreadable::new(id, Why::Locked, message)
}

/// Reads `dict`'s `key` as a byte string (either [`Value::Name`] or unencrypted [`Value::String`])
/// under `rules`, without collecting faults.
///
/// # Errors
///
/// Returns [`Unreadable`] with [`Why::Locked`] if the resolved value is an encrypted string
/// ([`Str::Encrypted`]), or propagates non-recoverable resolver failures.
pub fn byte_string_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<Cow<'o, [u8]>>, Unreadable> {
    byte_string_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a byte string under `rules`, reporting access faults to `sink`:
/// [`byte_string_of_with`] of the entry, none where it's missing.
///
/// # Errors
///
/// Returns [`Unreadable`] with [`Why::Locked`] if the resolved value is an encrypted string
/// ([`Str::Encrypted`]), saying the object that holds it and `key`, or propagates
/// non-recoverable resolver failures.
pub fn byte_string_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Cow<'o, [u8]>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    byte_string(&objects, raw, within, Some(key), rules, hops, sink)
}

/// Reads `value` as a byte string under `rules`, reporting access faults to `sink`.
///
/// Under [`Rules::Iso`], the chain through up to `hops` references to a [`Value::Name`] or an
/// unencrypted [`Value::String`], borrowed. Under [`Rules::Pdfium`], PDFium's `GetString`, as
/// `GetByteStringFor` and `GetByteStringAt` read it (`as of chromium/8152`): one reference
/// followed, a name's or a string's bytes borrowed, and a number's or a boolean's text made as
/// PDFium writes it (an integer as its 32 bits, a real as [`pdfium_real_text`], `true` and
/// `false`), told as [`Fault::WrongType`]; none for anything else.
///
/// # Errors
///
/// Returns [`Unreadable`] with [`Why::Locked`] if the resolved value is an encrypted string
/// ([`Str::Encrypted`]), or propagates non-recoverable resolver failures.
pub fn byte_string_of_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Cow<'o, [u8]>>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    byte_string(&objects, value, within, None, rules, hops, sink)
}

fn byte_string<'o, R, S>(
    objects: &R,
    value: &'o Object,
    within: Option<ObjectId>,
    key: Option<&[u8]>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<Cow<'o, [u8]>>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let Some(reached) = reached(objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    let made = |text: String, sink: &mut S| {
        tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
        Some(Cow::Owned(text.into_bytes()))
    };
    Ok(match (reached.object.value(), rules) {
        (Value::Name(name), _) => Some(Cow::Borrowed(name.as_bytes())),
        (Value::String(Str::Bytes(bytes), _), _) => Some(Cow::Borrowed(bytes.as_slice())),
        (Value::String(Str::Encrypted(_), _), _) => return Err(locked(reached.owner, key)),
        (Value::Integer(n), Rules::Pdfium) => made(pdfium_i32(*n).to_string(), sink),
        (Value::Real(r), Rules::Pdfium) => made(pdfium_real_text(*r as f32), sink),
        (Value::Bool(b), Rules::Pdfium) => made(b.to_string(), sink),
        _ => wrong(sink, &reached),
    })
}

/// Reads `dict`'s `key` as a text string's bytes under `rules`, to be decoded
/// ([`text::decode_str`](crate::text::decode_str)), reporting access faults to `sink`:
/// [`string_of_with`] of the entry, none where it's missing.
///
/// # Errors
///
/// Returns [`Unreadable`] with [`Why::Locked`] if the resolved value is an encrypted string
/// ([`Str::Encrypted`]), saying the object that holds it and `key`, or propagates
/// non-recoverable resolver failures.
pub fn string_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &[u8],
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<&'o [u8]>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(raw) = dict.get(key) else {
        return Ok(None);
    };
    text_string(&objects, raw, within, Some(key), rules, hops, sink)
}

/// Reads `value` as a text string's bytes under `rules`, to be decoded, reporting access faults
/// to `sink`.
///
/// Under [`Rules::Iso`], the chain through up to `hops` references to an unencrypted
/// [`Value::String`] (7.9.2.2); a name is no text string ([`Fault::WrongType`]). Under
/// [`Rules::Pdfium`], what PDFium's `GetUnicodeTextFor` decodes (`as of chromium/8152`): one
/// reference followed, and a string's bytes or a name's; a number or anything else is no text
/// ([`Fault::WrongType`]).
///
/// # Errors
///
/// Returns [`Unreadable`] with [`Why::Locked`] if the resolved value is an encrypted string
/// ([`Str::Encrypted`]), or propagates non-recoverable resolver failures.
pub fn string_of_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<&'o [u8]>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    text_string(&objects, value, within, None, rules, hops, sink)
}

fn text_string<'o, R, S>(
    objects: &R,
    value: &'o Object,
    within: Option<ObjectId>,
    key: Option<&[u8]>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<&'o [u8]>, Unreadable>
where
    R: Resolve<'o> + ?Sized,
    S: Sink<Fault> + ?Sized,
{
    let Some(reached) = reached(objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    Ok(match (reached.object.value(), rules) {
        (Value::String(Str::Bytes(bytes), _), _) => Some(bytes.as_slice()),
        (Value::String(Str::Encrypted(_), _), _) => return Err(locked(reached.owner, key)),
        (Value::Name(name), Rules::Pdfium) => Some(name.as_bytes()),
        _ => wrong(sink, &reached),
    })
}

/// Resolves `value` to an indirect [`Stream`] paired with its [`ObjectId`] under `rules`, without
/// collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn stream_of<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    rules: Rules,
    hops: usize,
) -> Result<Option<(ObjectId, &'o Stream)>, Unreadable> {
    stream_of_with(objects, value, None, rules, hops, &mut ())
}

/// Resolves `value` (inside `within`) to an indirect [`Stream`] paired with its [`ObjectId`]
/// under `rules`, reporting access faults to `sink`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn stream_of_with<'o, R, S>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    hops: usize,
    sink: &mut S,
) -> Result<Option<(ObjectId, &'o Stream)>, Unreadable>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
{
    let Some(reached) = reached(&objects, value, within, rules, hops, sink)? else {
        return Ok(None);
    };
    match (reached.owner, reached.object.as_stream()) {
        (Some(id), Some(stream)) if reached.hops > 0 => Ok(Some((id, stream))),
        _ => Ok(wrong(sink, &reached)),
    }
}

/// Stateful accessor bundling a resolver, [`Rules`], hop bound, and [`Sink<Fault>`] for repeated
/// lookups over one document or dictionary.
pub struct Access<'s, R, S: ?Sized> {
    objects: R,
    rules: Rules,
    hops: usize,
    sink: &'s mut S,
}

impl<R, S: ?Sized> fmt::Debug for Access<'_, R, S> {
    /// Prints policy and hop bound only: the resolver and sink may be closures or hold a whole
    /// document.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Access")
            .field("rules", &self.rules)
            .field("hops", &self.hops)
            .finish_non_exhaustive()
    }
}

impl<'s, R, S: Sink<Fault> + ?Sized> Access<'s, R, S> {
    /// Creates an [`Access`] bound to `objects`, `rules`, `hops`, and `sink`.
    #[must_use]
    pub fn new(objects: R, rules: Rules, hops: usize, sink: &'s mut S) -> Access<'s, R, S> {
        Access {
            objects,
            rules,
            hops,
            sink,
        }
    }

    /// Creates an [`Access`] following at most the family's [`HOPS`] (`32`).
    #[must_use]
    pub fn with_default_hops(objects: R, rules: Rules, sink: &'s mut S) -> Access<'s, R, S> {
        Access::new(objects, rules, HOPS, sink)
    }

    /// Active [`Rules`] policy.
    #[must_use]
    #[inline]
    pub const fn rules(&self) -> Rules {
        self.rules
    }

    /// Configured maximum indirect-reference hops.
    #[must_use]
    #[inline]
    pub const fn hops(&self) -> usize {
        self.hops
    }
}

impl<'o, R: Resolve<'o> + Copy, S: Sink<Fault> + ?Sized> Access<'_, R, S> {
    /// Delegates to [`follow_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn follow(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<Reached<'o>>, Unreadable> {
        follow_with(self.objects, value, within, self.hops, self.sink)
    }

    /// Delegates to [`follow_non_null_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn follow_non_null(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<Reached<'o>>, Unreadable> {
        follow_non_null_with(self.objects, value, within, self.hops, self.sink)
    }

    /// Delegates to [`follow_id_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn follow_id(&mut self, id: ObjectId) -> Result<Option<Reached<'o>>, Unreadable> {
        follow_id_with(self.objects, id, self.hops, self.sink)
    }

    /// Delegates to [`direct_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn direct(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<Reached<'o>>, Unreadable> {
        direct_with(self.objects, value, within, self.sink)
    }

    /// Delegates to [`integer_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn integer_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
        absent: i32,
    ) -> Result<i32, Unreadable> {
        integer_for_with(
            self.objects,
            dict,
            within,
            key,
            absent,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`i64_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn i64_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<i64>, Unreadable> {
        i64_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`number_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn number_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<f64>, Unreadable> {
        number_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`f32_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn f32_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
        absent: f32,
    ) -> Result<f32, Unreadable> {
        f32_for_with(
            self.objects,
            dict,
            within,
            key,
            absent,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`bool_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn bool_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<bool>, Unreadable> {
        bool_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`dict_of_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn dict_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<DictAt<'o>>, Unreadable> {
        dict_of_with(
            self.objects,
            value,
            within,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`dict_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn dict_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<DictAt<'o>>, Unreadable> {
        dict_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`array_of_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn array_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<ArrayAt<'o>>, Unreadable> {
        array_of_with(
            self.objects,
            value,
            within,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`array_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn array_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<ArrayAt<'o>>, Unreadable> {
        array_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`name_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn name_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<&'o [u8]>, Unreadable> {
        name_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`byte_string_for_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures and [`Why::Locked`] on encrypted
    /// strings.
    pub fn byte_string_for(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &[u8],
    ) -> Result<Option<Cow<'o, [u8]>>, Unreadable> {
        byte_string_for_with(
            self.objects,
            dict,
            within,
            key,
            self.rules,
            self.hops,
            self.sink,
        )
    }

    /// Delegates to [`stream_of_with`].
    ///
    /// # Errors
    ///
    /// Propagates non-recoverable [`Unreadable`] failures.
    pub fn stream_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<(ObjectId, &'o Stream)>, Unreadable> {
        stream_of_with(
            self.objects,
            value,
            within,
            self.rules,
            self.hops,
            self.sink,
        )
    }
}

#[cfg(test)]
mod tests;
