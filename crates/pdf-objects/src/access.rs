//! Dual-mode ISO 32000-2 and PDFium (`as of chromium/8152`) object-access primitives over
//! [`Resolve`].
//!
//! [`Object`] and [`Dict`] preserve raw file fidelity (source byte spans, key order, shadowed
//! duplicates, and raw bytes). This module owns the canonical interpretation rules when reading
//! values through indirect references under [`Rules::Iso`] versus [`Rules::Pdfium`]:
//!
//! - **Canonical [`Why`] triage:** every indirect lookup uses [`Resolve::try_resolve`] and
//!   [`Unreadable::triage`], treating [`Why::Damaged`] as recoverable (absent + [`Fault::Damaged`])
//!   while propagating [`Why::Limit`], [`Why::Bounds`], [`Why::Capped`], [`Why::Locked`],
//!   [`Why::Source`], [`Why::Filter`], and [`Why::Detached`].
//! - **Bounded reference following:** [`follow`]/[`follow_with`], [`follow_non_null`],
//!   [`follow_id`], and 1-hop [`direct`] (`CPDF_Object::GetDirect`).
//! - **Dual-mode typed extraction:** [`integer_for`] (`GetIntegerFor`), [`i64_for`],
//!   [`number_for`], [`f32_for`], [`bool_for`], [`dict_of`]/[`dict_for`] (`GetDict`/`GetDictFor`),
//!   [`array_of`]/[`array_for`], [`name_for`], [`byte_string_for`], and [`stream_of`], with every
//!   coercion and spec departure reported to a [`fault::Sink<Fault>`](crate::fault::Sink).

use std::fmt;

use pdf_tokenizer::Rules;

use crate::fault::{Place, Sink};
use crate::limits::HOPS;
use crate::object::{Dict, Object, ObjectId, Span, Str, Stream, Value};
use crate::{Resolve, Triage, Unreadable, Why};

/// A dictionary resolved from a direct or indirect value, paired with its owning [`ObjectId`].
pub type DictAt<'o> = (&'o Dict, Option<ObjectId>);

/// An array resolved from a direct or indirect value, paired with its owning [`ObjectId`].
pub type ArrayAt<'o> = (&'o [Object], Option<ObjectId>);

/// Result of resolving an [`Object`] through zero or more indirect references ([`follow`]).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Reached<'o> {
    /// Resolved non-reference object (may be [`Value::Null`] unless filtered via
    /// [`follow_non_null`]).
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
    /// An indirect reference pointed to another indirect reference (`id`).
    #[error("chained indirect reference through {id} R")]
    Chained {
        /// Identifier of the chained indirect reference target.
        id: ObjectId,
    },
    /// Indirect reference chain exceeded the configured hop limit (cycle or overly deep chain).
    #[error("indirect reference chain exceeded hop limit")]
    HopLimit,
    /// Resolved value had an unexpected PDF type for the requested accessor.
    #[error("value has wrong PDF object type")]
    WrongType,
    /// Numeric value fell outside the target integer representation.
    #[error("numeric value is out of range")]
    OutOfRange,
    /// A stream object was accepted via its dictionary under [`Rules::Pdfium`] (`GetDict`).
    #[error("stream accepted as dictionary")]
    StreamAsDict,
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

/// Resolves `id` via `objects.try_resolve` and triages [`Unreadable`] canonically:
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
    match objects.try_resolve(id) {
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

/// Follows indirect references starting from `value` up to `hops` times, without collecting
/// faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures ([`Why::Limit`], [`Why::Bounds`],
/// [`Why::Capped`], [`Why::Locked`], [`Why::Source`], [`Why::Filter`], [`Why::Detached`]).
pub fn follow<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    hops: usize,
) -> Result<Option<Reached<'o>>, Unreadable> {
    follow_with(objects, value, None, hops, &mut ())
}

/// Follows indirect references starting from `value` (inside `within`) up to `hops` times,
/// reporting [`Fault::Damaged`] and [`Fault::HopLimit`] to `sink`.
///
/// Returns `Ok(None)` for dangling references, damaged targets, or chains exceeding `hops`.
/// A resolved [`Value::Null`] is returned as `Ok(Some(_))`; use [`follow_non_null_with`] to treat
/// `null` as absent.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures via [`Unreadable::triage`].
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
    let mut cur = value;
    let mut owner = within;
    let mut followed = 0usize;
    loop {
        let Some(id) = cur.as_reference() else {
            return Ok(Some(Reached {
                object: cur,
                owner,
                hops: followed,
            }));
        };
        if followed >= hops {
            tell(
                sink,
                owner,
                cur.at().or_else(|| value.at()),
                Fault::HopLimit,
            );
            return Ok(None);
        }
        let Some(next) = resolve_triaged(&objects, id, owner, cur.at(), sink)? else {
            return Ok(None);
        };
        owner = Some(id);
        cur = next;
        followed += 1;
    }
}

