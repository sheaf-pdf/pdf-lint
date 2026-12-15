//! Bounded access to decrypted, filter-decoded PDF stream data ([`Streams`], [`WithStreams`]).
//!
//! [`Resolve`] looks up indirect objects—including stream dictionaries and raw
//! [`Data`](crate::object::Data) locations—without running stream filters or ciphers. Domain crates
//! that read decoded stream
//! payloads (such as content streams, `/ToUnicode` CMaps, or ICC profiles) accept [`Streams`] so
//! any file reader, cache, or custom closure ([`WithStreams`]) can supply decoded bytes under a
//! caller-enforced byte limit.

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;
#[cfg(target_has_atomic = "ptr")]
use std::sync::Arc;

use crate::Rules;
use crate::access::{self, Reached};
use crate::fault::quote;
use crate::limits::HOPS;
use crate::object::{Dict, Name, Named, Object, ObjectId, Value};
use crate::{Resolve, Unreadable, Why};

/// Maximum number of filters permitted in a single stream `/Filter` pipeline (matching `qpdf`).
pub const FILTERS: usize = 25;

/// Why a stream's `/Filter` and `/DecodeParms` pipeline cannot be decoded by standard filters.
///
/// Its `Debug` is a derived one's, but for a filter's name or a key, which print as a [`Name`]
/// does: their first 64 bytes, then their length, as a name a file gives may be of any length.
#[derive(Clone, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unfiltered {
    /// Its `/Filter` is neither a name nor an array.
    #[error("its /Filter is neither a name nor an array")]
    Filter,
    /// Its `/Filter` is an array of more than names.
    #[error("its /Filter's array isn't names")]
    Names,
    /// Its `/Filter` lists more filters than [`FILTERS`] (`25`).
    #[error("its /Filter lists {count} filters, more than {max}", max = FILTERS)]
    Filters {
        /// How many it lists.
        count: usize,
    },
    /// A filter the reader doesn't decode, by its name as written.
    #[error("its filter /{} isn't one the reader decodes", quote(.filter))]
    Unsupported {
        /// The filter's name.
        filter: Vec<u8>,
    },
    /// Its `/DecodeParms` has an entry for a filter that takes none.
    #[error("its /DecodeParms gives /{} parameters, which it takes none of", quote(.filter))]
    Unwanted {
        /// The filter's name.
        filter: Vec<u8>,
    },
    /// A filter's parameters the reader doesn't take, and why.
    #[error("/{}'s {why}", quote(.filter))]
    Parameters {
        /// The filter's name.
        filter: Vec<u8>,
        /// What it doesn't take of them.
        why: Box<Unfiltered>,
    },
    /// Its `/DecodeParms` is an array of another length than its filters'.
    #[error("its /DecodeParms has {entries} entries for {filters} filters")]
    Entries {
        /// How many entries `/DecodeParms` has.
        entries: usize,
        /// How many filters `/Filter` lists.
        filters: usize,
    },
    /// A reference where references aren't followed (such as a cross-reference stream dictionary).
    #[error(
        "its /Filter or /DecodeParms holds a reference, which a cross-reference stream's may not"
    )]
    Reference,
    /// A parameter that isn't an integer.
    #[error("/{key} isn't an integer")]
    Integer {
        /// The parameter's key.
        key: &'static str,
    },
    /// A `/Predictor` that isn't `1`, `2`, or `10..=15`.
    #[error("/Predictor is {value}, not 1, 2 or 10 to 15")]
    Predictor {
        /// What it is.
        value: i64,
    },
    /// A predictor's `/Colors`, `/BitsPerComponent`, or `/Columns` that isn't a `u32` count.
    #[error("/{key} is {value}, not a count")]
    Count {
        /// The parameter's key.
        key: &'static str,
        /// What it is.
        value: i64,
    },
    /// A predictor's `/Colors` or `/Columns` of `0`.
    #[error("/Colors or /Columns is 0")]
    Zero,
    /// A predictor's `/BitsPerComponent` that isn't `1, 2, 4, 8, 16`.
    #[error("/BitsPerComponent is {bits}, not 1, 2, 4, 8 or 16")]
    Bits {
        /// What it is.
        bits: u32,
    },
    /// An LZW filter's `/EarlyChange` that isn't `0` or `1`.
    #[error("/EarlyChange is {value}, not 0 or 1")]
    EarlyChange {
        /// What it is.
        value: i64,
    },
    /// A `/Crypt` filter's parameters that aren't a dictionary.
    #[error("parameters aren't a dictionary")]
    NotADictionary,
    /// A `/Crypt` filter's parameters with an unsupported key.
    #[error("parameters have /{}", quote(.key))]
    Key {
        /// The key.
        key: Vec<u8>,
    },
    /// A value of its `/Filter` or `/DecodeParms`, or one of their elements or parameters, that's
    /// a chain of more references than [`HOPS`], which ISO 32000-2 allows (7.3.10) and the reader
    /// doesn't follow: a cap of ours, the reader's, never the file's.
    #[error("{id} R, on the way to its /Filter or /DecodeParms, is past a chain of {hops} references", hops = HOPS)]
    Chain {
        /// The first reference past them.
        id: ObjectId,
    },
}

impl fmt::Debug for Unfiltered {
    /// Bounded: as derived, a name written as a [`Name`]'s `Debug` writes it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let named = |f: &mut fmt::Formatter<'_>, variant: &str, field: &str, name: &[u8]| {
            f.debug_struct(variant).field(field, &Named(name)).finish()
        };
        match self {
            Unfiltered::Filter => f.write_str("Filter"),
            Unfiltered::Names => f.write_str("Names"),
            Unfiltered::Filters { count } => {
                f.debug_struct("Filters").field("count", count).finish()
            }
            Unfiltered::Unsupported { filter } => named(f, "Unsupported", "filter", filter),
            Unfiltered::Unwanted { filter } => named(f, "Unwanted", "filter", filter),
            Unfiltered::Parameters { filter, why } => (f.debug_struct("Parameters"))
                .field("filter", &Named(filter))
                .field("why", why)
                .finish(),
            Unfiltered::Entries { entries, filters } => (f.debug_struct("Entries"))
                .field("entries", entries)
                .field("filters", filters)
                .finish(),
            Unfiltered::Reference => f.write_str("Reference"),
            Unfiltered::Integer { key } => f.debug_struct("Integer").field("key", key).finish(),
            Unfiltered::Predictor { value } => {
                f.debug_struct("Predictor").field("value", value).finish()
            }
            Unfiltered::Count { key, value } => (f.debug_struct("Count"))
                .field("key", key)
                .field("value", value)
                .finish(),
            Unfiltered::Zero => f.write_str("Zero"),
            Unfiltered::Bits { bits } => f.debug_struct("Bits").field("bits", bits).finish(),
            Unfiltered::EarlyChange { value } => {
                f.debug_struct("EarlyChange").field("value", value).finish()
            }
            Unfiltered::NotADictionary => f.write_str("NotADictionary"),
            Unfiltered::Key { key } => named(f, "Key", "key", key),
            Unfiltered::Chain { id } => f.debug_struct("Chain").field("id", id).finish(),
        }
    }
}

/// Predictor sample geometry parsed from `/DecodeParms` (ISO 32000-2, Table 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PredictorLayout {
    /// Components per sample (`/Colors`, `>= 1`).
    pub colors: u32,
    /// Bits per component (`/BitsPerComponent`: `1, 2, 4, 8, 16`).
    pub bits_per_component: u32,
    /// Samples per row (`/Columns`, `>= 1`).
    pub columns: u32,
}

/// Predictor mode parsed from `/DecodeParms` (ISO 32000-2, §7.4.4.4).
///
/// Exhaustive on purpose: no prediction, TIFF's or PNG's, the predictors `/Predictor` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FilterPredictor {
    /// No prediction (`/Predictor 1` or omitted).
    #[default]
    None,
    /// TIFF Predictor 2 (`/Predictor 2`).
    Tiff(PredictorLayout),
    /// PNG row prediction (`/Predictor 10..=15`).
    Png(PredictorLayout),
}

