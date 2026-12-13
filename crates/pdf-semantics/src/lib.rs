//! Read and write PDF document-level structures: dates, page trees, name and number trees,
//! destinations, actions, outlines, page labels, file specifications and embedded/associated
//! files, optional content groups, viewer preferences, `/Info` dictionaries, and XMP metadata
//! packets (ISO 32000-2, §7.7, §7.9, §7.11, §8.11, §12.2–12.4, §12.6, §14.3, §14.13).
//!
//! `pdf-semantics` operates over any [`Resolve`] implementation (`&Reading`, `&Document`,
//! `&BTreeMap`, or [`resolve_fn`](pdf_objects::resolve_fn)) without performing file I/O directly.
//! [`catalog`] locates the document catalog from a trailer dictionary; each entry is read through
//! [`pdf_objects::access`], as ISO 32000-2's rules or PDFium's read it.
//!
//! # Core Concepts
//!
//! - **Dates ([`date::Date`]):** Parse and format PDF `D:...` dates, preserving field presence
//!   and recording legacy syntax [`date::Quirk`]s.
//! - **Page trees ([`pages::pages`], [`pages::write`]):** Walk `/Pages` trees under ISO 32000-2
//!   rules or PDFium's rules as of chromium/8152, tracking each inherited attribute's
//!   [`pages::Origin`], or build balanced `/Pages` trees over caller-numbered page IDs.
//! - **Name and number trees ([`tree::names`], [`tree::numbers`]):** Lazily iterate entries in
//!   key order with cycle and depth bounds, or serialize flat trees ([`tree::write_names`],
//!   [`tree::write_numbers`]).
//! - **XMP metadata & conformance ([`xmp::read`], [`xmp::read_metadata`], [`xmp::write`],
//!   [`xmp::write_metadata`], [`xmp::check_info_sync`]):** Extract and write namespace-verified
//!   PDF/A, PDF/UA, PDF/VT, PDF/X, and PDF/E claims plus Dublin Core, XMP Basic, and Adobe PDF
//!   properties, and check `/Info` synchronization.
//! - **Document `/Info` dictionaries ([`info::read`], [`info::write`]):** Decode and serialize
//!   `/Info` text fields and dates.
//! - **Destinations, actions & outlines ([`dest`], [`action`], [`outlines`]):** Resolve explicit
//!   and named destinations ([`dest::DestTable`]), walk bounded `/A`, `/Next`, `/AA`, and
//!   `/OpenAction` chains ([`action::read_chain`], [`action::open_action`]), and read or write
//!   `/Outlines` bookmark hierarchies ([`outlines::read`], [`outlines::write`]).
//! - **Page labels, embedded files, optional content & viewer preferences ([`labels`], [`files`],
//!   [`ocg`], [`viewer`]):** Format `/PageLabels` ranges, inspect and construct `/EmbeddedFiles`
//!   and `/AF` associated files, evaluate `/OCProperties` (`/OCG` and `/OCMD`) layer visibility,
//!   and read or write `/ViewerPreferences` and catalog display properties.
//!
//! Spec departures are reported as [`Fault`]s to a [`Sink`] (skipped
//! when `()` is passed). All walks stop at the crate's constants ([`TREE_DEPTH`], [`PAGE_DEPTH`],
//! [`PAGES`] and the rest), and those that read what a file can make as large as it likes spend
//! the call's [`Budget`](pdf_objects::limits::Budget): a unit of work for each name or number
//! tree node and each outline item, and an XMP packet's bytes at most its `stream_bytes`. None
//! panics: reader caps and locked files return `Err(Unreadable)` so failed reads never masquerade
//! as empty trees, while corrupt objects emit [`Fault::Damaged`] and allow traversal to continue.
//! `pdf-objects` is re-exported at [`pdf_objects`].
//!
//! # Cargo Features
//!
//! - **`clock`** *(default)*: Enables `Date::now` and `Date::from_unix` via `chrono`.
//! - **`tracing`** *(optional)*: Emits numeric `tracing` spans over page-tree walks/counts
//!   ([`pages::pages`], [`pages::counted`]), page-tree writes ([`pages::write`]), and XMP packet
//!   reads ([`xmp::read`], [`xmp::read_from`]).
//!
//! # Example
//!
//! Build and read back a balanced page tree, round-trip a PDF/A-2b XMP packet, and normalize a date:
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_semantics::date::Date;
//! use pdf_semantics::pages::{self, Origin, PdfBox};
//! use pdf_semantics::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_semantics::pdf_objects::{Object, ObjectId, dict};
//! use pdf_semantics::pdf_objects::limits::Budget;
//! use pdf_semantics::xmp;
//!
//! // Three pages, objects 1 to 3, under a tree whose nodes are numbered from 10.
//! let numbered = [ObjectId::new(1, 0), ObjectId::new(2, 0), ObjectId::new(3, 0)];
//! let mut next = 10;
//! let ids = || {
//!     next += 1;
//!     ObjectId::new(next - 1, 0)
//! };
//! let written = pages::write(&numbered, 2, ids).unwrap();
//!
//! // The nodes, a box on the root for every page, and each page under its node.
//! let media = vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)];
//! let mut objects = BTreeMap::new();
//! for (id, mut node) in written.nodes {
//!     if id == written.root {
//!         node.set("MediaBox", media.clone());
//!     }
//!     objects.insert(id, Object::from(node));
//! }
//! for (&page, &parent) in numbered.iter().zip(&written.parents) {
//!     objects.insert(page, Object::from(dict! { "Type" => Object::name("Page"), "Parent" => parent }));
//! }
//!
//! // Read back by ISO's rules with nothing told, the last page's box its root's.
//! let catalog = dict! { "Pages" => written.root };
//! let mut faults = Vec::new();
//! let table = pages::pages(&objects, &catalog, Rules::Iso, &mut faults).unwrap();
//! assert!(faults.is_empty());
//! let last = table.get(2).unwrap();
//! assert_eq!(last.id, Some(ObjectId::new(3, 0)));
//! assert_eq!(last.media_box().value, PdfBox([0.0, 0.0, 612.0, 792.0]));
//! assert_eq!(last.media_box().origin, Origin::Ancestor(Some(written.root)));
//! assert_eq!(last.parents().collect::<Vec<_>>(), [ObjectId::new(12, 0), written.root]);
//!
//! // A packet claiming PDF/A-2b, written and read back.
//! let mut claims = xmp::Claims::default();
//! claims.pdfa_part = Some("2".into());
//! claims.pdfa_conformance = Some("B".into());
//! let packet = xmp::write(&claims).unwrap();
//! let read = xmp::read(packet.as_bytes(), None, &Budget::default(), &mut ()).unwrap();
//! assert_eq!(read.conformance().unwrap().pdfa.unwrap().to_string(), "PDF/A-2b");
//!
//! // A date: the apostrophe PDF 1.7 wrote last is read past, and not written.
//! let date = Date::read("D:20261111093000-08'00'").unwrap();
//! assert_eq!((date.year(), date.month()), (2026, Some(11)));
//! assert_eq!(date.write(), "D:20261111093000-08'00");
//! ```