/// Like [`follow`], treating a resolved [`Value::Null`] as absent (`Ok(None)`).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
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
/// Propagates non-recoverable [`Unreadable`] failures.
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
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn follow_id<'o, R: Resolve<'o>>(
    objects: R,
    id: ObjectId,
    hops: usize,
) -> Result<Option<Reached<'o>>, Unreadable> {
    follow_id_with(objects, id, hops, &mut ())
}

/// Follows indirect references starting from `id` up to `hops` times, reporting [`Fault::Damaged`]
/// and [`Fault::HopLimit`] to `sink`.
///
/// A `hops` value of `0` immediately reports [`Fault::HopLimit`] and returns `Ok(None)`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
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
    if hops == 0 {
        tell(sink, Some(id), None, Fault::HopLimit);
        return Ok(None);
    }
    let Some(first) = resolve_triaged(&objects, id, Some(id), None, sink)? else {
        return Ok(None);
    };
    let mut cur = first;
    let mut owner = id;
    let mut followed = 1usize;
    while let Some(next_id) = cur.as_reference() {
        if followed >= hops {
            tell(sink, Some(owner), cur.at(), Fault::HopLimit);
            return Ok(None);
        }
        let Some(next) = resolve_triaged(&objects, next_id, Some(owner), cur.at(), sink)? else {
            return Ok(None);
        };
        owner = next_id;
        cur = next;
        followed += 1;
    }
    Ok(Some(Reached {
        object: cur,
        owner: Some(owner),
        hops: followed,
    }))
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
    let Some(id) = value.as_reference() else {
        return Ok(Some(Reached {
            object: value,
            owner: within,
            hops: 0,
        }));
    };
    let Some(target) = resolve_triaged(&objects, id, within, value.at(), sink)? else {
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
pub fn integer_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    absent: i32,
    rules: Rules,
    hops: usize,
) -> Result<i32, Unreadable> {
    integer_for_with(objects, dict, None, key, absent, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a 32-bit integer under `rules` (`absent` if missing), reporting
/// coercions and access faults to `sink`.
///
/// - [`Rules::Pdfium`]: `absent` only when `key` is missing from `dict`. Otherwise follows at most
///   one reference; dangling/damaged/chained targets yield `0`; integers convert via
///   [`pdfium_i32`] (emitting [`Fault::OutOfRange`] outside `i32`); reals truncate toward zero via
///   `f32` ([`Fault::WrongType`]); `true` yields `1` and `false`/other types yield `0`
///   ([`Fault::WrongType`]).
/// - [`Rules::Iso`]: follows up to `hops` references; missing keys, `null`, dangling references,
///   damaged objects, and non-integers return `absent` (emitting [`Fault::WrongType`] or
///   [`Fault::OutOfRange`] when present with an invalid value).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
#[allow(clippy::too_many_arguments)]
pub fn integer_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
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
    if rules == Rules::Iso {
        let Some(reached) = follow_non_null_with(objects, raw, within, hops, sink)? else {
            return Ok(absent);
        };
        return match reached.object.value() {
            Value::Integer(n) => match i32::try_from(*n) {
                Ok(v) => Ok(v),
                Err(_) => {
                    tell(sink, reached.owner, reached.object.at(), Fault::OutOfRange);
                    Ok(absent)
                }
            },
            _ => {
                tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
                Ok(absent)
            }
        };
    }

    let Some(reached) = direct_with(objects, raw, within, sink)? else {
        return Ok(0);
    };
    match reached.object.value() {
        Value::Integer(n) => {
            if i32::try_from(*n).is_err() {
                tell(sink, reached.owner, reached.object.at(), Fault::OutOfRange);
            }
            Ok(pdfium_i32(*n))
        }
        Value::Real(r) => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(*r as f32 as i32)
        }
        Value::Bool(b) => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(i32::from(*b))
        }
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(0)
        }
    }
}

/// Reads `dict`'s `key` as an optional 64-bit integer under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn i64_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<i64>, Unreadable> {
    i64_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an optional 64-bit integer under `rules`, reporting coercions and access
