//! Owned PDF syntax objects, byte-span tracking, parser, serializer, text codecs, and resolver
//! traits (ISO 32000-2 §7.3).
//!
//! `pdf-objects` represents PDF values in memory while preserving source byte spans and exact
//! dictionary structure for diagnostics and copy-on-write serialization. It contains no file I/O,
//! stream decompression, or cipher implementations, exposing traits ([`Resolve`], [`Streams`],
//! [`fault::Sink`]) so higher-level crates can share one object model.
//!
//! # Quickstart
//!
//! ```
//! use pdf_objects::text::{self, Encoding, Quirk};
//! use pdf_objects::{Object, Span, Version, dict};
//!
//! // Dictionaries preserve entry order and duplicate keys; `get` returns the last one.
//! let page = dict! {
//!     "Type" => Object::name("Page"),
//!     "Rotate" => 90,
//!     "Rotate" => 180,
//! };
//! assert_eq!(page.get("Rotate").and_then(Object::as_integer), Some(180));
//! let shadowed: Vec<_> = page.duplicates().map(|e| e.value().as_integer()).collect();
//! assert_eq!(shadowed, [Some(90)]);
//!
//! // Attach or inspect byte spans.
//! let span = Span::new(None, 40, 43);
//! let rotate = Object::from(180).with_span(span);
//! assert_eq!(rotate.at().map(|s| (s.stream(), s.start(), s.end())), Some((None, 40, 43)));
//!
//! // Decode and encode ISO 32000-2 text strings (UTF-16BE BOM with a trailing odd byte).
//! let title = text::decode(b"\xFE\xFF\x00H\x00i\x00");
//! assert_eq!((title.text.as_str(), title.encoding), ("Hi", Encoding::Utf16Be));
//! assert_eq!(title.quirks, [Quirk::OddByte]);
//! assert_eq!(text::decode(&text::encode("Hi é")).text, "Hi é");
//!
//! // Parse and compare PDF header versions.
//! assert_eq!(Version::parse(b" 2.0\n"), Some(Version::new(2, 0)));
//! assert!(Version::new(1, 7) < Version::new(2, 0));
//! ```
//!
//! # Modules & Core Types
//!
//! - **Values and spans ([`Object`], [`Value`], [`Dict`], [`Name`], [`Str`], [`Stream`], [`Span`]):**
//!   Compact 64-byte [`Object`]s with inline small-buffer strings/names ([`SmallBytes`]). Mutating
//!   an [`Object`] via [`Object::value_mut`] or `as_*_mut` clears the span on the edited node and
//!   its ancestors, while [`Object::decrypt`] allows narrow in-place decryption of encrypted
//!   strings without invalidating spans. [`Structure`] provides a structure-only `Debug` view.
//! - **Text string codecs ([`text`], [`text::pdfium`]):** [`text`] implements bidirectional
//!   ISO 32000-2 §7.9.2.2 text string decoding and encoding (`PDFDocEncoding`, `UTF-16BE`, and
//!   `UTF-8` with BOM, including language escape sequences). [`text::pdfium`] reproduces PDFium's
//!   text decoding rules as of chromium/8152.
//! - **Parser and serializer ([`parse`], [`serialize`]):** Stack-safe iterative [`parse::Parser`]
//!   supporting direct values, indirect objects, streams, and positional windows under its own
//!   caps on one object ([`parse::Limits`], apart from a caller's [`Bounds`]) and lexical [`Rules`];
//!   deterministic [`serialize`] functions with on-the-fly [`serialize::Renumber`] and
//!   [`serialize::Encrypt`] hooks.
//! - **Resolver, dual-mode access, bounds, and diagnostic traits ([`Resolve`], [`Streams`],
//!   [`access`], [`limits`], [`fault`]):** Borrowed indirect object lookup ([`Resolve`],
//!   [`ResolveFn`]) and why an object doesn't read ([`Why`], sorted by [`Unreadable::triage`]
//!   and [`Unreadable::goes_without`]), ISO vs. PDFium readers of a dictionary's entries and of
//!   values through references ([`access`]), bounded
//!   decoded stream access ([`Streams`], [`DecodedStream`], [`StreamStatus`], [`WithStreams`]), the
//!   caller's bounds on hostile input and the budget each call spends of them ([`Bounds`],
//!   [`Budget`]) beside the family-wide constants ([`limits::HOPS`], [`limits::WORK_BYTES`]),
//!   zero-cost-when-disabled fault sinks ([`fault::Sink`], [`fault::Place`],
//!   [`fault::quote`]), and an error written with each of its sources ([`chain`]).
//! - **Object stores ([`store`]):** where a writer puts the objects it makes and changes, value
//!   by value ([`store::ObjectStore`]: read an object, put a whole object back, reserve a
//!   number), with no I/O, no reading rules and no budget, so copy-on-write, transactional, and
//!   undo-history object stores implement it alike; read as a resolver through
//!   [`store::Stored`], and over any resolver, its puts never written into it, as
//!   [`store::Overlay`].

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;
#[cfg(target_has_atomic = "ptr")]
use std::sync::Arc;

