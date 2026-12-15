//! The rasterizer's reads of what it draws by (a pattern's entries, a
//! shading's, a group's color space, the resources a name is looked up in),
//! each through [`pdf_objects::access`] under the render's rules
//! ([`RenderOpts::rules`](crate::RenderOpts::rules)): by PDFium's, as the
//! getter PDFium reads that key with reads it (`as of chromium/8152`); by ISO
//! 32000-2's, through the value's chain of references (7.3.10) to the type its
//! table gives.
//!
//! Each read is quiet: what one doesn't find is drawn without, and the fault
//! the render tells is the one that says what wasn't drawn
//! ([`Fault::InvalidPattern`](crate::Fault::InvalidPattern),
//! [`Fault::InvalidShading`](crate::Fault::InvalidShading)); a reference to
//! an object the file damaged reads as none, by the read triage, and any
//! other reason an object doesn't read is the `Err`.

use pdf_objects::access;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Unreadable};

/// How many of an array's numbers [`floats`] reads at most: more than any
/// entry the render reads so has a use for (a mesh's `/Decode` takes 36).
const FLOATS: usize = 64;

/// `value`, or the object it names: by PDFium's rules one reference, as
/// `GetDirect` follows one, a reference to a reference none; by ISO's the
/// chain. `null` is none.
pub(crate) fn direct<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    rules: Rules,
) -> Result<Option<&'o Object>, Unreadable> {
    let reached = if rules == Rules::Iso {
        access::follow_non_null_with(objects, value, None, &mut ())?
    } else {
        access::direct_with(objects, value, None, &mut ())?
    };
    Ok(reached
        .map(|reached| reached.object)
        .filter(|o| !o.is_null()))
}

/// Object `id`, one reference, by the read triage ([`access::resolve_with`]):
/// none where there's none or where the file damaged it, as PDFium draws
/// without an object it can't parse; any other reason it doesn't read is the
/// `Err`. For an object the render reaches by its number (a pattern, a
/// shading, a soft mask's group, an appearance), each of which says what
/// wasn't drawn for none.
pub(crate) fn object<'o, R: Resolve<'o>>(
    objects: R,
    id: ObjectId,
) -> Result<Option<&'o Object>, Unreadable> {
    access::resolve_with(&objects, id, None, None, &mut ())
}

/// The dictionary `value` is: by PDFium's rules as `GetDict` reaches one,
/// through two references, a stream's among them; by ISO's a dictionary
/// through its chain.
pub(crate) fn dict<'o, R: Resolve<'o>>(
    objects: R,
    value: &'o Object,
    rules: Rules,
) -> Result<Option<&'o Dict>, Unreadable> {
    let read = access::dict_of_with(objects, value, None, rules, &mut ())?;
    Ok(read.map(|(dict, _)| dict))
}

/// `dict`'s `key` as a dictionary ([`dict`]; PDFium's `GetDictFor`).
pub(crate) fn dict_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
) -> Result<Option<&'o Dict>, Unreadable> {
    let read = access::dict_for_with(objects, dict, None, key, rules, &mut ())?;
    Ok(read.map(|(dict, _)| dict))
}

/// `dict`'s `key` as an integer: by PDFium's rules `GetIntegerFor`'s, some
/// number wherever the key is (a real cut, `0` for what's no number); by
/// ISO's an integer through its chain. None where the key isn't there.
pub(crate) fn integer<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    rules: Rules,
) -> Result<Option<i64>, Unreadable> {
    access::i64_for_with(objects, dict, None, key, rules, &mut ())
}

/// `dict`'s `key` as a number: by PDFium's rules `GetFloatFor`'s, some
/// number wherever the key is (`0` for what's no number); by ISO's a number
/// through its chain. None where the key isn't there, and for one past
/// `f32`'s range.
pub(crate) fn number<'d, 'o: 'd, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    rules: Rules,
) -> Result<Option<f32>, Unreadable> {
    let Some(value) = dict.get(key) else {
        return Ok(None);
    };
    let read = access::f32_of_with(objects, value, None, rules, &mut ())?;
    Ok(read.filter(|n| n.is_finite()))
}