/// faults to `sink`.
///
/// Under [`Rules::Iso`], returns `Ok(Some(n))` only when `key` resolves to a [`Value::Integer`].
/// Under [`Rules::Pdfium`], returns `Ok(None)` only when `key` is absent from `dict`; otherwise
/// returns `Ok(Some(i64::from(v)))` using PDFium's `GetIntegerFor` coercion.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn i64_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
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
    if rules != Rules::Iso {
        return integer_for_with(objects, dict, within, key, 0, rules, hops, sink)
            .map(|v| Some(i64::from(v)));
    }
    let Some(reached) = follow_non_null_with(objects, raw, within, hops, sink)? else {
        return Ok(None);
    };
    match reached.object.value() {
        Value::Integer(n) => Ok(Some(*n)),
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
    }
}

/// Reads `dict`'s `key` as an optional PDF number (`f64`) under `rules`, without collecting
/// faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn number_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<f64>, Unreadable> {
    number_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an optional PDF number (`f64`) under `rules`, reporting access faults
/// to `sink`.
///
/// Under [`Rules::Iso`], follows up to `hops` references and returns `Some(n)` for integers or
/// reals (`None` for absent, `null`, or wrong type). Under [`Rules::Pdfium`], follows at most one
/// reference and narrows numbers through PDFium's 32-bit float conversion ([`pdfium_float_of`]);
/// returns `None` for missing keys, `null`, dangling/chained refs, or non-numbers (use
/// [`f32_for_with`] when PDFium's `0.0` default for non-numbers is desired).
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn number_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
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
    let reached = if rules == Rules::Iso {
        follow_non_null_with(objects, raw, within, hops, sink)?
    } else {
        direct_with(objects, raw, within, sink)?.filter(|r| !r.object.is_null())
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    match reached.object.value() {
        Value::Integer(n) => {
            if rules == Rules::Iso {
                Ok(Some(*n as f64))
            } else {
                Ok(Some(f64::from(pdfium_f32(*n))))
            }
        }
        Value::Real(r) => {
            if rules == Rules::Iso {
                Ok(Some(*r))
            } else {
                Ok(Some(f64::from(*r as f32)))
            }
        }
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
    }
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
pub fn f32_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    absent: f32,
    rules: Rules,
    hops: usize,
) -> Result<f32, Unreadable> {
    f32_for_with(objects, dict, None, key, absent, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a 32-bit float under `rules` (`absent` if missing), reporting coercions
/// and access faults to `sink`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
#[allow(clippy::too_many_arguments)]
pub fn f32_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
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
    if rules == Rules::Iso {
        let Some(reached) = follow_non_null_with(objects, raw, within, hops, sink)? else {
            return Ok(absent);
        };
        return match reached.object.value() {
            Value::Integer(n) => Ok(*n as f32),
            Value::Real(r) => Ok(*r as f32),
            _ => {
                tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
                Ok(absent)
            }
        };
    }

    let Some(reached) = direct_with(objects, raw, within, sink)? else {
        return Ok(0.0);
    };
    match reached.object.value() {
        Value::Integer(n) => Ok(pdfium_f32(*n)),
        Value::Real(r) => Ok(*r as f32),
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(0.0)
        }
    }
}