/// Parsed standard PDF stream filter step (`/FlateDecode`, `/LZWDecode`, `/ASCIIHexDecode`,
/// `/ASCII85Decode`, or `/RunLengthDecode`).
///
/// Not exhaustive, as a later edition of the standard, or an extension, may add a filter the
/// generic pipeline decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StandardFilter {
    /// `FlateDecode` (`/Fl`).
    Flate {
        /// Optional TIFF/PNG predictor.
        predictor: FilterPredictor,
    },
    /// `LZWDecode` (`/LZW`).
    Lzw {
        /// `/EarlyChange` (`true` by default).
        early_change: bool,
        /// Optional TIFF/PNG predictor.
        predictor: FilterPredictor,
    },
    /// `ASCIIHexDecode` (`/AHx`).
    AsciiHex,
    /// `ASCII85Decode` (`/A85`).
    Ascii85,
    /// `RunLengthDecode` (`/RL`).
    RunLength,
}

/// Parsed `/Filter` and `/DecodeParms` pipeline split into leading standard filters and optional
/// non-standard tail.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ParsedFilterChain {
    /// Leading standard filters (`/Crypt` validated and elided).
    pub standard: Vec<StandardFilter>,
    /// First non-standard filter and any filters listed after it.
    pub tail: Option<FilterTail>,
}

#[cfg(feature = "filters")]
impl ParsedFilterChain {
    /// Converts [`Self::standard`] into [`pdf_filters::Filter`] steps using the canonical
    /// `pdf-objects` ↔ `pdf-filters` mapping.
    #[must_use]
    pub fn to_filters(&self) -> Vec<pdf_filters::Filter> {
        self.standard
            .iter()
            .copied()
            .map(pdf_filters::Filter::from)
            .collect()
    }
}

#[cfg(feature = "filters")]
impl From<PredictorLayout> for pdf_filters::Layout {
    #[inline]
    fn from(layout: PredictorLayout) -> pdf_filters::Layout {
        pdf_filters::Layout {
            colors: layout.colors,
            bits_per_component: layout.bits_per_component,
            columns: layout.columns,
        }
    }
}

#[cfg(feature = "filters")]
impl From<pdf_filters::Layout> for PredictorLayout {
    #[inline]
    fn from(layout: pdf_filters::Layout) -> PredictorLayout {
        PredictorLayout {
            colors: layout.colors,
            bits_per_component: layout.bits_per_component,
            columns: layout.columns,
        }
    }
}

#[cfg(feature = "filters")]
impl From<FilterPredictor> for pdf_filters::Predictor {
    #[inline]
    fn from(pred: FilterPredictor) -> pdf_filters::Predictor {
        match pred {
            FilterPredictor::None => pdf_filters::Predictor::None,
            FilterPredictor::Tiff(layout) => pdf_filters::Predictor::Tiff(layout.into()),
            FilterPredictor::Png(layout) => pdf_filters::Predictor::Png(layout.into()),
        }
    }
}

#[cfg(feature = "filters")]
impl From<pdf_filters::Predictor> for FilterPredictor {
    #[inline]
    fn from(pred: pdf_filters::Predictor) -> FilterPredictor {
        match pred {
            pdf_filters::Predictor::None => FilterPredictor::None,
            pdf_filters::Predictor::Tiff(layout) => FilterPredictor::Tiff(layout.into()),
            pdf_filters::Predictor::Png(layout) => FilterPredictor::Png(layout.into()),
        }
    }
}

#[cfg(feature = "filters")]
impl From<StandardFilter> for pdf_filters::Filter {
    #[inline]
    fn from(filter: StandardFilter) -> pdf_filters::Filter {
        match filter {
            StandardFilter::Flate { predictor } => pdf_filters::Filter::Flate {
                predictor: predictor.into(),
            },
            StandardFilter::Lzw {
                early_change,
                predictor,
            } => pdf_filters::Filter::Lzw {
                early_change,
                predictor: predictor.into(),
            },
            StandardFilter::AsciiHex => pdf_filters::Filter::AsciiHex,
            StandardFilter::Ascii85 => pdf_filters::Filter::Ascii85,
            StandardFilter::RunLength => pdf_filters::Filter::RunLength,
        }
    }
}

#[cfg(feature = "filters")]
impl From<pdf_filters::Filter> for StandardFilter {
    #[inline]
    fn from(filter: pdf_filters::Filter) -> StandardFilter {
        match filter {
            pdf_filters::Filter::Flate { predictor } => StandardFilter::Flate {
                predictor: predictor.into(),
            },
            pdf_filters::Filter::Lzw {
                early_change,
                predictor,
            } => StandardFilter::Lzw {
                early_change,
                predictor: predictor.into(),
            },
            pdf_filters::Filter::AsciiHex => StandardFilter::AsciiHex,
            pdf_filters::Filter::Ascii85 => StandardFilter::Ascii85,
            pdf_filters::Filter::RunLength => StandardFilter::RunLength,
        }
    }
}

/// Maps a [`Rules`] reading policy to the corresponding [`pdf_filters::Reading`].
///
/// - [`Rules::Iso`] → [`pdf_filters::Reading::Qpdf`]
/// - [`Rules::Pdfium`] → [`pdf_filters::Reading::Pdfium`]
#[cfg(feature = "filters")]
#[must_use]
#[inline]
pub const fn filter_reading(rules: Rules) -> pdf_filters::Reading {
    match rules {
        Rules::Iso => pdf_filters::Reading::Qpdf,
        Rules::Pdfium => pdf_filters::Reading::Pdfium,
        _ => pdf_filters::Reading::Pdfium,
    }
}

/// Error returned by [`parse_filter_chain`] and [`parse_filter_chain_with`].
///
/// Exhaustive on purpose: the caller's resolver failed, or the filters' grammar did, the two
/// things a parse of a filter chain meets; each variant leaves room in its inner type
/// ([`Unfiltered`] is not exhaustive). Each is the error it holds, its words and its
/// `source()`; it's a [`std::error::Error`] where the resolver's error is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FilterChainError<E> {
    /// Indirect object lookup failed in the caller's resolver.
    #[error(transparent)]
    Resolve(E),
    /// `/Filter` or `/DecodeParms` violated standard filter grammar.
    #[error(transparent)]
    Unfiltered(Unfiltered),
}

impl<E> From<Unfiltered> for FilterChainError<E> {
    fn from(u: Unfiltered) -> Self {
        Self::Unfiltered(u)
    }
}

/// Expands ISO 32000-2 §8.9.7 Table 92 inline filter abbreviations to their canonical names.
#[must_use]
pub fn expand_filter_name(name: &[u8]) -> &[u8] {
    match name {
        b"AHx" => b"ASCIIHexDecode",
        b"A85" => b"ASCII85Decode",
        b"LZW" => b"LZWDecode",
        b"Fl" => b"FlateDecode",
        b"RL" => b"RunLengthDecode",
        b"CCF" => b"CCITTFaxDecode",
        b"DCT" => b"DCTDecode",
        other => other,
    }
}

/// Parses `dict`'s `/Filter` and `/DecodeParms` entries through [`Resolve::resolve`], stopping
/// at the first non-standard filter, each reference among them followed as `rules` say
/// ([`parse_filter_chain_with`]).
///
/// # Errors
///
/// Returns [`FilterChainError::Resolve`] if [`Resolve::resolve`] fails, or
/// [`FilterChainError::Unfiltered`] if `/Filter` or `/DecodeParms` is malformed, or reached
/// through a chain of more references than [`HOPS`] ([`Unfiltered::Chain`]: the reader's cap,
/// not the file's damage, which a caller says as [`Why::Capped`]).
pub fn parse_filter_chain<'o, R: Resolve<'o> + Copy>(
    objects: R,
    dict: &'o Dict,
    rules: Rules,
) -> Result<(ParsedFilterChain, Option<&'o [u8]>), FilterChainError<Unreadable>> {
    let resolver = |id: ObjectId| objects.resolve(id);
    parse_filter_chain_with(dict, Some(&resolver), rules)
}

