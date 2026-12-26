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
//! - **Scripts ([`script`]):** Find the JavaScript an `/A` or an `/AA` runs
//!   ([`script::triggered`]) and a document's own ([`script::document`]), and decode one's text
//!   when it's asked for ([`script::Script::text`]). No script is run or parsed.
//! - **Page labels, embedded files, optional content & viewer preferences ([`labels`], [`files`],
//!   [`ocg`], [`viewer`]):** Format `/PageLabels` ranges, inspect and construct `/EmbeddedFiles`
//!   and `/AF` associated files, evaluate `/OCProperties` (`/OCG` and `/OCMD`) layer visibility,
//!   and read or write `/ViewerPreferences` and catalog display properties.
//! - **Writes into a store ([`files::NewEmbeddedFile::apply`], [`pages::append`],
//!   [`xmp::claim`], [`xmp::set_metadata`], [`outlines::set`], [`labels::set`],
//!   [`viewer::set`]):** Add an embedded file, pages, or the catalog's metadata, outline, page
//!   labels and view to a document held in a `pdf-objects` `ObjectStore`, given its catalog's
//!   number: what's changed is read by the read triage before anything's put, and put back
//!   whole, so a write that fails has put nothing ([`Error`]).
//!
//! Spec departures are reported as [`Fault`]s to a [`Sink`] (skipped
//! when `()` is passed). All walks stop at the crate's constants ([`TREE_DEPTH`], [`PAGE_DEPTH`],
//! [`PAGES`] and the rest), and those that read what a file can make as large as it likes spend
//! the call's [`Budget`](pdf_objects::limits::Budget): a unit of work for each name or number
//! tree node, each outline item and each action, and an XMP packet's bytes, and a script's, at
//! most its `stream_bytes`. None panics: reader caps and locked files return `Err(Unreadable)`
//! so failed reads never masquerade as empty trees, while corrupt objects emit
//! [`Fault::Damaged`] and allow traversal to continue.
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
use pdf_objects::limits::{BudgetExhausted, HOPS};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{self, ObjectStore};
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
pub mod script;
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
/// destination's and an action's ([`dest::Error`], [`action::Error`]), a
/// script's ([`script::Error`]), the metadata packet's ([`xmp::Error`],
/// [`xmp::WriteError`]), and what a page-label table's or a name or number
/// tree's writer refuses ([`labels::WriteError`], [`tree::WriteError`]). An
/// arm is named for its module, a read's by the module's name and a write's
/// by that and `Write`.
/// Each module's own calls still return its own error; this is where a
/// crate that calls several keeps them, under one arm of its own.
///
/// The writes into an object store (pdf-objects' `ObjectStore`), each of
/// which reads the catalog at the number it's given and calls the writers
/// of a module or two, return it too: an embedded file
/// ([`files::NewEmbeddedFile::apply`]), pages appended to a page tree
/// ([`pages::append`]), and the catalog's metadata, outline, page labels
/// and view ([`xmp::claim`], [`xmp::set_metadata`], [`outlines::set`],
/// [`labels::set`], [`viewer::set`]). Beside the arms of the writers they
/// call, they have their own: a catalog that's none
/// ([`NoCatalog`](Error::NoCatalog)), a metadata stream claims would
/// replace ([`HasMetadata`](Error::HasMetadata)), a page tree a page can't
/// be added to ([`NoPageTree`](Error::NoPageTree)), an object read that
/// doesn't read for the caller's reason
/// ([`Unreadable`](Error::Unreadable)), and a tree's walk stopped short,
/// past the budget ([`Budget`](Error::Budget)) or its depth
/// ([`TreeTooDeep`](Error::TreeTooDeep)).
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
    /// A script's text, or the document's scripts, didn't read
    /// ([`script::Error`]).
    #[error(transparent)]
    Script(#[from] script::Error),
    /// The embedded or associated files didn't read ([`files::Error`]).
    #[error(transparent)]
    Files(#[from] files::Error),
    /// The page labels didn't read ([`labels::Error`]).
    #[error(transparent)]
    Labels(#[from] labels::Error),
    /// The optional content didn't read, or whether something is visible
    /// couldn't be told ([`ocg::Error`]).
    #[error(transparent)]
    OptionalContent(#[from] ocg::Error),
    /// The object a write into a store was given as the document's catalog
    /// holds no dictionary, or none that reads: none at that number, another
    /// kind of object (a reference to the catalog among them, as the target
    /// is the dictionary's own object), or one the file damaged.
    #[error("{0} R is no catalog's dictionary")]
    NoCatalog(ObjectId),
    /// Claims written into a document whose catalog names a metadata stream
    /// already, whose packet the claims' alone would replace, and what else
    /// it says be lost ([`xmp::claim`]).
    #[error("the catalog names a metadata stream already, which the claims alone would replace")]
    HasMetadata,
    /// Pages appended to a page tree whose catalog's `/Pages` names no node
    /// a page can be added under ([`pages::append`]): none by reference, a
    /// page, or one whose `/Count` isn't an integer, or can't count the
    /// pages added within 64 bits, or whose `/Kids` isn't an array.
    #[error("the catalog's /Pages names no page tree node a page can be added under")]
    NoPageTree,
    /// An object a write into a store read doesn't read for the caller's
    /// reason ([`Unreadable::triage`]): the catalog, what it names that the
    /// write changes, or a node of the tree it writes anew. Past a limit or
    /// a cap, behind a password, through a filter not taken, or whose
    /// source didn't give its bytes, it's never read as none.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// The walk of the embedded files' name tree ran out of the call's
    /// budget, a unit a node ([`files::NewEmbeddedFile::apply`]), so the
    /// tree isn't written anew from what was read of it.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// The embedded files' name tree is deeper than a tree is read
    /// ([`TREE_DEPTH`]), so it isn't written anew from what was read of it,
    /// which would lose the files below ([`files::NewEmbeddedFile::apply`]).
    #[error(
        "the name tree is deeper than {cap} levels, past which it isn't read, so it isn't written again"
    )]
    TreeTooDeep {
        /// The cap.
        cap: usize,
    },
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
    let reached =
        access::follow_non_null_with(ByRef(objects), value, within, &mut telling(sink, None))?;
    Ok(reached.map(|reached| (reached.object, reached.owner)))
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
        self.name_by(dict, within, key, self.rules, wrong)
    }

    /// `key` as a name by `rules`, whatever the entries are read by: ISO's
    /// for a key PDFium has no getter for, which nothing of PDFium's reads.
    pub(crate) fn name_by(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        rules: Rules,
        wrong: Fault,
    ) -> Result<Option<&'o [u8]>, Unreadable> {
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        access::name_for_with(objects, dict, within, key.as_bytes(), rules, &mut sink)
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
        access::byte_string_for_with(objects, dict, within, key.as_bytes(), rules, &mut sink)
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
        let read =
            access::string_for_with(objects, dict, within, key.as_bytes(), rules, &mut sink)?;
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
        access::bool_for_with(objects, dict, within, key.as_bytes(), rules, &mut sink)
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
        access::integer_of_with(objects, value, within, self.rules, &mut sink)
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
    /// third reference told as `wrong`.
    pub(crate) fn dict(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &str,
        wrong: Fault,
    ) -> Result<Option<access::DictAt<'o>>, Unreadable> {
        let rules = self.rules;
        let mut sink = telling(&mut *self.sink, Some(wrong));
        let objects = ByRef(&self.objects);
        access::dict_for_with(objects, dict, within, key.as_bytes(), rules, &mut sink)
    }

    /// `value`, written in `within`, as a dictionary
    /// ([`dict`](Self::dict)'s reading of a value).
    pub(crate) fn dict_of(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
        wrong: Fault,
    ) -> Result<Option<access::DictAt<'o>>, Unreadable> {
        let rules = self.rules;
        let mut sink = telling(&mut *self.sink, Some(wrong));
        access::dict_of_with(ByRef(&self.objects), value, within, rules, &mut sink)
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
        access::array_for_with(objects, dict, within, key.as_bytes(), self.rules, &mut sink)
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
        access::entry_for_with(objects, dict, within, key.as_bytes(), self.rules, &mut sink)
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
    let root = access::follow_non_null(objects, root)?;
    Ok(root.and_then(|root| root.object.as_dict()))
}