pub mod access;
pub mod fault;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(test)]
mod hygiene;
mod kinds;
pub mod limits;
pub mod object;
pub mod parse;
pub mod serialize;
pub mod store;
pub mod streams;
pub mod text;
pub mod version;

pub use limits::{Bounds, Budget, BudgetExhausted};
pub use object::{
    Data, Decrypt, Dict, Entry, Form, Name, Object, ObjectId, SmallBytes, Span, Str, Stream,
    Structure, Value,
};
/// Re-export of `pdf-filters` for backend-neutral filter vocabulary translation (`filters` feature).
#[cfg(feature = "filters")]
pub use pdf_filters;
/// Re-export of `pdf-tokenizer` for lexical tokenizing and [`Rules`].
pub use pdf_tokenizer;
pub use pdf_tokenizer::Rules;
pub use streams::{DecodedStream, FilterStep, FilterTail, StreamStatus, Streams, WithStreams};
pub use version::Version;

/// Resolves indirect [`ObjectId`] references to borrowed [`Object`]s.
///
/// An absent object is `Ok(None)`, which PDF treats as `null` (ISO 32000-2 §7.3.10), and one the
/// source holds but can't read is `Err(Unreadable)`, saying why, which [`Unreadable::triage`]
/// sorts for a read: one method, so no reader can take an object that doesn't read for one that
/// isn't there by asking another way. A read that means to take it so says so where it's meant,
/// and why: `.resolve(id).ok().flatten()`, or one of [`access`]' accessors, which read as PDFium's
/// do. The `'o` lifetime belongs to the trait rather than `&self`, allowing borrowed maps
/// (`&'o BTreeMap`, `&'o HashMap`), reader references, smart pointers, and [`resolve_fn`]
/// closures to implement `Resolve<'o>`.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_objects::{Object, ObjectId, Resolve, Unreadable, resolve_fn};
///
/// // Borrowed map directly implements `Resolve`.
/// let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(7))]);
/// let seven = (&objects).resolve(ObjectId::new(1, 0));
/// assert_eq!(seven.unwrap().and_then(Object::as_integer), Some(7));
/// assert_eq!((&objects).resolve(ObjectId::new(2, 0)), Ok(None));
///
/// // Wrap a closure with `resolve_fn`.
/// let custom = resolve_fn(|id: ObjectId| objects.get(&id));
/// let seven = custom.resolve(ObjectId::new(1, 0));
/// assert_eq!(seven.unwrap().and_then(Object::as_integer), Some(7));
///
/// // Implement `Resolve` on a custom container reference.
/// struct Store(BTreeMap<ObjectId, Object>);
/// impl<'o> Resolve<'o> for &'o Store {
///     fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
///         Ok(self.0.get(&id))
///     }
/// }
/// let store = Store(objects);
/// let seven = (&store).resolve(ObjectId::new(1, 0));
/// assert_eq!(seven.unwrap().and_then(Object::as_integer), Some(7));
/// ```
pub trait Resolve<'o> {
    /// Looks up `id`, returning `Ok(None)` if absent or `Err(Unreadable)` if present in the
    /// source but unreadable.
    ///
    /// # Errors
    ///
    /// Returns [`Unreadable`] when `id` exists but cannot be read—including [`Why::Filter`] when
    /// `id` resides in an object stream whose `/Filter` or `/DecodeParms` is unsupported or
    /// malformed (never [`Why::Detached`], which applies only to [`Streams::decoded`] and
    /// [`Streams::decoded_standard`]).
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable>;
}