/// Parses `dict`'s `/Filter` and `/DecodeParms` entries using an optional reference resolver
/// (`None` rejects indirect references with [`Unfiltered::Reference`], as required for
/// cross-reference stream dictionaries in ISO 32000-2 §7.5.8.2).
///
/// A reference among them is followed as `rules` say:
///
/// - [`Rules::Iso`]: each value, each element of `/Filter`'s or `/DecodeParms`' array, and each
///   parameter, through its chain of references, as ISO 32000-2 reads a value (7.3.10), through
///   [`HOPS`] of them at most.
/// - [`Rules::Pdfium`]: as PDFium's `GetDecoderArray` reads them (`as of chromium/8152`):
///   `/Filter`, and each element of its array, through one reference (`GetDirectObjectFor`,
///   `GetDirectObjectAt`), a value that names another reference none, so a `/Filter` so given
///   is no filter and the data is as written; `/DecodeParms` beside a lone filter through two
///   (`GetDirectObjectFor`, then `GetDict`, which follows the reference the first names), and
///   beside an array of filters through one, and each element of its array through one
///   (`GetDictAt`); and a parameter as `GetIntegerFor` reads it
///   ([`access::integer_of_with`]).
///
/// Returns `(chain, first_non_standard_raw_name)`.
///
/// # Errors
///
/// Returns [`FilterChainError::Resolve`] if `resolve` returns `Err`, or
/// [`FilterChainError::Unfiltered`] if `/Filter` or `/DecodeParms` is malformed, or reached
/// through a chain of more references than [`HOPS`] ([`Unfiltered::Chain`]: the reader's cap,
/// not the file's damage, which a caller says as [`Why::Capped`]).
pub fn parse_filter_chain_with<'a, E>(
    dict: &'a Dict,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<(ParsedFilterChain, Option<&'a [u8]>), FilterChainError<E>> {
    let filter = (dict.get(b"Filter"))
        .map(|o| chain_resolved(o, resolve, rules))
        .transpose()?;
    let names: Vec<&'a [u8]> = match filter {
        None | Some(None) => Vec::new(),
        Some(Some(filter)) => match filter.value() {
            Value::Name(name) => vec![&name[..]],
            Value::Array(array) => (array.iter())
                .map(|o| Ok(chain_resolved(o, resolve, rules)?.and_then(Object::as_name)))
                .collect::<Result<Option<_>, FilterChainError<E>>>()?
                .ok_or(Unfiltered::Names)?,
            _ => return Err(Unfiltered::Filter.into()),
        },
    };
    if names.len() > FILTERS {
        return Err(Unfiltered::Filters { count: names.len() }.into());
    }
    let lone = matches!(filter.flatten().map(Object::value), Some(Value::Name(_)));
    let parms = chain_parameters(dict, names.len(), lone, resolve, rules)?;
    let mut standard = Vec::new();
    let mut iter = names.into_iter().zip(parms);
    while let Some((name, parms)) = iter.next() {
        let none = |filter: StandardFilter| match parms {
            None => Ok(filter),
            Some(_) => Err(FilterChainError::Unfiltered(Unfiltered::Unwanted {
                filter: name.to_vec(),
            })),
        };
        standard.push(match name {
            b"FlateDecode" | b"Fl" => StandardFilter::Flate {
                predictor: map_filter_param(name, chain_predictor(parms, resolve, rules))?,
            },
            b"LZWDecode" | b"LZW" => StandardFilter::Lzw {
                early_change: map_filter_param(name, chain_early_change(parms, resolve, rules))?,
                predictor: map_filter_param(name, chain_predictor(parms, resolve, rules))?,
            },
            b"ASCIIHexDecode" | b"AHx" => none(StandardFilter::AsciiHex)?,
            b"ASCII85Decode" | b"A85" => none(StandardFilter::Ascii85)?,
            b"RunLengthDecode" | b"RL" => none(StandardFilter::RunLength)?,
            b"Crypt" => {
                map_filter_param(name, chain_crypt(parms, resolve, rules))?;
                continue;
            }
            _ => {
                let step = |raw: &'a [u8], p: Option<&'a Object>| {
                    FilterStep::new(
                        expand_filter_name(raw),
                        p.and_then(Object::as_dict).cloned(),
                    )
                };
                let first = step(name, parms);
                let after = iter.map(|(raw, p)| step(raw, p)).collect();
                return Ok((
                    ParsedFilterChain {
                        standard,
                        tail: Some(FilterTail::new(first, after)),
                    },
                    Some(name),
                ));
            }
        });
    }
    Ok((
        ParsedFilterChain {
            standard,
            tail: None,
        },
        None,
    ))
}

/// `res`, an error of a filter's parameters said as theirs ([`Unfiltered::Parameters`]): but a
/// chain past [`HOPS`], which is the reader's cap and no fault of the parameters, said alone.
fn map_filter_param<T, E>(
    filter: &[u8],
    res: Result<T, FilterChainError<E>>,
) -> Result<T, FilterChainError<E>> {
    res.map_err(|e| match e {
        FilterChainError::Resolve(r) => FilterChainError::Resolve(r),
        FilterChainError::Unfiltered(why @ Unfiltered::Chain { .. }) => {
            FilterChainError::Unfiltered(why)
        }
        FilterChainError::Unfiltered(why) => FilterChainError::Unfiltered(Unfiltered::Parameters {
            filter: filter.to_vec(),
            why: Box::new(why),
        }),
    })
}

/// A filter chain's resolver as a [`Resolve`], for [`access`]' following: what it gives; and
/// where it fails, its error kept to give back, and in its place [`Why::Source`], which the read
/// triage carries out of the following whole.
struct Through<'r, 'a, E> {
    resolve: &'r dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>,
    failed: Cell<Option<E>>,
}

impl<'a, E> Resolve<'a> for &Through<'_, 'a, E> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'a Object>, Unreadable> {
        (self.resolve)(id).map_err(|error| {
            self.failed.set(Some(error));
            Unreadable::new(id, Why::Source, "the filter chain's resolver failed")
        })
    }
}

/// `read` of the filter chain's resolver as a [`Through`]: what it gives, or the resolver's own
/// failure, or else the one error [`access`]' following makes of itself, a chain past [`HOPS`],
/// the reader's cap ([`Unfiltered::Chain`]).
fn through<'a, E, T>(
    resolve: &dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>,
    read: impl FnOnce(&Through<'_, 'a, E>) -> Result<T, Unreadable>,
) -> Result<T, FilterChainError<E>> {
    let through = Through {
        resolve,
        failed: Cell::new(None),
    };
    read(&through).map_err(|past| match through.failed.take() {
        Some(error) => FilterChainError::Resolve(error),
        None => Unfiltered::Chain { id: past.id }.into(),
    })
}

/// `o`, or what it refers to, followed as `rules` follow a value of the filters
/// ([`parse_filter_chain_with`]): under [`Rules::Iso`] its chain of references, as ISO 32000-2
/// reads a value (7.3.10), through [`HOPS`] of them at most ([`access::follow_non_null_with`]);
/// under [`Rules::Pdfium`] one reference ([`access::direct_with`]), one that names another
/// none. None for a null, a reference to no object, or a loop of them. A chain past [`HOPS`] is
/// [`Unfiltered::Chain`], the reader's cap, and where references aren't followed one is
/// [`Unfiltered::Reference`].
fn chain_resolved<'a, E>(
    o: &'a Object,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<Option<&'a Object>, FilterChainError<E>> {
    let Some(resolve) = resolve else {
        return match o.value() {
            Value::Ref(_) => Err(Unfiltered::Reference.into()),
            Value::Null => Ok(None),
            _ => Ok(Some(o)),
        };
    };
    let reached = through(resolve, |through| match rules {
        Rules::Iso => access::follow_non_null_with(through, o, None, &mut ()),
        _ => access::direct_with(through, o, None, &mut ()),
    })?;
    Ok(reached
        .map(|reached| reached.object)
        .filter(|o| !o.is_null()))
}