pub use pdf_objects;

pub use fault::{Fault, FaultKind};
pub use limits::{
    ACTION_CHAIN, OC_DEPTH, OUTLINE_DEPTH, PAGE_DEPTH, PAGES, TREE_DEPTH, XMP_BINDINGS, XMP_DEPTH,
};

use std::borrow::Cow;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::HOPS;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable, Why, text};

pub mod action;
pub mod date;
pub mod dest;
mod fault;
pub mod files;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(test)]
mod hygiene;
pub mod info;
mod kinds;
pub mod labels;
#[cfg(any(test, fuzzing))]
mod lim;
mod limits;
pub mod ocg;
pub mod outlines;
pub mod pages;
mod phases;
pub mod tree;
pub mod viewer;
pub mod xmp;

/// The error of one of the crate's reads or writes, for a caller that keeps
/// them as the crate's: each arm is its module's error, its words and its
/// `source()`, so a caller that matches on one finds it, by its kind, where
/// it was.
///
/// It holds each module's error a caller above keeps whole, with a `From`
/// for each: the page tree's ([`pages::Error`], [`pages::WriteError`]), the
/// outline's ([`outlines::Error`], [`outlines::WriteError`]), a
/// destination's and an action's ([`dest::Error`], [`action::Error`]), the
/// metadata packet's ([`xmp::Error`], [`xmp::WriteError`]), and what a
/// page-label table's or a name or number tree's writer refuses
/// ([`labels::WriteError`], [`tree::WriteError`]). An arm is named for its
/// module, a read's by the module's name and a write's by that and `Write`.
/// Each module's own calls still return its own error; this is where a
/// crate that calls several keeps them, under one arm of its own.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The page tree didn't read ([`pages::Error`]).
    #[error(transparent)]
    Pages(#[from] pages::Error),
    /// A page tree wasn't written ([`pages::WriteError`]).
    #[error(transparent)]
    PagesWrite(#[from] pages::WriteError),
    /// The document outline (`/Outlines`) didn't read ([`outlines::Error`]).
    #[error(transparent)]
    Outlines(#[from] outlines::Error),
    /// A document outline wasn't written ([`outlines::WriteError`]).
    #[error(transparent)]
    OutlinesWrite(#[from] outlines::WriteError),
    /// A `/PageLabels` table wasn't written ([`labels::WriteError`]).
    #[error(transparent)]
    LabelsWrite(#[from] labels::WriteError),
    /// A name or number tree wasn't written ([`tree::WriteError`]).
    #[error(transparent)]
    TreeWrite(#[from] tree::WriteError),
    /// The metadata stream's packet wasn't read ([`xmp::Error`]): where it
    /// stopped, and why as its `source()`. Boxed, as it holds what was read
    /// up to there, which would make every result that holds this error as
    /// large.
    #[error(transparent)]
    Xmp(Box<xmp::Error>),
    /// Claims that wouldn't read back as they're given weren't written as
    /// XMP ([`xmp::WriteError`]).
    #[error(transparent)]
    XmpWrite(#[from] xmp::WriteError),
    /// A destination, or the table of them, didn't read ([`dest::Error`]).
    #[error(transparent)]
    Dest(#[from] dest::Error),
    /// An action chain didn't read ([`action::Error`]).
    #[error(transparent)]
    Action(#[from] action::Error),
}

impl From<xmp::Error> for Error {
    fn from(error: xmp::Error) -> Error {
        Error::Xmp(Box::new(error))
    }
}

/// Reborrows a [`Resolve`] value by shared reference (`Resolve` cannot have a
/// blanket `&R` impl because closure resolvers implement `Resolve` directly).
pub(crate) struct ByRef<'a, R>(pub(crate) &'a R);

impl<'o, R: Resolve<'o>> Resolve<'o> for ByRef<'_, R> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        self.0.resolve(id)
    }
}

/// What a fault of `pdf_objects::access` is told as here, where a read of an
/// entry, or of an element of one, meets it: a damaged object as
/// [`Fault::Damaged`], a chain of references that loops as
/// [`Fault::ReferenceLoop`], and a value that is no value of the type read
/// (another type; a reference to a reference, where the rules follow one; an
/// integer past 32 bits; a stream where a dictionary is read) as `wrong`, the
/// reader's own kind of fault for the entry, or nothing where `wrong` is none,
/// the reader telling its own. Every read of the crate tells `access`' faults
/// through it.
pub(crate) fn told(fault: access::Fault, wrong: Option<&Fault>) -> Option<Fault> {
    match fault {
        access::Fault::Damaged { id } => Some(Fault::Damaged { id }),
        access::Fault::Loop { id } => Some(Fault::ReferenceLoop { id }),
        access::Fault::Chained { .. }
        | access::Fault::WrongType
        | access::Fault::OutOfRange
        | access::Fault::StreamAsDict => wrong.copied(),
        // A kind `access` gains is told nowhere until it's placed above,
        // which the test over every kind asks for.
        _ => None,
    }
}

/// `sink`, told `access`' faults as this crate's ([`told`]), each at the
/// place `access` gives it.
pub(crate) fn telling<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    wrong: Option<Fault>,
) -> impl Sink<access::Fault> + '_ {
    map_sink(sink, move |at, fault| {
        told(fault, wrong.as_ref()).map(|fault| (at, fault))
    })
}

/// A sink as `access` tells it, its faults the crate's ([`told`]), that
/// keeps whether an object on the way was lost: damaged, or on a loop of
/// references. It wants every fault, to know that, whatever its own sink
/// wants, and gives it those its own sink wants.
pub(crate) struct Lost<'s, S: ?Sized> {
    sink: &'s mut S,
    /// Whether an object on the way was lost.
    pub(crate) lost: bool,
}

impl<'s, S: ?Sized> Lost<'s, S> {
    pub(crate) fn new(sink: &'s mut S) -> Self {
        Lost { sink, lost: false }
    }
}

impl<S: Sink<Fault> + ?Sized> Sink<access::Fault> for Lost<'_, S> {
    fn fault(&mut self, at: Place, fault: access::Fault) {
        if matches!(
            fault,
            access::Fault::Damaged { .. } | access::Fault::Loop { .. }
        ) {
            self.lost = true;
        }
        if self.sink.wants()
            && let Some(fault) = told(fault, None)
        {
            self.sink.fault(at, fault);
        }
    }
}

/// The error of a chain of references past [`HOPS`], at `id`, the first not
/// followed: `access`' own for its chains, for a walk that follows a
/// reference at a time.
pub(crate) fn past(id: ObjectId) -> Unreadable {
    let message = format!("{id} R is past a chain of {HOPS} references");
    Unreadable::new(id, Why::Capped, message)
}

/// `value`, written in object `within`, followed through its references
/// ([`access::follow_non_null_with`], [`HOPS`] of them): what it comes to,
/// and the numbered object that is, `within` where it's written in place;
/// none for null, a reference to nothing, an object that doesn't read for the
/// file's damage ([`Triage::Damaged`](pdf_objects::Triage::Damaged)), told as
/// [`Fault::Damaged`], or a chain that comes back to a reference it has
/// passed, told as [`Fault::ReferenceLoop`].
///
/// # Errors
///
/// The resolver's [`Unreadable`] for an object that doesn't read for
/// another reason, never read as none, and one of [`Why::Capped`] for a
/// chain of more than [`HOPS`] references.
pub(crate) fn reached<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: &R,
    value: &'o Object,
    within: Option<ObjectId>,
    sink: &mut S,
) -> Result<Option<(&'o Object, Option<ObjectId>)>, Unreadable> {
    let reached = access::follow_non_null_with(
        ByRef(objects),
        value,
        within,
        HOPS,
        &mut telling(sink, None),
    )?;
    Ok(reached.map(|reached| (reached.object, reached.owner)))
}