/// Adapts a `Fn(ObjectId) -> Option<&'o Object>` closure or function pointer to [`Resolve`].
///
/// Using an explicit wrapper rather than a blanket `Fn` implementation keeps [`Resolve`] coherent
/// for smart pointers (`Box`, `Arc`), map references (`&BTreeMap`, `&HashMap`), and adapter types
/// (`&WithStreams`). Construct with [`resolve_fn`] or `ResolveFn(f)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ResolveFn<F: ?Sized>(pub F);

/// Wraps a `Fn(ObjectId) -> Option<&'o Object>` closure or function in [`ResolveFn`].
#[must_use]
pub const fn resolve_fn<F>(f: F) -> ResolveFn<F> {
    ResolveFn(f)
}

/// A closure gives an object or none, so it never says why one doesn't read.
impl<'o, F: Fn(ObjectId) -> Option<&'o Object> + ?Sized> Resolve<'o> for ResolveFn<F> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        Ok((self.0)(id))
    }
}

impl<'o, F: Fn(ObjectId) -> Option<&'o Object> + ?Sized> Resolve<'o> for &ResolveFn<F> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        Ok((self.0)(id))
    }
}

impl<'o> Resolve<'o> for &(dyn Resolve<'o> + '_) {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (**self).resolve(id)
    }
}

impl<'o> Resolve<'o> for &(dyn Resolve<'o> + Send + '_) {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (**self).resolve(id)
    }
}

impl<'o> Resolve<'o> for &(dyn Resolve<'o> + Send + Sync + '_) {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (**self).resolve(id)
    }
}

impl<'o, R: Resolve<'o> + ?Sized> Resolve<'o> for Box<R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (**self).resolve(id)
    }
}

impl<'o, R: Resolve<'o> + ?Sized> Resolve<'o> for &Box<R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (***self).resolve(id)
    }
}

#[cfg(target_has_atomic = "ptr")]
impl<'o, R: Resolve<'o> + ?Sized> Resolve<'o> for Arc<R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (**self).resolve(id)
    }
}

#[cfg(target_has_atomic = "ptr")]
impl<'o, R: Resolve<'o> + ?Sized> Resolve<'o> for &Arc<R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        (***self).resolve(id)
    }
}

/// A map holds an object or doesn't, so it never says why one doesn't read.
impl<'o> Resolve<'o> for &'o BTreeMap<ObjectId, Object> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        Ok(self.get(&id))
    }
}

impl<'o, S: BuildHasher> Resolve<'o> for &'o HashMap<ObjectId, Object, S> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        Ok(self.get(&id))
    }
}

/// Error returned when an indirect object or stream exists in the source but cannot be read
/// ([`Resolve::resolve`], [`Streams::decoded`]).
///
/// Beside which object doesn't read and why, a stream's failure says what its decode wrote
/// before it failed ([`Unreadable::spent`]), for the caller to charge as the decode's work
/// ([`Budget::charge_failed`]). That's an account of one call, not what the failure is, so
/// equality, the hash and `Debug` leave it out, written by hand for that alone: two failures
/// of the same object, for the same reason, in the same words, are the same failure.
#[derive(Clone, thiserror::Error)]
#[non_exhaustive]
#[error("{message}")]
pub struct Unreadable {
    /// Identifier of the unreadable object or stream.
    pub id: ObjectId,
    /// High-level failure category.
    pub why: Why,
    /// Diagnostic message from the reader.
    pub message: Box<str>,
    /// What the decode wrote before it failed ([`Unreadable::spent`]).
    spent: usize,
}

impl PartialEq for Unreadable {
    fn eq(&self, other: &Unreadable) -> bool {
        (self.id, self.why, &self.message) == (other.id, other.why, &other.message)
    }
}

impl Eq for Unreadable {}

impl core::hash::Hash for Unreadable {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        (self.id, self.why, &self.message).hash(state);
    }
}

impl core::fmt::Debug for Unreadable {
    /// The object, why and the reader's words, as the failure is compared; not what its decode
    /// spent ([`Unreadable::spent`]).
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Unreadable")
            .field("id", &self.id)
            .field("why", &self.why)
            .field("message", &self.message)
            .finish()
    }
}