/// `dict`'s `/DecodeParms`, beside a lone filter, as PDFium reads it (`as of chromium/8152`):
/// `GetDirectObjectFor`'s one reference ([`access::entry_for_with`]), and where that names
/// another, `GetDict`'s one more ([`access::direct_with`]); none for a null.
fn lone_parameters<'a, E>(
    dict: &'a Dict,
    resolve: &dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>,
) -> Result<Option<&'a Object>, FilterChainError<E>> {
    let reached = through(resolve, |through| {
        let entry =
            access::entry_for_with(through, dict, None, b"DecodeParms", Rules::Pdfium, &mut ())?;
        match entry {
            Some(Reached { object, owner, .. }) => {
                access::direct_with(through, object, owner, &mut ())
            }
            None => Ok(None),
        }
    })?;
    Ok(reached
        .map(|reached| reached.object)
        .filter(|o| !o.is_null()))
}

fn chain_parameters<'a, E>(
    dict: &'a Dict,
    count: usize,
    lone: bool,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<Vec<Option<&'a Object>>, FilterChainError<E>> {
    let Some(parms) = dict.get(b"DecodeParms") else {
        return Ok(vec![None; count]);
    };
    let parms = match resolve {
        Some(resolve) if lone && rules != Rules::Iso => lone_parameters(dict, resolve)?,
        _ => chain_resolved(parms, resolve, rules)?,
    };
    let Some(parms) = parms else {
        return Ok(vec![None; count]);
    };
    Ok(match parms.value() {
        Value::Array(array) if array.is_empty() || count == 0 => vec![None; count],
        Value::Array(array) if array.len() != count => {
            return Err(Unfiltered::Entries {
                entries: array.len(),
                filters: count,
            }
            .into());
        }
        Value::Array(array) => (array.iter())
            .map(|o| chain_resolved(o, resolve, rules))
            .collect::<Result<_, _>>()?,
        _ => vec![Some(parms); count],
    })
}

/// A filter's parameter `key` in `parms`, none where it has none: under [`Rules::Iso`] an
/// integer through its chain of references, another type [`Unfiltered::Integer`]; under
/// [`Rules::Pdfium`] as PDFium's `GetIntegerFor` reads it ([`access::integer_of_with`]): one
/// reference, one that doesn't come to a number `0`.
fn chain_integer<'a, E>(
    parms: Option<&'a Object>,
    key: &'static str,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<Option<i64>, FilterChainError<E>> {
    let Some(Value::Dict(dict)) = parms.map(Object::value) else {
        return Ok(None);
    };
    let Some(value) = dict.get(key.as_bytes()) else {
        return Ok(None);
    };
    if rules != Rules::Iso {
        let read = |through: &Through<'_, 'a, E>| {
            access::integer_of_with(through, value, None, rules, &mut ())
        };
        return match resolve {
            Some(resolve) => Ok(through(resolve, read)?.map(i64::from)),
            None if value.as_reference().is_some() => Err(Unfiltered::Reference.into()),
            // A direct value, which no reference is followed to read.
            None => {
                let none = |_: ObjectId| Ok::<Option<&'a Object>, E>(None);
                Ok(through(&none, read)?.map(i64::from))
            }
        };
    }
    match chain_resolved(value, resolve, rules)?.map(Object::value) {
        None => Ok(None),
        Some(Value::Integer(n)) => Ok(Some(*n)),
        Some(_) => Err(Unfiltered::Integer { key }.into()),
    }
}

fn chain_predictor<'a, E>(
    parms: Option<&'a Object>,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<FilterPredictor, FilterChainError<E>> {
    let colors = chain_integer(parms, "Colors", resolve, rules)?;
    let bits = chain_integer(parms, "BitsPerComponent", resolve, rules)?;
    let columns = chain_integer(parms, "Columns", resolve, rules)?;
    let png = match chain_integer(parms, "Predictor", resolve, rules)? {
        None | Some(1) => return Ok(FilterPredictor::None),
        Some(2) => false,
        Some(10..=15) => true,
        Some(value) => return Err(Unfiltered::Predictor { value }.into()),
    };
    let count = |key: &'static str, value: Option<i64>, default: u32| -> Result<u32, Unfiltered> {
        match value {
            None => Ok(default),
            Some(n) => u32::try_from(n).map_err(|_| Unfiltered::Count { key, value: n }),
        }
    };
    let layout = PredictorLayout {
        colors: count("Colors", colors, 1)?,
        bits_per_component: count("BitsPerComponent", bits, 8)?,
        columns: count("Columns", columns, 1)?,
    };
    if layout.colors == 0 || layout.columns == 0 {
        return Err(Unfiltered::Zero.into());
    }
    if !matches!(layout.bits_per_component, 1 | 2 | 4 | 8 | 16) {
        let bits = layout.bits_per_component;
        return Err(Unfiltered::Bits { bits }.into());
    }
    Ok(if png {
        FilterPredictor::Png(layout)
    } else {
        FilterPredictor::Tiff(layout)
    })
}

fn chain_early_change<'a, E>(
    parms: Option<&'a Object>,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<bool, FilterChainError<E>> {
    match chain_integer(parms, "EarlyChange", resolve, rules)? {
        None | Some(1) => Ok(true),
        Some(0) => Ok(false),
        Some(value) => Err(Unfiltered::EarlyChange { value }.into()),
    }
}

fn chain_crypt<'a, E>(
    parms: Option<&'a Object>,
    resolve: Option<&dyn Fn(ObjectId) -> Result<Option<&'a Object>, E>>,
    rules: Rules,
) -> Result<(), FilterChainError<E>> {
    let Some(parms) = parms else {
        return Ok(());
    };
    let Value::Dict(dict) = parms.value() else {
        return Err(Unfiltered::NotADictionary.into());
    };
    for (key, value) in dict.iter() {
        let value = chain_resolved(value, resolve, rules)?;
        let taken = match key {
            b"Name" => true,
            b"Type" => value.is_none_or(|v| v.as_name() == Some(b"CryptFilterDecodeParms")),
            _ => value.is_none(),
        };
        if !taken {
            return Err(Unfiltered::Key { key: key.to_vec() }.into());
        }
    }
    Ok(())
}

/// Completeness status of a [`DecodedStream`]'s payload returned by [`Streams`].
///
/// Allows strict linters and lenient viewers to share one [`Streams`] seam honestly without
/// hiding filter damage behind plain `Ok`. `#[non_exhaustive]` leaves room for future raw or
/// undecoded fallback modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum StreamStatus {
    /// Every leading standard filter decoded cleanly with zero faults.
    #[default]
    Intact,
    /// One or more leading standard filters encountered damage (e.g., bad checksum, truncation,
    /// corrupt deflate/LZW data, or short predictor row), and [`DecodedStream::data`] holds the
    /// partially recovered bytes.
    Partial,
}

/// Stream payload decoded through all leading standard filters, paired with any trailing
/// non-standard filters left for a caller's codec ([`Streams::decoded_standard`]) and an explicit
/// [`StreamStatus`].
///
/// `Debug` prints `data` by byte length rather than raw contents so unbounded stream payloads
/// never flood logs or diagnostics.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct DecodedStream<'a> {
    /// Decrypted stream bytes after every leading standard filter (`data.len() <= limit`).
    pub data: Cow<'a, [u8]>,
    /// First non-standard filter (for example `DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, or
    /// `JPXDecode`) and any filters listed after it, or `None` when the stream used only standard
    /// filters (or none).
    pub tail: Option<FilterTail>,
    /// Whether the leading standard filters decoded cleanly ([`StreamStatus::Intact`]) or
    /// recovered partial/damaged output ([`StreamStatus::Partial`]).
    pub status: StreamStatus,
}