/// `sink`, told `access`' faults as [`telling`] tells them, but for a
/// reference to a reference, which a dictionary's read by PDFium's rules
/// (`access::dict_for_with`, as `GetDictFor` reads it) follows once more and
/// reads on from: where it's met, its place is kept in `chained`, for the
/// reader to tell as `wrong` only where no dictionary was read.
fn telling_unchained<'s, S: Sink<Fault> + ?Sized>(
    sink: &'s mut S,
    wrong: Fault,
    chained: &'s mut Option<Place>,
) -> impl Sink<access::Fault> + 's {
    map_sink(sink, move |at, fault| match fault {
        access::Fault::Chained { .. } => {
            *chained = Some(at);
            None
        }
        fault => told(fault, Some(&wrong)).map(|fault| (at, fault)),
    })
}

/// The entries of a dictionary in object `within`, each read through
/// `access`' accessor for its type under `rules`, through [`HOPS`]
/// references: by ISO's rules its chain, by PDFium's as PDFium's getter for
/// the type reads it. A value that is no value of the type is none, told as
/// `wrong`, the reader's own fault for the key.
pub(crate) struct Entries<'s, R, S: ?Sized> {
    pub(crate) objects: R,
    pub(crate) rules: Rules,
    pub(crate) sink: &'s mut S,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Entries<'_, R, S> {
    /// `key` as a name (`access::name_for_with`; `GetNameFor`, in place).
    pub(crate) fn name(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<&'o [u8]>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        access::name_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut sink,
        )
    }

    /// `key` as a byte string, or a name's bytes
    /// (`access::byte_string_for_with`; `GetByteStringFor`, one reference,
    /// a number's or a boolean's text too).
    pub(crate) fn byte_string(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<Cow<'o, [u8]>>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        let rules = self.rules;
        access::byte_string_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            rules,
            HOPS,
            &mut sink,
        )
    }

    /// `key` as a text string, decoded (`access::string_for_with`;
    /// `GetUnicodeTextFor`, a name's bytes too).
    pub(crate) fn text(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<String>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        let rules = self.rules;
        let read = access::string_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            rules,
            HOPS,
            &mut sink,
        )?;
        Ok(read.map(|bytes| text::decode_str(bytes, rules)))
    }

    /// `key` as a boolean (`access::bool_for_with`; `GetBooleanFor`, in
    /// place).
    pub(crate) fn bool(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<bool>, Unreadable> {
        self.bool_by(dict, within, key, self.rules, wrong)
    }

    /// `key` as a boolean by `rules`, whatever the entries are read by: ISO's
    /// for a key PDFium has no getter for, which nothing of PDFium's reads.
    pub(crate) fn bool_by(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        rules: Rules,
        wrong: Fault,
    ) -> Result<Option<bool>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        access::bool_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            rules,
            HOPS,
            &mut sink,
        )
    }

    /// `value`, written in `within`, as an integer (`access::integer_of_with`;
    /// `GetIntegerFor`: by PDFium's rules always one, 0 where it reads as
    /// none).
    pub(crate) fn integer_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
    ) -> Result<Option<i32>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        access::integer_of_with(objects, value, within, self.rules, HOPS, &mut sink)
    }

    /// `key` as an integer ([`integer_of`](Self::integer_of)), none where
    /// it's missing.
    pub(crate) fn integer(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<i32>, Unreadable> {
        match dict.get(key.as_bytes()) {
            Some(value) => self.integer_of(value, within, wrong),
            None => Ok(None),
        }
    }

    /// `key` as a dictionary (`access::dict_for_with`; `GetDictFor`, two
    /// references and a stream's dictionary), and the object it's in; a
    /// second reference told as `wrong` only where no dictionary is read.
    pub(crate) fn dict(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<access::DictAt<'o>>, Unreadable> {
        let (mut chained, rules) = (None, self.rules);
        let read = {
            let mut sink = telling_unchained(&mut *self.sink, wrong, &mut chained);
            let objects = ByRef(&self.objects);
            access::dict_for_with(
                objects,
                dict,
                within,
                key.as_bytes(),
                rules,
                HOPS,
                &mut sink,
            )?
        };
        if read.is_none()
            && let Some(at) = chained
            && self.sink.wants()
        {
            self.sink.fault(at, wrong);
        }
        Ok(read)
    }

    /// `value`, written in `within`, as a dictionary
    /// ([`dict`](Self::dict)'s reading of a value).
    pub(crate) fn dict_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
    ) -> Result<Option<access::DictAt<'o>>, Unreadable> {
        let (mut chained, rules) = (None, self.rules);
        let read = {
            let mut sink = telling_unchained(&mut *self.sink, wrong, &mut chained);
            access::dict_of_with(ByRef(&self.objects), value, within, rules, HOPS, &mut sink)?
        };
        if read.is_none()
            && let Some(at) = chained
            && self.sink.wants()
        {
            self.sink.fault(at, wrong);
        }
        Ok(read)
    }

    /// `key` as an array (`access::array_for_with`; `GetArrayFor`, one
    /// reference).
    pub(crate) fn array(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<access::ArrayAt<'o>>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        access::array_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut sink,
        )
    }

    /// `key` as written and as it reads (`access::entry_for_with`; PDFium's
    /// `GetDirectObjectFor`, one reference), null kept: for a key of more
    /// than one type, which the reader matches.
    pub(crate) fn entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
    ) -> Result<Option<access::Reached<'o>>, Unreadable> {
        let mut sink = telling(&mut *self.sink, None);
        let objects = ByRef(&self.objects);
        access::entry_for_with(
            objects,
            dict,
            within,
            key.as_bytes(),
            self.rules,
            HOPS,
            &mut sink,
        )
    }
}