/// Object `catalog` of `store`, read whole by the read triage (pdf-objects'
/// [`store::dict_at`]), a copy for a write into the store to change and put
/// back: [`Error::NoCatalog`] where it holds no dictionary, or one the file
/// damaged, and [`Error::Unreadable`] where it doesn't read for the caller's
/// reason.
pub(crate) fn catalog_object<S: ObjectStore + ?Sized>(
    store: &S,
    catalog: ObjectId,
) -> Result<Object, Error> {
    match store::dict_at(store, catalog)? {
        Some((object, _)) => Ok(object.clone()),
        None => Err(Error::NoCatalog(catalog)),
    }
}

/// `value` set under `key` in `object`'s dictionary, its own or its
/// stream's, where it holds one.
pub(crate) fn set_in(object: &mut Object, key: &str, value: impl Into<Object>) {
    if let Some(dict) = object.as_dict_mut() {
        dict.set(key, value);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
    use pdf_objects::store::{ObjectStore, Overlay};
    use pdf_objects::{Object, ObjectId, Resolve, Unreadable, Why, chain, dict};

    use super::{Error, Fault, action, dest, files, labels, ocg, outlines, pages, xmp};

    /// Holds `read` to its budget: given as much memory and work as it spends,
    /// at least `least` bytes of the one, it reads; and a byte or a unit less,
    /// it fails by that running out, never giving a part of what it reads as
    /// the whole.
    #[track_caller]
    pub(crate) fn spends<T, E: Into<Error> + std::fmt::Debug>(
        least: usize,
        read: impl Fn(&mut Budget) -> Result<T, E>,
    ) {
        let mut budget = Budget::default();
        read(&mut budget).unwrap();
        let (memory, work) = (budget.memory_used(), budget.work_used());
        assert!(memory >= least, "{memory} bytes");
        let with = |memory, work| Bounds::DEFAULT.with_memory(memory).with_work(work).budget();
        read(&mut with(memory, work)).unwrap();
        let spent = |mut budget: Budget| match read(&mut budget).map_err(Into::into) {
            Err(
                Error::Files(files::Error::Budget(spent))
                | Error::Labels(labels::Error::Budget(spent))
                | Error::OptionalContent(ocg::Error::Budget(spent))
                | Error::Outlines(outlines::Error::Budget(spent))
                | Error::Dest(dest::Error::Budget(spent)),
            ) => spent,
            Err(error) => panic!("{error:?}"),
            Ok(_) => panic!("read within less than it spends"),
        };
        let short = spent(with(memory - 1, work));
        assert!(matches!(short, BudgetExhausted::Memory { .. }), "{short:?}");
        let short = spent(with(memory, work - 1));
        assert!(matches!(short, BudgetExhausted::Work { .. }), "{short:?}");
    }

    /// A resolver that holds what a map does, and says why for each object
    /// it lists that doesn't read.
    pub(crate) struct Unreads {
        pub(crate) objects: BTreeMap<ObjectId, Object>,
        pub(crate) unread: BTreeMap<ObjectId, Why>,
    }

    impl<'m> Resolve<'m> for &'m Unreads {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
            match self.unread.get(&id) {
                Some(&why) => Err(Unreadable::new(id, why, format!("{id} R doesn't read"))),
                None => Ok(self.objects.get(&id)),
            }
        }
    }

    pub(crate) fn id(n: u32) -> ObjectId {
        ObjectId::new(n, 0)
    }

    /// Each write into a store reads the catalog at the number it's given
    /// whole, by the read triage, before it puts anything, and puts nothing
    /// where it fails: one that doesn't read for the caller's reason is its
    /// `Unreadable`; one the file damaged, none, another kind of object or
    /// a reference to the catalog is no catalog. Where it reads, each puts
    /// the catalog back changed at its own number, or for a page, the page
    /// tree's root.
    #[test]
    fn each_store_write_reads_the_catalog_by_the_triage_and_puts_nothing_where_it_fails() {
        use super::files::NewEmbeddedFile;
        use super::labels::{self, LabelRange};
        use super::viewer::{self, CatalogView};

        type Write = fn(&mut dyn ObjectStore, ObjectId) -> Result<(), Error>;
        let writes: [(&str, Write); 7] = [
            ("embedded file", |store, catalog| {
                let spec = NewEmbeddedFile::new("a.txt", 0);
                let budget = &mut Budget::default();
                spec.apply(store, catalog, b"a".to_vec(), budget)
                    .map(|_| ())
            }),
            ("append", |store, catalog| {
                let page = (store.reserve(), dict! { "Type" => Object::name("Page") });
                pages::append(store, catalog, vec![page])
            }),
            ("claim", |store, catalog| {
                let claims = xmp::Claims {
                    pdfua_part: Some("1".into()),
                    ..xmp::Claims::default()
                };
                xmp::claim(store, catalog, &claims).map(|_| ())
            }),
            ("metadata", |store, catalog| {
                xmp::set_metadata(store, catalog, &xmp::Metadata::default()).map(|_| ())
            }),
            ("outlines", |store, catalog| {
                let items = [outlines::OutlineNode::new("One")];
                outlines::set(store, catalog, &items).map(|_| ())
            }),
            ("labels", |store, catalog| {
                labels::set(store, catalog, &[LabelRange::new(0, None)])
            }),
            ("view", |store, catalog| {
                let view = CatalogView {
                    lang: Some("en".into()),
                    ..CatalogView::default()
                };
                viewer::set(store, catalog, &view)
            }),
        ];
        let tree =
            dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 0 };
        let objects = BTreeMap::from([
            (
                id(1),
                Object::from(dict! { "Type" => Object::name("Catalog"), "Pages" => id(3) }),
            ),
            (id(2), Object::from(id(1))),
            (id(3), Object::from(tree)),
            (id(4), Object::from(4)),
        ]);
        let unread = BTreeMap::from([
            (id(5), Why::Locked),
            (id(6), Why::Bounds),
            (id(7), Why::Damaged),
        ]);
        let file = Unreads { objects, unread };
        for (name, write) in writes {
            for (at, why) in [(5, Why::Locked), (6, Why::Bounds)] {
                let mut store = Overlay::new(&file, 9);
                let refused = write(&mut store, id(at)).unwrap_err();
                let Error::Unreadable(unreadable) = &refused else {
                    panic!("{name}, {why:?}: {refused:?}");
                };
                assert_eq!((unreadable.id, unreadable.why), (id(at), why), "{name}");
                assert!(store.into_puts().is_empty(), "{name}, {why:?}: nothing put");
            }
            // Damaged, absent, an integer, and a reference to the catalog.
            for at in [7, 8, 4, 2] {
                let mut store = Overlay::new(&file, 9);
                let refused = write(&mut store, id(at));
                assert_eq!(refused, Err(Error::NoCatalog(id(at))), "{name}, {at}");
                assert!(store.into_puts().is_empty(), "{name}, {at}: nothing put");
            }
            // The catalog put back changed, or for a page, the tree's root.
            let changed = if name == "append" { id(3) } else { id(1) };
            let mut store = Overlay::new(&file, 9);
            write(&mut store, id(1)).unwrap();
            assert!(
                store.lookup(changed).unwrap() != file.objects.get(&changed),
                "{name}"
            );
            assert!(store.into_puts().contains_key(&changed), "{name}");
        }
    }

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
        let spent = pdf_objects::limits::Bounds::DEFAULT
            .with_work(0)
            .budget()
            .charge_work(1)
            .unwrap_err();
        let said = |error: &dyn std::error::Error| chain(error).to_string();
        let each: [(Error, String, &str); 15] = [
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
            (files::Error::Budget(spent).into(), said(&spent), "Files"),
            (
                labels::Error::Unreadable(unread.clone()).into(),
                said(&unread),
                "Labels",
            ),
            (
                ocg::Error::Budget(spent).into(),
                said(&spent),
                "OptionalContent",
            ),
            (unread.clone().into(), said(&unread), "Unreadable"),
            (spent.into(), said(&spent), "Budget"),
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
}

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;