impl<'a> DecodedStream<'a> {
    /// Creates an intact [`DecodedStream`] from `data` and optional remaining `tail`.
    #[must_use]
    pub const fn new(data: Cow<'a, [u8]>, tail: Option<FilterTail>) -> DecodedStream<'a> {
        DecodedStream {
            data,
            tail,
            status: StreamStatus::Intact,
        }
    }

    /// Creates a partially recovered [`DecodedStream`] (`status = StreamStatus::Partial`) from
    /// `data` and optional remaining `tail`.
    #[must_use]
    pub const fn partial(data: Cow<'a, [u8]>, tail: Option<FilterTail>) -> DecodedStream<'a> {
        DecodedStream {
            data,
            tail,
            status: StreamStatus::Partial,
        }
    }

    /// Returns this [`DecodedStream`] with [`Self::status`] set to `status`.
    #[must_use]
    pub const fn with_status(mut self, status: StreamStatus) -> DecodedStream<'a> {
        self.status = status;
        self
    }

    /// Returns `true` when [`Self::status`] is [`StreamStatus::Intact`].
    #[must_use]
    #[inline]
    pub const fn is_intact(&self) -> bool {
        matches!(self.status, StreamStatus::Intact)
    }

    /// Returns `true` when [`Self::status`] is [`StreamStatus::Partial`].
    #[must_use]
    #[inline]
    pub const fn is_partial(&self) -> bool {
        matches!(self.status, StreamStatus::Partial)
    }

    /// Converts borrowed `data` into an owned `'static` [`DecodedStream`], preserving `tail` and
    /// `status`.
    #[must_use]
    pub fn into_owned(self) -> DecodedStream<'static> {
        DecodedStream {
            data: Cow::Owned(self.data.into_owned()),
            tail: self.tail,
            status: self.status,
        }
    }
}

impl fmt::Debug for DecodedStream<'_> {
    /// Bounded output: prints `data` by byte length (stream payloads are unbounded).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodedStream")
            .field("data", &ByteLen(self.data.len()))
            .field("tail", &self.tail)
            .field("status", &self.status)
            .finish()
    }
}

/// Non-standard filter where standard stream decoding stopped, together with any filters listed
/// after it in `/Filter`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FilterTail {
    /// First non-standard filter (such as `DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, or
    /// `JPXDecode`) and its resolved `/DecodeParms` dictionary.
    pub first: FilterStep,
    /// Any filters listed after [`Self::first`] in pipeline order.
    ///
    /// Single-codec image streams have an empty `after`; callers decoding a trailing image codec
    /// should reject a non-empty `after` unless they explicitly handle the remaining steps.
    pub after: Vec<FilterStep>,
}

impl FilterTail {
    /// Creates a [`FilterTail`] starting at `first` followed by `after`.
    #[must_use]
    pub const fn new(first: FilterStep, after: Vec<FilterStep>) -> FilterTail {
        FilterTail { first, after }
    }
}

/// A single stream filter and its resolved `/DecodeParms` dictionary.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FilterStep {
    /// Filter name, with ISO 32000-2 §8.9.7 Table 92 inline abbreviations (`AHx`, `A85`, `LZW`,
    /// `Fl`, `RL`, `CCF`, `DCT`) expanded to their full names by stream chain readers.
    pub name: Name,
    /// Resolved `/DecodeParms` dictionary for this filter, when present and a dictionary.
    ///
    /// Indirect references *to* the `/DecodeParms` entry are resolved by the reader, while
    /// indirect references *inside* the dictionary (such as `/JBIG2Globals`) remain [`ObjectId`]
    /// references for the caller to resolve via [`Resolve`] and [`Streams`].
    pub parms: Option<Dict>,
}

impl FilterStep {
    /// Creates a [`FilterStep`] for filter `name` and optional parameter dictionary `parms`.
    #[must_use]
    pub fn new(name: impl Into<Name>, parms: Option<Dict>) -> FilterStep {
        FilterStep {
            name: name.into(),
            parms,
        }
    }
}

struct ByteLen(usize);

impl fmt::Debug for ByteLen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.0)
    }
}

/// Decodes and decrypts indirect PDF stream payloads up to a caller-supplied byte limit.
///
/// Implementations return `Cow::Borrowed` when decoded bytes are already cached in memory and
/// `Cow::Owned` when decoded on demand. Returned slices are guaranteed to have length at most
/// `limit`; outputs exceeding `limit` fail with [`Why::Limit`].
///
/// An implementation that decodes says on a failure what its filters wrote before it failed
/// ([`Unreadable::with_spent`], counted as pdf-filters' `decode_into_counted` counts it), so
/// that a caller asking within a [`Budget`](crate::limits::Budget) ([`limits::decoded`],
/// [`limits::decoded_standard`], pdf-content-streams' joins) charges that work
/// ([`Budget::charge_failed`](crate::limits::Budget::charge_failed)), and gives no more decodes
/// once it's past what's left. A failure that says nothing is charged nothing, so a file that
/// names a stream whose decode fails late may have it decoded again and again, each time within
/// `limit`, by one call.
///
/// [`limits::decoded`]: crate::limits::decoded
/// [`limits::decoded_standard`]: crate::limits::decoded_standard
pub trait Streams {
    /// Returns at most `limit` decrypted, filter-decoded bytes for stream `id`.
    ///
    /// `id` must be the stream object's own [`ObjectId`] (after resolving any indirect reference).
    ///
    /// # Errors
    ///
    /// Returns [`Unreadable`] with:
    /// - [`Why::Damaged`] if `id` is absent, is not a stream, or fails to decode any bytes;
    /// - [`Why::Limit`] if the decoded output exceeds `limit` bytes;
    /// - [`Why::Bounds`] if decoding exceeds the reading's own [`Bounds`](crate::Bounds), where
    ///   those are less than `limit`;
    /// - [`Why::Capped`] if decoding reaches a constant cap of the reader's, such as a filter
    ///   chain longer than [`FILTERS`];
    /// - [`Why::Locked`] if decryption requires a missing password or fails;
    /// - [`Why::Filter`] if `/Filter` or `/DecodeParms` is unsupported or malformed;
    /// - [`Why::Source`] if reading from the underlying byte source fails;
    /// - [`Why::Detached`] if the backing stream bytes are no longer attached.
    ///
    /// A failure of the decode says what its filters wrote ([`Unreadable::spent`]), as the
    /// trait says.
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable>;

    /// Decodes stream `id` through all leading standard filters up to `limit` bytes, stopping at
    /// the first non-standard filter (such as `DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, or
    /// `JPXDecode`) and returning the remaining [`FilterTail`] alongside the decoded bytes.
    ///
    /// When the stream uses only standard filters (or none), [`DecodedStream::tail`] is `None` and
    /// [`DecodedStream::data`] matches [`Streams::decoded`].
    ///
    /// The default implementation delegates to [`Streams::decoded`], returning `tail: None` on
    /// success and preserving [`Why::Filter`] for streams with non-standard filters on existing
    /// implementations.
    ///
    /// Resource limits and panic freedom apply only through the standard filters run by the
    /// implementation; callers running third-party image codecs on the returned bytes must enforce
    /// their own bounds and error handling on those codecs.
    ///
    /// # Errors
    ///
    /// Returns [`Unreadable`] for the same reasons as [`Streams::decoded`], except that
    /// implementations supporting partial filter chains return [`DecodedStream`] with `tail: Some`
    /// instead of [`Why::Filter`] when decoding stops cleanly at a non-standard filter within
    /// `limit`; a failure of the decode says what its filters wrote ([`Unreadable::spent`]), as
    /// [`Streams::decoded`]'s does.
    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        self.decoded(id, limit)
            .map(|data| DecodedStream::new(data, None))
    }
}

impl<S: Streams + ?Sized> Streams for &S {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        (**self).decoded(id, limit)
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        (**self).decoded_standard(id, limit)
    }
}