/// The catalog a trailer's `/Root` leads to (ISO 32000-2, 7.5.5, 7.7.2):
/// none where there's no `/Root`, or it isn't a dictionary. A reading has its
/// trailer (`reading.trailer().dict()`), and a document too
/// (`document.trailer().dict()`), and this finds where their walks start.
///
/// Over a file, a walk takes the reading or the document by reference, which
/// says why it gives no object where a closure can't:
///
/// ```
/// use pdf_semantics::pages::pages;
/// use pdf_semantics::pdf_objects::ObjectId;
/// use pdf_semantics::pdf_objects::pdf_tokenizer::Rules;
/// use pdf_semantics::{catalog, xmp};
/// use pdf_structure::read::{Options, Reading};
///
/// let file = b"%PDF-1.7\n\
///     1 0 obj\n<< /Pages 2 0 R >>\nendobj\n\
///     2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
///     3 0 obj\n<< /Type /Page /Parent 2 0 R >>\nendobj\n\
///     trailer\n<< /Root 1 0 R >>\n";
/// let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
/// let root = catalog(&reading, reading.trailer().dict()).unwrap().unwrap();
/// let table = pages(&reading, root, Rules::Iso, &mut ()).unwrap();
/// assert_eq!(table.get(0).unwrap().id, Some(ObjectId::new(3, 0)));
/// assert_eq!(xmp::metadata_stream(&reading, root), Ok(None));
///
/// // The file read whole, as a document, walks the same.
/// let document = reading.to_document().unwrap();
/// let root = catalog(&document, document.trailer().dict()).unwrap().unwrap();
/// let table = pages(&document, root, Rules::Iso, &mut ()).unwrap();
/// assert_eq!(table.get(0).unwrap().id, Some(ObjectId::new(3, 0)));
/// ```
///
/// # Errors
///
/// As [`access::follow_non_null`] fails for `/Root`: the resolver's
/// [`Unreadable`] for an object on the way that doesn't read but for the
/// file's damage, and one of [`Why::Capped`] for a chain of more than
/// [`HOPS`] references. A chain that loops is none.
pub fn catalog<'o, R: Resolve<'o>>(
    objects: R,
    trailer: &'o Dict,
) -> Result<Option<&'o Dict>, Unreadable> {
    let Some(root) = trailer.get(b"Root") else {
        return Ok(None);
    };
    let root = access::follow_non_null(objects, root, HOPS)?;
    Ok(root.and_then(|root| root.object.as_dict()))
}