/// Reads `dict`'s `key` as an optional PDF boolean under `rules`, without collecting faults.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn bool_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
    hops: usize,
) -> Result<Option<bool>, Unreadable> {
    bool_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as an optional PDF boolean under `rules`, reporting access faults to
/// `sink`.
///
/// For PDFium dictionary keys that coerce arbitrary values via `GetIntegerFor != 0` (such as
/// `CCITTFaxDecode` `/DecodeParms` flags), call [`integer_for_with`] and compare `!= 0`.
///
/// # Errors
///
/// Propagates non-recoverable [`Unreadable`] failures.
pub fn bool_for_with<'o, R, S>(
    objects: R,
    dict: &'o Dict,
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
    let reached = if rules == Rules::Iso {
        follow_non_null_with(objects, raw, within, hops, sink)?
    } else {
        direct_with(objects, raw, within, sink)?.filter(|r| !r.object.is_null())
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    match reached.object.value() {
        Value::Bool(b) => Ok(Some(*b)),
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
    }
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
        let Some(reached) = follow_non_null_with(objects, value, within, hops, sink)? else {
            return Ok(None);
        };
        return match reached.object.value() {
            Value::Dict(dict) => Ok(Some((dict, reached.owner))),
            _ => {
                tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
                Ok(None)
            }
        };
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
/// `sink`.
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
    let reached = if rules == Rules::Iso {
        follow_non_null_with(objects, value, within, hops, sink)?
    } else {
        direct_with(objects, value, within, sink)?.filter(|r| !r.object.is_null())
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    match reached.object.as_array() {
        Some(items) => Ok(Some((items, reached.owner))),
        None => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
    }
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
/// `sink`.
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
    let reached = if rules == Rules::Iso {
        follow_non_null_with(objects, raw, within, hops, sink)?
    } else {
        direct_with(objects, raw, within, sink)?.filter(|r| !r.object.is_null())
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    match reached.object.as_name() {
        Some(name) => Ok(Some(name)),
        None => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
    }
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
) -> Result<Option<&'o [u8]>, Unreadable> {
    byte_string_for_with(objects, dict, None, key, rules, hops, &mut ())
}

/// Reads `dict`'s `key` as a byte string (either [`Value::Name`] or unencrypted [`Value::String`])
/// under `rules`, reporting access faults to `sink`.
///
/// # Errors
///
/// Returns [`Unreadable`] with [`Why::Locked`] if the resolved value is an encrypted string
/// ([`Str::Encrypted`]), or propagates non-recoverable resolver failures.
pub fn byte_string_for_with<'o, R, S>(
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
    let reached = if rules == Rules::Iso {
        follow_non_null_with(objects, raw, within, hops, sink)?
    } else {
        direct_with(objects, raw, within, sink)?.filter(|r| !r.object.is_null())
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    match reached.object.value() {
        Value::Name(name) => Ok(Some(name.as_bytes())),
        Value::String(Str::Bytes(bytes), _) => Ok(Some(bytes.as_slice())),
        Value::String(Str::Encrypted(_), _) => Err(Unreadable::new(
            reached.owner.unwrap_or(ObjectId::new(0, 0)),
            Why::Locked,
            "encrypted string cannot be read without decrypting",
        )),
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
    }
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
    let reached = if rules == Rules::Iso {
        follow_non_null_with(objects, value, within, hops, sink)?
    } else {
        direct_with(objects, value, within, sink)?.filter(|r| !r.object.is_null())
    };
    let Some(reached) = reached else {
        return Ok(None);
    };
    match (reached.owner, reached.object.as_stream()) {
        (Some(id), Some(stream)) if reached.hops > 0 => Ok(Some((id, stream))),
        _ => {
            tell(sink, reached.owner, reached.object.at(), Fault::WrongType);
            Ok(None)
        }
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
    ) -> Result<Option<&'o [u8]>, Unreadable> {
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
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::dict;

    struct MixedStore {
        objects: BTreeMap<ObjectId, Object>,
        errors: BTreeMap<ObjectId, Why>,
    }

    impl<'o> Resolve<'o> for &'o MixedStore {
        fn resolve(&self, id: ObjectId) -> Option<&'o Object> {
            self.objects.get(&id)
        }

        fn try_resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
            if let Some(&why) = self.errors.get(&id) {
                return Err(Unreadable::new(id, why, "unreadable test object"));
            }
            Ok(self.objects.get(&id))
        }
    }

    #[test]
    fn pdfium_numeric_coercions_and_real_text_match_spec() {
        assert_eq!(pdfium_i32(0), 0);
        assert_eq!(pdfium_i32(i64::from(i32::MAX)), i32::MAX);
        assert_eq!(pdfium_i32(i64::from(i32::MAX) + 1), i32::MIN);
        assert_eq!(pdfium_i32(i64::from(u32::MAX)), -1);
        assert_eq!(pdfium_i32(i64::from(u32::MAX) + 1), 0);
        assert_eq!(pdfium_i32(i64::from(i32::MIN)), i32::MIN);
        assert_eq!(pdfium_i32(i64::from(i32::MIN) - 1), 0);

        assert_eq!(pdfium_integer_of(&Object::from(true)), 1);
        assert_eq!(pdfium_integer_of(&Object::from(false)), 0);
        assert_eq!(pdfium_integer_of(&Object::from(7.9_f64)), 7);
        assert_eq!(pdfium_integer_of(&Object::from(-7.9_f64)), -7);
        assert_eq!(pdfium_integer_of(&Object::name("Seven")), 0);

        assert_eq!(pdfium_float_of(&Object::from(true)), 0.0);
        assert_eq!(pdfium_float_of(&Object::from(12)), 12.0);
        assert_eq!(pdfium_float_of(&Object::from(0.5_f64)), 0.5);

        assert_eq!(pdfium_real_text(0.0), "0");
        assert_eq!(pdfium_real_text(-0.0), "0");
        assert_eq!(pdfium_real_text(f32::NAN), "0");
        assert_eq!(pdfium_real_text(0.5), ".5");
        assert_eq!(pdfium_real_text(-0.5), "-.5");
        assert_eq!(pdfium_real_text(12.25), "12.25");
        assert!(!pdfium_real_text(f32::INFINITY).starts_with('-'));
        assert!(pdfium_real_text(f32::NEG_INFINITY).starts_with('-'));
    }

    #[test]
    fn integer_for_differs_honestly_between_iso_and_pdfium() {
        let store = MixedStore {
            objects: BTreeMap::from([
                (ObjectId::new(1, 0), Object::from(7)),
                (ObjectId::new(2, 0), Object::reference(1)),
                (ObjectId::new(3, 0), Object::from(3.9_f64)),
                (ObjectId::new(4, 0), Object::from(true)),
                (ObjectId::new(5, 0), Object::null()),
                (ObjectId::new(6, 0), Object::from(i64::from(u32::MAX))),
            ]),
            errors: BTreeMap::from([
                (ObjectId::new(10, 0), Why::Damaged),
                (ObjectId::new(11, 0), Why::Locked),
                (ObjectId::new(12, 0), Why::Filter),
            ]),
        };

        let d = dict! {
            "OneHop" => Object::reference(1),
            "Chained" => Object::reference(2),
            "Real" => Object::reference(3),
            "Bool" => Object::reference(4),
            "Null" => Object::reference(5),
            "Wrap32" => Object::reference(6),
            "Dangling" => Object::reference(99),
            "Damaged" => Object::reference(10),
            "Locked" => Object::reference(11),
            "Filtered" => Object::reference(12),
            "Name" => Object::name("Hi"),
        };

        // Absent key returns `absent` in both modes with zero faults.
        assert_eq!(
            integer_for(&store, &d, b"Missing", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Missing", 1728, Rules::Pdfium, 32),
            Ok(1728)
        );

        // Chained reference: ISO follows to 7; PDFium stops after 1 hop -> 0 + Fault::Chained.
        let mut iso_faults = Vec::new();
        assert_eq!(
            integer_for_with(
                &store,
                &d,
                None,
                b"Chained",
                1728,
                Rules::Iso,
                32,
                &mut iso_faults
            ),
            Ok(7)
        );
        assert!(iso_faults.is_empty());

        let mut pdfium_faults = Vec::new();
        assert_eq!(
            integer_for_with(
                &store,
                &d,
                None,
                b"Chained",
                1728,
                Rules::Pdfium,
                32,
                &mut pdfium_faults
            ),
            Ok(0)
        );
        assert_eq!(pdfium_faults.len(), 1);
        assert_eq!(
            pdfium_faults[0].1,
            Fault::Chained {
                id: ObjectId::new(1, 0)
            }
        );

        // Real / Bool / Null / Name / Wrap32 / Dangling.
        assert_eq!(
            integer_for(&store, &d, b"Real", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Real", 1728, Rules::Pdfium, 32),
            Ok(3)
        );
        assert_eq!(
            integer_for(&store, &d, b"Bool", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Bool", 1728, Rules::Pdfium, 32),
            Ok(1)
        );
        assert_eq!(
            integer_for(&store, &d, b"Null", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Null", 1728, Rules::Pdfium, 32),
            Ok(0)
        );
        assert_eq!(
            integer_for(&store, &d, b"Name", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Name", 1728, Rules::Pdfium, 32),
            Ok(0)
        );
        assert_eq!(
            integer_for(&store, &d, b"Wrap32", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Wrap32", 1728, Rules::Pdfium, 32),
            Ok(-1)
        );
        assert_eq!(
            integer_for(&store, &d, b"Dangling", 1728, Rules::Iso, 32),
            Ok(1728)
        );
        assert_eq!(
            integer_for(&store, &d, b"Dangling", 1728, Rules::Pdfium, 32),
            Ok(0)
        );

        // Damaged is recoverable; Locked and Filter propagate!
        let mut damaged_faults = Vec::new();
        assert_eq!(
            integer_for_with(
                &store,
                &d,
                None,
                b"Damaged",
                1728,
                Rules::Iso,
                32,
                &mut damaged_faults
            ),
            Ok(1728)
        );
        assert_eq!(
            damaged_faults[0].1,
            Fault::Damaged {
                id: ObjectId::new(10, 0)
            }
        );
        assert_eq!(
            integer_for(&store, &d, b"Damaged", 1728, Rules::Pdfium, 32),
            Ok(0)
        );
        assert_eq!(
            integer_for(&store, &d, b"Locked", 1728, Rules::Iso, 32)
                .unwrap_err()
                .why,
            Why::Locked
        );
        assert_eq!(
            integer_for(&store, &d, b"Filtered", 1728, Rules::Pdfium, 32)
                .unwrap_err()
                .why,
            Why::Filter
        );
    }

    #[test]
    fn dict_of_implements_iso_vs_pdfium_get_dict() {
        let inner = dict! { "K" => 42 };
        let stream = Stream::new(inner.clone(), b"payload".to_vec());
        let store = BTreeMap::from([
            (ObjectId::new(1, 0), Object::from(inner.clone())),
            (ObjectId::new(2, 0), Object::reference(1)),
            (ObjectId::new(3, 0), Object::reference(2)),
            (ObjectId::new(4, 0), Object::from(stream)),
        ]);

        // Plain dict at 2 hops: both ISO and PDFium GetDict accept it; PDFium reports Chained.
        let mut faults = Vec::new();
        let ref2 = Object::reference(2);
        let got = dict_of_with(&store, &ref2, None, Rules::Pdfium, 32, &mut faults)
            .unwrap()
            .unwrap();
        assert_eq!(got.0, &inner);
        assert_eq!(got.1, Some(ObjectId::new(1, 0)));
        assert_eq!(
            faults,
            vec![(
                Place::new(Some(ObjectId::new(2, 0)), None),
                Fault::Chained {
                    id: ObjectId::new(1, 0)
                }
            )]
        );

        // 3 hops: ISO follows it, PDFium GetDict stops at 2 hops.
        let ref3 = Object::reference(3);
        assert!(dict_of(&store, &ref3, Rules::Iso, 32).unwrap().is_some());
        assert!(dict_of(&store, &ref3, Rules::Pdfium, 32).unwrap().is_none());

        // Stream dictionary: ISO rejects (WrongType), PDFium accepts (StreamAsDict).
        let ref4 = Object::reference(4);
        let mut iso_f = Vec::new();
        assert!(
            dict_of_with(&store, &ref4, None, Rules::Iso, 32, &mut iso_f)
                .unwrap()
                .is_none()
        );
        assert_eq!(iso_f[0].1, Fault::WrongType);

        let mut pdf_f = Vec::new();
        let got = dict_of_with(&store, &ref4, None, Rules::Pdfium, 32, &mut pdf_f)
            .unwrap()
            .unwrap();
        assert_eq!(got.0.get("K").and_then(Object::as_integer), Some(42));
        assert_eq!(pdf_f[0].1, Fault::StreamAsDict);
    }

    #[test]
    fn follow_enforces_hop_limit_and_byte_string_rejects_encrypted() {
        let store = BTreeMap::from([
            (ObjectId::new(1, 0), Object::reference(2)),
            (ObjectId::new(2, 0), Object::reference(1)),
        ]);
        let mut faults = Vec::new();
        assert_eq!(
            follow_id_with(&store, ObjectId::new(1, 0), 4, &mut faults),
            Ok(None)
        );
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].1, Fault::HopLimit);

        let enc_dict = dict! {
            "Plain" => Object::bytes(b"ok".as_slice()),
            "Named" => Object::name("Foo"),
            "Secret" => Object::new(Value::String(Str::encrypted(*b"cipher"), None)),
        };
        let mut sink = Vec::new();
        let mut acc = Access::with_default_hops(&store, Rules::Iso, &mut sink);
        assert_eq!(
            acc.byte_string_for(&enc_dict, None, b"Plain"),
            Ok(Some(&b"ok"[..]))
        );
        assert_eq!(
            acc.byte_string_for(&enc_dict, None, b"Named"),
            Ok(Some(&b"Foo"[..]))
        );
        assert_eq!(
            acc.byte_string_for(&enc_dict, Some(ObjectId::new(5, 0)), b"Secret")
                .unwrap_err()
                .why,
            Why::Locked
        );
        let dbg = format!("{acc:?}");
        assert!(dbg.contains("Access") && dbg.contains("Iso") && dbg.contains("32"));
    }
}