impl<S: Streams + ?Sized> Streams for Box<S> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        (**self).decoded(id, limit)
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        (**self).decoded_standard(id, limit)
    }
}

#[cfg(target_has_atomic = "ptr")]
impl<S: Streams + ?Sized> Streams for Arc<S> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        (**self).decoded(id, limit)
    }

    fn decoded_standard(
        &self,
        id: ObjectId,
        limit: usize,
    ) -> Result<DecodedStream<'_>, Unreadable> {
        (**self).decoded_standard(id, limit)
    }
}

/// Pairs an object resolver `R` with a stream-decoding function `F` to implement both [`Resolve`]
/// and [`Streams`].
///
/// [`WithStreams::decoded`] enforces the requested `limit`: if `F` returns more than `limit`
/// bytes, [`WithStreams`] returns `Err(Unreadable)` with [`Why::Limit`].
///
/// ```
/// use pdf_objects::{
///     Object, ObjectId, Resolve, Streams, Unreadable, Why, WithStreams, dict, resolve_fn,
/// };
///
/// let font = Object::from(dict! {
///     "Subtype" => Object::name("Type1"),
///     "BaseFont" => Object::name("Helvetica"),
/// });
/// let objects = resolve_fn(|id: ObjectId| (id == ObjectId::new(1, 0)).then_some(&font));
/// let reader = WithStreams::new(objects, |id: ObjectId, _limit: usize| match id.number {
///     2 => Ok(b"1 beginbfchar <41> <0041> endbfchar".to_vec()),
///     _ => Err(Unreadable::new(id, Why::Damaged, format!("{id} R is missing"))),
/// });
///
/// assert_eq!(reader.resolve(ObjectId::new(1, 0)), Ok(Some(&font)));
/// let cmap = reader.decoded(ObjectId::new(2, 0), 100).unwrap();
/// assert!(cmap.starts_with(b"1 beginbfchar"));
/// assert_eq!(reader.decoded(ObjectId::new(2, 0), 5).unwrap_err().why, Why::Limit);
/// assert_eq!(reader.decoded(ObjectId::new(3, 0), 100).unwrap_err().why, Why::Damaged);
/// ```
#[derive(Clone, Copy)]
pub struct WithStreams<R, F> {
    objects: R,
    streams: F,
}

impl<R, F> WithStreams<R, F> {
    /// Combines resolver `objects` with stream-decoding function `streams`.
    #[must_use]
    pub const fn new(objects: R, streams: F) -> WithStreams<R, F> {
        WithStreams { objects, streams }
    }

    /// Returns a reference to the underlying object resolver.
    #[must_use]
    pub const fn objects(&self) -> &R {
        &self.objects
    }
}

impl<R: fmt::Debug, F> fmt::Debug for WithStreams<R, F> {
    /// Omits the stream-decoding closure `F`, which does not implement `Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WithStreams")
            .field("objects", &self.objects)
            .finish_non_exhaustive()
    }
}

impl<'o, R: Resolve<'o>, F> Resolve<'o> for WithStreams<R, F> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        self.objects.resolve(id)
    }
}

impl<'o, R: Resolve<'o>, F> Resolve<'o> for &WithStreams<R, F> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        self.objects.resolve(id)
    }
}