#[cfg(test)]
mod tests {
    use pdf_objects::{ObjectId, Unreadable, Why, chain};

    use super::{Error, Fault, action, dest, outlines, pages, xmp};

    /// Each kind of `pdf_objects::access`' faults is told as this crate's, as
    /// the crate's one mapping of them has it: a damaged object and a loop
    /// as themselves, and every other kind as the reader's own fault for
    /// what it reads, or not at all where it has none. A kind `access`
    /// gains fails this until it's placed.
    #[test]
    fn every_kind_of_access_fault_is_told_as_the_crates() {
        use pdf_objects::access::{self, FaultKind};

        let id = ObjectId::new(7, 0);
        let wrong = Fault::ViewerPrefWrongType { key: "Duplex" };
        for &kind in FaultKind::ALL {
            let fault = match kind {
                FaultKind::Damaged => access::Fault::Damaged { id },
                FaultKind::Chained => access::Fault::Chained { id },
                FaultKind::Loop => access::Fault::Loop { id },
                FaultKind::WrongType => access::Fault::WrongType,
                FaultKind::OutOfRange => access::Fault::OutOfRange,
                FaultKind::StreamAsDict => access::Fault::StreamAsDict,
                _ => panic!("{kind:?}: a kind of access' faults placed nowhere"),
            };
            assert_eq!(fault.kind(), kind);
            let (with, alone) = match kind {
                FaultKind::Damaged => (Fault::Damaged { id }, Some(Fault::Damaged { id })),
                FaultKind::Loop => (
                    Fault::ReferenceLoop { id },
                    Some(Fault::ReferenceLoop { id }),
                ),
                _ => (wrong, None),
            };
            assert_eq!(super::told(fault, Some(&wrong)), Some(with), "{kind:?}");
            assert_eq!(super::told(fault, None), alone, "{kind:?}");
        }
    }