/// `dict`'s `key` as an array of exactly `N` numbers, a rectangle (`N` 4) or
/// a matrix (6): by PDFium's rules as `GetRectFor` and `GetMatrixFor` read
/// one, each element `GetFloatAt`'s; by ISO's `N` numbers through their
/// chains. None for an array of another length, and where a number is past
/// `f32`'s range.
pub(crate) fn numbers<'d, 'o: 'd, const N: usize, R: Resolve<'o>>(
    objects: R,
    dict: &'d Dict,
    key: &[u8],
    rules: Rules,
) -> Result<Option<[f32; N]>, Unreadable> {
    let read = access::numbers_for_with::<N, _, _>(objects, dict, None, key, rules, &mut ())?;
    let Some(read) = read else {
        return Ok(None);
    };
    let narrowed = read.map(|n| n as f32);
    Ok(narrowed.iter().all(|n| n.is_finite()).then_some(narrowed))
}

/// `dict`'s `key` as an array of numbers, its first [`FLOATS`]: by PDFium's
/// rules `GetArrayFor`'s array and each element `GetFloatAt`'s (`0` for what's
/// no number); by ISO's the array through its chain and each element a number
/// through its own, none where one isn't. None where a number is past `f32`'s
/// range.
pub(crate) fn floats<'o, R: Resolve<'o> + Copy>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
) -> Result<Option<Vec<f32>>, Unreadable> {
    let Some((items, owner, _)) = access::array_for_with(objects, dict, None, key, rules, &mut ())?
    else {
        return Ok(None);
    };
    let mut out = Vec::with_capacity(items.len().min(FLOATS));
    for item in items.iter().take(FLOATS) {
        let read = access::f32_of_with(objects, item, owner, rules, &mut ())?;
        match read {
            Some(n) if n.is_finite() => out.push(n),
            _ => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// `dict`'s `key` as `N` numbers read off an array of any length: by
/// PDFium's rules each `GetFloatAt`'s, `0` past the array's end, as its
/// shadings read `/Coords` and `/Domain`; by ISO's exactly `N` numbers
/// ([`numbers`]), as its tables give those entries.
pub(crate) fn floats_at<'o, const N: usize, R: Resolve<'o> + Copy>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
) -> Result<Option<[f32; N]>, Unreadable> {
    if rules == Rules::Iso {
        return numbers::<N, R>(objects, dict, key, rules);
    }
    let Some(read) = floats(objects, dict, key, rules)? else {
        return Ok(None);
    };
    let mut out = [0.0; N];
    for (slot, n) in out.iter_mut().zip(read) {
        *slot = n;
    }
    Ok(Some(out))
}

/// `dict`'s `key` as two booleans, `false` for each that isn't one: by
/// PDFium's rules `GetArrayFor`'s array and each element as `GetBooleanAt`
/// reads it, a boolean written in place; by ISO's an array of exactly two
/// booleans through their chains, both `false` where it isn't one.
pub(crate) fn booleans<'o, R: Resolve<'o> + Copy>(
    objects: R,
    dict: &'o Dict,
    key: &[u8],
    rules: Rules,
) -> Result<[bool; 2], Unreadable> {
    let Some((items, owner, _)) = access::array_for_with(objects, dict, None, key, rules, &mut ())?
    else {
        return Ok([false, false]);
    };
    let mut out = [false, false];
    if rules == Rules::Iso && items.len() != 2 {
        return Ok(out);
    }
    for (slot, item) in out.iter_mut().zip(items) {
        match access::bool_of_with(objects, item, owner, rules, &mut ())? {
            Some(b) => *slot = b,
            None if rules == Rules::Iso => return Ok([false, false]),
            None => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