impl Unreadable {
    /// Creates an [`Unreadable`] error for `id` with category `why` and diagnostic `message`,
    /// which spent nothing ([`Unreadable::spent`]).
    #[must_use]
    pub fn new(id: ObjectId, why: Why, message: impl Into<Box<str>>) -> Unreadable {
        Unreadable {
            id,
            why,
            message: message.into(),
            spent: 0,
        }
    }

    /// This failure, saying its decode wrote `spent` bytes before it failed: each filter's
    /// output of the stream's chain, those before the last among it, as pdf-filters'
    /// `decode_into_counted` counts them. A [`Streams`] that decodes sets it on the failure it
    /// gives, so its caller can charge the work ([`Budget::charge_failed`]).
    ///
    /// ```
    /// use std::hash::{BuildHasher, RandomState};
    ///
    /// use pdf_objects::{ObjectId, Unreadable, Why};
    ///
    /// let failed = Unreadable::new(ObjectId::new(4, 0), Why::Damaged, "4 0 R doesn't decode");
    /// let spent = failed.clone().with_spent(1 << 20);
    /// assert_eq!((failed.spent(), spent.spent()), (0, 1 << 20));
    /// // The same failure, what it spent apart.
    /// assert_eq!(failed, spent);
    /// let hashes = RandomState::new();
    /// assert_eq!(hashes.hash_one(&failed), hashes.hash_one(&spent));
    /// assert_eq!(format!("{failed:?}"), format!("{spent:?}"));
    /// ```
    #[must_use]
    pub fn with_spent(self, spent: usize) -> Unreadable {
        Unreadable { spent, ..self }
    }

    /// How many bytes the decode that failed wrote before it failed, through every filter of
    /// its chain ([`Unreadable::with_spent`]): 0 where nothing was decoded, or the failure
    /// isn't a decode's.
    #[must_use]
    pub const fn spent(&self) -> usize {
        self.spent
    }

    /// Classifies this failure into the canonical three-way reader action ([`Triage`]).
    ///
    /// - [`Why::Damaged`] → [`Triage::Damaged`] (treat target as absent and emit a fault);
    /// - [`Why::Limit`] → [`Triage::Limit`] (map to the caller's byte-limit / too-large error);
    /// - [`Why::Bounds`], [`Why::Capped`], [`Why::Locked`], [`Why::Source`], [`Why::Filter`],
    ///   [`Why::Detached`], and any future [`Why`] variant → [`Triage::Propagate`].
    #[must_use]
    pub fn triage(self) -> Triage {
        match self.why {
            Why::Damaged => Triage::Damaged(self),
            Why::Limit => Triage::Limit(self),
            Why::Bounds | Why::Capped | Why::Locked | Why::Source | Why::Filter | Why::Detached => {
                Triage::Propagate(self)
            }
        }
    }

    /// Whether a reader that uses a stream's data goes without it where it doesn't read, telling
    /// a fault, as PDFium draws a page without it (or a font with a substitute): where the file
    /// is what broke it, damaged ([`Why::Damaged`]) or through a filter the reader doesn't take
    /// ([`Why::Filter`]). Every other reason is the reader's own, or the caller's, and is never
    /// read as no data.
    ///
    /// This is the use rule for stream data (an image, a soft mask, a font program, a color
    /// lookup), apart from the read triage ([`Unreadable::triage`]), which takes only
    /// [`Why::Damaged`] for absent. A site may also go without one item past what it may decode
    /// ([`Why::Limit`]), as the reading's [`Bounds`] refuse such an item alone, and the rest of
    /// a page still draws; and where the call's [`Budget`] runs out, which no [`Why`] says, each
    /// site keeps its own outcome.
    #[must_use]
    pub const fn goes_without(&self) -> bool {
        matches!(self.why, Why::Damaged | Why::Filter)
    }
}