    /// An error that holds a failed read is that read, its words and its
    /// `source()`, so the chain of them says it once; and the crate's error
    /// is the module's, found where it was.
    #[test]
    fn an_error_that_holds_a_failed_read_says_it_once() {
        let unread = Unreadable::new(ObjectId::new(4, 0), Why::Locked, "it takes a password");
        let words = unread.to_string();
        let each = [
            chain(&action::Error::from(unread.clone())).to_string(),
            chain(&dest::Error::from(unread.clone())).to_string(),
            chain(&outlines::Error::from(unread.clone())).to_string(),
            chain(&pages::Error::from(unread.clone())).to_string(),
            chain(&xmp::XmpWhy::from(unread.clone())).to_string(),
        ];
        assert_eq!(each, [(); 5].map(|()| words.clone()));
        let dest = Error::from(dest::Error::from(unread.clone()));
        assert!(matches!(dest, Error::Dest(dest::Error::Unreadable(_))));
        assert_eq!(chain(&dest).to_string(), words);
        let action = Error::from(action::Error::from(unread));
        assert!(matches!(
            action,
            Error::Action(action::Error::Unreadable(_))
        ));
        assert_eq!(chain(&action).to_string(), words);
    }

    /// Each module's error goes into the crate's under its own arm, as that
    /// error: its words, and its chain of causes. A packet's error is boxed
    /// there, so the crate's error stays smaller than the claims it holds,
    /// and as small for every error that holds this one.
    #[test]
    fn each_modules_error_is_the_crates_under_its_own_arm() {
        use std::error::Error as _;

        use super::{labels, tree};

        let unread = Unreadable::new(ObjectId::new(4, 0), Why::Locked, "it takes a password");
        let stopped = xmp::Error {
            read: xmp::Claims::default(),
            at: 9,
            why: xmp::XmpWhy::from(unread.clone()),
        };
        let spaced = xmp::WriteError::Spaced {
            claim: "pdfaid:part",
        };
        let said = |error: &dyn std::error::Error| chain(error).to_string();
        let each: [(Error, String, &str); 10] = [
            (
                pages::Error::NoPages.into(),
                said(&pages::Error::NoPages),
                "Pages",
            ),
            (
                pages::WriteError::NoPages.into(),
                said(&pages::WriteError::NoPages),
                "PagesWrite",
            ),
            (
                outlines::Error::ActionTooLong.into(),
                said(&outlines::Error::ActionTooLong),
                "Outlines",
            ),
            (
                outlines::WriteError::InvalidColor.into(),
                said(&outlines::WriteError::InvalidColor),
                "OutlinesWrite",
            ),
            (
                labels::WriteError::NegativeStartPage { start_page: -1 }.into(),
                said(&labels::WriteError::NegativeStartPage { start_page: -1 }),
                "LabelsWrite",
            ),
            (
                tree::WriteError::StreamValue.into(),
                said(&tree::WriteError::StreamValue),
                "TreeWrite",
            ),
            (stopped.clone().into(), said(&stopped), "Xmp"),
            (spaced.clone().into(), said(&spaced), "XmpWrite"),
            (
                dest::Error::TooManyDests.into(),
                said(&dest::Error::TooManyDests),
                "Dest",
            ),
            (
                action::Error::TooLong.into(),
                said(&action::Error::TooLong),
                "Action",
            ),
        ];
        for (error, words, arm) in &each {
            let shown = format!("{error:?}");
            assert!(shown.starts_with(&format!("{arm}(")), "{arm}: {shown}");
            assert_eq!(said(error), *words, "{arm}");
        }
        assert_eq!(
            each[6].1,
            "XMP metadata reads no further than byte 9: it takes a password"
        );
        // The packet's error is the arm's, and why it stopped its cause.
        let Error::Xmp(held) = &each[6].0 else {
            panic!("{:?}", each[6].0);
        };
        assert_eq!(**held, stopped);
        let cause = each[6].0.source().expect("why the packet stopped");
        assert_eq!(cause.downcast_ref::<xmp::XmpWhy>(), Some(&stopped.why));
        assert!(size_of::<Error>() < size_of::<xmp::Error>());
    }