impl<R, F: Fn(ObjectId, usize) -> Result<Vec<u8>, Unreadable>> Streams for WithStreams<R, F> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        let bytes = (self.streams)(id, limit)?;
        if bytes.len() > limit {
            return Err(Unreadable::new(
                id,
                Why::Limit,
                format!(
                    "decoded stream {id} R length ({}) exceeds limit ({limit})",
                    bytes.len()
                ),
            ));
        }
        Ok(Cow::Owned(bytes))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::object::Stream;
    use crate::{ResolveFn, resolve_fn};

    struct Map {
        objects: BTreeMap<ObjectId, Object>,
        asked: AtomicUsize,
    }

    impl Streams for Map {
        fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            let stream = self.objects.get(&id).and_then(Object::as_stream);
            let Some(data) = stream.and_then(|s| s.data.bytes()) else {
                return Err(Unreadable::new(id, Why::Damaged, "no stream"));
            };
            if data.len() > limit {
                Err(Unreadable::new(id, Why::Limit, "past the limit"))
            } else {
                Ok(Cow::Borrowed(data))
            }
        }
    }

    fn map() -> Map {
        let stream = Stream::new(crate::dict! {}, b"abc".to_vec());
        let objects = BTreeMap::from([
            (ObjectId::new(1, 0), Object::from(stream)),
            (ObjectId::new(2, 0), Object::from(7)),
        ]);
        Map {
            objects,
            asked: AtomicUsize::new(0),
        }
    }

    fn by_resolve<'o>(r: impl Resolve<'o>, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        r.resolve(id)
    }

    fn gives<S: Streams + ?Sized>(streams: &S) -> Vec<Result<Vec<u8>, Why>> {
        let asked = [(1, 3), (1, 2), (2, 10), (3, 10)];
        asked
            .into_iter()
            .map(|(n, limit)| {
                streams
                    .decoded(ObjectId::new(n, 0), limit)
                    .map(Cow::into_owned)
                    .map_err(|u| u.why)
            })
            .collect()
    }

    fn expected() -> Vec<Result<Vec<u8>, Why>> {
        vec![
            Ok(b"abc".to_vec()),
            Err(Why::Limit),
            Err(Why::Damaged),
            Err(Why::Damaged),
        ]
    }

    /// A filter chain that doesn't parse is the error it holds, its words and its
    /// `source()`, so [`chain`](crate::chain) writes it as that error.
    #[test]
    fn a_filter_chain_error_is_the_error_it_holds() {
        use std::error::Error as _;

        let unreadable = Unreadable::new(ObjectId::new(5, 0), Why::Locked, "5 0 R is locked");
        let resolve = FilterChainError::<Unreadable>::Resolve(unreadable.clone());
        assert_eq!(resolve.to_string(), unreadable.to_string());
        assert!(resolve.source().is_none());
        assert_eq!(crate::chain(&resolve).to_string(), "5 0 R is locked");
        let unfiltered = FilterChainError::<Unreadable>::Unfiltered(Unfiltered::Reference);
        assert_eq!(unfiltered.to_string(), Unfiltered::Reference.to_string());
    }

    #[test]
    fn references_and_smart_pointers_forward_streams() {
        let map = map();
        assert_eq!(gives(&map), expected());
        assert_eq!(gives(&&map), expected());
        let dynamic: &dyn Streams = &map;
        assert_eq!(gives(dynamic), expected());
        assert_eq!(gives(&dynamic), expected());
        assert_eq!(map.asked.load(Ordering::Relaxed), 16);

        let by_ref = &map;
        let lent = Streams::decoded(&by_ref, ObjectId::new(1, 0), 3).unwrap();
        assert!(matches!(lent, Cow::Borrowed(b"abc")));

        let boxed: Box<dyn Streams> = Box::new(self::map());
        assert_eq!(gives(&boxed), expected());

        let shared: Arc<dyn Streams + Send + Sync> = Arc::new(self::map());
        assert_eq!(gives(&shared), expected());
    }

    #[test]
    fn with_streams_resolves_formats_debug_and_enforces_limit() {
        let map = map();
        let asked = Cell::new(Vec::new());
        let with = WithStreams::new(&map.objects, |id: ObjectId, limit: usize| {
            let mut was = asked.take();
            was.push((id, limit));
            asked.set(was);
            Streams::decoded(&map, id, limit).map(Cow::into_owned)
        });

        let dbg = format!("{with:?}");
        assert!(dbg.starts_with("WithStreams { objects:"));
        assert_eq!(with.objects().len(), 2);

        assert_eq!(
            (with.resolve(ObjectId::new(2, 0)).unwrap()).and_then(Object::as_integer),
            Some(7)
        );
        let with_ref = &with;
        assert_eq!(
            by_resolve(with_ref, ObjectId::new(2, 0))
                .unwrap()
                .and_then(Object::as_integer),
            Some(7)
        );
        assert_eq!(by_resolve(with_ref, ObjectId::new(3, 0)), Ok(None));
        assert_eq!(gives(&with), expected());
        let given = with.decoded(ObjectId::new(1, 0), 3).unwrap();
        assert!(matches!(given, Cow::Owned(ref data) if data == b"abc"));

        // Over-limit closure output is rejected with `Why::Limit`.
        let none = resolve_fn(|_: ObjectId| -> Option<&Object> { None });
        let over = WithStreams::new(none, |_: ObjectId, limit: usize| Ok(vec![0; limit + 1]));
        let copied = over;
        assert_eq!(
            over.decoded(ObjectId::new(1, 0), 4).unwrap_err().why,
            Why::Limit
        );
        assert_eq!(
            copied.decoded(ObjectId::new(1, 0), 0).unwrap_err().why,
            Why::Limit
        );

        // Underlying `resolve` and stream errors propagate unchanged.
        struct Locked;
        impl<'o> Resolve<'o> for Locked {
            fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
                Err(Unreadable::new(id, Why::Locked, "it wants a password"))
            }
        }

        for reason in [Why::Source, Why::Detached] {
            let locked = WithStreams::new(Locked, |id: ObjectId, _: usize| {
                Err::<Vec<u8>, _>(Unreadable::new(id, reason, "no bytes"))
            });
            let why = by_resolve(&locked, ObjectId::new(4, 0)).unwrap_err();
            assert_eq!((why.id, why.why), (ObjectId::new(4, 0), Why::Locked));
            let why = locked.decoded(ObjectId::new(4, 0), 1).unwrap_err();
            assert_eq!((why.why, why.to_string()), (reason, "no bytes".to_string()));
        }
    }

    #[test]
    fn with_streams_const_construction() {
        type Objects = ResolveFn<fn(ObjectId) -> Option<&'static Object>>;
        type Streamed = fn(ObjectId, usize) -> Result<Vec<u8>, Unreadable>;
        fn none(_: ObjectId) -> Option<&'static Object> {
            None
        }
        fn empty(_: ObjectId, _: usize) -> Result<Vec<u8>, Unreadable> {
            Ok(Vec::new())
        }
        const WITH: WithStreams<Objects, Streamed> = WithStreams::new(resolve_fn(none), empty);
        assert_eq!(WITH.resolve(ObjectId::new(1, 0)), Ok(None));
        assert_eq!(WITH.decoded(ObjectId::new(1, 0), 0).unwrap().as_ref(), b"");
    }

    #[test]
    fn decoded_standard_default_forwarding_and_debug_hygiene() {
        // Default `decoded_standard` keeps `Why::Filter` on existing `Streams` impls and returns
        // `tail: None` when `decoded` succeeds.
        let none = resolve_fn(|_: ObjectId| -> Option<&Object> { None });
        let legacy = WithStreams::new(none, |id: ObjectId, _: usize| match id.number {
            1 => Ok(b"plain".to_vec()),
            _ => Err(Unreadable::new(id, Why::Filter, "unsupported /DCTDecode")),
        });
        let plain = legacy.decoded_standard(ObjectId::new(1, 0), 10).unwrap();
        assert_eq!(plain.data.as_ref(), b"plain");
        assert_eq!(plain.tail, None);
        assert_eq!(
            legacy
                .decoded_standard(ObjectId::new(2, 0), 10)
                .unwrap_err()
                .why,
            Why::Filter
        );

        // Custom `decoded_standard` forwards through `&S`, `&dyn Streams`, `Box`, and `Arc`.
        struct CodecSource(Vec<u8>);
        impl Streams for CodecSource {
            fn decoded(&self, id: ObjectId, _: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
                Err(Unreadable::new(id, Why::Filter, "codec stream"))
            }

            fn decoded_standard(
                &self,
                id: ObjectId,
                limit: usize,
            ) -> Result<DecodedStream<'_>, Unreadable> {
                if self.0.len() > limit {
                    return Err(Unreadable::new(id, Why::Limit, "past limit"));
                }
                let step = FilterStep::new(
                    "DCTDecode",
                    Some(crate::dict! {
                        "ColorTransform" => 0,
                        "SecretNote" => Object::text("do-not-print-me"),
                    }),
                );
                let tail = FilterTail::new(step, vec![FilterStep::new("FlateDecode", None)]);
                Ok(DecodedStream::new(Cow::Borrowed(&self.0), Some(tail)))
            }
        }

        let src = CodecSource(b"SECRET_JPEG_PAYLOAD".to_vec());
        let check = |s: &dyn Streams| {
            let got = s.decoded_standard(ObjectId::new(5, 0), 64).unwrap();
            assert_eq!(got.data.as_ref(), b"SECRET_JPEG_PAYLOAD");
            let tail = got.tail.as_ref().unwrap();
            assert_eq!(tail.first.name.as_bytes(), b"DCTDecode");
            assert_eq!(
                tail.first
                    .parms
                    .as_ref()
                    .and_then(|d| d.get("ColorTransform"))
                    .and_then(Object::as_integer),
                Some(0)
            );
            assert_eq!(tail.after.len(), 1);
            assert_eq!(tail.after[0].name.as_bytes(), b"FlateDecode");

            // `Debug` prints stream payloads by byte length (unbounded data never prints) while
            // derived `FilterStep` prints dictionary metadata bounded at 64 bytes per string;
            // callers needing zero-text logging use `Dict::structure()`.
            let dbg = format!("{got:?}");
            assert!(!dbg.contains("SECRET_JPEG_PAYLOAD"), "{dbg}");
            assert!(dbg.contains("19 bytes"), "{dbg}");
            assert!(dbg.contains("status: Intact"), "{dbg}");
            let struct_dbg = format!("{:?}", tail.first.parms.as_ref().unwrap().structure());
            assert!(!struct_dbg.contains("do-not-print-me"), "{struct_dbg}");

            let owned = got.into_owned();
            assert_eq!(owned.data.as_ref(), b"SECRET_JPEG_PAYLOAD");
            assert!(owned.is_intact());
            assert!(!owned.is_partial());
        };

        check(&src);
        let src_ref = &src;
        check(&src_ref);
        let boxed: Box<dyn Streams> = Box::new(CodecSource(b"SECRET_JPEG_PAYLOAD".to_vec()));
        check(&boxed);
        let shared: Arc<dyn Streams + Send + Sync> =
            Arc::new(CodecSource(b"SECRET_JPEG_PAYLOAD".to_vec()));
        check(&shared);

        let partial = DecodedStream::partial(Cow::Borrowed(b"cut"), None);
        assert!(partial.is_partial());
        assert!(!partial.is_intact());
        assert_eq!(partial.status, StreamStatus::Partial);
        let owned_partial = partial.into_owned();
        assert!(owned_partial.is_partial());
        let flipped = owned_partial.with_status(StreamStatus::Intact);
        assert!(flipped.is_intact());
    }

    /// A `/Filter` is followed through a chain of as many references as
    /// [`HOPS`], as ISO 32000-2 reads a value (7.3.10); a chain of one more is
    /// the reader's cap, said, and a loop of them is no filter.
    #[test]
    fn a_filter_is_followed_through_a_chain_of_hops_references() {
        let filters = |references: u32, looped: bool| {
            let mut objects = BTreeMap::new();
            for n in 1..references {
                objects.insert(ObjectId::new(n, 0), Object::reference(n + 1));
            }
            let last = match looped {
                true => Object::reference(1),
                false => Object::name("FlateDecode"),
            };
            objects.insert(ObjectId::new(references, 0), last);
            let dict = crate::dict! { "Filter" => Object::reference(1) };
            let resolve = |id: ObjectId| Ok::<_, ()>(objects.get(&id));
            parse_filter_chain_with(&dict, Some(&resolve), Rules::Iso)
                .map(|(chain, _)| chain.standard.len())
        };
        let most = u32::try_from(HOPS).unwrap();
        assert_eq!(filters(most, false), Ok(1));
        let past = Unfiltered::Chain {
            id: ObjectId::new(most + 1, 0),
        };
        assert_eq!(
            past.to_string(),
            format!(
                "{} 0 R, on the way to its /Filter or /DecodeParms, is past a chain of {HOPS} references",
                most + 1
            ),
        );
        assert_eq!(filters(most + 1, false), Err(past.into()));
        assert_eq!(filters(3, true), Ok(0));
        // A parameter past them is said alone, not as the filter's.
        let mut objects = BTreeMap::new();
        for n in 1..=most + 1 {
            objects.insert(ObjectId::new(n, 0), Object::reference(n + 1));
        }
        let dict = crate::dict! {
            "Filter" => Object::name("FlateDecode"),
            "DecodeParms" => crate::dict! { "Predictor" => Object::reference(1) },
        };
        let resolve = |id: ObjectId| Ok::<_, ()>(objects.get(&id));
        let why = parse_filter_chain_with(&dict, Some(&resolve), Rules::Iso).unwrap_err();
        assert!(
            matches!(why, FilterChainError::Unfiltered(Unfiltered::Chain { .. })),
            "{why:?}"
        );
        // The resolver's own failure is its own.
        let failing = |_: ObjectId| Err::<Option<&Object>, _>("gone");
        let dict = crate::dict! { "Filter" => Object::reference(1) };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let why = parse_filter_chain_with(&dict, Some(&failing), rules).unwrap_err();
            assert_eq!(why, FilterChainError::Resolve("gone"), "{rules:?}");
        }
    }

    /// Under PDFium's rules, the filters are read as `GetDecoderArray` reads
    /// them: `/Filter` and an element of its array through one reference, a
    /// value that names another none, so that `/Filter` is no filter; a lone
    /// filter's `/DecodeParms` through two, an array's and each element of it
    /// through one; a parameter as `GetIntegerFor` reads it, one that doesn't
    /// come to a number `0`. ISO's rules follow each through its chain.
    #[test]
    fn under_pdfiums_rules_the_filters_are_followed_as_pdfium_follows_them() {
        // Objects 10 on: a chain of `references` from object 10, its last
        // `end`.
        let chain = |references: u32, end: Object| {
            let mut objects = BTreeMap::new();
            for n in 0..references - 1 {
                objects.insert(ObjectId::new(10 + n, 0), Object::reference(11 + n));
            }
            objects.insert(ObjectId::new(9 + references, 0), end);
            objects
        };
        let parse = |dict: &Dict, objects: &BTreeMap<ObjectId, Object>, rules| {
            let resolve = |id: ObjectId| Ok::<_, ()>(objects.get(&id));
            parse_filter_chain_with(dict, Some(&resolve), rules).map(|(chain, _)| chain.standard)
        };
        let flate = |predictor| StandardFilter::Flate { predictor };
        let png = FilterPredictor::Png(PredictorLayout {
            colors: 1,
            bits_per_component: 8,
            columns: 4,
        });
        let parms = || crate::dict! { "Predictor" => 12, "Columns" => 4 };
        let at = Object::reference(10);
        for references in 1..=3 {
            // `/Filter`, and an element of its array.
            let objects = chain(references, Object::name("FlateDecode"));
            for dict in [
                crate::dict! { "Filter" => at.clone() },
                crate::dict! { "Filter" => vec![at.clone()] },
            ] {
                let iso = parse(&dict, &objects, Rules::Iso);
                assert_eq!(iso, Ok(vec![flate(FilterPredictor::None)]), "{references}");
                let pdfium = parse(&dict, &objects, Rules::Pdfium);
                let element = dict.get(b"Filter").is_some_and(|f| f.as_array().is_some());
                let expected = match (references, element) {
                    (1, _) => Ok(vec![flate(FilterPredictor::None)]),
                    // No filter: the data as written.
                    (_, false) => Ok(vec![]),
                    // An array of what isn't names, as one direct.
                    (_, true) => Err(Unfiltered::Names.into()),
                };
                assert_eq!(pdfium, expected, "{references}, {dict:?}");
            }
            // `/DecodeParms` beside a lone filter, and beside an array of one,
            // and an element of its array.
            let objects = chain(references, Object::from(parms()));
            for (dict, followed) in [
                (
                    crate::dict! { "Filter" => Object::name("FlateDecode"), "DecodeParms" => at.clone() },
                    2,
                ),
                (
                    crate::dict! { "Filter" => vec![Object::name("FlateDecode")], "DecodeParms" => at.clone() },
                    1,
                ),
                (
                    crate::dict! { "Filter" => vec![Object::name("FlateDecode")], "DecodeParms" => vec![at.clone()] },
                    1,
                ),
            ] {
                let iso = parse(&dict, &objects, Rules::Iso);
                assert_eq!(iso, Ok(vec![flate(png)]), "{references}, {dict:?}");
                let pdfium = parse(&dict, &objects, Rules::Pdfium);
                let expected = match references <= followed {
                    true => flate(png),
                    false => flate(FilterPredictor::None),
                };
                assert_eq!(pdfium, Ok(vec![expected]), "{references}, {dict:?}");
            }
        }
        // A parameter through a reference is read; through two, `0`, which no
        // predictor takes; a real as PDFium's integer reads it.
        let given = |columns: Object| {
            let mut parms = parms();
            parms.set("Columns", columns);
            crate::dict! { "Filter" => Object::name("FlateDecode"), "DecodeParms" => parms }
        };
        let parameters = |why| {
            Err(FilterChainError::Unfiltered(Unfiltered::Parameters {
                filter: b"FlateDecode".to_vec(),
                why: Box::new(why),
            }))
        };
        let objects = chain(2, Object::from(4));
        let one = parse(&given(Object::reference(11)), &objects, Rules::Pdfium);
        assert_eq!(one, Ok(vec![flate(png)]));
        let two = parse(&given(at.clone()), &objects, Rules::Pdfium);
        assert_eq!(two, parameters(Unfiltered::Zero));
        assert_eq!(
            parse(&given(at.clone()), &objects, Rules::Iso),
            Ok(vec![flate(png)])
        );
        let real = parse(&given(Object::from(4.5)), &objects, Rules::Pdfium);
        assert_eq!(real, Ok(vec![flate(png)]));
        let iso = parse(&given(Object::from(4.5)), &objects, Rules::Iso);
        assert_eq!(iso, parameters(Unfiltered::Integer { key: "Columns" }));
    }

    #[cfg(feature = "filters")]
    #[test]
    fn filters_feature_translates_vocabulary_and_rules_canonically() {
        let layout = PredictorLayout {
            colors: 3,
            bits_per_component: 8,
            columns: 128,
        };
        let f_layout = pdf_filters::Layout::from(layout);
        assert_eq!(PredictorLayout::from(f_layout), layout);

        for pred in [
            FilterPredictor::None,
            FilterPredictor::Tiff(layout),
            FilterPredictor::Png(layout),
        ] {
            let fp = pdf_filters::Predictor::from(pred);
            assert_eq!(FilterPredictor::from(fp), pred);
        }

        let steps = [
            StandardFilter::AsciiHex,
            StandardFilter::Ascii85,
            StandardFilter::RunLength,
            StandardFilter::Flate {
                predictor: FilterPredictor::Png(layout),
            },
            StandardFilter::Lzw {
                early_change: false,
                predictor: FilterPredictor::Tiff(layout),
            },
        ];
        for step in steps {
            let ff = pdf_filters::Filter::from(step);
            assert_eq!(StandardFilter::from(ff), step);
        }

        let chain = ParsedFilterChain {
            standard: steps.to_vec(),
            tail: None,
        };
        assert_eq!(chain.to_filters().len(), steps.len());

        assert_eq!(filter_reading(Rules::Iso), pdf_filters::Reading::Qpdf);
        assert_eq!(filter_reading(Rules::Pdfium), pdf_filters::Reading::Pdfium);
    }
}