/// An error and each of its sources ([`core::error::Error::source`]), each after the one it
/// caused, joined by `": "`, written as one line ([`chain`]).
///
/// An error that keeps its cause as its `source()` doesn't repeat the cause's words in its own
/// `Display`, so text made of an error is made through this, to keep every cause's words: as
/// anyhow's alternate `{:#}` writes an error.
///
/// ```
/// use pdf_objects::{ObjectId, Unreadable, Why, chain};
///
/// #[derive(Debug, thiserror::Error)]
/// #[error("the catalog doesn't read")]
/// struct Catalog(#[source] Unreadable);
///
/// let cause = Unreadable::new(ObjectId::new(1, 0), Why::Locked, "1 0 R takes a password");
/// let error = Catalog(cause);
/// assert_eq!(error.to_string(), "the catalog doesn't read");
/// assert_eq!(
///     chain(&error).to_string(),
///     "the catalog doesn't read: 1 0 R takes a password"
/// );
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Chain<'a>(&'a (dyn core::error::Error + 'a));

/// Writes `error` and each of its sources, joined by `": "` ([`Chain`]).
#[must_use]
pub fn chain<'a>(error: &'a (dyn core::error::Error + 'a)) -> Chain<'a> {
    Chain(error)
}

impl core::fmt::Display for Chain<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0)?;
        let mut source = self.0.source();
        while let Some(cause) = source {
            write!(f, ": {cause}")?;
            source = cause.source();
        }
        Ok(())
    }
}

/// Canonical three-way classification of an [`Unreadable`] failure ([`Unreadable::triage`]).
///
/// Exhaustive on purpose: collapses `#[non_exhaustive]` [`Why`] into the three standard reader
/// actions so domain crates can match exhaustively without wildcard arms that could silently
/// swallow future [`Why`] variants.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Triage {
    /// Recoverable file-level syntax, offset, or container corruption ([`Why::Damaged`]): treat
    /// the object or stream as absent and report a domain fault when the sink wants faults.
    Damaged(Unreadable),
    /// Caller-supplied byte limit exceeded ([`Why::Limit`]): map to the crate's limit / too-large
    /// error.
    Limit(Unreadable),
    /// Non-recoverable failure ([`Why::Bounds`], [`Why::Capped`], [`Why::Locked`],
    /// [`Why::Source`], [`Why::Filter`], [`Why::Detached`], or any future [`Why`] variant):
    /// propagate as an error rather than pretending the target is absent. A reading's bounds
    /// ([`Why::Bounds`]) propagate as a constant does ([`Why::Capped`]): what's past either isn't
    /// known, so isn't read as none.
    Propagate(Unreadable),
}

impl Triage {
    /// Unwraps the inner [`Unreadable`] error.
    #[must_use]
    pub fn into_inner(self) -> Unreadable {
        match self {
            Triage::Damaged(u) | Triage::Limit(u) | Triage::Propagate(u) => u,
        }
    }
}