    /// The README is shown on crates.io and docs.rs, where a path beside
    /// the crate reaches nothing: its licence links are the repository's
    /// URLs, the manifest's `repository` and the file, and no link of it
    /// climbs out of the crate.
    #[test]
    fn the_readmes_licence_links_reach_the_files() {
        let readme = include_str!("../README.md");
        let repository = env!("CARGO_PKG_REPOSITORY");
        for file in ["LICENSE-APACHE", "LICENSE-MIT"] {
            let link = format!("[{file}]({repository}/blob/main/{file})");
            assert!(
                readme.contains(&link),
                "{file}'s link isn't the repository's URL"
            );
        }
        assert!(!readme.contains("](../"), "a link climbs out of the crate");
    }

    /// The crate doc's example is the README's first, line for line, so that
    /// what docs.rs shows and what crates.io shows are one example, and each
    /// runs as a doctest, with no feature.
    #[test]
    fn the_crate_docs_example_is_the_readmes_first() {
        let readme: Vec<&str> = (include_str!("../README.md").lines())
            .skip_while(|line| *line != "```rust")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect();
        let doc: Vec<&str> = (include_str!("lib.rs").lines())
            .map_while(|line| line.strip_prefix("//!"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .skip_while(|line| *line != "```")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect();
        assert!(readme.len() > 10, "the README's first example: {readme:?}");
        assert_eq!(doc, readme);
    }
}

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