/// Failure category for [`Unreadable`], letting callers branch on failure reasons without
/// coupling to a specific reader's error type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Why {
    /// Syntax, offset, or container corruption prevented reading the object or stream.
    Damaged,
    /// Decoded stream output exceeded the caller's `limit` in [`Streams::decoded`] or
    /// [`Streams::decoded_standard`].
    Limit,
    /// Reading reached a constant cap, which nothing a caller sets moves: the parser's nesting
    /// and values in one object ([`parse::ErrorKind::Nested`], [`parse::ErrorKind::Values`]), a
    /// filter chain longer than [`streams::FILTERS`], a chain of references through
    /// [`limits::HOPS`], or the cap on a stream's data of a reader with no [`Bounds`] to be
    /// opened again with, such as a document held in memory. Not the reading's [`Bounds`],
    /// which are [`Why::Bounds`].
    Capped,
    /// Reading ran past the reading's own [`Bounds`]: a stream whose data decodes past its
    /// [`Bounds::stream_bytes`] where that's less than the caller's `limit`, or an object in an
    /// object stream whose data those bounds cut off before it (its `stream_bytes`, or its
    /// [`Bounds::memory`] for the streams it decodes in all). A reading opened again with larger
    /// bounds reads it; a larger call [`Budget`] doesn't, which is
    /// [`BudgetExhausted`] and no [`Why`].
    Bounds,
    /// A required password was not supplied or decryption failed.
    Locked,
    /// Underlying byte-source I/O failed; retrying may succeed.
    Source,
    /// Unsupported filter or malformed `/Filter` / `/DecodeParms`. Returned by
    /// [`Streams::decoded`], [`Streams::decoded_standard`], and [`Resolve::resolve`] (when
    /// an indirect object resides inside an object stream whose filters cannot be decoded).
    Filter,
    /// Stream bytes are detached from any backing byte source. Returned only by
    /// [`Streams::decoded`] and [`Streams::decoded_standard`].
    Detached,
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::hash::{Hash, Hasher};

    use super::*;

    fn resolves<'o, R: Resolve<'o> + ?Sized>(resolve: &R) -> (Option<i64>, bool) {
        let one = resolve.resolve(ObjectId::new(1, 0)).unwrap();
        let two = resolve.resolve(ObjectId::new(2, 0)).unwrap();
        (one.and_then(Object::as_integer), two.is_none())
    }

    fn by_value<'o>(resolve: impl Resolve<'o>) -> (Option<i64>, bool) {
        resolves(&resolve)
    }

    fn nothing(_: ObjectId) -> Option<&'static Object> {
        None
    }

    #[test]
    fn resolve_fn_maps_smart_pointers_and_trait_objects() {
        let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(7))]);

        // Direct `&BTreeMap` resolution (by reference and by value).
        assert_eq!(resolves(&(&objects)), (Some(7), true));
        assert_eq!(by_value(&objects), (Some(7), true));

        // `resolve_fn` over a closure and function pointer.
        let closure = resolve_fn(|id: ObjectId| objects.get(&id));
        assert_eq!(resolves(&closure), (Some(7), true));
        let closure_ref = &closure;
        assert_eq!(by_value(closure_ref), (Some(7), true));
        assert_eq!(by_value(closure), (Some(7), true));

        const EMPTY: ResolveFn<fn(ObjectId) -> Option<&'static Object>> = resolve_fn(nothing);
        assert_eq!(by_value(EMPTY), (None, true));

        // Boxed and Arc'd resolvers, plus Send + Sync dyn trait objects.
        let boxed: Box<dyn Resolve<'_> + Send + Sync + '_> = Box::new(&objects);
        assert_eq!(resolves(&boxed), (Some(7), true));
        assert_eq!(by_value(&boxed), (Some(7), true));
        assert_eq!(by_value(&*boxed), (Some(7), true));

        let shared: Arc<dyn Resolve<'_> + Send + Sync + '_> = Arc::new(&objects);
        assert_eq!(resolves(&shared), (Some(7), true));
        assert_eq!(by_value(&shared), (Some(7), true));
        assert_eq!(by_value(Arc::clone(&shared)), (Some(7), true));

        let dyn_ref: &(dyn Resolve<'_> + '_) = &&objects;
        assert_eq!(by_value(dyn_ref), (Some(7), true));
        let dyn_send: &(dyn Resolve<'_> + Send + '_) = &&objects;
        assert_eq!(by_value(dyn_send), (Some(7), true));
    }

    #[test]
    fn resolve_hashmap() {
        let objects = HashMap::from([(ObjectId::new(1, 0), Object::from(7))]);
        assert_eq!(by_value(&objects), (Some(7), true));
        assert_eq!((&objects).resolve(ObjectId::new(2, 0)), Ok(None));
    }

    #[test]
    fn unreadable_preserves_reason_and_hashes() {
        struct Locked;
        impl<'o> Resolve<'o> for Locked {
            fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
                Err(Unreadable::new(id, Why::Locked, "password required"))
            }
        }

        let err = Locked.resolve(ObjectId::new(3, 1)).unwrap_err();
        assert_eq!((err.id, err.why), (ObjectId::new(3, 1), Why::Locked));
        assert_eq!(&*err.message, "password required");
        assert_eq!(err.to_string(), "password required");
        assert!(core::error::Error::source(&err).is_none());

        let boxed: Box<dyn Resolve<'_>> = Box::new(Locked);
        assert_eq!(boxed.resolve(ObjectId::new(3, 1)).unwrap_err(), err);

        let mut h1 = std::collections::hash_map::DefaultHasher::new();
        let mut h2 = std::collections::hash_map::DefaultHasher::new();
        err.hash(&mut h1);
        err.clone().hash(&mut h2);
        assert_eq!(h1.finish(), h2.finish());

        // Canonical `Triage` classifies every `Why` variant.
        let id = ObjectId::new(4, 0);
        assert!(matches!(
            Unreadable::new(id, Why::Damaged, "d").triage(),
            Triage::Damaged(_)
        ));
        assert!(matches!(
            Unreadable::new(id, Why::Limit, "l").triage(),
            Triage::Limit(_)
        ));
        for why in [
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
            Why::Filter,
            Why::Detached,
        ] {
            let triaged = Unreadable::new(id, why, "p").triage();
            assert!(matches!(triaged, Triage::Propagate(_)), "{why:?}");
            assert_eq!(triaged.into_inner().why, why);
        }
    }

    /// A reader goes without a stream's data where the file broke it, damaged or
    /// through a filter not taken, and for no other reason: not the caller's
    /// limit, which a site names beside it where it goes without one item past
    /// it, nor any reason of the reader's own.
    #[test]
    fn a_reader_goes_without_data_only_where_the_file_broke_it() {
        let id = ObjectId::new(4, 0);
        let without = |why| Unreadable::new(id, why, "w").goes_without();
        assert!(without(Why::Damaged));
        assert!(without(Why::Filter));
        for why in [
            Why::Limit,
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
            Why::Detached,
        ] {
            assert!(!without(why), "{why:?}");
        }
        // The use rule takes from the read triage's absent only what the file
        // broke: a filter not taken is propagated by the one, gone without by
        // the other.
        let filter = Unreadable::new(id, Why::Filter, "f");
        assert!(filter.goes_without());
        assert!(matches!(filter.triage(), Triage::Propagate(_)));
    }

    #[derive(Debug, thiserror::Error)]
    enum Wrapped {
        #[error("the outline doesn't read")]
        Outline(#[source] Box<Wrapped>),
        #[error("its first item doesn't")]
        Item(#[source] Unreadable),
        #[error(transparent)]
        Plain(Unreadable),
    }

    /// An error is written with each of its sources after it, joined by `": "`;
    /// one without a source as its `Display` alone; a transparent one as what it
    /// wraps, once.
    #[test]
    fn a_chain_writes_an_error_and_each_source_once() {
        let unreadable = || Unreadable::new(ObjectId::new(7, 0), Why::Locked, "7 0 R is locked");
        let alone = unreadable();
        assert_eq!(chain(&alone).to_string(), "7 0 R is locked");
        let error = Wrapped::Outline(Box::new(Wrapped::Item(unreadable())));
        assert_eq!(error.to_string(), "the outline doesn't read");
        assert_eq!(
            chain(&error).to_string(),
            "the outline doesn't read: its first item doesn't: 7 0 R is locked"
        );
        let plain = Wrapped::Outline(Box::new(Wrapped::Plain(unreadable())));
        assert_eq!(
            chain(&plain).to_string(),
            "the outline doesn't read: 7 0 R is locked"
        );
        assert!(format!("{:?}", chain(&error)).contains("Outline"));
    }

    #[test]
    fn readme_first_code_block_matches_lib_docs() {
        fn first_block<'a>(src: &'a str, prefix: &str, fence: &str) -> &'a str {
            let start_marker = format!("{prefix}{fence}\n");
            let after_start = src
                .split_once(&start_marker)
                .expect("missing opening code fence")
                .1;
            let end_marker = format!("\n{prefix}```");
            after_start
                .split_once(&end_marker)
                .expect("missing closing code fence")
                .0
        }

        let readme_block = first_block(include_str!("../README.md"), "", "```rust");
        let lib_raw = first_block(include_str!("lib.rs"), "//! ", "```");
        let lib_block = lib_raw
            .lines()
            .map(|line| {
                line.strip_prefix("//! ")
                    .or_else(|| line.strip_prefix("//!"))
                    .expect("doc block line missing //! prefix")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            lib_block, readme_block,
            "first code block in src/lib.rs must match first ```rust block in README.md"
        );
    }

    #[test]
    fn readme_license_links_use_repository_urls() {
        let readme = include_str!("../README.md");
        let repository = env!("CARGO_PKG_REPOSITORY");
        for file in ["LICENSE-APACHE", "LICENSE-MIT"] {
            let link = format!("[{file}]({repository}/blob/main/{file})");
            assert!(
                readme.contains(&link),
                "{file}'s link does not match repository URL"
            );
        }
        assert!(
            !readme.contains("](../"),
            "README contains relative parent link"
        );
    }
}
