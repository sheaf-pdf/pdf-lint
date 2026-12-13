//! The predicates in the model's cells, parsed, and evaluated where the
//! checked objects need them. The language is INTERNAL_GRAMMAR.md's
//! "Validation of predicates (declarative functions)": `fn:` functions,
//! fully bracketed `&&` and `||`, six comparisons, arithmetic, and keys,
//! `@` values and `::` paths from the object, its `parent::` or the
//! `trailer::`. What each function means is its "Predicates (declarative
//! functions)"; "Parameters to predicates" says any part of a predicate
//! may be indeterminable: a key the object lacks or has null, or a value
//! of a type the comparison can't use.
//!
//! [`SUPPORTED`] are the functions evaluated, all INTERNAL_GRAMMAR.md's
//! but `fn:IsFullyQualifiedFieldName`, which the embedded model's
//! corrections call. Any other comes to [`Truth::Unknown`], named: never
//! guessed, so that a checker can count a check an unknown predicate
//! stands in the way of as not made. Arithmetic is evaluated on numbers,
//! integers kept integers.
//!
//! A key the object lacks, or has null, is indeterminable, but for a
//! SpecialCase's or PossibleValues' `@Key` with a DefaultValue, which
//! stands in for it ([`Cx::defaults`]): "if both `/A` and `/B` are
//! optional and both had a DefaultValue [...] then this predicate would
//! always be determinable" ("Parameters to predicates"). As readers do:
//! qpdf takes an image without `/ImageMask` as no mask. Required and
//! IndirectReference take none: the model's author holds that a default
//! in a Required cell would hide a fault in the specification (upstream
//! issue #30). TestGrammar's `ReduceSCRow` takes defaults, and its
//! `ReducePVRow` doesn't.
//!
//! The version predicates, and `fn:Extension` with a statement, say when
//! the statement applies. Where it doesn't, it's vacant, and `&&` and `||`
//! go on without it, as TestGrammar's reduction does (its
//! `CPDFFile::ProcessPredicate`, Apache-2.0): `fn:IsPDFVersion(1.1,X) &&
//! fn:SinceVersion(1.7,Y)` is `Y` at 1.7 and asks nothing at 1.3. Each
//! column's reader says what a vacant predicate comes to there.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::hash::BuildHasher;
use std::num::ParseIntError;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

use pdf_color::Colorant;
use pdf_objects::access::{self, Fault};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Bounds, HOPS};
use pdf_objects::{
    Dict, Form, Object, ObjectId, Resolve, SmallBytes, Span, Str, Unreadable, Value, Version,
};
use rustc_hash::FxBuildHasher;

use crate::grammar::{At, Grammar, Table, Wrap, WrapFn, split, version};

/// The functions [`required`], [`holds`] and [`reference()`] evaluate;
/// `fn:RequiredValue` through [`required_value`]. Not `fn:IsFieldName`: the
/// model asks it, a partial field name, of a hide action's `/T`, which ISO
/// 32000-2 makes a fully qualified one, so that it would fail every hide
/// action naming a field below the top. The embedded model's corrections
/// put `fn:IsFullyQualifiedFieldName` in its place, which this crate
/// defines, not INTERNAL_GRAMMAR.md. `fn:NumberOfPages` and
/// `fn:PageProperty` read the pages a [`FileCx`] is given
/// ([`FileCx::pages`]), and can't be told without them;
/// `fn:FontHasLatinChars` reads what a [`FileCx`] is told of the fonts
/// ([`FileCx::latin`]), and can't be told without it. The colorant
/// functions read a colorant's name as pdf-color does ([`Colorant::of`]).
pub const SUPPORTED: &[&str] = &[
    "fn:AlwaysUnencrypted",
    "fn:ArrayLength",
    "fn:ArraySortAscending",
    "fn:BeforeVersion",
    "fn:BitClear",
    "fn:BitSet",
    "fn:BitsClear",
    "fn:BitsSet",
    "fn:Contains",
    "fn:Deprecated",
    "fn:Eval",
    "fn:Extension",
    "fn:FileSize",
    "fn:FontHasLatinChars",
    "fn:HasProcessColorants",
    "fn:HasSpotColorants",
    "fn:Ignore",
    "fn:ImageIsStructContentItem",
    "fn:InKeyMap",
    "fn:InNameTree",
    "fn:IsFullyQualifiedFieldName",
    "fn:IsHexString",
    "fn:IsMeaningful",
    "fn:IsPDFTagged",
    "fn:IsPDFVersion",
    "fn:IsPresent",
    "fn:IsRequired",
    "fn:KeyNameIsColorant",
    "fn:MustBeDirect",
    "fn:MustBeIndirect",
    "fn:NoCycle",
    "fn:Not",
    "fn:NotStandard14Font",
    "fn:NumberOfPages",
    "fn:PageContainsStructContentItems",
    "fn:PageProperty",
    "fn:RectHeight",
    "fn:RectWidth",
    "fn:RequiredValue",
    "fn:SinceVersion",
    "fn:StringLength",
];

/// The standard 14 fonts' names (ISO 32000-2, 9.6.2.2), which
/// `fn:NotStandard14Font` reads.
pub const STANDARD_14: [&str; 14] = [
    "Courier",
    "Courier-Bold",
    "Courier-Oblique",
    "Courier-BoldOblique",
    "Helvetica",
    "Helvetica-Bold",
    "Helvetica-Oblique",
    "Helvetica-BoldOblique",
    "Times-Roman",
    "Times-Bold",
    "Times-Italic",
    "Times-BoldItalic",
    "Symbol",
    "ZapfDingbats",
];

/// How deep a predicate may nest, in brackets and calls. The model's
/// deepest is 5 brackets deep (the census test prints it).
pub(crate) const DEPTH: usize = 32;

/// How deep a name tree's `/Kids` are read below its root
/// (`fn:InNameTree`): a number of ours (kind 4, as
/// [`pdf_objects::limits`] has the kinds), deeper than pdf-semantics'
/// own (32), as the predicates ask of keys a deeper tree may hold. The
/// walk is iterative, and each node and each `/Kids` and `/Names` array is
/// read once however many nodes hold it, so how deep it goes costs nothing
/// its nodes and the file's arrays don't: those are the work of the
/// file's [`Bounds`] ([`FileCx::bounds`]).
pub const TREE_DEPTH: usize = 2048;

/// How deep the form's fields are read below `/Fields`, an array and a
/// field each a level (`fn:IsFullyQualifiedFieldName`): a number of ours
/// (kind 4). Each node is read once, so how deep it goes costs nothing its
/// nodes don't but the longer names it makes, which the memory of the
/// file's [`Bounds`] bounds.
pub const FIELD_DEPTH: usize = 2048;

/// How deep the structure tree is read below its root, an array and an
/// element each a level (`fn:ImageIsStructContentItem`,
/// `fn:PageContainsStructContentItems`): a number of ours (kind 4).
pub const STRUCTURE_DEPTH: usize = 8192;

/// How deep a file's trees are read, as a value of the crate's own: a
/// [`FileCx`] reads under [`Caps::DEFAULT`], and the crate's tests and
/// fuzz body set them small to reach what's past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`TREE_DEPTH`].
    pub(crate) tree_depth: usize,
    /// [`FIELD_DEPTH`].
    pub(crate) field_depth: usize,
    /// [`STRUCTURE_DEPTH`].
    pub(crate) structure_depth: usize,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        tree_depth: TREE_DEPTH,
        field_depth: FIELD_DEPTH,
        structure_depth: STRUCTURE_DEPTH,
    };
}

/// How near two numbers are equal: TestGrammar's `ArlNumberTolerance`,
/// half the fifth digit old PDF specifications recommended.
pub const TOLERANCE: f64 = 0.000005;

const AND: &str = " && ";
const OR: &str = " || ";

/// A predicate, or a part of one.
///
/// Not exhaustive: the language is upstream's, which may grow a form, so a
/// match on it takes a wildcard, and a form more is a minor release.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Expr {
    /// `fn:Name(a,b)`: the function, `fn:` and all, and its arguments,
    /// none, one or two.
    Call(String, Vec<Expr>),
    /// `(e)`.
    Group(Box<Expr>),
    /// `a && b && c`.
    And(Vec<Expr>),
    /// `a || b || c`.
    Or(Vec<Expr>),
    /// `a==b`, `a<=b`.
    Cmp(Cmp, Box<Expr>, Box<Expr>),
    /// `a+b`, `a - b`, `a * b`, `a mod b`, as written: evaluated with `*`
    /// and `mod` before `+` and `-`, each left to right.
    Arith(Box<Expr>, Vec<(Arith, Expr)>),
    /// A key, a path, or the value at one: `Key`, `A::B`, `@Key`, `*`. A
    /// bare word compared with a value is a name (`@Type==Template`).
    Path(Path),
    /// An integer: `3`, `-1`.
    Int(i64),
    /// A real as written: `1.5` is also a PDF version.
    Real(String),
    /// `'text'`.
    Str(String),
    /// `true` or `false`.
    Bool(bool),
    /// `null`.
    Null,
}

/// A comparison.
///
/// Exhaustive on purpose: these are the six a comparison can be, each its
/// own question of an order, so a match on the six is checked by the
/// compiler; another would be a breaking release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
}

/// An arithmetic operator.
///
/// Not exhaustive: the language's operators are upstream's, which may add
/// one, so a match on them takes a wildcard, and an operator more is a
/// minor release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Arith {
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `mod`, the remainder.
    Mod,
}

/// A path through objects: keys and array indices between `::`, the
/// last maybe `@`, the value there (INTERNAL_GRAMMAR.md, "Validation of
/// predicates").
///
/// Not exhaustive: read by its fields, and never built outside this crate
/// ([`parse`] makes it), so a field more is a minor release.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Path {
    /// Where it starts.
    pub base: Base,
    /// The keys and indices it goes through. `*` (or a repeating row's
    /// `1*`) first is the row's own value, as in `@*`; `*` last after
    /// others is any entry.
    pub keys: Vec<String>,
    /// Whether it's the value at the path (`@Key`) rather than the key.
    pub value: bool,
    /// As written.
    pub text: String,
}

/// Where a path starts.
///
/// Not exhaustive: the language is upstream's, which may start a path
/// elsewhere, so a match on it takes a wildcard, and a start more is a
/// minor release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Base {
    /// The object the row is in.
    Here,
    /// The object `n` steps back on the walk's way to it: `parent::` is 1.
    Parent(usize),
    /// The trailer. `trailer::Catalog` is `trailer::Root`, which `keys`
    /// has.
    Trailer,
}

/// What a predicate comes to.
///
/// Exhaustive on purpose: a predicate holds, doesn't, or can't be told,
/// and a checker counts each its own way, so a match on the three is
/// checked by the compiler; a fourth would be a breaking release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Truth {
    /// It holds.
    True,
    /// It doesn't.
    False,
    /// It can't be told, for the first thing in the way: a function the
    /// evaluator doesn't support (`fn:BitsClear`), or a value it can't read
    /// (`@Type`, which the object lacks, with no default to stand in); or
    /// the text, as written, where it doesn't parse or isn't the call its
    /// cell asks for, an empty one as `an empty predicate`. Never empty.
    Unknown(String),
}

/// What every row of one file is evaluated in: the trailer, the version,
/// how a reference resolves (`R`, any [`Resolve`]), the file's length and
/// the extensions it's checked under, and the model the rows are of, when
/// it's given one ([`FileCx::grammar`]), which keeps their predicates
/// parsed; and what the predicates read of the file as a whole (its name
/// trees' keys, its structure tree's content items, its form's fields'
/// names), read under the bounds it's given ([`FileCx::bounds`]) and kept
/// inside it once read, the first kept where two threads read one at
/// once. [`FileCx::at`] makes a row's [`Cx`] from it. It's shared
/// across threads when its resolver is `Sync`, each thread making its
/// rows' [`Cx`]s there.
///
/// Its type names its resolver: one made from a closure
/// ([`pdf_objects::resolve_fn`]) is of its wrapper's type, and one over a
/// map, a document or a reading of that reference's. `FileCx<'a>`, the
/// default, is one over any resolver, a `dyn Resolve`, as a [`Cx`] reads
/// through it: so `&FileCx` in a signature takes a reference to one over
/// any resolver. It isn't kept so by value: one kept is kept by its
/// resolver's type, or boxed (`Box<FileCx>`).
///
/// An object its resolver gives none for is null to the predicates, as
/// one the file hasn't is (ISO 32000-2, 7.3.10), whatever the reason: over
/// a reading by position, one whose bytes the source failed to give is
/// null in that row, and missing from the form's fields and the structure
/// tree read then, which are kept so. pdf-structure's
/// `Reading::failed_resolves` counts those, for a caller to learn that some
/// were. They're read so on purpose: a predicate judges one row's value as
/// the file gives it, and a reference that doesn't read is told once, where
/// the walk that reads the file meets it (pdf-lint's `unresolved`), not
/// again, or left unjudged, by each row whose predicate passes through it.
/// `fn:InNameTree` alone asks why (`Resolve::resolve`), of each
/// reference on the way to its name tree and in it, the row's own value
/// aside: where one doesn't read, by a cap, a password, damage or the
/// source, or a chain of references runs past those a value is followed
/// through ([`HOPS`]), or loops, the tree isn't read whole, as pdf-semantics' `tree::names` has
/// it, and a key its readable part doesn't hold is unknown, not false. A
/// tree is kept as it was read, not whole for a source's failure too, as
/// what a `FileCx` reads once isn't read again for each row that asks: a
/// caller whose source may give the bytes if asked again asks through
/// another `FileCx`.
///
/// Those it keeps know an object by where it was written and by its
/// number, so the spans of the objects it's given, and of those its
/// resolver gives, are places in one file's bytes: an object copied from
/// another file keeps the span it had there, which can be another object's
/// here, so a copy is given its number, or its spans are dropped
/// ([`Object::unplace`]). Over a document of several files' objects, then,
/// its indirect objects are told apart by their numbers.
pub struct FileCx<'a, R: ?Sized = dyn Resolve<'a> + 'a> {
    /// The trailer as written (`trailer::`).
    trailer: &'a Dict,
    /// The file's version: its header's, or its catalog's `/Version` when
    /// later.
    version: Version,
    /// The file's length in bytes, when the reader knows (`fn:FileSize`).
    size: Option<usize>,
    /// The extensions the file is checked under, as the model names them
    /// (`fn:Extension`).
    extensions: &'a BTreeSet<String>,
    /// The file's name trees' keys, as `fn:InNameTree` reads them: each
    /// tree once.
    trees: Trees,
    /// The structure tree's content items, as `fn:ImageIsStructContentItem`
    /// and `fn:PageContainsStructContentItems` read them: once.
    structure: Structure,
    /// The form's fields' fully qualified names, as
    /// `fn:IsFullyQualifiedFieldName` reads them: once.
    fields: Fields,
    /// The file's pages' dictionaries, in order, as `fn:NumberOfPages` and
    /// `fn:PageProperty` read them, when given ([`FileCx::pages`]).
    pages: Option<&'a [&'a Dict]>,
    /// Which font descriptors' fonts have Latin characters, as
    /// `fn:FontHasLatinChars` reads them, when given ([`FileCx::latin`]).
    latin: Option<&'a Latin>,
    /// The model whose rows' predicates it's asked, which parses each once,
    /// when given ([`FileCx::grammar`]).
    grammar: Option<&'a Grammar>,
    /// The bounds its trees are read under ([`FileCx::bounds`]), each
    /// walk a budget of its own of them.
    bounds: Bounds,
    /// How deep its trees are read: the constants, but in the crate's own
    /// tests and fuzz body.
    caps: Caps,
    /// An indirect object; none for one the file hasn't, which is null
    /// (ISO 32000-2, 7.3.10). Last, so that a `FileCx` of any resolver is
    /// read through one of `dyn Resolve` ([`Cx`]'s).
    resolve: R,
}

/// The extensions a file is checked under when [`FileCx::extensions`]
/// gives none.
static NO_EXTENSIONS: BTreeSet<String> = BTreeSet::new();

impl<'a, R: Resolve<'a>> FileCx<'a, R> {
    /// A file of `trailer` at `version`, whose references `resolve` gives
    /// the objects of; of no known length, checked under no extension, its
    /// trees read under [`Bounds::DEFAULT`].
    #[must_use]
    pub fn new(trailer: &'a Dict, version: Version, resolve: R) -> FileCx<'a, R> {
        FileCx {
            trailer,
            version,
            size: None,
            extensions: &NO_EXTENSIONS,
            trees: Trees::default(),
            structure: Structure::default(),
            fields: Fields::default(),
            pages: None,
            latin: None,
            grammar: None,
            bounds: Bounds::DEFAULT,
            caps: Caps::DEFAULT,
            resolve,
        }
    }

    /// The file's length in bytes, when the reader knows (`fn:FileSize`).
    #[must_use = "it gives the FileCx back, with the length"]
    pub fn size(mut self, size: Option<usize>) -> FileCx<'a, R> {
        self.size = size;
        self
    }

    /// The extensions it's checked under, as the model names them
    /// (`fn:Extension`).
    #[must_use = "it gives the FileCx back, with the extensions"]
    pub fn extensions(mut self, extensions: &'a BTreeSet<String>) -> FileCx<'a, R> {
        self.extensions = extensions;
        self
    }

    /// The file's pages, in order, as ISO 32000-2 numbers them (7.7.3):
    /// what `fn:NumberOfPages()` counts and `fn:PageProperty` reads, each
    /// page's dictionary as its resolver gives it, so that a reference to a
    /// page is known as the page it names. Unless given, neither can be
    /// told. A page tree's walk gives them, as pdf-semantics' `pages` does
    /// by ISO's rules.
    #[must_use = "it gives the FileCx back, with the pages"]
    pub fn pages(mut self, pages: &'a [&'a Dict]) -> FileCx<'a, R> {
        self.pages = Some(pages);
        self
    }

    /// What `fn:FontHasLatinChars()` reads: which font descriptors' fonts
    /// have Latin characters ([`Latin`]), as only a reader of the fonts can
    /// say. Unless given, it can't be told.
    #[must_use = "it gives the FileCx back, with what's said of the fonts"]
    pub fn latin(mut self, latin: &'a Latin) -> FileCx<'a, R> {
        self.latin = Some(latin);
        self
    }

    /// The model whose rows' cells it's asked of: each predicate in them is
    /// then parsed once, the first time a `FileCx` given the model asks,
    /// and kept with the model for every file and thread after, where
    /// unless given each is parsed every time it's asked. The answers are
    /// the same either way. The model keeps every text asked through a
    /// `FileCx` given it, first come, a caller's own as well as its rows'
    /// cells, up to as many as it has rows, near enough, more than its
    /// rows' cells hold: past that, a text it hasn't is parsed every time,
    /// and not kept. So a caller's own texts take room from the rows', and
    /// are kept as long as the model is: [`Grammar::embedded`]'s, for the
    /// process, shared by every file and thread.
    #[must_use = "it gives the FileCx back, with the model"]
    pub fn grammar(mut self, grammar: &'a Grammar) -> FileCx<'a, R> {
        self.grammar = Some(grammar);
        self
    }

    /// The bounds the file's trees are read under, which the predicates
    /// that read a tree read: each walk it keeps the result of, a name
    /// tree's, the form's fields' or the structure tree's, is a call with a
    /// budget of its own of them ([`Bounds::budget`]), spending a unit of
    /// work a node it reads (and a kid of an array of the structure tree's
    /// read again under another page), and of memory the bytes of each
    /// field's fully qualified name before it's made and what reading an
    /// array again holds (its entry under the page, its kids to be read).
    /// Past them, what's left isn't read, and a key, a name or an item the
    /// part read doesn't hold is unknown, never false; so it is past how
    /// deep each tree is read ([`TREE_DEPTH`], [`FIELD_DEPTH`],
    /// [`STRUCTURE_DEPTH`]). Unless given, [`Bounds::DEFAULT`].
    #[must_use = "it gives the FileCx back, with the bounds"]
    pub fn bounds(mut self, bounds: Bounds) -> FileCx<'a, R> {
        self.bounds = bounds;
        self
    }

    /// How deep its trees are read, set small by the crate's own tests and
    /// fuzz body.
    #[cfg(any(test, fuzzing))]
    #[must_use]
    pub(crate) fn caps(mut self, caps: Caps) -> FileCx<'a, R> {
        self.caps = caps;
        self
    }

    /// The row at `at` in `container`, the dictionary, array or stream its
    /// value is in: reached through no parents, with no defaults, and of
    /// no number, until [`Cx::parents`], [`Cx::defaults`] and [`Cx::id`]
    /// say.
    #[must_use]
    pub fn at<'c>(&'c self, container: &'c Object, at: At<'c>) -> Cx<'c, 'a>
    where
        R: 'c,
    {
        Cx {
            file: self,
            container,
            id: None,
            at,
            parents: &[],
            defaults: None,
        }
    }
}

/// One over any resolver, as `&FileCx` in a signature takes it.
impl<'a> FileCx<'a> {
    /// The row at `at` in `container`, as one over its resolver's own type
    /// makes it.
    #[must_use]
    pub fn at<'c>(&'c self, container: &'c Object, at: At<'c>) -> Cx<'c, 'a> {
        Cx {
            file: self,
            container,
            id: None,
            at,
            parents: &[],
            defaults: None,
        }
    }
}

/// What's read the same whatever its resolver.
impl<R: ?Sized> FileCx<'_, R> {
    /// A SinceVersion cell read as [`since`] reads it, under the extensions
    /// the file's checked under ([`FileCx::extensions`]), and through its
    /// model when it's given one ([`FileCx::grammar`]). The file's own: it
    /// says another where another file is checked under other extensions.
    #[must_use]
    pub fn since(&self, cell: &str) -> Since {
        since_in(cell, self.extensions, self.grammar)
    }
}

/// Its parts but its resolver, which needn't be one that can be shown,
/// and none of the file's values, which may be decrypted: the trailer by
/// its count of entries, and what it keeps of the file's trees (the name
/// trees' keys, the structure tree's content items, the fields' names) by
/// their counts; the pages by their count, and the model by its digest.
impl<R: ?Sized> fmt::Debug for FileCx<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileCx")
            .field("trailer", &format_args!("{} entries", self.trailer.len()))
            .field("version", &self.version)
            .field("size", &self.size)
            .field("extensions", &self.extensions)
            .field("trees", &self.trees)
            .field("structure", &self.structure)
            .field("fields", &self.fields)
            .field("pages", &self.pages.map(<[_]>::len))
            .field("latin", &self.latin.is_some())
            .field("grammar", &self.grammar.map(Grammar::digest))
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}

/// Which font descriptors' fonts have Latin characters, as
/// `fn:FontHasLatinChars()` reads them (ISO 32000-2, 9.8.1, Table 120's
/// `/CapHeight`): what only a reader of the fonts can say, given for each
/// descriptor it's said of, known by its number, else by where it was
/// written, as the structure tree's content items are. Of one it isn't said
/// of, the function can't be told. A [`FileCx`] reads it where it's given
/// ([`FileCx::latin`]), so it serves one file.
#[derive(Debug, Clone, Default)]
pub struct Latin {
    /// What's said of those that are indirect objects, by number.
    ids: HashMap<ObjectId, bool>,
    /// What's said of those written directly, by where they were written.
    spans: HashMap<Span, bool>,
}

impl Latin {
    /// Says whether the font of the descriptor that's object `id`, by its
    /// number alone, or without one of that written at `at`, has Latin
    /// characters, as [`Latin::get`] finds it; said of twice, it has where
    /// either says so. Of one of no number that has no span, built in
    /// memory, nothing is said, as it can't be found again.
    pub fn insert(&mut self, id: Option<ObjectId>, at: Option<Span>, latin: bool) {
        let said = match (id, at) {
            (Some(id), _) => self.ids.entry(id).or_insert(false),
            (None, Some(at)) => self.spans.entry(at).or_insert(false),
            (None, None) => return,
        };
        *said |= latin;
    }

    /// What's said of the descriptor that's object `id`, by its number
    /// alone, or without one of that written at `at`; none where nothing
    /// is.
    #[must_use]
    pub fn get(&self, id: Option<ObjectId>, at: Option<Span>) -> Option<bool> {
        match (id, at) {
            (Some(id), _) => self.ids.get(&id).copied(),
            (None, Some(at)) => self.spans.get(&at).copied(),
            (None, None) => None,
        }
    }
}

/// What a predicate is evaluated in: the row's place, the walk's way to
/// it, and its file's [`FileCx`], which makes it ([`FileCx::at`]). Small,
/// and made for each row.
#[derive(Clone, Copy)]
pub struct Cx<'c, 'a> {
    /// The file, its resolver whichever it is.
    file: &'c FileCx<'a, dyn Resolve<'a> + 'c>,
    /// The dictionary, array or stream the row's value is in.
    container: &'c Object,
    /// The indirect object the container is, when the caller says.
    id: Option<ObjectId>,
    /// Where in it: the key or element the row matched.
    at: At<'c>,
    /// The objects the walk came through to `container`, nearest first.
    parents: &'c [&'c Object],
    /// The container's table, for its DefaultValues.
    defaults: Option<&'c Table>,
}

impl<'c, 'a> Cx<'c, 'a> {
    /// The objects the walk came through to the container, nearest first
    /// (`parent::`).
    #[must_use = "a Cx is a copy: it gives a new one, with the parents"]
    pub fn parents(mut self, parents: &'c [&'c Object]) -> Cx<'c, 'a> {
        self.parents = parents;
        self
    }

    /// The container's table, whose DefaultValues stand in for a key the
    /// container lacks or has null, read as `@Key` (`@ImageMask`): given
    /// for SpecialCase and PossibleValues, none for the other columns.
    #[must_use = "a Cx is a copy: it gives a new one, with the defaults"]
    pub fn defaults(mut self, table: Option<&'c Table>) -> Cx<'c, 'a> {
        self.defaults = table;
        self
    }

    /// The number of the indirect object the container is, not one it's
    /// written inside: `fn:ImageIsStructContentItem`,
    /// `fn:PageContainsStructContentItems` and `fn:NoCycle` know it by that
    /// alone, where without one they know it by where it was written. So
    /// one built in memory, or edited, which has no span, is still known,
    /// and one whose bytes are another object's too, as an object stream's
    /// header can start two of its objects at one offset, is told apart
    /// from it.
    #[must_use = "a Cx is a copy: it gives a new one, with the number"]
    pub fn id(mut self, id: ObjectId) -> Cx<'c, 'a> {
        self.id = Some(id);
        self
    }

    /// The dictionary, array or stream the row's value is in.
    /// `fn:ImageIsStructContentItem` and `fn:PageContainsStructContentItems`
    /// know it as the objects the structure tree points at are known: by
    /// its number when [`Cx::id`] gives it, and else by where it was
    /// written, its span; not by where it's kept, so a copy is known as the
    /// object it copies while it has its span or its number.
    #[must_use]
    pub fn container(&self) -> &'c Object {
        self.container
    }

    /// Where in the container the row is: the key or element it matched,
    /// which `@*` and `@1*` read.
    #[must_use]
    pub fn at(&self) -> At<'c> {
        self.at
    }
}

/// Its row's place: the container and each parent by kind and where it
/// was written, the number [`Cx::id`] gives, the key or element, and the
/// defaults' table by name; not their values, which are the file's and may
/// be decrypted, nor its file.
impl fmt::Debug for Cx<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parents: Vec<Shape> = self.parents.iter().map(|&parent| Shape(parent)).collect();
        f.debug_struct("Cx")
            .field("container", &Shape(self.container))
            .field("id", &self.id)
            .field("at", &self.at)
            .field("parents", &parents)
            .field("defaults", &self.defaults.map(|table| &table.name))
            .finish_non_exhaustive()
    }
}

/// An object as a `Debug` that holds none of a file's values shows it: its
/// kind, as [`Value`] names it, and where it was written.
struct Shape<'o>(&'o Object);

impl fmt::Debug for Shape<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.0.value() {
            Value::Null => "Null",
            Value::Bool(_) => "Bool",
            Value::Integer(_) => "Integer",
            Value::Real(_) => "Real",
            Value::Name(_) => "Name",
            Value::String(..) => "String",
            Value::Array(_) => "Array",
            Value::Dict(_) => "Dict",
            Value::Stream(_) => "Stream",
            Value::Ref(_) => "Ref",
        };
        f.debug_struct(kind).field("at", &self.0.at()).finish()
    }
}

/// The interactive form's fields' fully qualified names, kept once read,
/// the first kept where two threads read them at once.
#[derive(Default)]
struct Fields(OnceLock<Names>);

/// The names once read, as [`Names`] shows them; none before.
impl fmt::Debug for Fields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.get().fmt(f)
    }
}

/// Fields' fully qualified names, as text, and whether they're all of
/// them: every field read, and every partial name a string whose text
/// the reader gave.
struct Names {
    names: HashSet<Arc<str>>,
    whole: bool,
}

/// How many names, and whether they're all; not the names, which are the
/// file's strings.
impl fmt::Debug for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Names")
            .field("names", &self.names.len())
            .field("whole", &self.whole)
            .finish()
    }
}

/// The structure tree's content items, kept once read, the first kept
/// where two threads read them at once. It knows the
/// objects it found by where they were written, or their numbers
/// ([`Known`]), so it serves one file.
#[derive(Default)]
struct Structure(OnceLock<Items>);

/// The items once read, as [`Items`] shows them; none before.
impl fmt::Debug for Structure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.get().fmt(f)
    }
}

/// What the structure tree says of its content items (ISO 32000-2,
/// 14.7.5): the objects its object references (OBJR) point at, and the
/// pages its marked-content items are on.
#[derive(Debug)]
struct Items {
    objects: Objects,
    pages: Objects,
}

/// The objects content items of one kind name, each as it's [`Known`],
/// and whether they're all of them.
struct Objects {
    /// The numbers of those named by reference.
    ids: HashSet<ObjectId>,
    /// Where they were written, those the reader placed.
    spans: HashSet<Span>,
    /// Whether one the reader didn't place.
    unplaced: bool,
    /// Whether they're all of them: every node read, and every item's
    /// object found.
    whole: bool,
}

/// How many of each, and whether they're all; not the numbers and places
/// themselves, which may be many.
impl fmt::Debug for Objects {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Objects")
            .field("ids", &self.ids.len())
            .field("spans", &self.spans.len())
            .field("unplaced", &self.unplaced)
            .field("whole", &self.whole)
            .finish()
    }
}

impl Objects {
    /// None yet, and all of them.
    fn new() -> Objects {
        Objects {
            ids: HashSet::new(),
            spans: HashSet::new(),
            unplaced: false,
            whole: true,
        }
    }

    /// One more, as it's known.
    fn insert(&mut self, object: Known) {
        self.ids.extend(object.id);
        match object.at {
            Some(at) => {
                self.spans.insert(at);
            }
            None => self.unplaced = true,
        }
    }

    /// Whether `object` is one of them. An indirect object, by its number
    /// alone: it is when one has that number, and else isn't, as one
    /// written directly never is an indirect object. Without a number, by
    /// where it was written: it is when one was written there; it isn't
    /// when there are none, or it and each of them were placed, elsewhere;
    /// else it can't be told, none.
    fn has(&self, object: Known) -> Option<bool> {
        if let Some(id) = object.id {
            return Some(self.ids.contains(&id));
        }
        let none = self.ids.is_empty() && self.spans.is_empty() && !self.unplaced;
        match object.at {
            Some(at) if self.spans.contains(&at) => Some(true),
            Some(_) if !self.unplaced => Some(false),
            _ => none.then_some(false),
        }
    }
}

/// An object as the structure tree's content items and the name trees'
/// roots are known: by where it was written, and by its number when it's
/// an indirect object. Either may be unknown: an object built in memory,
/// or edited, has no span, and one written directly, no number. Two
/// objects of a file never share a number, but may share a span, as an
/// object stream's header can start two of its objects at one offset, or
/// one inside another; so where there's a number, it says. Not by where
/// it's kept, which a lazy reader needn't keep the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Known {
    at: Option<Span>,
    id: Option<ObjectId>,
}

/// The keys of a file's name trees, each kept once read, the first kept
/// where two threads read one at once, by the tree's root,
/// the object its own entry comes to, as it's [`Known`]: where it was
/// written and the number of the object its entry's references end at
/// ([`entry_id`]), both, so that two roots written at one span are kept
/// apart by their numbers; so it serves one file. A root known by neither
/// is read each time it's asked of. Not by where it's kept: a root in a
/// container given for a row may be dropped after it, and another root
/// take its place.
#[derive(Default)]
struct Trees(Mutex<HashMap<Known, Arc<Tree>>>);

/// Each tree kept, as [`Tree`] shows it, in no order; `<locked>` while a
/// thread reads them, as std's `Mutex` shows itself.
impl fmt::Debug for Trees {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.try_lock() {
            Ok(trees) => f.debug_list().entries(trees.values()).finish(),
            Err(TryLockError::Poisoned(trees)) => {
                f.debug_list().entries(trees.get_ref().values()).finish()
            }
            Err(TryLockError::WouldBlock) => f.write_str("<locked>"),
        }
    }
}

impl Trees {
    /// The trees read so far. A map that a panic poisoned is read as it
    /// is: a tree is stored whole, or not at all.
    fn lock(&self) -> MutexGuard<'_, HashMap<Known, Arc<Tree>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A name tree's keys, and whether they're all of them: every node read,
/// and every key a string whose bytes the reader gave.
struct Tree {
    keys: HashSet<SmallBytes>,
    whole: bool,
}

/// How many keys, and whether they're all; not the keys, which are the
/// file's strings.
impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tree")
            .field("keys", &self.keys.len())
            .field("whole", &self.whole)
            .finish()
    }
}

/// What a type's IndirectReference cell asks of its value.
///
/// Exhaustive on purpose: a value is asked to be direct, indirect or
/// either, or what's asked can't be told, so a match on the four is
/// checked by the compiler; another would be a breaking release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// That it be direct.
    Direct,
    /// That it be an indirect reference.
    Indirect,
    /// Nothing.
    Either,
    /// It can't be told, as [`Truth::Unknown`].
    Unknown(String),
}

/// When a key came in: its SinceVersion cell.
///
/// Exhaustive on purpose: a key came in with a version or an extension,
/// or its cell can't be read, so a match on the three is checked by the
/// compiler; another would be a breaking release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    /// In this version.
    In(Version),
    /// With this extension, and in no version, the file not being checked
    /// under it (not among the extensions [`since`] is given).
    Extension(String),
    /// A cell the reader doesn't read, as written, an empty one as `an
    /// empty predicate`.
    Unknown(String),
}

/// What the version predicates around a type, a value or a link make of
/// it at a file's version.
///
/// Exhaustive on purpose: an item is let in, let in and deprecated, or
/// kept out, so a match on the three is checked by the compiler; another
/// would be a breaking release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Allowed at the file's version, under its extensions.
    Allowed,
    /// Allowed, and deprecated from this version, which the file's is at
    /// or past.
    AllowedDeprecated(Version),
    /// Not at the file's version, or not under its extensions: as if the
    /// model hadn't it.
    Excluded,
}

/// The Required cell (INTERNAL_GRAMMAR.md, "Column 5 - Required"): `TRUE`,
/// `FALSE`, or `fn:IsRequired(cond)`, required when `cond` is true and
/// optional when it's false, or when nothing in it applies at the file's
/// version.
#[must_use]
pub fn required(cell: &str, cx: &Cx) -> Truth {
    match cell {
        "TRUE" => return Truth::True,
        "FALSE" => return Truth::False,
        _ => {}
    }
    let expr = parsed(cell, cx.file.grammar);
    let Ok(Expr::Call(f, args)) = &*expr else {
        return Truth::Unknown(unknown_by(cell));
    };
    match (f.as_str(), &args[..]) {
        ("fn:IsRequired", [cond]) => truth(cond, cx).truth(false),
        _ => Truth::Unknown(unknown_by(cell)),
    }
}

/// Whether a value meets a predicate: its SpecialCase (INTERNAL_GRAMMAR.md,
/// "Column 10 - SpecialCase": true valid, false invalid), or an `fn:Eval`
/// among its PossibleValues. Met when nothing in it applies at the file's
/// version.
#[must_use]
pub fn holds(text: &str, cx: &Cx) -> Truth {
    match &*parsed(text, cx.file.grammar) {
        Ok(expr) => truth(expr, cx).truth(true),
        Err(_) => Truth::Unknown(unknown_by(text)),
    }
}

/// What a type's IndirectReference cell asks (INTERNAL_GRAMMAR.md, "Column
/// 6 - IndirectReference"): `TRUE` an indirect reference, `FALSE` nothing,
/// `fn:MustBeDirect()` and `fn:MustBeIndirect()` that it be direct or
/// indirect, and with a condition, that when it holds; when it doesn't, or
/// nothing in it applies at the file's version, nothing.
#[must_use]
pub fn reference(cell: &str, cx: &Cx) -> Reference {
    match cell {
        "TRUE" => return Reference::Indirect,
        "FALSE" => return Reference::Either,
        _ => {}
    }
    let expr = parsed(cell, cx.file.grammar);
    let Ok(Expr::Call(f, args)) = &*expr else {
        return Reference::Unknown(unknown_by(cell));
    };
    let must = match f.as_str() {
        "fn:MustBeDirect" => Reference::Direct,
        "fn:MustBeIndirect" => Reference::Indirect,
        _ => return Reference::Unknown(unknown_by(cell)),
    };
    let applies = match &args[..] {
        [] => Tri::Is(true),
        [cond] => truth(cond, cx),
        _ => return Reference::Unknown(unknown_by(cell)),
    };
    match applies {
        Tri::Is(true) => must,
        Tri::Is(false) | Tri::Vacant => Reference::Either,
        Tri::Unknown(why) => Reference::Unknown(why),
    }
}

/// The SinceVersion cell read (INTERNAL_GRAMMAR.md, "Column 3 -
/// SinceVersion"), under `extensions`: a version; `fn:Extension(X)` or
/// `fn:Extension(X,v)`, an extension's, in every version or from `v` when
/// X is one of `extensions`; or `fn:Eval(fn:Extension(X,v) || w)`, an
/// extension's from `v` and standard from `w`, the earlier of the two
/// when X is one of `extensions`, else `w` (TestGrammar without X in its
/// `--extensions`). [`FileCx::since`] reads it under a file's extensions.
#[must_use]
pub fn since(cell: &str, extensions: &BTreeSet<String>) -> Since {
    since_in(cell, extensions, None)
}

/// [`since`], parsing as `grammar` keeps its rows' predicates, when given.
fn since_in(cell: &str, extensions: &BTreeSet<String>, grammar: Option<&Grammar>) -> Since {
    if let Some(v) = version(cell) {
        return Since::In(v);
    }
    let unread = || Since::Unknown(unknown_by(cell));
    let expr = parsed(cell, grammar);
    let Ok(Expr::Call(f, args)) = &*expr else {
        return unread();
    };
    let under = |name: &Path| extensions.contains(&name.text);
    match (f.as_str(), &args[..]) {
        ("fn:Extension", [Expr::Path(name)]) if under(name) => Since::In(Version::new(1, 0)),
        ("fn:Extension", [Expr::Path(name)]) => Since::Extension(name.text.clone()),
        ("fn:Extension", [Expr::Path(name), Expr::Real(v)]) => match version(v) {
            Some(v) if under(name) => Since::In(v),
            Some(_) => Since::Extension(name.text.clone()),
            None => unread(),
        },
        ("fn:Eval", [Expr::Or(items)]) => match &items[..] {
            [Expr::Call(g, inner), Expr::Real(w)] if g == "fn:Extension" => {
                let Some(w) = version(w) else {
                    return unread();
                };
                match &inner[..] {
                    [Expr::Path(name), Expr::Real(v)] if under(name) => {
                        version(v).map_or_else(unread, |v| Since::In(v.min(w)))
                    }
                    _ => Since::In(w),
                }
            }
            _ => unread(),
        },
        _ => unread(),
    }
}

/// `wraps` at the file's version: `fn:SinceVersion`, `fn:BeforeVersion`
/// and `fn:IsPDFVersion` let the item in at their versions only;
/// `fn:Deprecated(v,X)` lets it in at every version, deprecated from `v`
/// on (INTERNAL_GRAMMAR.md, "Predicates (declarative functions)":
/// deprecation "is allowed/permitted but is strongly recommended
/// against"); and `fn:Extension` lets it in under one of `extensions`
/// only.
#[must_use]
pub fn gate(wraps: &[Wrap], file: Version, extensions: &BTreeSet<String>) -> Gate {
    let mut deprecated: Option<Version> = None;
    for wrap in wraps {
        // The loader takes no wrap whose version doesn't read.
        let allowed = match (wrap.func, version(&wrap.arg)) {
            (WrapFn::SinceVersion, Some(v)) => file >= v,
            (WrapFn::BeforeVersion, Some(v)) => file < v,
            (WrapFn::IsPDFVersion, Some(v)) => file == v,
            (WrapFn::Deprecated, Some(v)) => {
                if file >= v {
                    deprecated = Some(deprecated.map_or(v, |d| d.min(v)));
                }
                true
            }
            (WrapFn::Extension, _) => extensions.contains(&wrap.arg),
            (_, None) => false,
        };
        if !allowed {
            return Gate::Excluded;
        }
    }
    deprecated.map_or(Gate::Allowed, Gate::AllowedDeprecated)
}

/// What's unknown by a text the evaluator can't read, or that isn't the
/// call its cell asks for: the text, as written, or for an empty one, which
/// would say nothing, `an empty predicate`.
fn unknown_by(text: &str) -> String {
    match text {
        "" => "an empty predicate".to_string(),
        _ => text.to_string(),
    }
}

/// [`holds`], when every function in `text` is [`SUPPORTED`]: else
/// unknown, by the first that isn't, even where the rest would decide
/// it. TestGrammar takes a predicate it hasn't wholly implemented as no
/// verdict either way (its `WasFullyImplemented`, which ParseObjects.cpp's
/// `check_everything` reads); the checker's rules read SpecialCase and
/// PossibleValues so.
#[must_use]
pub fn holds_fully(text: &str, cx: &Cx) -> Truth {
    let fully = |parse: &Result<Expr, Error>, unsupported: Option<&str>| match parse {
        Ok(expr) => match unsupported {
            Some(f) => Truth::Unknown(f.to_string()),
            None => truth(expr, cx).truth(true),
        },
        Err(_) => Truth::Unknown(unknown_by(text)),
    };
    let kept = (cx.file.grammar).and_then(|grammar| grammar.parses().find(text));
    match kept {
        Some(kept) => fully(&kept.parse, kept.unsupported.as_deref()),
        None => {
            let parse = parse(text);
            fully(&parse, parse.as_ref().ok().and_then(unsupported))
        }
    }
}

/// A PossibleValues item `fn:RequiredValue(condition,value)`
/// (INTERNAL_GRAMMAR.md: the value "must by value when condition
/// evaluates to true"): whether the condition holds, read as
/// [`holds_fully`] reads a predicate, and the value, as the model writes
/// it. None for any other item.
#[must_use]
pub fn required_value(text: &str, cx: &Cx) -> Option<(Truth, String)> {
    let expr = parsed(text, cx.file.grammar);
    let Ok(Expr::Call(f, args)) = &*expr else {
        return None;
    };
    let [condition, value] = &args[..] else {
        return None;
    };
    (f == "fn:RequiredValue").then(|| {
        let holds = match unsupported(condition) {
            Some(g) => Truth::Unknown(g.to_string()),
            None => truth(condition, cx).truth(false),
        };
        (holds, value.to_string())
    })
}

/// Whether a SpecialCase that's a note to readers, `fn:Ignore` or
/// `fn:IsMeaningful`, maybe under a version predicate, says they ignore
/// the row: `fn:Ignore` when its condition holds, or always;
/// `fn:IsMeaningful` when its condition doesn't. False where the note
/// doesn't apply at the file's version; none for any other SpecialCase.
#[must_use]
pub fn ignored(text: &str, cx: &Cx) -> Option<Truth> {
    let expr = parsed(text, cx.file.grammar);
    let Ok(expr) = &*expr else {
        return None;
    };
    note(expr, cx).map(|ignored| ignored.truth(false))
}

/// [`ignored`] of `e`: vacant where the note doesn't apply.
fn note(e: &Expr, cx: &Cx) -> Option<Tri> {
    let Expr::Call(f, args) = e else {
        return None;
    };
    // As [`holds_fully`] reads a predicate: unknown for one that calls a
    // function the evaluator doesn't support, whatever the rest says.
    let fully = |condition: &Expr| match unsupported(condition) {
        Some(g) => Tri::Unknown(g.to_string()),
        None => truth(condition, cx),
    };
    match (f.as_str(), &args[..]) {
        ("fn:Ignore", []) => Some(Tri::Is(true)),
        ("fn:Ignore", [condition]) => Some(fully(condition)),
        ("fn:IsMeaningful", [condition]) => Some(match fully(condition) {
            Tri::Is(meaningful) => Tri::Is(!meaningful),
            other => other,
        }),
        (g @ ("fn:SinceVersion" | "fn:BeforeVersion" | "fn:IsPDFVersion"), [v, inner]) => {
            let v = version_of(v)?;
            let applies = match g {
                "fn:SinceVersion" => cx.file.version >= v,
                "fn:BeforeVersion" => cx.file.version < v,
                _ => cx.file.version == v,
            };
            let ignored = note(inner, cx)?;
            Some(if applies { ignored } else { Tri::Vacant })
        }
        _ => None,
    }
}

/// The first function in `e` that isn't [`SUPPORTED`].
fn unsupported(e: &Expr) -> Option<&str> {
    match e {
        Expr::Call(f, _) if !SUPPORTED.contains(&f.as_str()) => Some(f),
        // A note to readers, whose condition never decides it.
        Expr::Call(f, _) if matches!(f.as_str(), "fn:Ignore" | "fn:IsMeaningful") => None,
        Expr::Call(_, args) | Expr::And(args) | Expr::Or(args) => args.iter().find_map(unsupported),
        Expr::Group(inner) => unsupported(inner),
        Expr::Cmp(_, a, b) => unsupported(a).or_else(|| unsupported(b)),
        Expr::Arith(first, rest) => {
            unsupported(first).or_else(|| rest.iter().find_map(|(_, e)| unsupported(e)))
        }
        Expr::Path(_)
        | Expr::Int(_)
        | Expr::Real(_)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Null => None,
    }
}

/// `text`, the whole of it, parsed.
///
/// # Errors
///
/// An [`Error`] where it isn't a predicate, or is one nested deeper than
/// the parser goes: the predicate, then what stopped the parser, and where
/// when it knows.
pub fn parse(text: &str) -> Result<Expr, Error> {
    #[cfg(test)]
    PARSED.with(|n| n.set(n.get() + 1));
    let mut p = Parser {
        text,
        at: 0,
        depth: 0,
    };
    let expr = p.expr()?;
    if p.at != text.len() {
        return Err(Error::After {
            predicate: text.to_string(),
            rest: p.rest().to_string(),
        });
    }
    Ok(expr)
}

#[cfg(test)]
thread_local! {
    /// How many times [`parse`] has run on this thread: so the tests see
    /// the parses a model keeps used, each test on its own thread.
    static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The predicates asked through a model, by a [`FileCx`] given it, each
/// parsed the first time it's asked for, on whichever thread asks, and
/// kept, the first parse where two threads ask at once. A parse is a
/// function of its text alone, so one kept is what parsing it again gives,
/// an error too. It keeps a text as it's first asked, so a run pays for the
/// texts it asks and no others; it has room for as many as the model has
/// rows, rounded up to a power of two and 32 at the least (more than the
/// texts its rows' cells hold), and past that a text it hasn't is parsed
/// each time, and not kept: it's bounded by the model.
pub(crate) struct Parses {
    /// Twice its room, so one is always free. A text is kept in the first
    /// free slot from where its hash falls, going on past each that holds
    /// another's; a slot once taken is never given up, so a text kept is
    /// found before the first free slot from its hash, or it isn't kept.
    slots: Box<[OnceLock<Box<Kept>>]>,
    /// How many texts it keeps.
    room: usize,
    /// How many it's kept: past its room by a text a thread at most, where
    /// threads take slots at once.
    taken: AtomicUsize,
}

/// A text kept, with its hash and its parse.
struct Kept {
    hash: u64,
    text: Box<str>,
    parse: Result<Expr, Error>,
    /// The first function in its parse that isn't [`SUPPORTED`], as
    /// [`holds_fully`] reads it.
    unsupported: Option<Box<str>>,
}

impl Parses {
    /// Room for the predicates asked through `grammar`, none of them kept
    /// yet.
    pub(crate) fn of(grammar: &Grammar) -> Parses {
        let rows: usize = grammar.tables().map(|table| table.rows.len()).sum();
        let room = rows.max(32).next_power_of_two();
        Parses {
            slots: (0..2 * room).map(|_| OnceLock::new()).collect(),
            room,
            taken: AtomicUsize::new(0),
        }
    }

    /// `text` parsed, when it's kept, or there's room to keep it: parsed the
    /// first time it's asked for, and kept.
    fn get(&self, text: &str) -> Option<&Result<Expr, Error>> {
        self.find(text).map(|kept| &kept.parse)
    }

    /// `text` kept, or kept now, when there's room to keep it.
    fn find(&self, text: &str) -> Option<&Kept> {
        // The Fx hash, unkeyed: the texts are the model's rows' and the
        // caller's own, never a file's, and a run of slots ends at the first
        // free one or the slots' count, whatever they are.
        let hash = FxBuildHasher.hash_one(text);
        let last = self.slots.len() - 1;
        // Any of the hash's bits will do, where a usize has fewer.
        let mut at = hash as usize & last;
        for _ in 0..self.slots.len() {
            let slot = &self.slots[at];
            let kept = match slot.get() {
                Some(kept) => kept,
                None if self.taken.load(Relaxed) >= self.room => return None,
                // Taken for `text`, unless another thread takes it first for
                // its own, which is then read as any other's.
                None => slot.get_or_init(|| {
                    self.taken.fetch_add(1, Relaxed);
                    let parse = parse(text);
                    let unsupported = parse.as_ref().ok().and_then(unsupported).map(Box::from);
                    Box::new(Kept {
                        hash,
                        text: text.into(),
                        parse,
                        unsupported,
                    })
                }),
            };
            if kept.hash == hash && *kept.text == *text {
                return Some(kept);
            }
            at = (at + 1) & last;
        }
        None
    }

    /// The texts it keeps.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> BTreeSet<&str> {
        let slots = self.slots.iter().filter_map(OnceLock::get);
        slots.map(|kept| &*kept.text).collect()
    }
}

/// `text` parsed: as `grammar` keeps it, when it's kept or there's room to
/// keep it; else, or without a grammar, afresh.
fn parsed<'g>(text: &str, grammar: Option<&'g Grammar>) -> Cow<'g, Result<Expr, Error>> {
    match grammar.and_then(|grammar| grammar.parses().get(text)) {
        Some(kept) => Cow::Borrowed(kept),
        None => Cow::Owned(parse(text)),
    }
}

/// Why a predicate doesn't parse ([`parse`]): each says the predicate as
/// written, then what stopped the parser, and where when the parser knows:
/// a byte offset in it, or the text it stopped at. Std's error under one
/// is its source, which its words don't repeat: pdf-objects' `chain`, or
/// anyhow's `{:#}`, writes both.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Text after a whole predicate.
    #[error("{predicate:?}: {rest:?} after a whole predicate")]
    After {
        /// The predicate.
        predicate: String,
        /// The text after it.
        rest: String,
    },
    /// Not the bracket a call or a group wants.
    #[error("{predicate:?}: {token:?} expected at {at}, not {rest:?}")]
    Expected {
        /// The predicate.
        predicate: String,
        /// What was wanted: `(` or `)`.
        token: &'static str,
        /// Where.
        at: usize,
        /// The text from there.
        rest: String,
    },
    /// `&&` and `||` joining one list, which takes brackets
    /// (INTERNAL_GRAMMAR.md, "Validation of predicates").
    #[error("{predicate:?}: && and || mixed without brackets at {at}")]
    Mixed {
        /// The predicate.
        predicate: String,
        /// Where the other one comes.
        at: usize,
    },
    /// Terms nested deeper than the parser goes.
    #[error("{predicate:?}: nested deeper than {DEPTH} at {at}")]
    Nested {
        /// The predicate.
        predicate: String,
        /// Where the term too deep starts.
        at: usize,
    },
    /// A string that doesn't end.
    #[error("{predicate:?}: a string left open")]
    StringOpen {
        /// The predicate.
        predicate: String,
    },
    /// A string with nothing in it, which a predicate never has.
    #[error("{predicate:?}: an empty string at {at}")]
    EmptyString {
        /// The predicate.
        predicate: String,
        /// Where its text would be, past the opening quote.
        at: usize,
    },
    /// No term where one should be.
    #[error("{predicate:?}: a term expected at {at}, not {rest:?}")]
    Term {
        /// The predicate.
        predicate: String,
        /// Where.
        at: usize,
        /// The text from there.
        rest: String,
    },
    /// A `fn:` without a function's CamelCase name after it.
    #[error("{predicate:?}: fn: and a CamelCase name expected at {at}")]
    Call {
        /// The predicate.
        predicate: String,
        /// Where the name should be.
        at: usize,
    },
    /// An integer outside 64 bits.
    #[error("{predicate:?}: {word} is out of range")]
    Range {
        /// The predicate.
        predicate: String,
        /// The integer, as written.
        word: String,
        /// Why, as std says.
        #[source]
        error: ParseIntError,
    },
    /// A path that names no object: `trailer` alone.
    #[error("{predicate:?}: {path:?}: a path to nothing")]
    Nothing {
        /// The predicate.
        predicate: String,
        /// The path, as written.
        path: String,
    },
    /// A path through what isn't a key or an index.
    #[error("{predicate:?}: {path:?}: {key:?} isn't a key")]
    Key {
        /// The predicate.
        predicate: String,
        /// The path, as written.
        path: String,
        /// What isn't a key.
        key: String,
    },
}

/// [`Truth`] as evaluation carries it, with one more: vacant, a statement
/// that doesn't apply, which `&&` and `||` go on without.
enum Tri {
    Is(bool),
    Vacant,
    Unknown(String),
}

impl Tri {
    /// As a [`Truth`], `vacant` what a vacant one comes to.
    fn truth(self, vacant: bool) -> Truth {
        match self {
            Tri::Is(true) => Truth::True,
            Tri::Is(false) => Truth::False,
            Tri::Vacant if vacant => Truth::True,
            Tri::Vacant => Truth::False,
            Tri::Unknown(why) => Truth::Unknown(why),
        }
    }
}

/// What `e` comes to as a condition.
fn truth(e: &Expr, cx: &Cx) -> Tri {
    match e {
        Expr::Group(inner) => truth(inner, cx),
        Expr::And(items) => join(items, false, cx),
        Expr::Or(items) => join(items, true, cx),
        Expr::Cmp(op, a, b) => compare(*op, a, b, cx),
        Expr::Call(f, args) => call(f, args, cx),
        // `Key` means the key is present (INTERNAL_GRAMMAR.md, "Validation
        // of predicates").
        Expr::Path(p) if !p.value => present(p, cx),
        Expr::Bool(b) => Tri::Is(*b),
        Expr::Arith(..)
        | Expr::Path(_)
        | Expr::Int(_)
        | Expr::Real(_)
        | Expr::Str(_)
        | Expr::Null => Tri::Unknown(e.to_string()),
    }
}

/// `items` joined by `||` (`or`) or `&&`: decided by the first item that
/// decides it, true for `||` and false for `&&`; else unknown when one
/// is, by the first that is. Vacant items are left out, and when all are,
/// it's vacant.
fn join(items: &[Expr], or: bool, cx: &Cx) -> Tri {
    let mut unknown = None;
    let mut vacant = true;
    for item in items {
        match truth(item, cx) {
            Tri::Is(b) if b == or => return Tri::Is(or),
            Tri::Is(_) => vacant = false,
            Tri::Vacant => {}
            Tri::Unknown(why) => {
                unknown.get_or_insert(why);
            }
        }
    }
    match unknown {
        Some(why) => Tri::Unknown(why),
        None if vacant => Tri::Vacant,
        None => Tri::Is(!or),
    }
}

/// A function's truth: each in [`SUPPORTED`] as INTERNAL_GRAMMAR.md's
/// "Predicates (declarative functions)" defines it, any other unknown.
fn call(f: &str, args: &[Expr], cx: &Cx) -> Tri {
    match (f, args) {
        // From `v` on; or the statement, which applies from `v` on.
        ("fn:SinceVersion", [v, statement @ ..]) => {
            at_version(f, v, statement, cx, |file, v| file >= v)
        }
        // Before `v`; or the statement, which applies before `v` only.
        ("fn:BeforeVersion", [v, statement @ ..]) => {
            at_version(f, v, statement, cx, |file, v| file < v)
        }
        // At `v`; or the statement, which applies at `v` only.
        ("fn:IsPDFVersion", [v, statement @ ..]) => {
            at_version(f, v, statement, cx, |file, v| file == v)
        }
        // Under an extension the file is checked under, true, and the
        // statement under it applies; under another, false, and the
        // statement applies nowhere (TestGrammar without the extension in
        // its `--extensions`).
        ("fn:Extension", [Expr::Path(name)]) => Tri::Is(cx.file.extensions.contains(&name.text)),
        ("fn:Extension", [Expr::Path(name), statement]) => {
            match cx.file.extensions.contains(&name.text) {
                true => truth(statement, cx),
                false => Tri::Vacant,
            }
        }
        // The statement, deprecated from `v`, and so still allowed.
        ("fn:Deprecated", [v, statement]) if version_of(v).is_some() => truth(statement, cx),
        // The expression; the condition the key is required under; the
        // condition it must be direct or indirect under, always without
        // one.
        ("fn:Eval" | "fn:IsRequired", [e]) => truth(e, cx),
        ("fn:MustBeDirect" | "fn:MustBeIndirect", []) => Tri::Is(true),
        ("fn:MustBeDirect" | "fn:MustBeIndirect", [cond]) => truth(cond, cx),
        ("fn:Not", [e]) => match truth(e, cx) {
            Tri::Is(b) => Tri::Is(!b),
            other => other,
        },
        // With a condition: when the key is present, the condition; else
        // it asks nothing.
        ("fn:IsPresent", [k]) => is_present(k, cx),
        ("fn:IsPresent", [k, cond]) => match is_present(k, cx) {
            Tri::Is(true) => truth(cond, cx),
            Tri::Is(false) => Tri::Vacant,
            other => other,
        },
        ("fn:NotStandard14Font", []) => Tri::Is(not_standard_14(cx)),
        ("fn:FontHasLatinChars", []) => has_latin(f, cx),
        ("fn:HasSpotColorants", [k]) => has_colorant(f, k, cx, true),
        ("fn:HasProcessColorants", [k]) => has_colorant(f, k, cx, false),
        ("fn:KeyNameIsColorant", []) => key_is_colorant(f, cx),
        ("fn:NoCycle", []) => no_cycle(f, cx),
        // A note to readers, which asks nothing of the value: the row is
        // ignored when the condition holds, or always, or only meaningful
        // when it holds ([`ignored`] says which).
        ("fn:Ignore", [] | [_]) | ("fn:IsMeaningful", [_]) => Tri::Is(true),
        ("fn:IsPDFTagged", []) => tagged(cx),
        ("fn:Contains", [k, v]) => contains(f, k, v, cx),
        ("fn:ArraySortAscending", [k, step]) => sorted(f, k, step, cx),
        ("fn:AlwaysUnencrypted", []) => unencrypted(f, cx),
        ("fn:IsHexString", []) => hex(f, cx),
        ("fn:InNameTree", [Expr::Path(tree)]) => in_name_tree(f, tree, cx),
        ("fn:ImageIsStructContentItem", []) => content_item(f, &items(cx).objects, cx),
        ("fn:PageContainsStructContentItems", []) => content_item(f, &items(cx).pages, cx),
        ("fn:InKeyMap", [Expr::Path(map)]) => in_key_map(f, map, cx),
        ("fn:IsFullyQualifiedFieldName", [Expr::Path(p)]) if p.value => field_name(f, p, cx),
        // A bit of the row's own value, or a run of them, clear or set.
        ("fn:BitClear" | "fn:BitSet", [bit]) => bits(f, bit, bit, cx),
        ("fn:BitsClear" | "fn:BitsSet", [low, high]) => bits(f, low, high, cx),
        _ => Tri::Unknown(f.to_string()),
    }
}

/// Whether the row's container is a Type 1 font (`/Type /Font /Subtype
/// /Type1`) whose `/BaseFont` isn't one of the standard 14 fonts' names
/// (ISO 32000-2, 9.6.2.2), as INTERNAL_GRAMMAR.md's `fn:NotStandard14Font`
/// asks.
fn not_standard_14(cx: &Cx) -> bool {
    let name = |key: &[u8]| value_at(cx.container, At::Key(key), cx)?.as_name();
    name(b"Type") == Some(b"Font")
        && name(b"Subtype") == Some(b"Type1")
        && !name(b"BaseFont").is_some_and(|base| STANDARD_14.iter().any(|f| f.as_bytes() == base))
}

/// Whether the row's container, a font descriptor, is one whose font has
/// Latin characters (`fn:FontHasLatinChars`), which ISO 32000-2 requires
/// `/CapHeight` of (9.8.1, Table 120), as its [`FileCx`] is told
/// ([`FileCx::latin`]): by the container's number where [`Cx::id`] gives
/// it, else by where it was written. Unknown where nothing is said of it.
fn has_latin(f: &str, cx: &Cx) -> Tri {
    let said = (cx.file.latin).and_then(|latin| latin.get(cx.id, cx.container.at()));
    said.map_or_else(|| Tri::Unknown(f.to_string()), Tri::Is)
}

/// Whether the array at `k`, a DeviceN space's names (`parent::1` from its
/// attributes dictionary), names a spot colorant (`spot`,
/// `fn:HasSpotColorants`) or a process one (`fn:HasProcessColorants`), each
/// element through its references, its name read by [`Colorant::of`]. A
/// process colorant is one of the four of a CMYK device. A spot colorant is
/// any other name but `All` and `None`, which name no colorant (ISO
/// 32000-2, 8.6.6.4), and but those the row's container's process
/// dictionary lists among its `/Components`, which are the space's process
/// colorants, any other being a spot one, which its `/Colorants` is
/// required for (8.6.6.5, Tables 70 and 71); a `/Process` or `/Components`
/// that doesn't read lists none. True where one element is one; false where
/// every element is a name and none is; else unknown.
fn has_colorant(f: &str, k: &Expr, cx: &Cx, spot: bool) -> Tri {
    let Ok(names) = array(k, cx) else {
        return Tri::Unknown(f.to_string());
    };
    let process = match spot {
        true => process_components(cx),
        false => Vec::new(),
    };
    let mut unknown = false;
    for name in names {
        let Some(name) = deref(name, cx).and_then(Object::as_name) else {
            unknown = true;
            continue;
        };
        let colorant = Colorant::of(name);
        let is = match spot {
            true => colorant == Colorant::Spot && !process.contains(&name),
            false => colorant.is_process(),
        };
        if is {
            return Tri::Is(true);
        }
    }
    match unknown {
        true => Tri::Unknown(f.to_string()),
        false => Tri::Is(false),
    }
}

/// The names the row's container's `/Process` dictionary lists among its
/// `/Components` (ISO 32000-2, 8.6.6.5, Table 71), each through its
/// references: none where either doesn't read, and none of an element
/// that isn't a name.
fn process_components<'c>(cx: &Cx<'c, '_>) -> Vec<&'c [u8]> {
    let components = value_at(cx.container, At::Key(b"Process"), cx)
        .and_then(|process| value_at(process, At::Key(b"Components"), cx));
    match components.map(Object::value) {
        Some(Value::Array(components)) => (components.iter())
            .filter_map(|c| deref(c, cx).and_then(Object::as_name))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the row's key names a colorant (`fn:KeyNameIsColorant`), as each
/// of a Type 5 halftone's keys but its own does, a primary color component
/// or a spot colorant (ISO 32000-2, 10.6.5.6): any name but `All` and
/// `None`, which name none (8.6.6.4), read by [`Colorant::of`]. At an
/// array's element, the element's value where it's a name; unknown where
/// it isn't.
fn key_is_colorant(f: &str, cx: &Cx) -> Tri {
    let name = match cx.at {
        At::Key(key) => Some(key),
        At::Index(_) => value_at(cx.container, cx.at, cx).and_then(Object::as_name),
    };
    match name.map(Colorant::of) {
        Some(Colorant::All | Colorant::None) => Tri::Is(false),
        Some(_) => Tri::Is(true),
        None => Tri::Unknown(f.to_string()),
    }
}

/// Whether the row's key, followed from the row's container through each
/// object its value refers to, keyed the same, never comes back to an
/// object met on the way (`fn:NoCycle`: "no cycles (loops) when using the
/// current key or array index to key into the linked list of objects").
/// True where it ends: at an object without the key, or whose value isn't
/// a reference, or names no object, or one that doesn't read, whatever
/// the reason, as [`FileCx`] says, and why (each reference by the triage,
/// [`access::resolve_with`]). False where it comes to one met already, the
/// container among them, known by its number where [`Cx::id`] gives it,
/// else by where it was written. Unknown past [`HOPS`] objects.
fn no_cycle(f: &str, cx: &Cx) -> Tri {
    let mut met: HashSet<ObjectId> = cx.id.into_iter().collect();
    let written = cx.container.at().filter(|_| cx.id.is_none());
    let mut o = cx.container;
    for _ in 0..HOPS {
        let Some(id) = entry(o, cx.at, cx).and_then(Object::as_reference) else {
            return Tri::Is(true);
        };
        if !met.insert(id) {
            return Tri::Is(false);
        }
        let next = access::resolve_with(&objects(cx), id, None, None, &mut ());
        let Some(next) = next.ok().flatten() else {
            return Tri::Is(true);
        };
        if written.is_some() && next.at() == written {
            return Tri::Is(false);
        }
        o = next;
    }
    Tri::Unknown(f.to_string())
}

/// Whether bits `low` to `high` of the row's own value, a bitmask whose
/// lowest bit is 1, are all clear (`f` `fn:BitClear` or `fn:BitsClear`)
/// or all set: false for a value that doesn't fit in 32 bits, which each
/// asserts it does, a negative one fitting as its two's complement.
fn bits(f: &str, low: &Expr, high: &Expr, cx: &Cx) -> Tri {
    let unknown = || Tri::Unknown(f.to_string());
    let (&Expr::Int(low), &Expr::Int(high)) = (low, high) else {
        return unknown();
    };
    let (Ok(low), Ok(high)) = (u32::try_from(low), u32::try_from(high)) else {
        return unknown();
    };
    if !(1 <= low && low <= high && high <= 32) {
        return unknown();
    }
    let Some(value) = value_at(cx.container, cx.at, cx).and_then(Object::as_integer) else {
        return unknown();
    };
    let value = u32::try_from(value)
        .ok()
        .or_else(|| i32::try_from(value).ok().map(|v| v as u32));
    let Some(value) = value else {
        return Tri::Is(false);
    };
    let mask = (u32::MAX >> (32 - (high - low + 1))) << (low - 1);
    Tri::Is(match f {
        "fn:BitClear" | "fn:BitsClear" => value & mask == 0,
        _ => value & mask == mask,
    })
}

/// A version predicate `f` of `v`: whether the file's version `applies`,
/// or with a statement, the statement where it applies.
fn at_version(
    f: &str,
    v: &Expr,
    statement: &[Expr],
    cx: &Cx,
    applies: fn(Version, Version) -> bool,
) -> Tri {
    let Some(v) = version_of(v) else {
        return Tri::Unknown(f.to_string());
    };
    match statement {
        [] => Tri::Is(applies(cx.file.version, v)),
        [statement] if applies(cx.file.version, v) => truth(statement, cx),
        [_] => Tri::Vacant,
        _ => Tri::Unknown(f.to_string()),
    }
}

/// `fn:IsPresent`'s first argument: a key or path, or an array's index
/// (INTERNAL_GRAMMAR.md, "Column 1 - Key": an annotation's color's
/// `fn:IsPresent(2)`), whether the object has it; else an expression, the
/// form that asks the row be present when the expression is true. For a
/// present row, the only kind a SpecialCase is read for, that comes to the
/// expression (TestGrammar reduces it so).
fn is_present(k: &Expr, cx: &Cx) -> Tri {
    match named(k) {
        Some(p) => present(&p, cx),
        None => truth(k, cx),
    }
}

/// `k` as a function's argument that names a key: a key or path, or an
/// array's index (`fn:StringLength(0)`).
fn named(k: &Expr) -> Option<Path> {
    match k {
        Expr::Path(p) if !p.value => Some(p.clone()),
        Expr::Int(i) if *i >= 0 => Some(Path {
            base: Base::Here,
            keys: vec![i.to_string()],
            value: false,
            text: i.to_string(),
        }),
        _ => None,
    }
}

/// Whether the object has what `p` names, null being absent (ISO 32000-2,
/// 7.3.7). A path ending in `*` asks for any entry of the dictionary or
/// array before it, and not of a stream's dictionary: the rows that ask
/// (an annotation's AS, `AP::N::*`) mean a dictionary of appearance
/// states, which INTERNAL_GRAMMAR.md's "Proposals for future predicates"
/// would write `fn:IsDictionary(AP::N)`.
fn present(p: &Path, cx: &Cx) -> Tri {
    let found = match p.keys.split_last() {
        Some((last, before)) if last == "*" && !before.is_empty() => {
            walk(p, before, cx).map(|o| o.is_some_and(|o| has_entry(o, cx)))
        }
        _ => walk(p, &p.keys, cx).map(|o| o.is_some()),
    };
    match found {
        Ok(found) => Tri::Is(found),
        Err(why) => Tri::Unknown(why),
    }
}

/// The object at the end of `keys` from `p`'s base: none when one of them
/// isn't there; an error, `p` as written, for a `*` past the start, which
/// only presence reads, and for a step that can't be told ([`step`]).
fn walk<'c>(p: &Path, keys: &[String], cx: &Cx<'c, '_>) -> Result<Option<&'c Object>, String> {
    let (mut at, keys) = match (p.base, keys) {
        (Base::Here, [first, rest @ ..]) if wild(first) => {
            (value_at(cx.container, cx.at, cx), rest)
        }
        (Base::Here, _) => (Some(cx.container), keys),
        (Base::Parent(n), _) => (parent(n, keys, cx), keys),
        (Base::Trailer, [first, rest @ ..]) => {
            let entry = cx.file.trailer.get(first.as_bytes());
            (entry.and_then(|o| deref(o, cx)), rest)
        }
        (Base::Trailer, []) => return Err(p.text.clone()),
    };
    for key in keys {
        if wild(key) {
            return Err(p.text.clone());
        }
        at = match at {
            Some(o) => step(o, key, cx).ok_or_else(|| p.text.clone())?,
            None => None,
        };
    }
    Ok(at)
}

/// The object `n` steps back on the walk's way to the container
/// (`parent::`), and past any arrays there when the path goes on with a
/// key, not an index: an array holds no keys, and what a key means there
/// is what holds the array. An object reference in a structure element's
/// `/K` array has the array as its parent, but its `parent::Pg` is the
/// element's (ISO 32000-2, 14.7.5.3: an object reference's own `/Pg`,
/// where it has one, says the page its object is on, and the element's
/// says it where it hasn't), while a DeviceN colourspace's attributes'
/// `parent::1` indexes the array itself.
fn parent<'c>(n: usize, keys: &[String], cx: &Cx<'c, '_>) -> Option<&'c Object> {
    let mut at = n.checked_sub(1)?;
    let by_key = keys
        .first()
        .is_some_and(|k| !wild(k) && k.parse::<usize>().is_err());
    while by_key && matches!(cx.parents.get(at)?.value(), Value::Array(_)) {
        at += 1;
    }
    cx.parents.get(at).copied()
}

/// Whether `key` is `*` or a repeating row's `1*`.
fn wild(key: &str) -> bool {
    key.ends_with('*')
}

/// `o`'s entry under `key`, an array's element when it's an index: none
/// when `o` is null or hasn't it. A name into an array, or any key into a
/// value that isn't an array, a dictionary or a stream, can't be told
/// (INTERNAL_GRAMMAR.md, "Parameters to predicates"): itself none.
fn step<'c>(o: &'c Object, key: &str, cx: &Cx<'c, '_>) -> Option<Option<&'c Object>> {
    let at = match deref(o, cx).map(|o| o.value()) {
        None => return Some(None),
        Some(Value::Array(_)) => At::Index(key.parse().ok()?),
        Some(Value::Dict(_) | Value::Stream(_)) => At::Key(key.as_bytes()),
        Some(_) => return None,
    };
    Some(value_at(o, at, cx))
}

/// `o`'s entry at `at`, a stream's from its dictionary; none for null.
pub(crate) fn value_at<'c>(o: &'c Object, at: At, cx: &Cx<'c, '_>) -> Option<&'c Object> {
    deref(entry(o, at, cx)?, cx)
}

/// `o`'s entry at `at` as written, its references not followed.
fn entry<'c>(o: &'c Object, at: At, cx: &Cx<'c, '_>) -> Option<&'c Object> {
    match (deref(o, cx)?.value(), at) {
        (Value::Dict(d), At::Key(key)) => d.get(key),
        (Value::Stream(s), At::Key(key)) => s.dict.get(key),
        (Value::Array(a), At::Index(i)) => a.get(i),
        _ => None,
    }
}

/// The file's resolver, what it gives read for as long as a predicate's
/// context lends it: for [`access`]' following, whose value and resolver
/// share a lifetime.
#[derive(Clone, Copy)]
struct Lent<'c, 'a>(&'c (dyn Resolve<'a> + 'c));

impl<'c, 'a: 'c> Resolve<'c> for Lent<'c, 'a> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'c Object>, Unreadable> {
        self.0.resolve(id)
    }
}

/// The file's resolver, as [`access`] reads through it.
fn objects<'c, 'a>(cx: &Cx<'c, 'a>) -> Lent<'c, 'a> {
    Lent(&cx.file.resolve)
}

/// `o` with its chain of references followed, as ISO 32000-2 reads a value
/// (7.3.10), through [`HOPS`] of them at most ([`access::follow_non_null`]):
/// none for null, for a reference to an object the file hasn't, which is
/// null, and for one that doesn't read, whatever the reason, as
/// [`FileCx`] says, and why; and none for a loop of them, or a chain past
/// [`HOPS`]. [`deref_tried`] asks why.
fn deref<'c>(o: &'c Object, cx: &Cx<'c, '_>) -> Option<&'c Object> {
    let reached = access::follow_non_null(objects(cx), o, HOPS).ok().flatten();
    reached.map(|reached| reached.object)
}

/// A reference that doesn't read, for a reason its resolver gives, or a
/// chain of them past [`HOPS`], or one that's damaged, or a loop of them:
/// what [`deref_tried`] stops at.
struct Unread;

/// What [`deref_tried`]'s following tells it, kept: whether a reference on
/// the way was damaged, or met again. `access` reads both as none, ISO
/// 32000-2's null for a reference to no object (7.3.10); a predicate that
/// asks why takes neither for null, as the object is there, its value not
/// known, and a loop has none to know.
#[derive(Default)]
struct Unsure(bool);

impl Sink<Fault> for Unsure {
    fn fault(&mut self, _: Place, fault: Fault) {
        if matches!(fault, Fault::Damaged { .. } | Fault::Loop { .. }) {
            self.0 = true;
        }
    }
}

/// `o` with its references followed as [`deref()`] follows them
/// ([`access::follow_with`]), each through [`Resolve::resolve`], which
/// says why one doesn't read: none for null, or for a reference to an
/// object the file hasn't; [`Unread`] for one that doesn't read, by a cap,
/// a password, damage or the source, for a loop of them, and for a chain
/// past [`HOPS`], which [`deref()`] ends as null.
fn deref_tried<'c>(o: &'c Object, cx: &Cx<'c, '_>) -> Result<Option<&'c Object>, Unread> {
    let mut unsure = Unsure::default();
    let reached = access::follow_with(objects(cx), o, None, HOPS, &mut unsure);
    match reached {
        Ok(_) if unsure.0 => Err(Unread),
        Ok(reached) => Ok(reached.map(|r| r.object).filter(|o| !o.is_null())),
        Err(_) => Err(Unread),
    }
}

/// What stops [`walk_tried`]: a step that can't be told, as [`walk`] stops
/// at one, or a reference on the way that doesn't read ([`Unread`]).
enum Stop {
    Step,
    Unread,
}

impl From<Unread> for Stop {
    fn from(_: Unread) -> Stop {
        Stop::Unread
    }
}

/// The object at the end of `p`, as [`walk`] reaches it, but each reference
/// on the way followed through [`deref_tried`]: stopped by one that doesn't
/// read. The row's own value, where the path starts at it (`@*`), is read
/// as every value is ([`value_at`]).
fn walk_tried<'c>(p: &Path, cx: &Cx<'c, '_>) -> Result<Option<&'c Object>, Stop> {
    let (mut at, keys) = match (p.base, &p.keys[..]) {
        (Base::Here, [first, rest @ ..]) if wild(first) => {
            (value_at(cx.container, cx.at, cx), rest)
        }
        (Base::Here, keys) => (Some(cx.container), keys),
        (Base::Parent(n), keys) => (parent(n, keys, cx), keys),
        (Base::Trailer, [first, rest @ ..]) => match cx.file.trailer.get(first.as_bytes()) {
            Some(entry) => (deref_tried(entry, cx)?, rest),
            None => (None, rest),
        },
        (Base::Trailer, []) => return Err(Stop::Step),
    };
    // As [`walk`], a `*` past the start can't be told, wherever the path
    // stops.
    if keys.iter().any(|key| wild(key)) {
        return Err(Stop::Step);
    }
    for key in keys {
        let Some(o) = at else { break };
        let Some(o) = deref_tried(o, cx)? else {
            return Ok(None);
        };
        let at_key = match o.value() {
            Value::Array(_) => At::Index(key.parse().map_err(|_| Stop::Step)?),
            Value::Dict(_) | Value::Stream(_) => At::Key(key.as_bytes()),
            _ => return Err(Stop::Step),
        };
        // `o` is followed, so [`entry`] follows nothing more of it.
        at = match entry(o, at_key, cx) {
            Some(value) => deref_tried(value, cx)?,
            None => None,
        };
    }
    Ok(at)
}

/// How the object `o` comes to, its references followed as [`deref()`]
/// follows them, is [`Known`]: by where it was written, and the number of
/// the last of them, none when `o` is written directly.
fn deref_known(o: &Object, cx: &Cx) -> Option<Known> {
    let reached = access::follow_non_null(objects(cx), o, HOPS)
        .ok()
        .flatten()?;
    let id = (reached.hops > 0).then_some(reached.owner).flatten();
    Some(Known {
        at: reached.object.at(),
        id,
    })
}

/// Whether `o` is a dictionary or array with an entry that isn't null.
fn has_entry<'c>(o: &'c Object, cx: &Cx<'c, '_>) -> bool {
    match o.value() {
        Value::Dict(d) => d.iter().any(|(_, v)| deref(v, cx).is_some()),
        Value::Array(a) => a.iter().any(|v| deref(v, cx).is_some()),
        _ => false,
    }
}

/// A value a comparison reads.
enum Scalar {
    Int(i64),
    Real(f64),
    Name(Vec<u8>),
    Str(String),
    Bool(bool),
}

impl Scalar {
    fn number(&self) -> Option<f64> {
        match *self {
            Scalar::Int(i) => Some(i as f64),
            Scalar::Real(r) => Some(r),
            _ => None,
        }
    }
}

/// `a op b`: names, strings and booleans compared for equality, numbers
/// also in order, an integer standing for a number (INTERNAL_GRAMMAR.md,
/// "Validation of predicates"); unknown for anything else, or a side that
/// can't be read. `==` with what `fn:PageProperty` reads of each element of
/// an array holds where one is equal ([`any_equal`]).
fn compare(op: Cmp, a: &Expr, b: &Expr, cx: &Cx) -> Tri {
    if op == Cmp::Eq {
        for (one, other) in [(a, b), (b, a)] {
            if let Some(each) = each(other, cx) {
                return any_equal(one, &each, format!("{a}{}{b}", op.symbol()), cx);
            }
        }
    }
    let (x, y) = match (operand(a, cx), operand(b, cx)) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(why), _) | (_, Err(why)) => return Tri::Unknown(why),
    };
    let order = match (&x, &y) {
        (Scalar::Int(x), Scalar::Int(y)) => Some(x.cmp(y)),
        _ => (x.number().zip(y.number())).and_then(|(x, y)| x.partial_cmp(&y)),
    };
    let holds = match op {
        Cmp::Eq => equal(&x, &y),
        Cmp::Ne => equal(&x, &y).map(|equal| !equal),
        _ => order.map(|o| op.holds(o)),
    };
    holds.map_or_else(|| Tri::Unknown(format!("{a}{}{b}", op.symbol())), Tri::Is)
}

/// Whether `x` is `y`: names, strings and booleans alike, and numbers
/// within [`TOLERANCE`], an integer standing for a number; none for two
/// that don't compare.
fn equal(x: &Scalar, y: &Scalar) -> Option<bool> {
    match (x, y) {
        (Scalar::Int(x), Scalar::Int(y)) => Some(x == y),
        (Scalar::Name(x), Scalar::Name(y)) => Some(x == y),
        (Scalar::Str(x), Scalar::Str(y)) => Some(x == y),
        (Scalar::Bool(x), Scalar::Bool(y)) => Some(x == y),
        _ => (x.number().zip(y.number())).map(|(x, y)| (x - y).abs() <= TOLERANCE),
    }
}

/// What `e` comes to as a comparison's side, or what's in the way.
fn operand(e: &Expr, cx: &Cx) -> Result<Scalar, String> {
    match e {
        Expr::Group(inner) => operand(inner, cx),
        Expr::Int(i) => Ok(Scalar::Int(*i)),
        Expr::Real(r) => r.parse().map(Scalar::Real).map_err(|_| r.clone()),
        Expr::Str(s) => Ok(Scalar::Str(s.clone())),
        Expr::Bool(b) => Ok(Scalar::Bool(*b)),
        // A bare word compared is a name: `@Type==Template`.
        Expr::Path(p) if !p.value => match (p.base, &p.keys[..]) {
            (Base::Here, [name]) => Ok(Scalar::Name(name.as_bytes().to_vec())),
            _ => Err(p.text.clone()),
        },
        Expr::Path(p) => match walk(p, &p.keys, cx)? {
            Some(o) => scalar(o),
            None => default(p, cx),
        }
        .ok_or_else(|| p.text.clone()),
        Expr::Call(f, args) => match (f.as_str(), &args[..]) {
            ("fn:Eval", [e]) => operand(e, cx),
            // The rectangle's width and height, its corners any two
            // opposite ones (ISO 32000-2, 7.9.5).
            ("fn:RectWidth", [k]) => {
                rect(k, cx).map(|[x0, _, x1, _]| Scalar::Real((x1 - x0).abs()))
            }
            ("fn:RectHeight", [k]) => {
                rect(k, cx).map(|[_, y0, _, y1]| Scalar::Real((y1 - y0).abs()))
            }
            ("fn:ArrayLength", [k]) => array(k, cx).map(|a| Scalar::Int(a.len() as i64)),
            ("fn:StringLength", [k]) => string_length(k, cx),
            ("fn:FileSize", []) => (cx.file.size)
                .and_then(|n| i64::try_from(n).ok())
                .map(Scalar::Int)
                .ok_or_else(|| f.clone()),
            ("fn:NumberOfPages", []) => pages(f, cx).map(|pages| Scalar::Int(pages.len() as i64)),
            ("fn:PageProperty", _) => match page_property(f, args, cx)? {
                Property::One(Some(o)) => scalar(o).ok_or_else(|| f.clone()),
                _ => Err(f.clone()),
            },
            _ => Err(f.clone()),
        },
        Expr::Arith(first, rest) => arithmetic(e, first, rest, cx),
        Expr::And(_) | Expr::Or(_) | Expr::Cmp(..) | Expr::Null => Err(e.to_string()),
    }
}

/// `o` as a comparison reads it: none for an array, a dictionary or a
/// stream.
fn scalar(o: &Object) -> Option<Scalar> {
    Some(match o.value() {
        Value::Integer(i) => Scalar::Int(*i),
        Value::Real(r) => Scalar::Real(*r),
        Value::Name(name) => Scalar::Name(name.as_bytes().to_vec()),
        Value::String(s, _) => Scalar::Str(s.text()?),
        Value::Bool(b) => Scalar::Bool(*b),
        _ => return None,
    })
}

/// The rectangle at `k`, a key or path: four numbers.
fn rect(k: &Expr, cx: &Cx) -> Result<[f64; 4], String> {
    let numbers: Option<Vec<f64>> = (array(k, cx)?.iter())
        .map(|o| deref(o, cx).and_then(|o| scalar(o)?.number()))
        .collect();
    numbers
        .and_then(|n| <[f64; 4]>::try_from(n).ok())
        .ok_or_else(|| k.to_string())
}

/// The array at `k`, a key or path, or a page's that `fn:PageProperty`
/// reads.
fn array<'c>(k: &Expr, cx: &Cx<'c, '_>) -> Result<&'c [Object], String> {
    match k {
        Expr::Path(p) if !p.value => match walk(p, &p.keys, cx)?.map(|o| o.value()) {
            Some(Value::Array(a)) => Ok(a),
            _ => Err(p.text.clone()),
        },
        Expr::Call(f, args) if f == "fn:PageProperty" => match page_property(f, args, cx)? {
            Property::One(Some(o)) => match o.value() {
                Value::Array(a) => Ok(a),
                _ => Err(f.clone()),
            },
            _ => Err(f.clone()),
        },
        Expr::Call(f, _) => Err(f.clone()),
        _ => Err(k.to_string()),
    }
}

/// This file's pages, as `fn:NumberOfPages` and `fn:PageProperty` (`f`)
/// read them ([`FileCx::pages`]); `f` where they weren't given, and in a
/// row whose `parent::` is a target dictionary, which makes the row's a
/// target under another's `/T`: ISO 32000-2 12.6.4.4 makes each target on
/// the way the current document in turn, so the pages it means are another
/// document's, not this file's.
fn pages<'c>(f: &str, cx: &Cx<'c, '_>) -> Result<&'c [&'c Dict], String> {
    match cx.file.pages {
        Some(pages) if !under_target(cx) => Ok(pages),
        _ => Err(f.to_string()),
    }
}

/// Whether the row's `parent::` is a target dictionary (ISO 32000-2,
/// 12.6.4.4, Table 205): one with `/R`, which an action, with `/S`, hasn't.
fn under_target(cx: &Cx) -> bool {
    let Some(&parent) = cx.parents.first() else {
        return false;
    };
    let has = |key: &[u8]| value_at(parent, At::Key(key), cx).is_some();
    has(b"R") && !has(b"S")
}

/// The page `page`, `fn:PageProperty`'s (`f`) first argument, names: an
/// index, from 0, written or at a path (`@P`), or a reference to a page at
/// a path, the page whose dictionary it resolves to. `f` for a string (a
/// named destination), an index past the pages, or what's no page; the
/// path as written where it has nothing.
fn page<'c>(f: &str, page: &Expr, cx: &Cx<'c, '_>) -> Result<&'c Dict, String> {
    let pages = pages(f, cx)?;
    let index = |i: i64| usize::try_from(i).ok().and_then(|i| pages.get(i)).copied();
    let found = match page {
        Expr::Int(i) => index(*i),
        Expr::Path(p) if p.value => match walk(p, &p.keys, cx)? {
            Some(o) => match o.value() {
                Value::Integer(i) => index(*i),
                _ => {
                    (o.as_dict()).and_then(|d| pages.iter().copied().find(|&p| std::ptr::eq(p, d)))
                }
            },
            None => return Err(p.text.clone()),
        },
        _ => None,
    };
    found.ok_or_else(|| f.to_string())
}

/// What `fn:PageProperty(page, path)` reads (INTERNAL_GRAMMAR.md's
/// "Predicates (declarative functions)"): `path`, its keys and indices from
/// the page's dictionary.
enum Property<'c> {
    /// What's at the path; none where a key or an element isn't there.
    One(Option<&'c Object>),
    /// Where a key follows an array, what each of its elements has at the
    /// rest of the path: `Annots::@NM`, each annotation's `/NM`.
    Each(Vec<Option<&'c Object>>),
}

/// What `fn:PageProperty` (`f`) of `args` reads: its page's ([`page`]),
/// along its path from the page's dictionary, as [`walk`] goes along one,
/// but that a key after an array is each element's ([`Property::Each`]),
/// as INTERNAL_GRAMMAR.md's own example (`fn:PageProperty(@P,Annots::@NM)`)
/// means; past that, a key into an array can't be told, as anywhere. `f`
/// for a path that isn't the page's own keys.
fn page_property<'c>(f: &str, args: &[Expr], cx: &Cx<'c, '_>) -> Result<Property<'c>, String> {
    let [page_at, Expr::Path(path)] = args else {
        return Err(f.to_string());
    };
    let Some((first, rest)) = path.keys.split_first() else {
        return Err(f.to_string());
    };
    if path.base != Base::Here || path.keys.iter().any(|k| wild(k)) {
        return Err(f.to_string());
    }
    let along = |mut at: Option<&'c Object>, keys: &[String]| {
        for key in keys {
            at = match at {
                Some(o) => step(o, key, cx).ok_or_else(|| path.text.clone())?,
                None => None,
            };
        }
        Ok::<_, String>(at)
    };
    let mut at = (page(f, page_at, cx)?.get(first.as_bytes())).and_then(|o| deref(o, cx));
    for (i, key) in rest.iter().enumerate() {
        let Some(o) = at else {
            break;
        };
        match o.value() {
            Value::Array(elements) if key.parse::<usize>().is_err() => {
                let each = (elements.iter())
                    .map(|element| along(deref(element, cx), &rest[i..]))
                    .collect::<Result<_, _>>()?;
                return Ok(Property::Each(each));
            }
            _ => at = step(o, key, cx).ok_or_else(|| path.text.clone())?,
        }
    }
    Ok(Property::One(at))
}

/// What `e`, a side of `==`, reads of each element of an array, where it's
/// `fn:PageProperty` with a key after an array in its path.
fn each<'c>(e: &Expr, cx: &Cx<'c, '_>) -> Option<Vec<Option<&'c Object>>> {
    match e {
        Expr::Group(inner) => each(inner, cx),
        Expr::Call(f, args) if f == "fn:PageProperty" => match page_property(f, args, cx) {
            Ok(Property::Each(each)) => Some(each),
            _ => None,
        },
        _ => None,
    }
}

/// `one==` what an array's elements have (`each`): it holds where one's is
/// equal, an element without it being no match; it doesn't where none is,
/// unless one's can't be compared (another type, or a string whose bytes
/// the reader didn't give), when it can't be told, for `text`.
fn any_equal(one: &Expr, each: &[Option<&Object>], text: String, cx: &Cx) -> Tri {
    let x = match operand(one, cx) {
        Ok(x) => x,
        Err(why) => return Tri::Unknown(why),
    };
    let mut told = true;
    for value in each.iter().flatten() {
        match scalar(value).and_then(|y| equal(&x, &y)) {
            Some(true) => return Tri::Is(true),
            Some(false) => {}
            None => told = false,
        }
    }
    match told {
        true => Tri::Is(false),
        false => Tri::Unknown(text),
    }
}

/// The length in bytes of the string at `k`, a key, path or index; what
/// stands in the way for a string whose bytes the reader didn't give.
fn string_length(k: &Expr, cx: &Cx) -> Result<Scalar, String> {
    let p = named(k).ok_or_else(|| k.to_string())?;
    match walk(&p, &p.keys, cx)?.map(|o| o.value()) {
        Some(Value::String(Str::Bytes(bytes), _)) => Ok(Scalar::Int(bytes.len() as i64)),
        Some(Value::String(..)) => Err("the string's bytes".to_string()),
        _ => Err(p.text.clone()),
    }
}

/// Whether the value at `k` is `v`, or an array holding it
/// (`fn:Contains`, which the model asks of a stream's `/Filter`, a name or
/// an array of them). An array's elements that aren't simple values hold
/// nothing, as in TestGrammar's `fn_Contains`.
fn contains(f: &str, k: &Expr, v: &Expr, cx: &Cx) -> Tri {
    let Expr::Path(p) = k else {
        return Tri::Unknown(f.to_string());
    };
    let want = match operand(v, cx) {
        Ok(want) => want,
        Err(why) => return Tri::Unknown(why),
    };
    let found = match walk(p, &p.keys, cx) {
        Ok(Some(o)) => o,
        Ok(None) => {
            return match default(p, cx) {
                Some(d) => Tri::Is(equal(&d, &want) == Some(true)),
                None => Tri::Unknown(p.text.clone()),
            };
        }
        Err(why) => return Tri::Unknown(why),
    };
    let held = |o: &Object| scalar(o).and_then(|s| equal(&s, &want)) == Some(true);
    Tri::Is(match found.value() {
        Value::Array(a) => a.iter().any(|e| deref(e, cx).is_some_and(held)),
        _ => held(found),
    })
}

/// Whether every `step`-th element of the array at `k`, from the first,
/// is a number no less than the one before (`fn:ArraySortAscending`):
/// false for one that isn't a number, and an empty array sorted.
fn sorted(f: &str, k: &Expr, step: &Expr, cx: &Cx) -> Tri {
    let step = match step {
        Expr::Int(n) if *n >= 1 => usize::try_from(*n).ok(),
        _ => None,
    };
    let Some(step) = step else {
        return Tri::Unknown(f.to_string());
    };
    let elements = match array(k, cx) {
        Ok(elements) => elements,
        Err(why) => return Tri::Unknown(why),
    };
    let numbers: Option<Vec<f64>> = (elements.iter().step_by(step))
        .map(|o| deref(o, cx).and_then(|o| scalar(o)?.number()))
        .collect();
    Tri::Is(numbers.is_some_and(|n| n.windows(2).all(|w| w[0] <= w[1])))
}

/// Whether the row's own value is a string the file wrote unencrypted
/// (`fn:AlwaysUnencrypted`). The rows that ask are strings no reader
/// decrypts (the trailer's `/ID`, the encryption dictionary's), so any
/// string as read is as written, but ciphertext the reader didn't
/// decrypt, which can't be told; anything else isn't a string.
fn unencrypted(f: &str, cx: &Cx) -> Tri {
    match value_at(cx.container, cx.at, cx).map(|o| o.value()) {
        Some(Value::String(Str::Encrypted(_), _)) => Tri::Unknown("the string's bytes".to_string()),
        Some(Value::String(..)) => Tri::Is(true),
        Some(_) => Tri::Is(false),
        None => Tri::Unknown(f.to_string()),
    }
}

/// Whether the row's own value is a string written as a hex string
/// (`fn:IsHexString`), by its [`Form`]: unknown when it has none, as a
/// string built without choosing, or read by a reader that doesn't say.
fn hex(f: &str, cx: &Cx) -> Tri {
    match value_at(cx.container, cx.at, cx).map(|o| o.value()) {
        Some(Value::String(_, Some(form))) => Tri::Is(*form == Form::Hex),
        Some(Value::String(_, None)) | None => Tri::Unknown(f.to_string()),
        Some(_) => Tri::Is(false),
    }
}

/// Whether the row's own value, a string, is a key of the name tree at
/// `tree` (`fn:InNameTree`): false when the row is absent, or the file has
/// no such tree. A row that isn't a string isn't what the function asks
/// of (INTERNAL_GRAMMAR.md: "which must be a PDF string"), and can't be
/// told; nor can one whose bytes the reader didn't give, or one the tree's
/// readable keys don't hold when some of it doesn't read. The references
/// on the way to the tree, and those in it, are followed asking why one
/// doesn't read ([`walk_tried`], [`name_tree`]): where one on the way
/// doesn't, no tree is read, and a key can't be told. The row's own value
/// is read as every value is, null where it doesn't read.
fn in_name_tree(f: &str, tree: &Path, cx: &Cx) -> Tri {
    let key = match value_at(cx.container, cx.at, cx).map(|o| o.value()) {
        None => return Tri::Is(false),
        Some(Value::String(Str::Bytes(key), _)) => key,
        Some(Value::String(..)) => return Tri::Unknown("the string's bytes".to_string()),
        Some(_) => return Tri::Unknown(f.to_string()),
    };
    let root = match walk_tried(tree, cx) {
        Ok(Some(root)) => root,
        Ok(None) => return Tri::Is(false),
        Err(Stop::Step) => return Tri::Unknown(tree.text.clone()),
        Err(Stop::Unread) => return Tri::Unknown(f.to_string()),
    };
    let known = Known {
        at: root.at(),
        id: entry_id(tree, cx),
    };
    // Read with no lock held, as reading it resolves; two threads may
    // both read it, and the first stored is kept.
    let tree = match known {
        Known { at: None, id: None } => Arc::new(name_tree(root, cx)),
        known => {
            let kept = cx.file.trees.lock().get(&known).cloned();
            kept.unwrap_or_else(|| {
                let read = Arc::new(name_tree(root, cx));
                Arc::clone(cx.file.trees.lock().entry(known).or_insert(read))
            })
        }
    };
    match (tree.keys.contains(key), tree.whole) {
        (true, _) => Tri::Is(true),
        (false, true) => Tri::Is(false),
        (false, false) => Tri::Unknown(f.to_string()),
    }
}

/// The number of the object at the end of `p` when its own entry, the
/// last on the way, is a reference: the last of the references that
/// entry starts, as [`deref()`] follows them, never one followed before it.
/// None when the entry is written directly, `p` names none (the container
/// itself, or a parent), or doesn't reach one.
fn entry_id(p: &Path, cx: &Cx) -> Option<ObjectId> {
    let (last, before) = p.keys.split_last()?;
    let raw = match (p.base, before) {
        (Base::Here, []) if wild(last) => entry(cx.container, cx.at, cx),
        (Base::Trailer, []) => cx.file.trailer.get(last.as_bytes()),
        _ => {
            // What holds the entry, as [`walk`] reaches it: a parent by the
            // whole path, whose first key says which.
            let holder = match (p.base, before) {
                (Base::Parent(n), []) => parent(n, &p.keys, cx),
                _ => walk(p, before, cx).ok().flatten(),
            }?;
            let at = match deref(holder, cx)?.value() {
                Value::Array(_) => At::Index(last.parse().ok()?),
                _ => At::Key(last.as_bytes()),
            };
            entry(holder, at, cx)
        }
    }?;
    deref_known(raw, cx)?.id
}

/// The keys of the name tree at `root` (ISO 32000-2, 7.9.6): each node's
/// `/Names` pairs' first, through its `/Kids`, each node once, as deep as
/// [`TREE_DEPTH`] and as many as the work of its file's [`Bounds`] lets, a
/// unit a node charged before it's read; and each `/Names` and `/Kids`
/// array once, however many nodes hold it, so the walk costs what its
/// nodes and the file's arrays do. Each reference in it is followed
/// through [`deref_tried`]: one that doesn't read leaves the tree not
/// whole, and the walk goes on beside it. A `/Names` or `/Kids` that's
/// null, or a reference to nothing, is none, and a kid or a key that is, a
/// part not read, as pdf-semantics' walk reads them.
fn name_tree<'c>(root: &'c Object, cx: &Cx<'c, '_>) -> Tree {
    let mut tree = Tree {
        keys: HashSet::new(),
        whole: true,
    };
    let address = |o: &Object| std::ptr::from_ref(o) as usize;
    // The nodes read, and the arrays.
    let (mut seen, mut arrays) = (HashSet::new(), HashSet::new());
    let mut budget = cx.file.bounds.budget();
    let mut nodes = vec![(root, 0)];
    while let Some((node, depth)) = nodes.pop() {
        if depth > cx.file.caps.tree_depth {
            tree.whole = false;
            continue;
        }
        if seen.contains(&address(node)) {
            continue;
        }
        if budget.charge_work(1).is_err() {
            tree.whole = false;
            continue;
        }
        seen.insert(address(node));
        let Value::Dict(node) = node.value() else {
            tree.whole = false;
            continue;
        };
        // The array at `key`: none where there's none or it's been read
        // already, and `Some(None)` where it isn't an array.
        let mut array = |key: &[u8]| match node.get(key).map(|o| deref_tried(o, cx)) {
            Some(Ok(Some(o))) => match o.value() {
                Value::Array(array) if arrays.insert(address(o)) => Ok(Some(Some(&array[..]))),
                Value::Array(_) => Ok(None),
                _ => Ok(Some(None)),
            },
            Some(Ok(None)) | None => Ok(None),
            Some(Err(Unread)) => Err(Unread),
        };
        match array(b"Names") {
            Ok(Some(Some(names))) => {
                for key in names.iter().step_by(2) {
                    match deref_tried(key, cx).map(|o| o.map(Object::value)) {
                        Ok(Some(Value::String(Str::Bytes(key), _))) => {
                            tree.keys.insert(key.clone());
                        }
                        _ => tree.whole = false,
                    }
                }
            }
            Ok(None) => {}
            Ok(Some(None)) | Err(Unread) => tree.whole = false,
        }
        match array(b"Kids") {
            Ok(Some(Some(kids))) => {
                for kid in kids {
                    match deref_tried(kid, cx) {
                        Ok(Some(kid)) => nodes.push((kid, depth + 1)),
                        Ok(None) | Err(Unread) => tree.whole = false,
                    }
                }
            }
            Ok(None) => {}
            Ok(Some(None)) | Err(Unread) => tree.whole = false,
        }
    }
    tree
}

/// Whether the string at `p` is the fully qualified name of a field of
/// the file's interactive form (`fn:IsFullyQualifiedFieldName`, which
/// this crate defines for a hide action's `/T`, a string of which names a
/// field by its fully qualified name: ISO 32000-2, 12.6.4.11), as text,
/// however each is encoded. A value that isn't a string isn't what the
/// function asks of, and can't be told; nor can one whose text the
/// reader didn't give, or one the form's readable fields don't name when
/// some of it doesn't read. A file without a form has no fields.
fn field_name(f: &str, p: &Path, cx: &Cx) -> Tri {
    let name = match walk(p, &p.keys, cx).map(|o| o.map(|o| o.value())) {
        Ok(Some(Value::String(s, _))) => match s.text() {
            Some(name) => name,
            None => return Tri::Unknown("the string's bytes".to_string()),
        },
        Ok(Some(_)) => return Tri::Unknown(f.to_string()),
        Ok(None) => return Tri::Unknown(p.text.clone()),
        Err(why) => return Tri::Unknown(why),
    };
    // Read outside the cell, as reading them resolves; the first kept.
    let fields = match cx.file.fields.0.get() {
        Some(fields) => fields,
        None => {
            let read = field_names(cx);
            cx.file.fields.0.get_or_init(|| read)
        }
    };
    match (fields.names.contains(name.as_str()), fields.whole) {
        (true, _) => Tri::Is(true),
        (false, true) => Tri::Is(false),
        (false, false) => Tri::Unknown(f.to_string()),
    }
}

/// The fully qualified names of the fields of the catalog's `/AcroForm`
/// (ISO 32000-2, 12.7.4.2): from each field in its `/Fields` down through
/// `/Kids`, each one's partial name, `/T`, after its parent's and a
/// period; one without `/T` has its parent's, as it's another way the same
/// field is shown, not a field of its own, and one at the top without it,
/// none. Each node once, as deep as [`FIELD_DEPTH`] and as many as the
/// work of its file's [`Bounds`] lets, a unit a node charged before it's
/// read, and each name's bytes charged to their memory before it's made: a
/// field past them, and those under it, not named.
fn field_names<'c>(cx: &Cx<'c, '_>) -> Names {
    let mut names = Names {
        names: HashSet::new(),
        whole: true,
    };
    let fields = (cx.file.trailer.get(b"Root").and_then(|o| deref(o, cx)))
        .and_then(|catalog| value_at(catalog, At::Key(b"AcroForm"), cx))
        .and_then(|form| value_at(form, At::Key(b"Fields"), cx));
    let Some(fields) = fields else {
        return names;
    };
    let mut seen = HashSet::new();
    // Each node, its parent's name, and its depth; and what's been spent of
    // the walk's budget, its nodes and the bytes of names made.
    let mut budget = cx.file.bounds.budget();
    let mut nodes: Vec<(&'c Object, Option<Arc<str>>, usize)> = vec![(fields, None, 0)];
    while let Some((node, parent, depth)) = nodes.pop() {
        let address = std::ptr::from_ref(node) as usize;
        if depth > cx.file.caps.field_depth {
            names.whole = false;
            continue;
        }
        if seen.contains(&address) {
            continue;
        }
        if budget.charge_work(1).is_err() {
            names.whole = false;
            continue;
        }
        seen.insert(address);
        let field = match node.value() {
            Value::Array(kids) => {
                for kid in kids {
                    match deref(kid, cx) {
                        Some(kid) => nodes.push((kid, parent.clone(), depth + 1)),
                        None => names.whole = false,
                    }
                }
                continue;
            }
            Value::Dict(field) => field,
            _ => {
                names.whole = false;
                continue;
            }
        };
        let name = match field
            .get(b"T")
            .and_then(|t| deref(t, cx))
            .map(|t| t.value())
        {
            // Its parent's, kept when it was made.
            None => parent,
            Some(Value::String(t, _)) => match t.text() {
                Some(t) => {
                    let size = parent.as_ref().map_or(0, |parent| parent.len() + 1) + t.len();
                    if budget.charge_memory(size).is_err() {
                        names.whole = false;
                        continue;
                    }
                    let name: Arc<str> = match parent {
                        Some(parent) => format!("{parent}.{t}").into(),
                        None => t.into(),
                    };
                    names.names.insert(Arc::clone(&name));
                    Some(name)
                }
                // Neither it nor the fields under it can be named.
                None => {
                    names.whole = false;
                    continue;
                }
            },
            Some(_) => {
                names.whole = false;
                continue;
            }
        };
        if let Some(kids) = field.get(b"Kids").and_then(|k| deref(k, cx)) {
            nodes.push((kids, name, depth + 1));
        }
    }
    names
}

/// Whether the row's container is one of `found`, the objects the
/// structure tree points at or the pages it puts marked content on,
/// known by the number [`Cx::id`] gives, else by its span
/// ([`Objects::has`]): false when each is told apart from it and they're
/// all there are, else unknown.
fn content_item(f: &str, found: &Objects, cx: &Cx) -> Tri {
    let container = Known {
        at: cx.container.at(),
        id: cx.id,
    };
    match (found.has(container), found.whole) {
        (Some(true), _) => Tri::Is(true),
        (Some(false), true) => Tri::Is(false),
        (Some(false), false) | (None, _) => Tri::Unknown(f.to_string()),
    }
}

/// The structure tree's content items ([`Items`]), read the first time
/// they're asked for: outside the cell, as reading them resolves, the
/// first kept.
fn items<'c>(cx: &Cx<'c, '_>) -> &'c Items {
    match cx.file.structure.0.get() {
        Some(items) => items,
        None => {
            let read = structure(cx);
            cx.file.structure.0.get_or_init(|| read)
        }
    }
}

/// The content items of the structure tree from the catalog's
/// `/StructTreeRoot` (ISO 32000-2, 14.7.2 and 14.7.5): a structure
/// element's kids, through its `/K`, are elements, marked-content
/// identifiers (an integer, on the element's `/Pg`), marked-content
/// references (MCR, on their own `/Pg`, else the element's; one in a
/// form XObject's stream, `/Stm`, isn't on the page) and object references
/// (OBJR, to their `/Obj`). An MCR or OBJR is told by its `/Type`, or
/// without one by its `/MCID` or `/Obj` where an element would have `/S`.
/// Each page and object is [`Known`] as its entry, `/Pg` or `/Obj`, names
/// it. A file without a structure tree has no content items. Each
/// dictionary is read once, and an array once under each page it's
/// reached from, as its marked-content identifiers are on the page of the
/// element it's reached from, so an array that holds itself is read once;
/// as deep as [`STRUCTURE_DEPTH`], and no more dictionaries, and kids of
/// an array read again under another page, than the work of its file's
/// [`Bounds`] lets, a unit each, charged before it's read; what reading an
/// array again holds beyond the file's own objects is charged to their
/// memory.
fn structure<'c>(cx: &Cx<'c, '_>) -> Items {
    let mut items = Items {
        objects: Objects::new(),
        pages: Objects::new(),
    };
    let address = |o: &Object| std::ptr::from_ref(o) as usize;
    let Some(root) = (cx.file.trailer.get(b"Root").and_then(|o| deref(o, cx)))
        .and_then(|catalog| value_at(catalog, At::Key(b"StructTreeRoot"), cx))
    else {
        return items;
    };
    // The dictionaries read; the arrays read, and each with the pages it's
    // been read under.
    let (mut seen, mut arrays, mut read) = (HashSet::new(), HashSet::new(), HashSet::new());
    // Each node, the page of the element it's a kid of, and its depth; and
    // how many have been counted.
    let mut nodes: Vec<(&'c Object, Option<Known>, usize)> = Vec::new();
    if let Some(kids) = value_at(root, At::Key(b"K"), cx) {
        nodes.push((kids, None, 0));
    }
    let mut budget = cx.file.bounds.budget();
    let cut = 'walk: {
        while let Some((node, page, depth)) = nodes.pop() {
            if depth > cx.file.caps.structure_depth {
                items.objects.whole = false;
                items.pages.whole = false;
                continue;
            }
            match node.value() {
                Value::Array(kids) => {
                    if !read.insert((address(node), page)) {
                        continue;
                    }
                    // Read again, under another page: its kids counted, and
                    // what that holds beyond the file's own objects, the
                    // array's entry under the page and its kids on the stack,
                    // charged to memory.
                    if !arrays.insert(address(node)) {
                        let kids_read = u64::try_from(kids.len()).unwrap_or(u64::MAX);
                        let held = (kids.len())
                            .saturating_mul(size_of::<(&Object, Option<Known>, usize)>())
                            .saturating_add(size_of::<(usize, Option<Known>)>());
                        if budget.charge_work(kids_read).is_err()
                            || budget.charge_memory(held).is_err()
                        {
                            break 'walk true;
                        }
                    }
                    for kid in kids {
                        if let Some(kid) = deref(kid, cx) {
                            nodes.push((kid, page, depth + 1));
                        }
                    }
                }
                // A marked-content identifier, on the element's page.
                Value::Integer(_) => match page {
                    Some(page) => items.pages.insert(page),
                    None => items.pages.whole = false,
                },
                Value::Dict(d) => {
                    if seen.contains(&address(node)) {
                        continue;
                    }
                    if budget.charge_work(1).is_err() {
                        break 'walk true;
                    }
                    seen.insert(address(node));
                    let name = |key: &[u8]| d.get(key).and_then(|o| deref(o, cx)?.as_name());
                    let has = |key: &[u8]| d.get(key).and_then(|o| deref(o, cx)).is_some();
                    let own_page = d.get(b"Pg").and_then(|o| deref_known(o, cx));
                    let element = !has(b"S");
                    if name(b"Type") == Some(b"MCR") || (element && has(b"MCID")) {
                        if has(b"Stm") {
                            continue;
                        }
                        match own_page.or(page) {
                            Some(page) => items.pages.insert(page),
                            None => items.pages.whole = false,
                        }
                    } else if name(b"Type") == Some(b"OBJR") || (element && has(b"Obj")) {
                        match d.get(b"Obj").and_then(|o| deref_known(o, cx)) {
                            Some(object) => items.objects.insert(object),
                            None => items.objects.whole = false,
                        }
                    } else if let Some(kids) = d.get(b"K").and_then(|o| deref(o, cx)) {
                        nodes.push((kids, own_page, depth + 1));
                    }
                }
                _ => {}
            }
        }
        false
    };
    if cut {
        items.objects.whole = false;
        items.pages.whole = false;
    }
    items
}

/// Whether the row's own value, a name, is a key of the dictionary at
/// `map` (`fn:InKeyMap`, which the model asks of a destination's name in
/// the catalog's `/Dests`): false when the row is absent, or the file has
/// no such dictionary; and a row that isn't a name can't be told.
fn in_key_map(f: &str, map: &Path, cx: &Cx) -> Tri {
    let key = match value_at(cx.container, cx.at, cx).map(|o| o.value()) {
        None => return Tri::Is(false),
        Some(Value::Name(key)) => key,
        Some(_) => return Tri::Unknown(f.to_string()),
    };
    match walk(map, &map.keys, cx).map(|o| o.map(|o| o.value())) {
        Ok(Some(Value::Dict(map))) => Tri::Is(map.get(key).and_then(|o| deref(o, cx)).is_some()),
        Ok(None) => Tri::Is(false),
        Ok(Some(_)) => Tri::Unknown(f.to_string()),
        Err(why) => Tri::Unknown(why),
    }
}

/// Whether the file is a Tagged PDF (`fn:IsPDFTagged`): its catalog's
/// `/MarkInfo /Marked` true, which is false when absent (ISO 32000-2,
/// 14.7.1).
fn tagged(cx: &Cx) -> Tri {
    let marked = Path {
        base: Base::Trailer,
        keys: ["Root", "MarkInfo", "Marked"].map(String::from).to_vec(),
        value: true,
        text: "trailer::Catalog::MarkInfo::@Marked".to_string(),
    };
    match walk(&marked, &marked.keys, cx) {
        Ok(o) => Tri::Is(o.is_some_and(|o| matches!(o.value(), Value::Bool(true)))),
        Err(why) => Tri::Unknown(why),
    }
}

/// The DefaultValue that stands in for the key `p` names when the
/// container lacks it ([`Cx::defaults`]): a constant, the one of a key
/// whose types have one between them. None for a path or `@*`, or for a
/// default that's an array, another key's value, or a predicate
/// (INTERNAL_GRAMMAR.md, "Column 8 - DefaultValue"), as for a key with no
/// default.
fn default(p: &Path, cx: &Cx) -> Option<Scalar> {
    let table = cx.defaults?;
    let ([key], Base::Here) = (&p.keys[..], p.base) else {
        return None;
    };
    if wild(key) {
        return None;
    }
    let at = match key.parse() {
        Ok(i) => At::Index(i),
        Err(_) => At::Key(key.as_bytes()),
    };
    // Not a wildcard row's, which has no default of the key's own.
    let row = table.row(at).filter(|row| row.key == *key)?;
    let text = match row.r#type.len() {
        1 => row.default_value.as_str(),
        // `[];[None]`: a default for each type, or none.
        _ => {
            let parts = split(&row.default_value, ';').ok()?;
            let mut given = (parts.iter())
                .map(|part| part.strip_prefix('[')?.strip_suffix(']'))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .filter(|part| !part.is_empty());
            let first = given.next()?;
            if !given.all(|part| part == first) {
                return None;
            }
            first
        }
    };
    match parse(text).ok()? {
        Expr::Int(i) => Some(Scalar::Int(i)),
        Expr::Real(r) => r.parse().ok().map(Scalar::Real),
        Expr::Bool(b) => Some(Scalar::Bool(b)),
        Expr::Str(s) => Some(Scalar::Str(s)),
        Expr::Path(name) if !name.value && name.base == Base::Here => match &name.keys[..] {
            [name] if !wild(name) => Some(Scalar::Name(name.as_bytes().to_vec())),
            _ => None,
        },
        _ => None,
    }
}

/// A number arithmetic reads and makes.
#[derive(Debug, Clone, Copy)]
enum Num {
    Int(i64),
    Real(f64),
}

/// `whole`, `first` and the operators and operands after it, as a
/// number: `*` and `mod` before `+` and `-`, each left to right. Integers
/// stay integers and a real makes a real, as TestGrammar's
/// `ProcessPredicate` types them. `mod` takes integers, a real that's
/// whole standing for one, and its remainder has the sign of what's
/// divided, as there. What's in the way is the error: an operand that
/// can't be read, or isn't a number; or `whole`, for an integer that
/// overflows, a `mod` of a fraction, or of 0.
fn arithmetic(
    whole: &Expr,
    first: &Expr,
    rest: &[(Arith, Expr)],
    cx: &Cx,
) -> Result<Scalar, String> {
    let number = |e: &Expr| match operand(e, cx)? {
        Scalar::Int(i) => Ok(Num::Int(i)),
        Scalar::Real(r) => Ok(Num::Real(r)),
        _ => Err(e.to_string()),
    };
    let apply = |op: Arith, a: Num, b: Num| -> Result<Num, String> {
        let integer = |n: Num| match n {
            Num::Int(i) => Some(i),
            // Within i64, exactly: `as` saturates past it.
            Num::Real(r) if r.fract() == 0.0 && r.abs() < 9.0e15 => Some(r as i64),
            Num::Real(_) => None,
        };
        let real = |n: Num| match n {
            Num::Int(i) => i as f64,
            Num::Real(r) => r,
        };
        let done = match (op, a, b) {
            (Arith::Mod, a, b) => integer(a)
                .zip(integer(b))
                .and_then(|(a, b)| a.checked_rem(b))
                .map(Num::Int),
            (Arith::Add, Num::Int(a), Num::Int(b)) => a.checked_add(b).map(Num::Int),
            (Arith::Sub, Num::Int(a), Num::Int(b)) => a.checked_sub(b).map(Num::Int),
            (Arith::Mul, Num::Int(a), Num::Int(b)) => a.checked_mul(b).map(Num::Int),
            (Arith::Add, a, b) => Some(Num::Real(real(a) + real(b))),
            (Arith::Sub, a, b) => Some(Num::Real(real(a) - real(b))),
            (Arith::Mul, a, b) => Some(Num::Real(real(a) * real(b))),
        };
        done.ok_or_else(|| whole.to_string())
    };
    // Each term's sign, and its value with `*` and `mod` applied.
    let mut terms = vec![(Arith::Add, number(first)?)];
    for (op, e) in rest {
        let n = number(e)?;
        match op {
            Arith::Mul | Arith::Mod => {
                let (_, term) = terms.last_mut().expect("never empty");
                *term = apply(*op, *term, n)?;
            }
            Arith::Add | Arith::Sub => terms.push((*op, n)),
        }
    }
    let (_, mut total) = terms[0];
    for &(op, n) in &terms[1..] {
        total = apply(op, total, n)?;
    }
    Ok(match total {
        Num::Int(i) => Scalar::Int(i),
        Num::Real(r) => Scalar::Real(r),
    })
}

/// `e`'s version, when it's a version as the model writes one.
fn version_of(e: &Expr) -> Option<Version> {
    match e {
        Expr::Real(text) => version(text),
        _ => None,
    }
}

impl Cmp {
    /// Every comparison, the longer of those that start alike first.
    const ALL: [Cmp; 6] = [Cmp::Eq, Cmp::Ne, Cmp::Le, Cmp::Ge, Cmp::Lt, Cmp::Gt];

    /// As the model writes it: `==`, `<=`.
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Cmp::Eq => "==",
            Cmp::Ne => "!=",
            Cmp::Lt => "<",
            Cmp::Le => "<=",
            Cmp::Gt => ">",
            Cmp::Ge => ">=",
        }
    }

    /// Whether it holds of two values in `order`.
    fn holds(self, order: Ordering) -> bool {
        match self {
            Cmp::Eq => order.is_eq(),
            Cmp::Ne => order.is_ne(),
            Cmp::Lt => order.is_lt(),
            Cmp::Le => order.is_le(),
            Cmp::Gt => order.is_gt(),
            Cmp::Ge => order.is_ge(),
        }
    }
}

impl Arith {
    const ALL: [Arith; 4] = [Arith::Add, Arith::Sub, Arith::Mul, Arith::Mod];

    /// As the model writes it: `-` and `*` spaced, to tell them from a
    /// negative number and a wildcard, and `mod` (INTERNAL_GRAMMAR.md,
    /// "Predicates (declarative functions)").
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Arith::Add => "+",
            Arith::Sub => " - ",
            Arith::Mul => " * ",
            Arith::Mod => " mod ",
        }
    }
}

/// A predicate as the model writes it, which every one in the model
/// prints back as.
impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let join = |f: &mut fmt::Formatter, items: &[Expr], sep: &str| -> fmt::Result {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    f.write_str(sep)?;
                }
                write!(f, "{item}")?;
            }
            Ok(())
        };
        match self {
            Expr::Call(name, args) => {
                write!(f, "{name}(")?;
                join(f, args, ",")?;
                f.write_str(")")
            }
            Expr::Group(inner) => write!(f, "({inner})"),
            Expr::And(items) => join(f, items, AND),
            Expr::Or(items) => join(f, items, OR),
            Expr::Cmp(op, a, b) => write!(f, "{a}{}{b}", op.symbol()),
            Expr::Arith(first, rest) => {
                write!(f, "{first}")?;
                for (op, e) in rest {
                    write!(f, "{}{e}", op.symbol())?;
                }
                Ok(())
            }
            Expr::Path(p) => f.write_str(&p.text),
            Expr::Int(i) => write!(f, "{i}"),
            Expr::Real(text) => f.write_str(text),
            Expr::Str(s) => write!(f, "'{s}'"),
            Expr::Bool(b) => write!(f, "{b}"),
            Expr::Null => f.write_str("null"),
        }
    }
}

/// A recursive descent over a predicate's text, as INTERNAL_GRAMMAR.md's
/// "Predicates (declarative functions)" spaces it: a space each side of
/// `&&`, `||`, `-`, `*` and `mod`, and nowhere else.
struct Parser<'s> {
    text: &'s str,
    at: usize,
    /// How many terms the parser is inside.
    depth: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn eat(&mut self, token: &str) -> bool {
        let ate = self.rest().starts_with(token);
        if ate {
            self.at += token.len();
        }
        ate
    }

    /// The one of `ops` the text goes on with.
    fn peek<T: Copy, const N: usize>(
        &self,
        ops: [T; N],
        symbol: fn(T) -> &'static str,
    ) -> Option<T> {
        ops.into_iter()
            .find(|&op| self.rest().starts_with(symbol(op)))
    }

    fn expect(&mut self, token: &'static str) -> Result<(), Error> {
        if !self.eat(token) {
            return Err(Error::Expected {
                predicate: self.text.to_string(),
                token,
                at: self.at,
                rest: self.rest().to_string(),
            });
        }
        Ok(())
    }

    /// Comparisons joined by `&&` or by `||`: mixing them takes brackets
    /// (INTERNAL_GRAMMAR.md, "Validation of predicates").
    fn expr(&mut self) -> Result<Expr, Error> {
        let first = self.comparison()?;
        let (op, other, joined): (_, _, fn(Vec<Expr>) -> Expr) = match self.rest() {
            rest if rest.starts_with(AND) => (AND, OR, Expr::And),
            rest if rest.starts_with(OR) => (OR, AND, Expr::Or),
            _ => return Ok(first),
        };
        let mut items = vec![first];
        while self.eat(op) {
            items.push(self.comparison()?);
        }
        if self.rest().starts_with(other) {
            return Err(Error::Mixed {
                predicate: self.text.to_string(),
                at: self.at,
            });
        }
        Ok(joined(items))
    }

    /// Arithmetic, maybe compared.
    fn comparison(&mut self) -> Result<Expr, Error> {
        let left = self.arith()?;
        let Some(op) = self.peek(Cmp::ALL, Cmp::symbol) else {
            return Ok(left);
        };
        self.at += op.symbol().len();
        let right = self.arith()?;
        Ok(Expr::Cmp(op, Box::new(left), Box::new(right)))
    }

    /// Terms joined by arithmetic.
    fn arith(&mut self) -> Result<Expr, Error> {
        let first = self.term()?;
        let mut rest = Vec::new();
        while let Some(op) = self.peek(Arith::ALL, Arith::symbol) {
            self.at += op.symbol().len();
            rest.push((op, self.term()?));
        }
        Ok(if rest.is_empty() {
            first
        } else {
            Expr::Arith(Box::new(first), rest)
        })
    }

    /// A bracketed expression, a call, a string or a word, inside no more
    /// than [`DEPTH`] others.
    fn term(&mut self) -> Result<Expr, Error> {
        if self.depth >= DEPTH {
            return Err(Error::Nested {
                predicate: self.text.to_string(),
                at: self.at,
            });
        }
        self.depth += 1;
        let term = self.term_within();
        self.depth -= 1;
        term
    }

    fn term_within(&mut self) -> Result<Expr, Error> {
        if self.eat("(") {
            let inner = self.expr()?;
            self.expect(")")?;
            return Ok(Expr::Group(Box::new(inner)));
        }
        if self.eat("fn:") {
            return self.call();
        }
        let text = self.text;
        if self.eat("'") {
            // Never empty, and without escapes (TestGrammar's `ArlString`).
            let rest = &text[self.at..];
            let end = rest.find('\'').ok_or_else(|| Error::StringOpen {
                predicate: text.to_string(),
            })?;
            if end == 0 {
                return Err(Error::EmptyString {
                    predicate: text.to_string(),
                    at: self.at,
                });
            }
            self.at += end + 1;
            return Ok(Expr::Str(rest[..end].to_string()));
        }
        let rest = &text[self.at..];
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || "_.-*@:".contains(c)))
            .unwrap_or(rest.len());
        if len == 0 {
            return Err(Error::Term {
                predicate: text.to_string(),
                at: self.at,
                rest: rest.to_string(),
            });
        }
        self.at += len;
        word(text, &rest[..len])
    }

    /// `Name(...)`, after a call's `fn:`: none, one or two arguments
    /// (INTERNAL_GRAMMAR.md, "Validation of predicates").
    fn call(&mut self) -> Result<Expr, Error> {
        let text = self.text;
        let rest = &text[self.at..];
        let len = (rest.find(|c: char| !c.is_ascii_alphanumeric())).unwrap_or(rest.len());
        let name = &rest[..len];
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(Error::Call {
                predicate: text.to_string(),
                at: self.at,
            });
        }
        self.at += len;
        self.expect("(")?;
        let mut args = Vec::new();
        if !self.eat(")") {
            args.push(self.expr()?);
            if self.eat(",") {
                args.push(self.expr()?);
            }
            self.expect(")")?;
        }
        Ok(Expr::Call(format!("fn:{name}"), args))
    }
}

/// A word of `predicate`: `true`, `false` or `null`, an integer, a real,
/// or else a path.
fn word(predicate: &str, word: &str) -> Result<Expr, Error> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = word.strip_prefix('-').unwrap_or(word);
    let real = unsigned
        .split_once('.')
        .is_some_and(|(whole, fraction)| digits(whole) && digits(fraction));
    Ok(match word {
        "true" => Expr::Bool(true),
        "false" => Expr::Bool(false),
        "null" => Expr::Null,
        _ if digits(unsigned) => Expr::Int(word.parse().map_err(|error| Error::Range {
            predicate: predicate.to_string(),
            word: word.to_string(),
            error,
        })?),
        _ if real => Expr::Real(word.to_string()),
        _ => Expr::Path(path(predicate, word)?),
    })
}

/// `A::B::@C`, a word of `predicate`, as a path: `parent::`s or a
/// `trailer::` first, then keys, which only `parent` (the object itself)
/// may go without.
fn path(predicate: &str, text: &str) -> Result<Path, Error> {
    let mut keys: Vec<&str> = text.split("::").collect();
    let mut value = false;
    if let Some(last) = keys.last_mut()
        && let Some(key) = last.strip_prefix('@')
    {
        *last = key;
        value = true;
    }
    let parents = keys.iter().take_while(|&&k| k == "parent").count();
    let (base, skip) = match keys[0] {
        _ if parents > 0 => (Base::Parent(parents), parents),
        "trailer" => (Base::Trailer, 1),
        _ => (Base::Here, 0),
    };
    let mut keys: Vec<String> = keys[skip..].iter().map(|k| k.to_string()).collect();
    if base == Base::Trailer && keys.first().is_some_and(|k| k == "Catalog") {
        keys[0] = "Root".to_string();
    }
    let parent = matches!(base, Base::Parent(_));
    if keys.is_empty() && !parent {
        return Err(Error::Nothing {
            predicate: predicate.to_string(),
            path: text.to_string(),
        });
    }
    if let Some(key) = keys.iter().find(|k| !key_like(k)) {
        return Err(Error::Key {
            predicate: predicate.to_string(),
            path: text.to_string(),
            key: key.clone(),
        });
    }
    Ok(Path {
        base,
        keys,
        value,
        text: text.to_string(),
    })
}

/// Whether a path may go through `key`: a key or an index, `*`, or a
/// repeating row's `1*` (INTERNAL_GRAMMAR.md, "Column 1 - Key"); never
/// `parent` or `trailer` past the path's start.
fn key_like(key: &str) -> bool {
    let plain =
        !key.is_empty() && (key.bytes()).all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    let repeat = (key.strip_suffix('*')).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
    !matches!(key, "parent" | "trailer") && (plain || repeat)
}

#[cfg(test)]
mod tests {
    //! The predicate language: every predicate in the model parses and
    //! prints back as written, with a census of its functions; and each
    //! supported function means what INTERNAL_GRAMMAR.md says, on the
    //! model's own cells where it has them.

    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::sync::Barrier;
    use std::thread::ThreadId;

    use pdf_objects::{Dict, Unreadable, Why, dict, resolve_fn};

    use super::*;
    use crate::grammar::{self, Grammar, Row, model, split};

    /// A version the model names.
    fn v(text: &str) -> Version {
        version(text).unwrap()
    }

    /// Every predicate in the model, read from its tables as they are:
    /// where it is (table, line and column) and its text. A cell is split
    /// into its types' groups and those into their items
    /// (INTERNAL_GRAMMAR.md, "TSV Data Fields"); Key holds none, and Note
    /// is prose.
    fn predicates() -> Vec<(String, String)> {
        let mut found = Vec::new();
        for &(name, text) in model::TABLES {
            for (i, line) in text.lines().enumerate().skip(1) {
                let cells: Vec<&str> = line.split('\t').collect();
                for (column, cell) in grammar::HEADER.iter().zip(&cells).take(11).skip(1) {
                    for group in split(cell, ';').unwrap() {
                        let inner = group.strip_prefix('[').and_then(|g| g.strip_suffix(']'));
                        for item in split(inner.unwrap_or(group), ',').unwrap() {
                            if item.contains("fn:") {
                                found
                                    .push((format!("{name}:{} {column}", i + 1), item.to_string()));
                            }
                        }
                    }
                }
            }
        }
        found
    }

    /// Every call in `e`, by function, counted into `census`.
    fn calls(e: &Expr, census: &mut BTreeMap<String, usize>) {
        match e {
            Expr::Call(name, args) => {
                *census.entry(name.clone()).or_default() += 1;
                args.iter().for_each(|a| calls(a, census));
            }
            Expr::Group(inner) => calls(inner, census),
            Expr::And(items) | Expr::Or(items) => items.iter().for_each(|i| calls(i, census)),
            Expr::Cmp(_, a, b) => {
                calls(a, census);
                calls(b, census);
            }
            Expr::Arith(first, rest) => {
                calls(first, census);
                rest.iter().for_each(|(_, e)| calls(e, census));
            }
            Expr::Path(_)
            | Expr::Int(_)
            | Expr::Real(_)
            | Expr::Str(_)
            | Expr::Bool(_)
            | Expr::Null => {}
        }
    }

    /// How deeply `text` nests its brackets.
    fn nesting(text: &str) -> usize {
        let (mut depth, mut deepest, mut quoted) = (0usize, 0, false);
        for c in text.chars() {
            match c {
                '\'' => quoted = !quoted,
                '(' if !quoted => {
                    depth += 1;
                    deepest = deepest.max(depth);
                }
                ')' if !quoted => depth -= 1,
                _ => {}
            }
        }
        deepest
    }

    #[test]
    fn every_predicate_in_the_model_parses() {
        let all = predicates();
        let mut census = BTreeMap::new();
        let mut failed = Vec::new();
        for (at, text) in &all {
            match parse(text) {
                Ok(e) => {
                    assert_eq!(e.to_string(), *text, "{at}: it prints back as written");
                    calls(&e, &mut census);
                }
                Err(e) => failed.push(format!("{at}: {e:#}")),
            }
        }
        assert!(
            failed.is_empty(),
            "{} of {} predicates don't parse:\n{}",
            failed.len(),
            all.len(),
            failed.join("\n")
        );
        // Every `fn:` in the model's cells is a call in one of them.
        let mut written = 0;
        for &(_, text) in model::TABLES {
            for line in text.lines().skip(1) {
                let cells = line.split('\t').take(11).skip(1);
                written += cells.map(|cell| cell.matches("fn:").count()).sum::<usize>();
            }
        }
        assert_eq!(census.values().sum::<usize>(), written);
        for &name in SUPPORTED {
            assert!(
                census.contains_key(name),
                "{name} is supported but the model has none"
            );
        }

        let deepest = all.iter().map(|(_, text)| nesting(text)).max().unwrap();
        println!(
            "Arlington predicates: {} in the model's cells, {written} calls of {} functions, nested at most {deepest} deep",
            all.len(),
            census.len()
        );
        let mut by_count: Vec<_> = census.iter().collect();
        by_count.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (name, n) in by_count {
            let supported = if SUPPORTED.contains(&name.as_str()) {
                "supported"
            } else {
                "unsupported: unknown, counted"
            };
            println!("  {n:>5}  {name:<34} {supported}");
        }
    }

    #[test]
    fn every_since_required_and_indirect_reference_cell_has_a_form_its_reader_reads() {
        let mut since_in = BTreeMap::new();
        let mut extensions = 0;
        for table in Grammar::embedded().tables() {
            for row in &table.rows {
                let at = format!("{}:{}", table.name, row.line);
                match since(&row.since_version, &none()) {
                    Since::In(v) => *since_in.entry(v).or_insert(0) += 1,
                    Since::Extension(_) => extensions += 1,
                    Since::Unknown(cell) => panic!("{at}: SinceVersion {cell:?} doesn't read"),
                }
                if !matches!(row.required.as_str(), "TRUE" | "FALSE") {
                    let call = parse(&row.required).unwrap();
                    assert!(
                        matches!(&call, Expr::Call(f, args) if f == "fn:IsRequired" && args.len() == 1),
                        "{at}: Required {call}"
                    );
                }
                for cell in &row.indirect_reference {
                    if !matches!(cell.as_str(), "TRUE" | "FALSE") {
                        let call = parse(cell).unwrap();
                        let Expr::Call(f, args) = &call else {
                            panic!("{at}: IndirectReference {call}");
                        };
                        assert!(
                            matches!(f.as_str(), "fn:MustBeDirect" | "fn:MustBeIndirect")
                                && args.len() <= 1,
                            "{at}: IndirectReference {call}"
                        );
                    }
                }
            }
        }
        let by_version: Vec<String> = (since_in.iter()).map(|(v, n)| format!("{v} {n}")).collect();
        println!(
            "SinceVersion: {extensions} keys an extension's; by version, {}",
            by_version.join(", ")
        );
    }

    /// The trailer and objects of a file, for predicates to read; its
    /// length, when it says.
    struct File {
        trailer: Dict,
        objects: BTreeMap<ObjectId, Object>,
        size: Option<usize>,
        /// The extensions it's checked under.
        extensions: BTreeSet<String>,
        /// Its pages, when given, each its object's number.
        pages: Option<Vec<u32>>,
    }

    /// No extensions.
    fn none() -> BTreeSet<String> {
        BTreeSet::new()
    }

    impl File {
        fn new(trailer: Dict, objects: impl IntoIterator<Item = (u32, Object)>) -> File {
            let objects = objects
                .into_iter()
                .map(|(n, o)| (ObjectId::new(n, 0), o))
                .collect();
            File {
                trailer,
                objects,
                size: None,
                extensions: BTreeSet::new(),
                pages: None,
            }
        }

        /// What `f` says of the row at `at` in `container`, reached through
        /// `parents`, in this file at `version`.
        fn eval<T: PartialEq + fmt::Debug>(
            &self,
            container: &Object,
            at: At,
            parents: &[&Object],
            version: &str,
            f: impl Fn(&Cx) -> T,
        ) -> T {
            self.eval_with(None, container, at, parents, version, f)
        }

        /// [`File::eval`] with `defaults`, as for a SpecialCase. It says
        /// the same through a [`FileCx`] given the embedded model, which
        /// keeps its rows' predicates parsed, and one given none.
        fn eval_with<T: PartialEq + fmt::Debug>(
            &self,
            defaults: Option<&Table>,
            container: &Object,
            at: At,
            parents: &[&Object],
            version: &str,
            f: impl Fn(&Cx) -> T,
        ) -> T {
            let resolve = resolve_fn(|id: ObjectId| self.objects.get(&id));
            let pages: Option<Vec<&Dict>> = (self.pages.as_ref()).map(|pages| {
                let page = |n| self.objects[&ObjectId::new(n, 0)].as_dict().unwrap();
                pages.iter().map(|&n| page(n)).collect()
            });
            let [alone, given] = [None, Some(Grammar::embedded())].map(|grammar| {
                let file = FileCx::new(&self.trailer, v(version), &resolve)
                    .size(self.size)
                    .extensions(&self.extensions);
                let file = match grammar {
                    Some(grammar) => file.grammar(grammar),
                    None => file,
                };
                let file = match &pages {
                    Some(pages) => file.pages(pages),
                    None => file,
                };
                f(&file.at(container, at).parents(parents).defaults(defaults))
            });
            assert_eq!(given, alone, "through the model's parses and without");
            alone
        }

        /// What `f` says over one [`FileCx`] of this file at `version`,
        /// every row it makes reading the same; and how many times each
        /// object was resolved.
        fn counted<T>(
            &self,
            version: &str,
            f: impl FnOnce(&FileCx) -> T,
        ) -> (T, BTreeMap<ObjectId, usize>) {
            let resolved = RefCell::new(BTreeMap::new());
            let said = {
                let resolve = resolve_fn(|id: ObjectId| {
                    *resolved.borrow_mut().entry(id).or_insert(0) += 1;
                    self.objects.get(&id)
                });
                let file = FileCx::new(&self.trailer, v(version), &resolve)
                    .size(self.size)
                    .extensions(&self.extensions);
                f(&file)
            };
            (said, resolved.into_inner())
        }
    }

    /// A file with nothing but a catalog, object 1.
    fn bare() -> File {
        let catalog = dict! { "Type" => Object::name("Catalog") }.into();
        File::new(dict! { "Root" => Object::reference(1) }, [(1, catalog)])
    }

    /// The model's row `key` of `table`.
    fn row(table: &str, key: &[u8]) -> &'static Row {
        let table = Grammar::embedded().table(table).unwrap();
        table.row(At::Key(key)).unwrap()
    }

    /// `text` held of `container` at `version` in `file`.
    fn holds_in(file: &File, container: &Object, version: &str, text: &str) -> Truth {
        file.eval(container, At::Key(b"X"), &[], version, |cx| holds(text, cx))
    }

    /// `cell` as Required of `container` at `version` in `file`.
    fn required_in(file: &File, container: &Object, version: &str, cell: &str) -> Truth {
        file.eval(container, At::Key(b"X"), &[], version, |cx| {
            required(cell, cx)
        })
    }

    fn unknown(why: &str) -> Truth {
        Truth::Unknown(why.to_string())
    }

    fn integers(n: impl IntoIterator<Item = i64>) -> Object {
        n.into_iter().map(Object::from).collect::<Vec<_>>().into()
    }

    #[test]
    fn is_present_reads_keys_paths_from_the_trailer_and_any_entry() {
        let catalog = dict! { "Type" => Object::name("Catalog"), "PieceInfo" => dict! {} }.into();
        let file = File::new(dict! { "Root" => Object::reference(1) }, [(1, catalog)]);
        let here = dict! {
            "Null" => Object::null(),
            "Gone" => Object::reference(9),
            "Kept" => 1,
        }
        .into();
        let present = |text: &str| holds_in(&file, &here, "1.7", text);
        assert_eq!(
            present("fn:IsPresent(trailer::Catalog::PieceInfo)"),
            Truth::True
        );
        assert_eq!(
            present("fn:IsPresent(trailer::Root::PieceInfo)"),
            Truth::True,
            "Root is Catalog"
        );
        assert_eq!(
            present("fn:IsPresent(trailer::Info::ModDate)"),
            Truth::False
        );
        assert_eq!(present("fn:IsPresent(Kept)"), Truth::True);
        assert_eq!(
            present("fn:IsPresent(Null)"),
            Truth::False,
            "null is absent"
        );
        assert_eq!(
            present("fn:IsPresent(Gone)"),
            Truth::False,
            "a reference to no object is null"
        );
        assert_eq!(present("fn:Not(fn:IsPresent(Gone))"), Truth::True);

        // An annotation's color has a third element if it has a second: an
        // array's element by its index.
        let colors = Grammar::embedded().table("ArrayOf_4NumbersColorAnnotation");
        let second = &colors.unwrap().row(At::Index(1)).unwrap().special_case[0];
        for (color, met) in [(vec![0, 1], Truth::False), (vec![0, 1, 0], Truth::True)] {
            let color = integers(color);
            let is = file.eval(&color, At::Index(1), &[], "1.7", |cx| holds(second, cx));
            assert_eq!(is, met, "{second}: {color:?}");
        }

        // An annotation's AS is required when its appearances are
        // dictionaries of states, not when they're one stream each.
        let appearance = || Object::stream(dict! { "Subtype" => Object::name("Form") });
        let annot = |n: Object| Object::from(dict! { "AP" => dict! { "N" => n } });
        let states = annot(dict! { "Off" => appearance(), "On" => appearance() }.into());
        let one = annot(appearance());
        let empty = annot(dict! { "Off" => Object::null() }.into());
        let as_ = &row("AnnotSquare", b"AS").required;
        assert_eq!(required_in(&file, &states, "1.7", as_), Truth::True);
        assert_eq!(required_in(&file, &one, "1.7", as_), Truth::False);
        assert_eq!(
            required_in(&file, &empty, "1.7", as_),
            Truth::False,
            "a null entry is none"
        );

        // The trailer's Info, from 1.4 with a catalog's PieceInfo: its
        // ModDate. Without PieceInfo, or before 1.4, it asks nothing.
        let info = &row("FileTrailer", b"Info").special_case[0];
        let with = |info_dict: Dict, catalog: Dict| {
            File::new(
                dict! { "Root" => Object::reference(1), "Info" => Object::reference(2) },
                [(1, catalog.into()), (2, info_dict.into())],
            )
        };
        let pieces = || dict! { "PieceInfo" => dict! {} };
        let dated = || dict! { "ModDate" => Object::text("D:20261024") };
        for (file, version, met) in [
            (with(dated(), pieces()), "1.4", Truth::True),
            (with(dict! {}, pieces()), "1.4", Truth::False),
            (with(dict! {}, pieces()), "1.3", Truth::True),
            (with(dict! {}, dict! {}), "1.7", Truth::True),
        ] {
            let trailer = Object::from(file.trailer.clone());
            assert_eq!(
                holds_in(&file, &trailer, version, info),
                met,
                "at {version}"
            );
        }
    }

    #[test]
    fn the_trailers_info_is_required_from_1_4_when_the_catalog_has_piece_info() {
        let info = &row("FileTrailer", b"Info").required;
        let pieces = dict! { "Type" => Object::name("Catalog"), "PieceInfo" => dict! {} }.into();
        let file = File::new(dict! { "Root" => Object::reference(1) }, [(1, pieces)]);
        let trailer = Object::from(file.trailer.clone());
        assert_eq!(required_in(&file, &trailer, "1.3", info), Truth::False);
        assert_eq!(required_in(&file, &trailer, "1.4", info), Truth::True);
        let bare = bare();
        let trailer = Object::from(bare.trailer.clone());
        assert_eq!(required_in(&bare, &trailer, "1.4", info), Truth::False);
    }

    #[test]
    fn an_annotations_appearance_is_required_from_2_0_unless_its_rect_is_a_point() {
        let ap = &row("AnnotSquare", b"AP").required;
        let file = bare();
        let square = |rect: [i64; 4]| {
            Object::from(dict! { "Subtype" => Object::name("Square"), "Rect" => integers(rect) })
        };
        let wide = square([0, 0, 100, 50]);
        assert_eq!(required_in(&file, &wide, "1.7", ap), Truth::False);
        assert_eq!(required_in(&file, &wide, "2.0", ap), Truth::True);
        let point = square([5, 5, 5, 5]);
        assert_eq!(required_in(&file, &point, "2.0", ap), Truth::False);
        let zero_width = square([5, 0, 5, 10]);
        assert_eq!(
            required_in(&file, &zero_width, "2.0", ap),
            Truth::True,
            "it has a height"
        );
        let turned = square([100, 50, 0, 0]);
        assert_eq!(
            required_in(&file, &turned, "2.0", ap),
            Truth::True,
            "any two opposite corners"
        );
        let unboxed = Object::from(dict! { "Subtype" => Object::name("Square") });
        assert_eq!(required_in(&file, &unboxed, "2.0", ap), unknown("Rect"));
    }

    #[test]
    fn a_pages_parent_is_required_unless_it_is_a_template() {
        let parent = row("PageObject", b"Parent");
        let file = bare();
        let page = |ty: &str| Object::from(dict! { "Type" => Object::name(ty) });
        assert_eq!(
            required_in(&file, &page("Page"), "1.7", &parent.required),
            Truth::True
        );
        assert_eq!(
            required_in(&file, &page("Template"), "1.7", &parent.required),
            Truth::False
        );
        let untyped = Object::from(dict! {});
        assert_eq!(
            required_in(&file, &untyped, "1.7", &parent.required),
            unknown("@Type")
        );
        // And a template's shall not be present: fn:Not(fn:IsPresent(cond)).
        let special = &parent.special_case[0];
        assert_eq!(holds_in(&file, &page("Page"), "1.7", special), Truth::True);
        assert_eq!(
            holds_in(&file, &page("Template"), "1.7", special),
            Truth::False
        );
    }

    #[test]
    fn version_predicates_hold_at_their_edges() {
        let file = bare();
        let x = Object::from(dict! { "X" => 1 });
        let req = |version: &str, cell: &str| required_in(&file, &x, version, cell);
        for (version, is) in [("1.6", false), ("1.7", true), ("2.0", false)] {
            assert_eq!(
                req(version, "fn:IsRequired(fn:IsPDFVersion(1.7))") == Truth::True,
                is,
                "{version}"
            );
        }
        for (version, is) in [("1.2", true), ("1.3", false)] {
            assert_eq!(
                req(version, "fn:IsRequired(fn:BeforeVersion(1.3))") == Truth::True,
                is,
                "{version}"
            );
        }
        for (version, is) in [("1.4", false), ("1.5", true)] {
            assert_eq!(
                req(version, "fn:IsRequired(fn:SinceVersion(1.5))") == Truth::True,
                is,
                "{version}"
            );
        }
        // A statement where it doesn't apply asks nothing: no requirement,
        // and nothing to meet.
        let statement = "fn:IsRequired(fn:SinceVersion(2.0,fn:IsPresent(X)))";
        assert_eq!(req("1.7", statement), Truth::False);
        assert_eq!(req("2.0", statement), Truth::True);
        let before = "fn:BeforeVersion(2.0,fn:Not(fn:IsPresent(X)))";
        assert_eq!(holds_in(&file, &x, "1.7", before), Truth::False);
        assert_eq!(holds_in(&file, &x, "2.0", before), Truth::True);
        // An annotation's F: the bits each version leaves clear, none before
        // 1.3. ToggleNoView, bit 9, came in 1.5.
        let f = &row("AnnotSquare", b"F").special_case[0];
        let met = |version: &str, flags: i64| {
            let annot = Object::from(dict! { "F" => flags });
            file.eval(&annot, At::Key(b"F"), &[], version, |cx| holds(f, cx))
        };
        for (version, toggle) in [
            ("1.2", true),
            ("1.3", false),
            ("1.4", false),
            ("1.5", true),
            ("2.0", true),
        ] {
            assert_eq!(met(version, 4), Truth::True, "{version}: Print");
            let toggle = if toggle { Truth::True } else { Truth::False };
            assert_eq!(met(version, 1 << 8), toggle, "{version}: ToggleNoView");
        }
    }

    #[test]
    fn an_extension_and_then_a_version_is_since_the_version() {
        assert_eq!(since("1.5", &none()), Since::In(v("1.5")));
        assert_eq!(
            since(&row("CollectionSplit", b"Direction").since_version, &none()),
            Since::In(v("2.0"))
        );
        assert_eq!(
            since("fn:Eval(fn:Extension(X,1.7) || 2.0)", &none()),
            Since::In(v("2.0"))
        );
        assert_eq!(
            since(&row("FileTrailer", b"AuthCode").since_version, &none()),
            Since::Extension("ISO_TS_32004".to_string())
        );
        assert_eq!(
            since("fn:Extension(AAPL)", &none()),
            Since::Extension("AAPL".to_string())
        );
        assert_eq!(
            since("2.1", &none()),
            Since::Unknown("2.1".to_string()),
            "not a version the model has"
        );
        // No extension is allowed: false, and a statement under one asks
        // nothing.
        let file = bare();
        let x = Object::from(dict! {});
        assert_eq!(
            required_in(&file, &x, "2.0", "fn:IsRequired(fn:Extension(PDF_VT2))"),
            Truth::False
        );
        let under = "fn:Extension(ETSI_PAdES,fn:IsPresent(Cert))";
        assert_eq!(holds_in(&file, &x, "2.0", under), Truth::True);

        // Under extensions the file is checked under, a key is theirs from
        // their version, or from the earlier of theirs and the standard's;
        // a predicate under one is true and its statement applies.
        let claimed = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        let x_and_aapl: BTreeSet<String> = claimed(&["X", "AAPL"]);
        let either = "fn:Eval(fn:Extension(X,1.7) || 2.0)";
        assert_eq!(since(either, &x_and_aapl), Since::In(v("1.7")));
        assert_eq!(
            since("fn:Extension(AAPL)", &x_and_aapl),
            Since::In(v("1.0"))
        );
        assert_eq!(
            since("fn:Extension(AAPL,1.6)", &x_and_aapl),
            Since::In(v("1.6"))
        );
        assert_eq!(
            since("fn:Extension(Y,1.6)", &x_and_aapl),
            Since::Extension("Y".to_string())
        );
        let file = File {
            extensions: claimed(&["PDF_VT2", "ETSI_PAdES"]),
            ..bare()
        };
        assert_eq!(
            required_in(&file, &x, "2.0", "fn:IsRequired(fn:Extension(PDF_VT2))"),
            Truth::True
        );
        assert_eq!(holds_in(&file, &x, "2.0", under), Truth::False);
    }

    #[test]
    fn deprecated_allows_what_it_marks() {
        let values = &row("EncryptionStandard", b"V").possible_values[0];
        let two = values.iter().find(|w| w.item == "2").unwrap();
        assert_eq!(
            gate(&two.wraps, v("1.3"), &none()),
            Gate::Excluded,
            "since 1.4"
        );
        assert_eq!(gate(&two.wraps, v("1.7"), &none()), Gate::Allowed);
        assert_eq!(
            gate(&two.wraps, v("2.0"), &none()),
            Gate::AllowedDeprecated(v("2.0"))
        );
        let zero = values.iter().find(|w| w.item == "0").unwrap();
        assert_eq!(gate(&zero.wraps, v("1.0"), &none()), Gate::Allowed);
        assert_eq!(
            gate(&zero.wraps, v("1.7"), &none()),
            Gate::AllowedDeprecated(v("1.1")),
            "deprecated in 1.1"
        );

        let wrap = |func, arg: &str| Wrap {
            func,
            arg: arg.to_string(),
        };
        let from = [wrap(WrapFn::SinceVersion, "1.4")];
        assert_eq!(gate(&from, v("1.3"), &none()), Gate::Excluded);
        assert_eq!(gate(&from, v("1.4"), &none()), Gate::Allowed);
        let before = [wrap(WrapFn::BeforeVersion, "1.3")];
        assert_eq!(gate(&before, v("1.2"), &none()), Gate::Allowed);
        assert_eq!(gate(&before, v("1.3"), &none()), Gate::Excluded);
        let only = [wrap(WrapFn::IsPDFVersion, "1.2")];
        assert_eq!(gate(&only, v("1.1"), &none()), Gate::Excluded);
        assert_eq!(gate(&only, v("1.2"), &none()), Gate::Allowed);
        assert_eq!(gate(&only, v("1.3"), &none()), Gate::Excluded);
        assert_eq!(gate(&[], v("1.0"), &none()), Gate::Allowed);
        let twice = [
            wrap(WrapFn::Deprecated, "1.7"),
            wrap(WrapFn::Deprecated, "1.4"),
        ];
        assert_eq!(
            gate(&twice, v("1.5"), &none()),
            Gate::AllowedDeprecated(v("1.4"))
        );
        assert_eq!(
            gate(&twice, v("2.0"), &none()),
            Gate::AllowedDeprecated(v("1.4"))
        );
        // An extension's link, at its version or not, is no version's.
        let annots = Grammar::embedded()
            .table("ArrayOfAnnots")
            .unwrap()
            .row(At::Index(0))
            .unwrap();
        let projection = annots.link[0]
            .iter()
            .find(|l| l.item == "AnnotProjection")
            .unwrap();
        assert_eq!(gate(&projection.wraps, v("1.7"), &none()), Gate::Excluded);
        // Unless it's checked under the extension, at the link's version.
        let adbe = BTreeSet::from(["ADBE_Extn3".to_string()]);
        assert_eq!(gate(&projection.wraps, v("1.7"), &adbe), Gate::Allowed);
        assert_eq!(gate(&projection.wraps, v("1.6"), &adbe), Gate::Excluded);
    }

    #[test]
    fn the_trailers_id_must_be_direct_when_the_file_is_encrypted() {
        let id = &row("FileTrailer", b"ID").indirect_reference[0];
        let file = bare();
        let reads = |trailer: Dict, version: &str, cell: &str| {
            let trailer = Object::from(trailer);
            file.eval(&trailer, At::Key(b"ID"), &[], version, |cx| {
                reference(cell, cx)
            })
        };
        let encrypted = || dict! { "Root" => Object::reference(1), "Encrypt" => dict! {} };
        assert_eq!(reads(encrypted(), "1.7", id), Reference::Direct);
        assert_eq!(reads(file.trailer.clone(), "1.7", id), Reference::Either);
        let info = &row("FileTrailer", b"Info").indirect_reference[0];
        assert_eq!(
            reads(file.trailer.clone(), "1.7", info),
            Reference::Indirect
        );
        assert_eq!(reads(file.trailer.clone(), "2.0", info), Reference::Either);
        let size = &row("FileTrailer", b"Size").indirect_reference[0];
        assert_eq!(reads(file.trailer.clone(), "1.7", size), Reference::Direct);
        let root = &row("FileTrailer", b"Root").indirect_reference[0];
        assert_eq!(
            reads(file.trailer.clone(), "1.7", root),
            Reference::Indirect
        );
        let encrypt = &row("FileTrailer", b"Encrypt").indirect_reference[0];
        assert_eq!(
            reads(file.trailer.clone(), "1.7", encrypt),
            Reference::Either
        );
    }

    #[test]
    fn unknown_goes_through_and_and_or_until_something_decides() {
        let file = bare();
        let x = |n: i64| Object::from(dict! { "X" => n });
        let is = |n, text: &str| holds_in(&file, &x(n), "1.7", text);
        assert_eq!(
            is(2, "fn:Eval(fn:IsEncryptedWrapper() && (@X==1))"),
            Truth::False
        );
        assert_eq!(
            is(2, "fn:Eval((@X==1) && fn:IsEncryptedWrapper())"),
            Truth::False
        );
        assert_eq!(
            is(1, "fn:Eval(fn:IsEncryptedWrapper() && (@X==1))"),
            unknown("fn:IsEncryptedWrapper")
        );
        assert_eq!(
            is(1, "fn:Eval(fn:IsEncryptedWrapper() || (@X==1))"),
            Truth::True
        );
        assert_eq!(
            is(2, "fn:Eval(fn:IsEncryptedWrapper() || (@X==1))"),
            unknown("fn:IsEncryptedWrapper")
        );
        assert_eq!(
            is(1, "fn:Eval(fn:IsMeaningful() && fn:IsEncryptedWrapper())"),
            unknown("fn:IsMeaningful"),
            "the first"
        );
        assert_eq!(
            is(1, "fn:Not(fn:IsEncryptedWrapper())"),
            unknown("fn:IsEncryptedWrapper")
        );
    }

    #[test]
    fn a_rule_holds_fully_only_when_every_function_in_it_is_supported() {
        let file = bare();
        let x = |n: i64| Object::from(dict! { "X" => n });
        let fully =
            |n, text: &str| file.eval(&x(n), At::Key(b"X"), &[], "1.7", |cx| holds_fully(text, cx));
        let decided = "fn:Eval(fn:IsEncryptedWrapper() || (@X==1))";
        assert_eq!(holds_in(&file, &x(1), "1.7", decided), Truth::True);
        assert_eq!(fully(1, decided), unknown("fn:IsEncryptedWrapper"));
        assert_eq!(
            fully(1, "fn:Eval((@X==1) && fn:Not(fn:IsEncryptedWrapper()))"),
            unknown("fn:IsEncryptedWrapper"),
            "however deep"
        );
        assert_eq!(fully(1, "fn:Eval((@X>=0) && (@X<=1))"), Truth::True);
        assert_eq!(fully(2, "fn:Eval((@X>=0) && (@X<=1))"), Truth::False);
        assert_eq!(fully(2, "fn:Eval((@X mod 2)==0)"), Truth::True);
        assert_eq!(fully(3, "fn:Eval((@X mod 2)==0)"), Truth::False);
    }

    #[test]
    fn an_unsupported_function_is_unknown() {
        let file = bare();
        let x = Object::from(dict! { "A" => 1 });
        assert_eq!(
            holds_in(&file, &x, "1.7", "fn:Eval(fn:IsEncryptedWrapper())"),
            unknown("fn:IsEncryptedWrapper")
        );
    }

    /// `fn:NumberOfPages()` counts the pages a [`FileCx`] is given, and
    /// `fn:PageProperty` reads a page's own keys, a key after an array each
    /// element's for `==`, as the model's target dictionary asks them: its
    /// `/P` past the pages and within; its `/A` an index past the page's
    /// `/Annots` and within, and a string equal to one annotation's `/NM`, to
    /// none, and to none where one's can't be compared. A page named by a
    /// string, a named destination, or by an index past the pages, can't be
    /// told, nor can a page without `/Annots`; a reference names the page
    /// it resolves to, and one to no page none. Neither function can be told
    /// without the pages, nor in a target under another's `/T`, whose pages
    /// are another document's (ISO 32000-2, 12.6.4.4), though under an
    /// action's they're this file's.
    #[test]
    fn the_page_functions_read_the_pages_given() {
        let annotation = |nm: Option<Object>| {
            let mut annotation = dict! { "Subtype" => Object::name("Text") };
            if let Some(nm) = nm {
                annotation.set("NM", nm);
            }
            Object::from(annotation)
        };
        let page = |annots: Option<Vec<u32>>| {
            let mut page = dict! { "Type" => Object::name("Page") };
            if let Some(annots) = annots {
                let annots: Vec<_> = annots.into_iter().map(Object::reference).collect();
                page.set("Annots", annots);
            }
            Object::from(page)
        };
        let mut file = File::new(
            dict! { "Root" => Object::reference(1) },
            [
                (1, dict! { "Type" => Object::name("Catalog") }.into()),
                (3, page(Some(vec![5, 6]))),
                (4, page(None)),
                (5, annotation(Some(Object::text("one")))),
                (6, annotation(None)),
                (7, annotation(Some(Object::from(5)))),
                (8, page(Some(vec![6, 7]))),
            ],
        );
        let target = |p: Object, a: Object| {
            Object::from(dict! { "R" => Object::name("C"), "P" => p, "A" => a })
        };
        let action = Object::from(dict! { "S" => Object::name("GoToE"), "T" => Object::null() });
        let embedded = Object::from(dict! { "R" => Object::name("C"), "N" => Object::text("x") });
        let item = |key: &[u8], i: usize| &row("Target", key).possible_values[i][0].item;
        let (p, a, nm) = (item(b"P", 0), item(b"A", 0), item(b"A", 1));
        assert_eq!(p, "fn:Eval((@P>=0) && (@P<fn:NumberOfPages()))");
        assert_eq!(nm, "fn:Eval(@A==fn:PageProperty(@P,Annots::@NM))");
        let is = |file: &File, target: &Object, parents: &[&Object], text: &str| {
            file.eval(target, At::Key(b"A"), parents, "1.7", |cx| holds(text, cx))
        };
        let pages = unknown("fn:NumberOfPages");
        let property = unknown("fn:PageProperty");
        let first = target(0.into(), 1.into());
        assert_eq!(is(&file, &first, &[&action], p), pages, "not given");
        assert_eq!(is(&file, &first, &[&action], a), property, "not given");

        file.pages = Some(vec![3, 4, 8]);
        let of = |p: i64, a: Object| target(p.into(), a);
        for (target, met) in [
            (of(2, 0.into()), Truth::True),
            (of(3, 0.into()), Truth::False),
            (of(-1, 0.into()), Truth::False),
        ] {
            assert_eq!(is(&file, &target, &[&action], p), met, "{target:?}");
            assert_eq!(is(&file, &target, &[], p), met, "no parent");
        }
        for (target, met) in [
            (of(0, 1.into()), Truth::True),
            (of(0, 2.into()), Truth::False),
            (of(1, 0.into()), property.clone()),
            (of(3, 0.into()), property.clone()),
        ] {
            assert_eq!(is(&file, &target, &[&action], a), met, "{target:?}");
        }
        for (target, met) in [
            (of(0, Object::text("one")), Truth::True),
            (of(0, Object::text("two")), Truth::False),
            (of(1, Object::text("one")), property.clone()),
            (
                of(2, Object::text("one")),
                unknown("@A==fn:PageProperty(@P,Annots::@NM)"),
            ),
        ] {
            assert_eq!(is(&file, &target, &[&action], nm), met, "{target:?}");
        }
        let named = target(Object::text("chapter"), 0.into());
        assert_eq!(
            is(&file, &named, &[&action], a),
            property,
            "a named destination"
        );

        let nested = target(5.into(), 0.into());
        assert_eq!(is(&file, &nested, &[&embedded], p), pages, "under a target");
        assert_eq!(
            is(&file, &first, &[&embedded], a),
            property,
            "under a target"
        );
        assert_eq!(is(&file, &nested, &[&action], p), Truth::False);

        let at = |pg: u32| Object::from(dict! { "Pg" => Object::reference(pg) });
        let length = "fn:Eval(fn:ArrayLength(fn:PageProperty(@Pg,Annots))==2)";
        assert_eq!(holds_in(&file, &at(3), "1.7", length), Truth::True);
        assert_eq!(holds_in(&file, &at(5), "1.7", length), property, "no page");
    }

    /// `fn:NoCycle`, the model's on an object stream's `/Extends`: the key
    /// followed through the objects it refers to ends, true; or comes back
    /// to one met on the way, the container among them, by its number or
    /// where it was written, false. Past as many objects as a value goes
    /// through to its object, it can't be told.
    #[test]
    fn no_cycle_follows_the_key_through_the_objects_it_names() {
        let cell = &row("ObjectStream", b"Extends").special_case[0];
        assert_eq!(cell, "fn:NoCycle()");
        // Object stream `n`, extending `to`, written at byte `n`.
        let container = |n: u32, to: Option<u32>| {
            let mut dict = dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0 };
            if let Some(to) = to {
                dict.set("Extends", Object::reference(to));
            }
            let stream = Object::from(pdf_objects::Stream::new(dict, Vec::new()));
            (n, stream.with_span(written(n as usize)))
        };
        let file = |links: &[(u32, Option<u32>)]| {
            let objects = links.iter().map(|&(n, to)| container(n, to));
            File::new(dict! { "Root" => Object::reference(1) }, objects)
        };
        // Whether object `n`'s /Extends has no cycle: given its number
        // where `id`, else known by where it was written.
        let no_cycle = |file: &File, n: u32, id: bool| {
            let o = &file.objects[&ObjectId::new(n, 0)];
            file.eval(o, At::Key(b"Extends"), &[], "1.7", |cx| match id {
                true => holds(cell, &cx.id(ObjectId::new(n, 0))),
                false => holds(cell, cx),
            })
        };

        // A chain, 10 to 11 to 12, which extends none; and one without
        // /Extends.
        let chain = file(&[(10, Some(11)), (11, Some(12)), (12, None)]);
        for (n, id) in [(10, true), (10, false), (11, true), (12, true)] {
            assert_eq!(no_cycle(&chain, n, id), Truth::True, "{n}");
        }
        // A cycle of two, from either.
        let two = file(&[(10, Some(11)), (11, Some(10))]);
        for (n, id) in [(10, true), (10, false), (11, true), (11, false)] {
            assert_eq!(no_cycle(&two, n, id), Truth::False, "{n} {id}");
        }
        // One extending itself: by its number, by where it was written,
        // and by neither, once it comes back to itself.
        let own = file(&[(10, Some(10))]);
        assert_eq!(no_cycle(&own, 10, true), Truth::False);
        assert_eq!(no_cycle(&own, 10, false), Truth::False);
        let unplaced = Object::from(dict! { "Extends" => Object::reference(10) });
        let own = File::new(dict! {}, [(10, unplaced.clone())]);
        let said = own.eval(&unplaced, At::Key(b"Extends"), &[], "1.7", |cx| {
            holds(cell, cx)
        });
        assert_eq!(said, Truth::False);
        // A cycle entered past the start: 10 to 11 to 12 to 11.
        let looped = file(&[(10, Some(11)), (11, Some(12)), (12, Some(11))]);
        assert_eq!(no_cycle(&looped, 10, true), Truth::False);
        // A reference to no object ends it, as null.
        let none = file(&[(10, Some(11)), (11, Some(99))]);
        assert_eq!(no_cycle(&none, 10, true), Truth::True);
        // A chain of HOPS objects, the container among them, is told; one
        // of more can't be.
        let last = 10 + HOPS as u32 - 1;
        let links: Vec<_> = (10..last).map(|n| (n, Some(n + 1))).collect();
        let mut within = links.clone();
        within.push((last, None));
        assert_eq!(no_cycle(&file(&within), 10, true), Truth::True);
        let mut past = links;
        past.push((last, Some(last + 1)));
        past.push((last + 1, None));
        assert_eq!(no_cycle(&file(&past), 10, true), unknown("fn:NoCycle"));
    }

    #[test]
    fn arithmetic_comes_to_a_number_or_what_stands_in_its_way() {
        let file = bare();
        let x = Object::from(dict! {
            "A" => 1,
            "B" => 2,
            "K" => integers([1, 2, 3, 4]),
            "Half" => 0.5,
            "Whole" => 180.0,
            "Big" => i64::MAX,
            "N" => Object::name("Name"),
        });
        let is = |text: &str| holds_in(&file, &x, "1.7", text);
        assert_eq!(is("fn:Eval((@A+@B)==3)"), Truth::True);
        assert_eq!(is("fn:Eval((@A - @B)<0)"), Truth::True);
        assert_eq!(is("fn:Eval((@A - @B)==-1)"), Truth::True);
        assert_eq!(is("fn:Eval((fn:ArrayLength(K) mod 2)==0)"), Truth::True);
        assert_eq!(is("fn:Eval((fn:ArrayLength(K) mod 3)==0)"), Truth::False);
        // `*` and `mod` before `+` and `-`: 1+6, not 3 * 3.
        assert_eq!(is("fn:Eval((@A+@B * 3)==7)"), Truth::True);
        assert_eq!(
            is("fn:Eval((@B - @A - @A)==0)"),
            Truth::True,
            "left to right"
        );
        // A real makes a real; an integer stands for a number.
        assert_eq!(is("fn:Eval((@Half * 2)==1.0)"), Truth::True);
        assert_eq!(is("fn:Eval((@Half+@A)==1.5)"), Truth::True);
        assert_eq!(
            is("fn:Eval((@Whole mod 90)==0)"),
            Truth::True,
            "a whole real"
        );

        // A page's /Rotate, a multiple of 90, negative ones too.
        let rotated = |r: i64| {
            let page = Object::from(dict! { "Rotate" => r });
            holds_in(&file, &page, "1.7", "fn:Eval((@Rotate mod 90)==0)")
        };
        assert_eq!(rotated(180), Truth::True);
        assert_eq!(rotated(-90), Truth::True);
        assert_eq!(rotated(45), Truth::False);
        // A Type 1 font's /Widths, one for each code from /FirstChar to
        // /LastChar.
        let widths = "fn:Eval(fn:ArrayLength(Widths)==(1+(@LastChar - @FirstChar)))";
        let font = |last: i64| {
            let font = dict! { "Widths" => integers([500, 600, 700]), "FirstChar" => 32, "LastChar" => last };
            holds_in(&file, &font.into(), "1.7", widths)
        };
        assert_eq!(font(34), Truth::True);
        assert_eq!(font(35), Truth::False);

        // What can't be read, or isn't a number, stands in the way; and an
        // overflow, a fraction's mod or a mod of 0, the whole.
        assert_eq!(is("fn:Eval((@Gone+1)==2)"), unknown("@Gone"));
        assert_eq!(is("fn:Eval((@N+1)==2)"), unknown("@N"));
        assert_eq!(is("fn:Eval((@Big * 2)==0)"), unknown("@Big * 2"));
        assert_eq!(is("fn:Eval((@Big+@A)==0)"), unknown("@Big+@A"));
        assert_eq!(is("fn:Eval((@Half mod 2)==0)"), unknown("@Half mod 2"));
        assert_eq!(is("fn:Eval((@A mod 0)==0)"), unknown("@A mod 0"));
        // A number is no condition.
        assert_eq!(is("fn:Eval(@A+@B)"), unknown("@A+@B"));
    }

    #[test]
    fn functions_read_strings_arrays_and_the_file() {
        let mut file = bare();
        let bytes = |b: &[u8]| Object::new(Value::String(Str::bytes(b), None));
        let x = Object::from(dict! {
            "ID" => vec![bytes(&[7; 16]), bytes(b"0123")],
            "Panose" => bytes(&[0; 12]),
            "Cipher" => Object::new(Value::String(Str::encrypted([1, 2]), None)),
            "N" => 1,
            "Prev" => 500,
            "Index" => integers([0, 3, 5, 1, 9, 2]),
            "Down" => integers([5, 1, 0, 3]),
            "Even" => integers([0, 1, 0, 2]),
            "Mixed" => vec![
                Object::from(0),
                Object::from(1),
                Object::name("A"),
                Object::from(2),
            ],
            "Empty" => integers([]),
            "Filter" => Object::name("DCTDecode"),
            "Filters" => vec![Object::name("FlateDecode"), Object::name("DCTDecode")],
        });
        let is = |file: &File, text: &str| holds_in(file, &x, "1.7", text);
        // A string's length in bytes, by key or by an array's index.
        let id = x.as_dict().unwrap().get(b"ID").unwrap().clone();
        let element = |i| {
            file.eval(&id, At::Index(i), &[], "1.7", |cx| {
                holds(&format!("fn:Eval(fn:StringLength({i})>=16)"), cx)
            })
        };
        assert_eq!(element(0), Truth::True);
        assert_eq!(element(1), Truth::False);
        assert_eq!(
            is(&file, "fn:Eval(fn:StringLength(Panose)==12)"),
            Truth::True
        );
        assert_eq!(
            is(&file, "fn:Eval(fn:StringLength(Cipher)==2)"),
            unknown("the string's bytes")
        );
        assert_eq!(is(&file, "fn:Eval(fn:StringLength(N)==1)"), unknown("N"));
        // The file's length, when the reader knows it.
        let prev = "fn:Eval((@Prev>=0) && (@Prev<=fn:FileSize()))";
        assert_eq!(is(&file, prev), unknown("fn:FileSize"));
        file.size = Some(1000);
        assert_eq!(is(&file, prev), Truth::True);
        file.size = Some(100);
        assert_eq!(is(&file, prev), Truth::False);
        // Every second element, from the first, no less than the one before.
        assert_eq!(is(&file, "fn:ArraySortAscending(Index,2)"), Truth::True);
        assert_eq!(is(&file, "fn:ArraySortAscending(Down,2)"), Truth::False);
        assert_eq!(
            is(&file, "fn:ArraySortAscending(Even,2)"),
            Truth::True,
            "equal"
        );
        assert_eq!(
            is(&file, "fn:ArraySortAscending(Mixed,2)"),
            Truth::False,
            "a name"
        );
        assert_eq!(is(&file, "fn:ArraySortAscending(Empty,2)"), Truth::True);
        assert_eq!(is(&file, "fn:ArraySortAscending(Gone,2)"), unknown("Gone"));
        assert_eq!(
            is(&file, "fn:ArraySortAscending(Index,0)"),
            unknown("fn:ArraySortAscending")
        );
        // A name, or an array holding it.
        assert_eq!(is(&file, "fn:Contains(@Filter,DCTDecode)"), Truth::True);
        assert_eq!(is(&file, "fn:Contains(@Filters,DCTDecode)"), Truth::True);
        assert_eq!(is(&file, "fn:Contains(@Filter,FlateDecode)"), Truth::False);
        assert_eq!(is(&file, "fn:Contains(@Gone,DCTDecode)"), unknown("@Gone"));
        // The file's catalog's /MarkInfo /Marked.
        let tagged = |marked: Option<bool>| {
            let mut catalog = dict! { "Type" => Object::name("Catalog") };
            if let Some(marked) = marked {
                catalog.set("MarkInfo", dict! { "Marked" => marked });
            }
            let file = File::new(
                dict! { "Root" => Object::reference(1) },
                [(1, catalog.into())],
            );
            holds_in(&file, &x, "1.7", "fn:IsPDFTagged()")
        };
        assert_eq!(tagged(Some(true)), Truth::True);
        assert_eq!(tagged(Some(false)), Truth::False);
        assert_eq!(tagged(None), Truth::False);
    }

    #[test]
    fn functions_read_the_rows_own_string() {
        let file = bare();
        let row = |value: Value| Object::from(dict! { "X" => Object::new(value) });
        let sig = |form| row(Value::String(Str::bytes(*b"sig"), form));
        let string = sig(None);
        let cipher = row(Value::String(Str::encrypted(*b"sig"), None));
        let number = row(Value::Integer(1));
        let is = |file: &File, x: &Object, text: &str| holds_in(file, x, "1.7", text);
        // As written, when the reader says.
        assert_eq!(
            is(&file, &string, "fn:IsHexString()"),
            unknown("fn:IsHexString")
        );
        let hex = sig(Some(Form::Hex));
        assert_eq!(is(&file, &hex, "fn:IsHexString()"), Truth::True);
        let literal = sig(Some(Form::Literal));
        assert_eq!(is(&file, &literal, "fn:IsHexString()"), Truth::False);
        let cipher_hex = row(Value::String(Str::encrypted(*b"sig"), Some(Form::Hex)));
        assert_eq!(is(&file, &cipher_hex, "fn:IsHexString()"), Truth::True);
        assert_eq!(is(&file, &number, "fn:IsHexString()"), Truth::False);
        // Unencrypted: any string as read, but ciphertext.
        assert_eq!(is(&file, &string, "fn:AlwaysUnencrypted()"), Truth::True);
        assert_eq!(
            is(&file, &cipher, "fn:AlwaysUnencrypted()"),
            unknown("the string's bytes")
        );
        assert_eq!(is(&file, &number, "fn:AlwaysUnencrypted()"), Truth::False);
    }

    #[test]
    fn a_name_tree_and_a_key_map_hold_the_rows_name() {
        let bytes = |b: &str| Object::new(Value::String(Str::bytes(b.as_bytes()), None));
        // A tree of two leaves under a root, one leaf indirect, and a
        // catalog's old-style /Dests.
        let leaf = |keys: &[&str]| {
            let names: Vec<Object> = (keys.iter())
                .flat_map(|k| [bytes(k), Object::from(0)])
                .collect();
            Object::from(dict! { "Names" => names })
        };
        let dests = dict! { "Kids" => vec![Object::reference(2), leaf(&["b", "c"])] };
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "Names" => dict! { "Dests" => dests },
            "Dests" => dict! { "Old" => vec![Object::from(0)] },
        };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into()), (2, leaf(&["a"]))],
        );
        let tree = "fn:InNameTree(trailer::Catalog::Names::Dests)";
        let row = |value: Object| Object::from(dict! { "X" => value });
        let is = |file: &File, x: &Object, text: &str| holds_in(file, x, "1.7", text);
        for key in ["a", "b", "c"] {
            assert_eq!(is(&file, &row(bytes(key)), tree), Truth::True, "{key}");
        }
        assert_eq!(is(&file, &row(bytes("d")), tree), Truth::False);
        assert_eq!(
            is(&file, &Object::from(dict! {}), tree),
            Truth::False,
            "an absent row"
        );
        assert_eq!(
            is(
                &file,
                &row(bytes("a")),
                "fn:InNameTree(trailer::Catalog::Names::Pages)"
            ),
            Truth::False,
            "no such tree"
        );
        assert_eq!(
            is(&file, &row(Object::from(1)), tree),
            unknown("fn:InNameTree")
        );
        let cipher = Object::new(Value::String(Str::encrypted(*b"a"), None));
        assert_eq!(is(&file, &row(cipher), tree), unknown("the string's bytes"));
        // A tree that doesn't all read: what it's found to hold, it holds;
        // what it isn't can't be told.
        let broken = dict! { "Kids" => vec![Object::reference(9), leaf(&["b"])] };
        let catalog =
            dict! { "Type" => Object::name("Catalog"), "Names" => dict! { "Dests" => broken } };
        let partial = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into())],
        );
        assert_eq!(is(&partial, &row(bytes("b")), tree), Truth::True);
        assert_eq!(
            is(&partial, &row(bytes("a")), tree),
            unknown("fn:InNameTree")
        );
        // The old-style map, by name.
        let map = "fn:InKeyMap(trailer::Catalog::Dests)";
        assert_eq!(is(&file, &row(Object::name("Old")), map), Truth::True);
        assert_eq!(is(&file, &row(Object::name("New")), map), Truth::False);
        assert_eq!(is(&file, &Object::from(dict! {}), map), Truth::False);
        assert_eq!(is(&file, &row(bytes("Old")), map), unknown("fn:InKeyMap"));
        assert_eq!(
            is(
                &file,
                &row(Object::name("Old")),
                "fn:InKeyMap(trailer::Catalog::Gone)"
            ),
            Truth::False,
            "no such map"
        );
    }

    #[test]
    fn a_parent_is_what_holds_an_array_for_a_key_and_the_array_for_an_index() {
        let file = bare();
        // An object reference in a structure element's /K array.
        let element = Object::from(dict! { "Pg" => 1, "S" => Object::name("Link") });
        let kids = Object::from(vec![Object::from(dict! { "Type" => Object::name("OBJR") })]);
        let reference = Object::from(dict! { "Type" => Object::name("OBJR") });
        let parents = [&kids, &element];
        let is = |text: &str| {
            file.eval(&reference, At::Key(b"Pg"), &parents, "1.7", |cx| {
                holds(text, cx)
            })
        };
        assert_eq!(
            is("fn:IsPresent(parent::Pg)"),
            Truth::True,
            "past the array"
        );
        assert_eq!(is("fn:IsPresent(parent::0)"), Truth::True, "into the array");
        assert_eq!(
            is("fn:IsPresent(parent::1)"),
            Truth::False,
            "into the array"
        );
    }

    /// Bytes `n` of the file: where a value was written.
    fn written(n: usize) -> Span {
        Span::new(None, n, n + 1)
    }

    /// A name tree's leaf of `keys`.
    fn leaf(keys: &[&str]) -> Object {
        let names: Vec<Object> = (keys.iter())
            .flat_map(|k| [Object::text(k), Object::from(0)])
            .collect();
        dict! { "Names" => names }.into()
    }

    /// Whether each of `keys`, a row of a container of its own made for
    /// it, is in the name tree at `tree`, over `file`.
    fn in_tree(file: &FileCx, tree: &str, keys: &[&str]) -> Vec<Truth> {
        let text = format!("fn:InNameTree({tree})");
        (keys.iter())
            .map(|key| {
                let container = Object::from(dict! { "X" => Object::text(key) });
                holds(&text, &file.at(&container, At::Key(b"X")))
            })
            .collect()
    }

    #[test]
    fn a_name_tree_is_read_once_for_every_row_of_a_file() {
        // The catalog's /Dests, by reference, over a kid by reference,
        // which only reading the tree resolves: each row's own path
        // resolves the catalog and the root, and again for the number its
        // entry ends at.
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "Names" => dict! { "Dests" => Object::reference(2) },
        };
        let root = dict! { "Kids" => vec![Object::reference(3)] };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [
                (1, Object::from(catalog).with_span(written(10))),
                (2, Object::from(root).with_span(written(20))),
                (3, leaf(&["a", "b"]).with_span(written(30))),
            ],
        );
        let tree = "trailer::Catalog::Names::Dests";
        let (said, resolved) = file.counted("1.7", |file| {
            in_tree(file, tree, &["a", "b", "c", "a", "b", "c"])
        });
        let (t, f) = (Truth::True, Truth::False);
        assert_eq!(said, [t.clone(), t.clone(), f.clone(), t.clone(), t, f]);
        assert_eq!(resolved[&ObjectId::new(3, 0)], 1, "the kid, read once");
        assert_eq!(resolved[&ObjectId::new(2, 0)], 12, "the root, twice a row");
    }

    #[test]
    fn a_name_trees_array_is_read_once_however_many_nodes_hold_it() {
        // 500 nodes, 10 to 509, each holding one /Kids array, 3, of all
        // of them, and one /Names array, 4; the root, 2, holding the /Kids
        // array too. Read once each, the arrays cost what they hold, where
        // read with each node, they'd cost its square.
        let n = 500;
        let kids: Vec<Object> = (10..10 + n).map(Object::reference).collect();
        let node = || dict! { "Kids" => Object::reference(3), "Names" => Object::reference(4) };
        let catalog = dict! { "Type" => Object::name("Catalog"), "Names" => dict! { "Dests" => Object::reference(2) } };
        let mut objects = vec![
            (1, Object::from(catalog)),
            (2, dict! { "Kids" => Object::reference(3) }.into()),
            (3, kids.into()),
            (4, vec![Object::text("k"), Object::from(0)].into()),
        ];
        objects.extend((10..10 + n).map(|n| (n, Object::from(node()))));
        let file = File::new(dict! { "Root" => Object::reference(1) }, objects);
        let tree = "trailer::Catalog::Names::Dests";
        let (said, resolved) = file.counted("1.7", |file| in_tree(file, tree, &["k", "z"]));
        assert_eq!(said, [Truth::True, Truth::False], "read whole");
        for id in 10..10 + n {
            assert_eq!(resolved[&ObjectId::new(id, 0)], 1, "{id}, read once");
        }
        let all: usize = resolved.values().sum();
        assert!(all < 4 * n as usize, "{all} objects resolved");
    }

    #[test]
    fn a_name_tree_is_kept_by_where_its_root_was_written_or_its_number() {
        // A root over a kid by reference, 3, which only reading the tree
        // resolves: the catalog's /Dests, written directly or by
        // reference, to 2; placed or not.
        let root = || Object::from(dict! { "Kids" => vec![Object::reference(3)] });
        let file = |dests: Object, two: Option<Object>| {
            let catalog =
                dict! { "Type" => Object::name("Catalog"), "Names" => dict! { "Dests" => dests } };
            let mut objects = vec![(1, Object::from(catalog)), (3, leaf(&["a"]))];
            objects.extend(two.map(|two| (2, two)));
            File::new(dict! { "Root" => Object::reference(1) }, objects)
        };
        // The answers, each the same; and how often the kid is read.
        let reads = |file: &File| {
            let (said, resolved) = file.counted("1.7", |file| {
                in_tree(
                    file,
                    "trailer::Catalog::Names::Dests",
                    &["a", "c", "a", "c"],
                )
            });
            let (t, f) = (Truth::True, Truth::False);
            assert_eq!(said, [t.clone(), f.clone(), t, f]);
            resolved[&ObjectId::new(3, 0)]
        };
        // Where it was written, directly or by reference.
        assert_eq!(reads(&file(root().with_span(written(20)), None)), 1);
        let two = Some(root().with_span(written(20)));
        assert_eq!(reads(&file(Object::reference(2), two)), 1);
        // Not placed: by its number.
        assert_eq!(reads(&file(Object::reference(2), Some(root()))), 1);
        // Neither: read for each row.
        assert_eq!(reads(&file(root(), None)), 4);

        // A container's own, built in memory: read for each row; placed,
        // once.
        for (root, reads) in [(root(), 4), (root().with_span(written(40)), 1)] {
            let file = file(Object::null(), None);
            let ((), resolved) = file.counted("1.7", |file| {
                for (key, holds_it) in [("a", true), ("c", false), ("a", true), ("c", false)] {
                    let container =
                        Object::from(dict! { "T" => root.clone(), "X" => Object::text(key) });
                    let said = holds("fn:InNameTree(T)", &file.at(&container, At::Key(b"X")));
                    assert_eq!(said == Truth::True, holds_it, "{key}");
                }
            });
            assert_eq!(resolved[&ObjectId::new(3, 0)], reads);
        }
    }

    #[test]
    fn two_name_trees_written_directly_in_one_catalog_each_hold_their_own_keys() {
        // /Dests and /EmbeddedFiles, each written directly in the
        // catalog's /Names, itself direct: no reference names either but
        // the catalog's, which names both.
        for placed in [true, false] {
            let (mut dests, mut files) = (leaf(&["d"]), leaf(&["e"]));
            if placed {
                (dests, files) = (dests.with_span(written(20)), files.with_span(written(30)));
            }
            let names = dict! { "Dests" => dests, "EmbeddedFiles" => files };
            let catalog = dict! { "Type" => Object::name("Catalog"), "Names" => names };
            let file = File::new(
                dict! { "Root" => Object::reference(1) },
                [(1, Object::from(catalog).with_span(written(10)))],
            );
            let (said, _) = file.counted("1.7", |file| {
                let tree = |name: &str| format!("trailer::Catalog::Names::{name}");
                [
                    in_tree(file, &tree("Dests"), &["d", "e"]),
                    in_tree(file, &tree("EmbeddedFiles"), &["d", "e"]),
                    in_tree(file, &tree("Dests"), &["d", "e"]),
                ]
            });
            let (t, f) = (Truth::True, Truth::False);
            let dests = vec![t.clone(), f.clone()];
            assert_eq!(said, [dests.clone(), vec![f, t], dests], "placed: {placed}");
        }
    }

    #[test]
    fn two_name_trees_written_at_one_span_are_told_apart_by_their_numbers() {
        // /Dests, 2, and /EmbeddedFiles, 3, copied from two files, each
        // keeping where it was written in its own: the same span.
        let names =
            dict! { "Dests" => Object::reference(2), "EmbeddedFiles" => Object::reference(3) };
        let catalog = dict! { "Type" => Object::name("Catalog"), "Names" => names };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [
                (1, Object::from(catalog)),
                (2, leaf(&["d"]).with_span(written(20))),
                (3, leaf(&["e"]).with_span(written(20))),
            ],
        );
        let (said, _) = file.counted("1.7", |file| {
            let tree = |name: &str| format!("trailer::Catalog::Names::{name}");
            [
                in_tree(file, &tree("Dests"), &["d", "e"]),
                in_tree(file, &tree("EmbeddedFiles"), &["d", "e"]),
                in_tree(file, &tree("Dests"), &["d", "e"]),
            ]
        });
        let (t, f) = (Truth::True, Truth::False);
        let dests = vec![t.clone(), f.clone()];
        assert_eq!(said, [dests.clone(), vec![f, t], dests]);
    }

    #[test]
    fn rows_of_containers_made_and_dropped_in_turn_read_their_own_trees() {
        // One file; containers made for a row and dropped after it, each
        // with a tree of its own written directly under the same key, and
        // a row of its own key and of the one before's.
        let file = bare();
        let key = |i: usize| Object::text(&format!("k{i}"));
        let tree = |i: usize, placed: bool| {
            let tree = Object::from(dict! { "Names" => vec![key(i), Object::from(0)] });
            match placed {
                true => tree.with_span(written(100 + 10 * i)),
                false => tree,
            }
        };
        let rows = |file: &FileCx, container: &Object| {
            let row = |at: &[u8]| holds("fn:InNameTree(T)", &file.at(container, At::Key(at)));
            (row(b"X"), row(b"Y"))
        };
        let own = vec![(Truth::True, Truth::False); 8];
        for placed in [true, false] {
            let (said, _) = file.counted("1.7", |file| {
                (1..9)
                    .map(|i| {
                        let container =
                            dict! { "T" => tree(i, placed), "X" => key(i), "Y" => key(i - 1) };
                        rows(file, &container.into())
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!(said, own, "placed: {placed}");
            // One container, its tree replaced in turn: each kept where the
            // one before it was.
            let (said, _) = file.counted("1.7", |file| {
                let mut container = Object::from(dict! { "T" => Object::null() });
                let mut kept = None;
                (1..9)
                    .map(|i| {
                        let dict = container.as_dict_mut().unwrap();
                        dict.set("T", tree(i, placed));
                        dict.set("X", key(i));
                        dict.set("Y", key(i - 1));
                        let at = std::ptr::from_ref(dict.get(b"T").unwrap());
                        assert_eq!(*kept.get_or_insert(at), at, "kept in the same place");
                        rows(file, &container)
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!(said, own, "placed: {placed}, in turn in one container");
        }
    }

    /// A resolver over `objects` that fails each object `fails` names for
    /// its `Why`, as a reader fails one it can't read; and, where `once`
    /// names one, fails it for the source the first time it's asked for.
    #[derive(Clone, Copy)]
    struct Failing<'o> {
        objects: &'o BTreeMap<ObjectId, Object>,
        fails: &'o [(u32, Why)],
        once: Option<(u32, &'o Cell<bool>)>,
    }

    impl<'o> Failing<'o> {
        fn new(objects: &'o BTreeMap<ObjectId, Object>, fails: &'o [(u32, Why)]) -> Failing<'o> {
            Failing {
                objects,
                fails,
                once: None,
            }
        }
    }

    impl<'o> Resolve<'o> for Failing<'o> {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
            let named = (self.fails.iter()).find(|(n, _)| *n == id.number);
            let why = named.map(|&(_, why)| why).or_else(|| match self.once {
                Some((n, failed)) if n == id.number && !failed.replace(true) => Some(Why::Source),
                _ => None,
            });
            match why {
                Some(why) => Err(Unreadable::new(id, why, "made to fail")),
                None => Ok(self.objects.get(&id)),
            }
        }
    }

    /// A file whose catalog, 1, has `/Names`, 2, whose `/Dests`, 3, is a
    /// name tree, each by reference: the root's `/Kids`, 4, holds a node,
    /// 5, over a leaf, 7, whose `/Names`, 8, holds `a` and, by reference,
    /// 9, `b`; and a leaf, 6, holding `c`.
    fn dests() -> File {
        let names = vec![
            Object::text("a"),
            Object::from(0),
            Object::reference(9),
            Object::from(0),
        ];
        File::new(
            dict! { "Root" => Object::reference(1) },
            [
                (
                    1,
                    dict! { "Type" => Object::name("Catalog"), "Names" => Object::reference(2) }
                        .into(),
                ),
                (2, dict! { "Dests" => Object::reference(3) }.into()),
                (3, dict! { "Kids" => Object::reference(4) }.into()),
                (4, vec![Object::reference(5), Object::reference(6)].into()),
                (5, dict! { "Kids" => vec![Object::reference(7)] }.into()),
                (6, leaf(&["c"])),
                (7, dict! { "Names" => Object::reference(8) }.into()),
                (8, names.into()),
                (9, Object::text("b")),
            ],
        )
    }

    /// The answers `said` writes, one a letter: true, false, or unknown
    /// for `fn:InNameTree`.
    fn truths(said: &str) -> Vec<Truth> {
        (said.chars())
            .map(|c| match c {
                'T' => Truth::True,
                'F' => Truth::False,
                _ => unknown("fn:InNameTree"),
            })
            .collect()
    }

    /// Whether `a`, `b`, `c` and `z` are in [`dests`]' tree, over `file`.
    fn in_dests(file: &FileCx) -> Vec<Truth> {
        in_tree(
            file,
            "trailer::Catalog::Names::Dests",
            &["a", "b", "c", "z"],
        )
    }

    #[test]
    fn a_name_tree_whose_reference_doesn_t_read_can_t_say_a_key_is_missing() {
        let file = dests();
        let asks = |fails: &[(u32, Why)]| {
            let resolve = Failing::new(&file.objects, fails);
            in_dests(&FileCx::new(&file.trailer, v("1.7"), resolve))
        };
        assert_eq!(asks(&[]), truths("TTTF"), "all of it read");
        // Each place a reference can fail, on the way to the tree or in it:
        // what's read of the rest is held, and a key it doesn't hold can't
        // be told.
        let places = [
            (1, "the catalog", "UUUU"),
            (2, "its /Names", "UUUU"),
            (3, "the tree's root", "UUUU"),
            (4, "the root's /Kids", "UUUU"),
            (5, "a node", "UUTU"),
            (7, "the node's kid", "UUTU"),
            (8, "a leaf's /Names", "UUTU"),
            (9, "a key", "TUTU"),
            (6, "a kid", "TTUU"),
        ];
        for why in [
            Why::Damaged,
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
        ] {
            for (n, what, said) in places {
                assert_eq!(asks(&[(n, why)]), truths(said), "{what}, {why:?}");
            }
        }
        // A reference to nothing reads as it does where nothing asks why:
        // the way to the tree, its root, or a /Names or /Kids, none; a kid
        // or a key, a part not read.
        let missing = [
            (1, "the catalog", "FFFF"),
            (2, "its /Names", "FFFF"),
            (3, "the tree's root", "FFFF"),
            (4, "the root's /Kids", "FFFF"),
            (5, "a node", "UUTU"),
            (8, "a leaf's /Names", "FFTF"),
            (9, "a key", "TUTU"),
            (6, "a kid", "TTUU"),
        ];
        for (n, what, said) in missing {
            let mut objects = file.objects.clone();
            objects.remove(&ObjectId::new(n, 0));
            let resolve = Failing::new(&objects, &[]);
            let asked = FileCx::new(&file.trailer, v("1.7"), resolve);
            assert_eq!(in_dests(&asked), truths(said), "{what}, missing");
            let closure = resolve_fn(|id: ObjectId| objects.get(&id));
            let asked = FileCx::new(&file.trailer, v("1.7"), &closure);
            assert_eq!(
                in_dests(&asked),
                truths(said),
                "{what}, missing, by a closure"
            );
        }
        // The row's own value is read as every value is: one that doesn't
        // read is null, as an absent row is.
        let mut objects = file.objects.clone();
        objects.insert(ObjectId::new(10, 0), Object::text("a"));
        let row = Object::from(dict! { "X" => Object::reference(10) });
        let tree = "fn:InNameTree(trailer::Catalog::Names::Dests)";
        for (fails, said) in [
            (&[][..], Truth::True),
            (&[(10, Why::Damaged)], Truth::False),
        ] {
            let file = FileCx::new(&file.trailer, v("1.7"), Failing::new(&objects, fails));
            assert_eq!(holds(tree, &file.at(&row, At::Key(b"X"))), said);
        }
    }

    /// `n` objects from 100 on, each a reference to the next, the last to
    /// `to`: a reference to 100 is a chain of `n + 1` of them.
    fn chain(objects: &mut BTreeMap<ObjectId, Object>, n: usize, to: u32) {
        let last = 99 + u32::try_from(n).unwrap();
        for at in 100..=last {
            let next = if at == last { to } else { at + 1 };
            objects.insert(ObjectId::new(at, 0), Object::reference(next));
        }
    }

    #[test]
    fn a_chain_of_references_past_hops_leaves_a_name_tree_not_read_whole() {
        // Over a closure, which can't say why an object doesn't read: one
        // past the chain's cap isn't read, on the way to the tree or in it,
        // and a key isn't said to be missing, where it was read as null;
        // nor where the references loop.
        let file = dests();
        let places: [(u32, &[u8], u32, &str, &str); 4] = [
            (1, b"Names", 2, "the catalog's /Names", "UUUU"),
            (2, b"Dests", 3, "the tree's root", "UUUU"),
            (3, b"Kids", 4, "the root's /Kids", "UUUU"),
            (7, b"Names", 8, "a leaf's /Names", "UUTU"),
        ];
        for (holder, key, to, what, said) in places {
            // A chain of one reference past HOPS, and one of HOPS.
            for (n, said) in [(HOPS, said), (HOPS - 1, "TTTF")] {
                let mut objects = file.objects.clone();
                chain(&mut objects, n, to);
                let id = ObjectId::new(holder, 0);
                let held = objects.get_mut(&id).unwrap().as_dict_mut().unwrap();
                held.set(key, Object::reference(100));
                let closure = resolve_fn(|id: ObjectId| objects.get(&id));
                let file = FileCx::new(&file.trailer, v("1.7"), &closure);
                assert_eq!(
                    in_dests(&file),
                    truths(said),
                    "{what}: {} references",
                    n + 1
                );
            }
            // A loop of references, 100 to 101 and back, is read as a
            // chain past the cap: it names no object, and what it would
            // have named isn't known.
            let mut objects = file.objects.clone();
            chain(&mut objects, 2, 100);
            let id = ObjectId::new(holder, 0);
            let held = objects.get_mut(&id).unwrap().as_dict_mut().unwrap();
            held.set(key, Object::reference(100));
            let closure = resolve_fn(|id: ObjectId| objects.get(&id));
            let file = FileCx::new(&file.trailer, v("1.7"), &closure);
            assert_eq!(in_dests(&file), truths(said), "{what}: a loop");
        }
    }

    /// A value is read through its chain of references as ISO 32000-2
    /// reads one (7.3.10), through as many as [`HOPS`]: the row's own and
    /// another key's alike; a chain of one more, and a loop, are null, which
    /// can't be compared.
    #[test]
    fn a_value_is_read_through_a_chain_of_hops_references() {
        let most = u32::try_from(HOPS).unwrap();
        // The container's /X and /Y each a reference to 100, the start of
        // a chain of `n` references ending at 7, or a loop.
        let file = |n: u32, looped: bool| {
            let mut objects: Vec<(u32, Object)> = (100..99 + n)
                .map(|at| (at, Object::reference(at + 1)))
                .collect();
            let last = match looped {
                true => Object::reference(100),
                false => Object::from(7),
            };
            objects.push((99 + n, last));
            File::new(dict! {}, objects)
        };
        let container = Object::from(dict! {
            "X" => Object::reference(100),
            "Y" => Object::reference(100),
        });
        // A null can't be compared: the key's value is unknown.
        for (n, looped, read) in [
            (1, false, true),
            (most, false, true),
            (most + 1, false, false),
            (3, true, false),
        ] {
            let file = file(n, looped);
            for key in ["X", "Y"] {
                let said = holds_in(&file, &container, "1.7", &format!("fn:Eval(@{key}==7)"));
                let want = match read {
                    true => Truth::True,
                    false => unknown(&format!("@{key}")),
                };
                assert_eq!(said, want, "{n} {looped}, /{key}");
            }
        }
    }

    #[test]
    fn a_name_tree_not_read_whole_is_kept_so_for_its_file() {
        // The source fails the kid, 6, the first time it's asked for: the
        // tree's kept as it was read, not whole, for the file, and read
        // again by another.
        let file = dests();
        let failed = Cell::new(false);
        let resolve = Failing {
            objects: &file.objects,
            fails: &[],
            once: Some((6, &failed)),
        };
        let first = FileCx::new(&file.trailer, v("1.7"), resolve);
        assert_eq!(in_dests(&first), truths("TTUU"));
        assert!(failed.get(), "the kid didn't read");
        assert_eq!(in_dests(&first), truths("TTUU"), "as it was read");
        let again = FileCx::new(&file.trailer, v("1.7"), resolve);
        assert_eq!(in_dests(&again), truths("TTTF"), "read again");
        // A way to the tree that doesn't read keeps nothing: the row after
        // reads it.
        let failed = Cell::new(false);
        let resolve = Failing {
            once: Some((2, &failed)),
            ..resolve
        };
        let file = FileCx::new(&file.trailer, v("1.7"), resolve);
        assert_eq!(in_dests(&file), truths("UTTF"));
    }

    #[test]
    fn a_fully_qualified_field_name_is_a_fields_in_the_form() {
        let text = |s: &str| Object::text(s);
        // `a` with a field `b`, a widget of its own, and a field without a
        // name of its own, `a`'s, with a field `d`; `c`, whose name is
        // UTF-16; and a field at the top without a name.
        let utf16: Vec<u8> = [0xFE, 0xFF].into_iter().chain([0, b'c']).collect();
        let fields = vec![
            Object::reference(2),
            dict! { "T" => Object::bytes(utf16), "FT" => Object::name("Tx") }.into(),
            dict! { "FT" => Object::name("Tx") }.into(),
        ];
        let a = dict! {
            "T" => text("a"),
            "Kids" => vec![
                Object::from(dict! { "T" => text("b"), "Parent" => Object::reference(2) }),
                Object::from(
                    dict! { "Subtype" => Object::name("Widget"), "Parent" => Object::reference(2) },
                ),
                Object::from(dict! { "Kids" => vec![Object::from(dict! { "T" => text("d") })] }),
            ],
        };
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "AcroForm" => dict! { "Fields" => fields },
        };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into()), (2, a.into())],
        );
        let fqn = "fn:IsFullyQualifiedFieldName(@X)";
        let is = |file: &File, name: Object| {
            holds_in(file, &Object::from(dict! { "X" => name }), "1.7", fqn)
        };
        for name in ["a", "a.b", "a.d", "c"] {
            assert_eq!(is(&file, text(name)), Truth::True, "{name}");
        }
        for name in ["b", "d", "a.c", "a.b.c", "", "A"] {
            assert_eq!(is(&file, text(name)), Truth::False, "{name}");
        }
        assert_eq!(
            is(&file, Object::from(1)),
            unknown("fn:IsFullyQualifiedFieldName")
        );
        let cipher = Object::new(Value::String(Str::encrypted(*b"a"), None));
        assert_eq!(is(&file, cipher), unknown("the string's bytes"));
        // No form, no fields.
        assert_eq!(is(&bare(), text("a")), Truth::False);
        // A form that doesn't all read: a name it has is a field's, and one
        // it hasn't can't be told.
        let fields = vec![Object::reference(9), dict! { "T" => text("d") }.into()];
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "AcroForm" => dict! { "Fields" => fields },
        };
        let partial = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into())],
        );
        assert_eq!(is(&partial, text("d")), Truth::True);
        assert_eq!(
            is(&partial, text("e")),
            unknown("fn:IsFullyQualifiedFieldName")
        );
        // An array's string, as `@*` reads it.
        let names = Object::from(vec![text("a.b"), text("z")]);
        let element = |i| {
            file.eval(&names, At::Index(i), &[], "1.7", |cx| {
                holds("fn:IsFullyQualifiedFieldName(@*)", cx)
            })
        };
        assert_eq!((element(0), element(1)), (Truth::True, Truth::False));
    }

    #[test]
    fn the_structure_trees_content_items_are_on_its_pages_and_objects() {
        // Pages 2 to 5 and an image, 6; a tree whose elements put marked
        // content on 2 (by MCID), 3 (by an MCR's own /Pg) and 4 (in a
        // form XObject's stream, which isn't the page's), and point at 6.
        let page = || Object::from(dict! { "Type" => Object::name("Page") });
        let image = Object::from(dict! { "Subtype" => Object::name("Image") });
        let mcr = |pg: Option<u32>, stm: bool| {
            let mut mcr = dict! { "Type" => Object::name("MCR"), "MCID" => 0 };
            if let Some(pg) = pg {
                mcr.set("Pg", Object::reference(pg));
            }
            if stm {
                mcr.set("Stm", Object::reference(6));
            }
            Object::from(mcr)
        };
        let element = |pg: u32, kids: Vec<Object>| {
            Object::from(
                dict! { "S" => Object::name("P"), "Pg" => Object::reference(pg), "K" => kids },
            )
        };
        let objr =
            Object::from(dict! { "Type" => Object::name("OBJR"), "Obj" => Object::reference(6) });
        let tree = |extra: Vec<Object>| {
            let mut kids = vec![
                element(2, vec![Object::from(0), Object::from(1)]),
                element(
                    2,
                    vec![mcr(Some(3), false), mcr(Some(4), true), objr.clone()],
                ),
            ];
            kids.extend(extra);
            let root = dict! { "Type" => Object::name("StructTreeRoot"), "K" => kids };
            let catalog = dict! { "Type" => Object::name("Catalog"), "StructTreeRoot" => root };
            File::new(
                dict! { "Root" => Object::reference(1) },
                [
                    (1, catalog.into()),
                    (2, page()),
                    (3, page()),
                    (4, page()),
                    (5, page()),
                    (6, image.clone()),
                ],
            )
        };
        let asks = |file: &File, n: u32, text: &str| {
            let container = file.objects.get(&ObjectId::new(n, 0)).unwrap();
            item_in(file, container, Some(ObjectId::new(n, 0)), text)
        };
        let pages = "fn:PageContainsStructContentItems()";
        let file = tree(Vec::new());
        assert_eq!(asks(&file, 2, pages), Truth::True, "by MCID");
        assert_eq!(asks(&file, 3, pages), Truth::True, "by an MCR's /Pg");
        assert_eq!(
            asks(&file, 4, pages),
            Truth::False,
            "in a form XObject's stream"
        );
        assert_eq!(asks(&file, 5, pages), Truth::False);
        assert_eq!(asks(&file, 6, "fn:ImageIsStructContentItem()"), Truth::True);
        assert_eq!(
            asks(&file, 5, "fn:ImageIsStructContentItem()"),
            Truth::False
        );
        // An MCR without a page, its element's or its own: the pages not
        // found can't be told.
        let lost = Object::from(dict! { "S" => Object::name("P"), "K" => vec![mcr(None, false)] });
        let file = tree(vec![lost]);
        assert_eq!(asks(&file, 2, pages), Truth::True);
        assert_eq!(asks(&file, 5, pages), unknown(&pages[..pages.len() - 2]));
        // No structure tree, no content items.
        let catalog = dict! { "Type" => Object::name("Catalog") };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into()), (2, page())],
        );
        assert_eq!(asks(&file, 2, pages), Truth::False);
    }

    #[test]
    fn a_structure_tree_whose_array_holds_itself_is_read_once_and_whole() {
        // The root's /K, 5, an array holding itself, twice or three times,
        // and an element putting marked content on page 2: reached again
        // under the page it's been read under, it isn't read again, so the
        // tree is read whole and quickly.
        for times in [1, 2, 3, 1000] {
            let mut kids = vec![Object::reference(5); times];
            kids.push(
                dict! { "S" => Object::name("P"), "Pg" => Object::reference(2), "K" => 0 }.into(),
            );
            let root =
                dict! { "Type" => Object::name("StructTreeRoot"), "K" => Object::reference(5) };
            let catalog = dict! { "Type" => Object::name("Catalog"), "StructTreeRoot" => root };
            let page = || Object::from(dict! { "Type" => Object::name("Page") });
            let file = File::new(
                dict! { "Root" => Object::reference(1) },
                [
                    (1, catalog.into()),
                    (2, page()),
                    (3, page()),
                    (5, kids.into()),
                ],
            );
            let asks = |n: u32| {
                let container = file.objects.get(&ObjectId::new(n, 0)).unwrap();
                let text = "fn:PageContainsStructContentItems()";
                item_in(&file, container, Some(ObjectId::new(n, 0)), text)
            };
            assert_eq!(asks(2), Truth::True, "{times}");
            assert_eq!(asks(3), Truth::False, "{times}: read whole");
        }
    }

    /// Whether pages 2 to 5 have marked content, under `under`, in a
    /// structure tree whose root's `/K` is the elements `elements` gives,
    /// each an element of `/Pg` the page it names and `/K` the object it
    /// names, an array.
    fn on_pages(
        under: (Caps, Bounds),
        elements: &[(u32, u32)],
        arrays: impl IntoIterator<Item = (u32, Object)>,
    ) -> Vec<Truth> {
        let elements: Vec<Object> = (elements.iter())
            .map(|&(pg, k)| {
                let element =
                    dict! { "S" => Object::name("P"), "Pg" => Object::reference(pg), "K" => Object::reference(k) };
                Object::from(element)
            })
            .collect();
        let root = dict! { "Type" => Object::name("StructTreeRoot"), "K" => elements };
        let catalog = dict! { "Type" => Object::name("Catalog"), "StructTreeRoot" => root };
        let mut objects = vec![(1, Object::from(catalog))];
        objects.extend((2..6).map(|n| (n, Object::from(dict! { "Type" => Object::name("Page") }))));
        objects.extend(arrays);
        let file = File::new(dict! { "Root" => Object::reference(1) }, objects);
        let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let cx = read_under(FileCx::new(&file.trailer, v("1.7"), closure), under);
        (2..6)
            .map(|n| {
                let id = ObjectId::new(n, 0);
                let at = cx.at(&file.objects[&id], At::Key(b"X")).id(id);
                holds("fn:PageContainsStructContentItems()", &at)
            })
            .collect()
    }

    #[test]
    fn a_structure_tree_is_read_whole_however_many_kids_its_elements_have() {
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:PageContainsStructContentItems");
        // Three elements on page 2, each of 30 marked-content identifiers:
        // three dictionaries read, and 90 kids looked at.
        let mcids = || Object::from((0..30).map(Object::from).collect::<Vec<_>>());
        let arrays = || [(10, mcids()), (11, mcids()), (12, mcids())];
        let elements = [(2, 10), (2, 11), (2, 12)];
        let under = caps(TREE_DEPTH, STRUCTURE_DEPTH, 3);
        let said = on_pages(under, &elements, arrays());
        assert_eq!(said, [t.clone(), f.clone(), f.clone(), f.clone()], "whole");
        let under = caps(TREE_DEPTH, STRUCTURE_DEPTH, 2);
        assert_eq!(
            on_pages(under, &elements, arrays())[1..],
            [u.clone(), u.clone(), u]
        );
        // 40,000 elements, each of 30: 1,200,000 kids, read whole under
        // the default bounds.
        let objects = (0..40_000u32).map(|n| (10 + n, mcids()));
        let elements: Vec<_> = (0..40_000u32).map(|n| (2, 10 + n)).collect();
        let said = on_pages((Caps::DEFAULT, Bounds::DEFAULT), &elements, objects);
        assert_eq!(said, [t, f.clone(), f.clone(), f]);
    }

    #[test]
    fn an_array_of_several_pages_elements_is_read_under_each_its_kids_counted_again() {
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:PageContainsStructContentItems");
        // Three elements, on pages 2, 3 and 4, sharing one array of five
        // marked-content identifiers, 10, so each page has marked content:
        // three dictionaries, and the array read again twice, ten kids.
        let array = || {
            [(
                10,
                Object::from((0..5).map(Object::from).collect::<Vec<_>>()),
            )]
        };
        let elements = [(2, 10), (3, 10), (4, 10)];
        let said = on_pages(caps(TREE_DEPTH, STRUCTURE_DEPTH, 13), &elements, array());
        assert_eq!(said, [t.clone(), t.clone(), t, f.clone()], "whole");
        let said = on_pages(caps(TREE_DEPTH, STRUCTURE_DEPTH, 12), &elements, array());
        assert_eq!(said[3], u, "past its nodes");
        // Two of them on one page: read once under it.
        let elements = [(2, 10), (3, 10), (3, 10)];
        let said = on_pages(caps(TREE_DEPTH, STRUCTURE_DEPTH, 8), &elements, array());
        assert_eq!(said, [Truth::True, Truth::True, f.clone(), f]);
    }

    #[test]
    fn an_array_read_again_under_another_page_charges_what_it_holds_to_memory() {
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:PageContainsStructContentItems");
        // As above: three elements, on pages 2, 3 and 4, sharing one array
        // of five marked-content identifiers, read again twice, each time
        // its entry under the page and its five kids on the stack held.
        let array = || {
            [(
                10,
                Object::from((0..5).map(Object::from).collect::<Vec<_>>()),
            )]
        };
        let elements = [(2, 10), (3, 10), (4, 10)];
        let node = size_of::<(&Object, Option<Known>, usize)>();
        let held = 5 * node + size_of::<(usize, Option<Known>)>();
        let under = |memory| (Caps::DEFAULT, Bounds::DEFAULT.with_memory(memory));
        let said = on_pages(under(2 * held), &elements, array());
        assert_eq!(said, [t.clone(), t.clone(), t.clone(), f.clone()], "whole");
        // The array read under page 4 first, then 3, then 2.
        let said = on_pages(under(2 * held - 1), &elements, array());
        assert_eq!(
            said,
            [u.clone(), t.clone(), t, u.clone()],
            "past its memory"
        );

        // A fan-out of 300 elements, each on a page of its own, sharing an
        // array of 300 empty arrays: 90,000 arrays read again, past 1 MiB
        // of memory long before the work runs out; whole under the
        // defaults, with no marked content on pages 2 to 5.
        let pages =
            (100..400u32).map(|n| (n, Object::from(dict! { "Type" => Object::name("Page") })));
        let empty = Object::from(
            (0..300)
                .map(|_| Object::from(Vec::<Object>::new()))
                .collect::<Vec<_>>(),
        );
        let objects = || pages.clone().chain([(10, empty.clone())]);
        let elements: Vec<_> = (100..400u32).map(|n| (n, 10)).collect();
        let said = on_pages((Caps::DEFAULT, Bounds::DEFAULT), &elements, objects());
        assert_eq!(said, [f.clone(), f.clone(), f.clone(), f], "whole");
        let said = on_pages(under(1 << 20), &elements, objects());
        assert_eq!(
            said,
            [u.clone(), u.clone(), u.clone(), u],
            "past its memory"
        );
    }

    /// A name tree read as deep as `tree_depth` and the structure tree as
    /// deep as `depth`, each walk given `nodes` of work, a unit a node.
    fn caps(tree_depth: usize, depth: usize, nodes: u64) -> (Caps, Bounds) {
        let caps = Caps {
            tree_depth,
            structure_depth: depth,
            ..Caps::DEFAULT
        };
        (caps, Bounds::DEFAULT.with_work(nodes))
    }

    /// The form's fields read as deep as `depth`, the walk given `nodes`
    /// of work, a unit a node, and `bytes` of memory for their names.
    fn field_caps(depth: usize, nodes: u64, bytes: usize) -> (Caps, Bounds) {
        let caps = Caps {
            field_depth: depth,
            ..Caps::DEFAULT
        };
        (caps, Bounds::DEFAULT.with_work(nodes).with_memory(bytes))
    }

    /// `cx`, its trees read as deep as `under`'s caps say and under its
    /// bounds.
    fn read_under<'a, R: Resolve<'a>>(
        cx: FileCx<'a, R>,
        (caps, bounds): (Caps, Bounds),
    ) -> FileCx<'a, R> {
        cx.caps(caps).bounds(bounds)
    }

    #[test]
    fn a_files_trees_are_read_under_the_default_caps_unless_given_others() {
        let depths = (TREE_DEPTH, FIELD_DEPTH, STRUCTURE_DEPTH);
        assert_eq!(depths, (2048, 2048, 8192));
        let caps = Caps::DEFAULT;
        let read = (caps.tree_depth, caps.field_depth, caps.structure_depth);
        assert_eq!(read, depths);
        let file = bare();
        let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let cx = FileCx::new(&file.trailer, v("1.7"), closure);
        assert_eq!((cx.bounds, cx.caps), (Bounds::DEFAULT, Caps::DEFAULT));
        let shown = format!("{cx:?}");
        assert!(
            shown.contains(&format!("bounds: {:?}", Bounds::DEFAULT)),
            "{shown}"
        );
        let lowered = Bounds::DEFAULT.with_work(4).with_memory(5);
        let lowered = FileCx::new(&file.trailer, v("1.7"), closure).bounds(lowered);
        assert!(format!("{lowered:?}").contains("memory: 5, work: 4 }"));
    }

    #[test]
    fn a_tree_past_its_files_caps_is_unknown_never_false_where_it_may_hold_what_s_asked() {
        // A name tree, its root, 3, over a node, 5, and a leaf, 6, at depth
        // 1, and the node's leaf, 7, at depth 2: four nodes, read 3, 6, 5,
        // 7, as the walk takes the last kid first.
        let file = dests();
        let names = |under: (Caps, Bounds)| {
            let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
            in_dests(&read_under(
                FileCx::new(&file.trailer, v("1.7"), closure),
                under,
            ))
        };
        let depth = STRUCTURE_DEPTH;
        assert_eq!(names(caps(2, depth, 4)), truths("TTTF"), "at its size");
        assert_eq!(names(caps(1, depth, 4)), truths("UUTU"), "past its depth");
        assert_eq!(names(caps(2, depth, 3)), truths("UUTU"), "past its nodes");
        assert_eq!(names(caps(2, depth, 0)), truths("UUUU"), "no nodes");

        // The form's fields: /Fields, an array, at depth 0; `a` at 1; its
        // /Kids at 2; `a.b` at 3; its /Kids at 4; `a.b.c` at 5: six nodes.
        let c = dict! { "T" => Object::text("c") };
        let b = dict! { "T" => Object::text("b"), "Kids" => vec![Object::from(c)] };
        let a = dict! { "T" => Object::text("a"), "Kids" => vec![Object::from(b)] };
        let form = dict! { "Fields" => vec![Object::from(a)] };
        let catalog = dict! { "Type" => Object::name("Catalog"), "AcroForm" => form };
        let fields = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into())],
        );
        let named = |under: (Caps, Bounds)| {
            let closure = resolve_fn(|id: ObjectId| fields.objects.get(&id));
            let file = read_under(FileCx::new(&fields.trailer, v("1.7"), closure), under);
            (["a.b", "a.b.c", "z"].iter())
                .map(|name| {
                    let row = Object::from(dict! { "X" => Object::text(name) });
                    holds(
                        "fn:IsFullyQualifiedFieldName(@X)",
                        &file.at(&row, At::Key(b"X")),
                    )
                })
                .collect::<Vec<_>>()
        };
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:IsFullyQualifiedFieldName");
        let field = |depth, nodes| field_caps(depth, nodes, 16 << 20);
        assert_eq!(named(field(5, 6)), [t.clone(), t.clone(), f], "at its size");
        assert_eq!(
            named(field(4, 6)),
            [t.clone(), u.clone(), u.clone()],
            "past its depth"
        );
        assert_eq!(
            named(field(5, 5)),
            [t, u.clone(), u.clone()],
            "past its nodes"
        );
        assert_eq!(named(field(5, 0)), [u.clone(), u.clone(), u], "no nodes");

        // The structure tree: the root's /K, an array, at depth 0; two
        // elements on page 2 at 1, each its /K at 2 and a marked-content
        // identifier at 3: two dictionaries read.
        let element = || dict! { "S" => Object::name("P"), "Pg" => Object::reference(2), "K" => vec![Object::from(0)] };
        let elements = vec![Object::from(element()), Object::from(element())];
        let root = dict! { "Type" => Object::name("StructTreeRoot"), "K" => elements };
        let catalog = dict! { "Type" => Object::name("Catalog"), "StructTreeRoot" => root };
        let page = || Object::from(dict! { "Type" => Object::name("Page") });
        let tagged = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into()), (2, page()), (3, page())],
        );
        let on = |under: (Caps, Bounds)| {
            let closure = resolve_fn(|id: ObjectId| tagged.objects.get(&id));
            let file = read_under(FileCx::new(&tagged.trailer, v("1.7"), closure), under);
            [2, 3].map(|n| {
                let id = ObjectId::new(n, 0);
                let cx = file.at(&tagged.objects[&id], At::Key(b"X")).id(id);
                holds("fn:PageContainsStructContentItems()", &cx)
            })
        };
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:PageContainsStructContentItems");
        let structure = |depth, nodes| caps(32, depth, nodes);
        assert_eq!(on(structure(3, 2)), [t.clone(), f], "at its size");
        assert_eq!(
            on(structure(2, 2)),
            [u.clone(), u.clone()],
            "past its depth"
        );
        // The second element read first, its marked content found.
        assert_eq!(on(structure(3, 1)), [t, u.clone()], "past its nodes");
        assert_eq!(on(structure(3, 0)), [u.clone(), u], "no nodes");
    }

    #[test]
    fn each_tree_is_read_as_deep_as_its_constant_and_no_deeper() {
        // A name tree whose one key, `k`, is in a leaf `deep` levels below
        // its root, each node above it of one kid.
        let in_deep_tree = |deep: u32| {
            let names = dict! { "Dests" => Object::reference(10) };
            let catalog = dict! { "Type" => Object::name("Catalog"), "Names" => names };
            let mut objects = vec![(1, Object::from(catalog))];
            for k in 0..deep {
                let node = dict! { "Kids" => vec![Object::reference(11 + k)] };
                objects.push((10 + k, node.into()));
            }
            objects.push((10 + deep, leaf(&["k"])));
            let file = File::new(dict! { "Root" => Object::reference(1) }, objects);
            let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
            let cx = FileCx::new(&file.trailer, v("1.7"), closure);
            in_tree(&cx, "trailer::Catalog::Names::Dests", &["k", "z"])
        };
        let deepest = u32::try_from(TREE_DEPTH).unwrap();
        assert_eq!(in_deep_tree(deepest), truths("TF"), "at the depth");
        assert_eq!(in_deep_tree(deepest + 1), truths("UU"), "past it");

        // The form's fields: a chain of fields of one-byte names, field `k`
        // at `2k + 1` below /Fields and its /Kids at `2k + 2`, so the
        // 1,024th field's /Kids are at FIELD_DEPTH and the 1,025th field
        // past it.
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:IsFullyQualifiedFieldName");
        let under = (Caps::DEFAULT, Bounds::DEFAULT);
        let last = u32::try_from(FIELD_DEPTH / 2).unwrap();
        let named = chain_named(last, 1, under, &[last - 1]);
        assert_eq!(named, [t.clone(), f], "at the depth");
        let named = chain_named(last + 1, 1, under, &[last - 1, last]);
        assert_eq!(named, [t, u.clone(), u], "past it");

        // The structure tree: a chain of elements, each on page 2 and its
        // /K the next, the root's /K the first at depth 0, and the last
        // one's /K a marked-content identifier `deep` levels below.
        let on_page = |deep: u32| {
            let mut objects = vec![];
            for k in 0..deep {
                let next = match k + 1 < deep {
                    true => Object::reference(11 + k),
                    false => Object::from(0),
                };
                let element = dict! {
                    "S" => Object::name("P"),
                    "Pg" => Object::reference(2),
                    "K" => next,
                };
                objects.push((10 + k, element.into()));
            }
            let root =
                dict! { "Type" => Object::name("StructTreeRoot"), "K" => Object::reference(10) };
            let catalog = dict! { "Type" => Object::name("Catalog"), "StructTreeRoot" => root };
            objects.push((1, catalog.into()));
            for n in [2, 3] {
                objects.push((n, dict! { "Type" => Object::name("Page") }.into()));
            }
            let file = File::new(dict! { "Root" => Object::reference(1) }, objects);
            let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
            let cx = FileCx::new(&file.trailer, v("1.7"), closure);
            [2, 3].map(|n| {
                let id = ObjectId::new(n, 0);
                let at = cx.at(&file.objects[&id], At::Key(b"X")).id(id);
                holds("fn:PageContainsStructContentItems()", &at)
            })
        };
        let u = unknown("fn:PageContainsStructContentItems");
        let deepest = u32::try_from(STRUCTURE_DEPTH).unwrap();
        assert_eq!(
            on_page(deepest),
            [Truth::True, Truth::False],
            "at the depth"
        );
        assert_eq!(on_page(deepest + 1), [u.clone(), u], "past it");
    }

    /// What `fn:IsFullyQualifiedFieldName` says, under `under`, of each
    /// name of `asked` and of one of none, in a form whose fields are a
    /// chain `n` long, field `k` object `10 + k` and the one kid of the one
    /// before, each one's `/T` `len` bytes of one letter: field `k`'s name
    /// is `k + 1` of them, a period between each two.
    fn chain_named(n: u32, len: usize, under: (Caps, Bounds), asked: &[u32]) -> Vec<Truth> {
        let t = "A".repeat(len);
        let mut objects = Vec::new();
        for k in 0..n {
            let mut field = dict! { "T" => Object::text(&t) };
            if k + 1 < n {
                field.set(b"Kids", vec![Object::reference(11 + k)]);
            }
            objects.push((10 + k, Object::from(field)));
        }
        let form = dict! { "Fields" => vec![Object::reference(10)] };
        objects.push((
            1,
            dict! { "Type" => Object::name("Catalog"), "AcroForm" => form }.into(),
        ));
        let file = File::new(dict! { "Root" => Object::reference(1) }, objects);
        let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let cx = read_under(FileCx::new(&file.trailer, v("1.7"), closure), under);
        let name = |k: u32| vec![t.as_str(); k as usize + 1].join(".");
        (asked.iter().map(|&k| name(k)))
            .chain(["z".to_string()])
            .map(|name| {
                let row = Object::from(dict! { "X" => Object::text(&name) });
                holds(
                    "fn:IsFullyQualifiedFieldName(@X)",
                    &cx.at(&row, At::Key(b"X")),
                )
            })
            .collect()
    }

    #[test]
    fn the_fields_names_are_made_no_longer_than_their_budget_of_bytes() {
        let (t, f) = (Truth::True, Truth::False);
        let u = unknown("fn:IsFullyQualifiedFieldName");
        // Four fields of 100-byte partial names: their names 100, 201, 302
        // and 403 bytes, 1,006 in all.
        let named =
            |bytes| chain_named(4, 100, field_caps(FIELD_DEPTH, 100_000, bytes), &[0, 2, 3]);
        assert_eq!(named(1006), [t.clone(), t.clone(), t.clone(), f], "all");
        let past = [t.clone(), t.clone(), u.clone(), u.clone()];
        assert_eq!(named(1005), past, "one byte fewer: the last not made");
        assert_eq!(named(603), past);
        assert_eq!(named(602), [t, u.clone(), u.clone(), u.clone()]);
        assert_eq!(named(0), [u.clone(), u.clone(), u.clone(), u]);
    }

    #[test]
    fn a_field_without_a_partial_name_makes_none() {
        // A field of a 100-byte partial name, its 1,000 kids without one,
        // and one kid more, `b`: two names made, 100 and 102 bytes, the
        // kids' their parent's.
        let t = "A".repeat(100);
        let mut kids = vec![Object::from(dict! { "FT" => Object::name("Tx") }); 1000];
        kids.push(dict! { "T" => Object::text("b") }.into());
        let top = dict! { "T" => Object::text(&t), "Kids" => kids };
        let form = dict! { "Fields" => vec![Object::from(top)] };
        let catalog = dict! { "Type" => Object::name("Catalog"), "AcroForm" => form };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into())],
        );
        let closure = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let cx = read_under(
            FileCx::new(&file.trailer, v("1.7"), closure),
            field_caps(FIELD_DEPTH, 100_000, 202),
        );
        let asks = |name: &str| {
            let row = Object::from(dict! { "X" => Object::text(name) });
            holds(
                "fn:IsFullyQualifiedFieldName(@X)",
                &cx.at(&row, At::Key(b"X")),
            )
        };
        assert_eq!(asks(&t), Truth::True);
        assert_eq!(asks(&format!("{t}.b")), Truth::True);
        assert_eq!(asks("z"), Truth::False, "read whole");
    }

    #[test]
    fn a_deep_form_of_long_names_costs_its_budget_not_the_square_of_its_depth() {
        // 1,000 fields deep, each of a 1,000-byte partial name: their names
        // would be 500 MB, and a walk given 16 MiB of memory makes 16 MiB
        // of them, the first 183 or so.
        let u = unknown("fn:IsFullyQualifiedFieldName");
        let under = field_caps(FIELD_DEPTH, 100_000, 16 << 20);
        let named = chain_named(1000, 1000, under, &[0, 100, 999]);
        assert_eq!(named, [Truth::True, Truth::True, u.clone(), u]);
    }

    /// `text`, a content item's function, held of `container` in `file`:
    /// the indirect object `id`, when it's one.
    fn item_in(file: &File, container: &Object, id: Option<ObjectId>, text: &str) -> Truth {
        file.eval(container, At::Key(b"X"), &[], "1.7", |cx| match id {
            Some(id) => holds(text, &cx.id(id)),
            None => holds(text, cx),
        })
    }

    /// A file of `objects` and a catalog, 1, whose structure tree's one
    /// element puts marked content on its `/Pg`, `pg`, by an MCID, and
    /// points at `obj`, an object reference's `/Obj`.
    fn tagged(pg: Object, obj: Object, objects: impl IntoIterator<Item = (u32, Object)>) -> File {
        let objr = Object::from(dict! { "Type" => Object::name("OBJR"), "Obj" => obj });
        let element =
            dict! { "S" => Object::name("P"), "Pg" => pg, "K" => vec![Object::from(0), objr] };
        let root = dict! { "Type" => Object::name("StructTreeRoot"), "K" => element };
        let catalog = dict! { "Type" => Object::name("Catalog"), "StructTreeRoot" => root };
        let mut all = vec![(1, Object::from(catalog))];
        all.extend(objects);
        File::new(dict! { "Root" => Object::reference(1) }, all)
    }

    #[test]
    fn a_content_item_is_known_by_where_it_was_written_or_its_number() {
        let page = || Object::from(dict! { "Type" => Object::name("Page") });
        let image = || Object::from(dict! { "Subtype" => Object::name("Image") });
        let (pages, images) = (
            "fn:PageContainsStructContentItems()",
            "fn:ImageIsStructContentItem()",
        );
        let unknown_page = unknown("fn:PageContainsStructContentItems");
        let unknown_image = unknown("fn:ImageIsStructContentItem");
        let (t, f) = (Truth::True, Truth::False);
        // Pages 2 and 5 and an image, 6, placed or not; the tree names
        // page 2 and the image by reference.
        let file = |placed: bool| {
            let at = |o: Object, n| if placed { o.with_span(written(n)) } else { o };
            let objects = [
                (2, at(page(), 20)),
                (5, at(page(), 50)),
                (6, at(image(), 60)),
            ];
            tagged(Object::reference(2), Object::reference(6), objects)
        };
        let object = |file: &File, n| file.objects.get(&ObjectId::new(n, 0)).unwrap().clone();

        // Placed: each item known by where it was written and its number.
        let placed = file(true);
        // By where: the object as resolved, or a copy that keeps its span,
        // without its number.
        assert_eq!(item_in(&placed, &object(&placed, 2), None, pages), t);
        assert_eq!(item_in(&placed, &object(&placed, 6), None, images), t);
        // By its number: an equal copy built in memory, which has no span,
        // where its address said it wasn't.
        assert_eq!(
            item_in(&placed, &page(), Some(ObjectId::new(2, 0)), pages),
            t
        );
        assert_eq!(
            item_in(&placed, &image(), Some(ObjectId::new(6, 0)), images),
            t
        );
        // Told apart by either: another page, as resolved or numbered.
        assert_eq!(item_in(&placed, &object(&placed, 5), None, pages), f);
        assert_eq!(
            item_in(&placed, &page(), Some(ObjectId::new(5, 0)), pages),
            f
        );
        // A page written directly, elsewhere: no item's span is its.
        assert_eq!(
            item_in(&placed, &page().with_span(written(90)), None, pages),
            f
        );
        // An equal copy without its number: nothing tells it apart.
        assert_eq!(item_in(&placed, &page(), None, pages), unknown_page);
        assert_eq!(item_in(&placed, &image(), None, images), unknown_image);

        // Not placed: each item known by its number alone.
        let unplaced = file(false);
        assert_eq!(
            item_in(&unplaced, &page(), Some(ObjectId::new(2, 0)), pages),
            t
        );
        assert_eq!(
            item_in(&unplaced, &page(), Some(ObjectId::new(5, 0)), pages),
            f
        );
        // Without its number, the object resolve gives can't be told: its
        // address no longer says.
        let two = object(&unplaced, 2);
        assert_eq!(item_in(&unplaced, &two, None, pages), unknown_page);
        // A page known by its span alone, beside items known by their
        // numbers alone, can't be told apart from them either.
        let direct = page().with_span(written(90));
        assert_eq!(item_in(&unplaced, &direct, None, pages), unknown_page);

        // Beside no content items, an object nothing identifies isn't one.
        let catalog = dict! { "Type" => Object::name("Catalog") };
        let bare = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into())],
        );
        assert_eq!(item_in(&bare, &page(), None, pages), f);
        assert_eq!(item_in(&bare, &image(), None, images), f);

        // An object an item names directly, placed: known by where it was
        // written, which no number could say.
        let inline = image().with_span(written(70));
        let direct = tagged(
            Object::reference(2),
            inline.clone(),
            [(2, page()), (6, image())],
        );
        assert_eq!(item_in(&direct, &inline, None, images), t);
        assert_eq!(
            item_in(&direct, &image().with_span(written(60)), None, images),
            f
        );

        // An item the reader didn't place, written directly: never an
        // indirect object, so not image 6; a container nothing identifies
        // could be it, though no other item is.
        let lost = tagged(
            Object::reference(2),
            image(),
            [
                (2, page().with_span(written(20))),
                (6, image().with_span(written(60))),
            ],
        );
        let six = object(&lost, 6);
        assert_eq!(item_in(&lost, &six, Some(ObjectId::new(6, 0)), images), f);
        assert_eq!(item_in(&lost, &image(), None, images), unknown_image);
        assert_eq!(item_in(&lost, &page(), Some(ObjectId::new(2, 0)), pages), t);

        // Named through a chain of references, 7 to 6: by the last, the
        // object the image is, never one followed before it.
        let chain = tagged(
            Object::reference(2),
            Object::reference(7),
            [(2, page()), (6, image()), (7, Object::reference(6))],
        );
        assert_eq!(
            item_in(&chain, &image(), Some(ObjectId::new(6, 0)), images),
            t
        );
        assert_eq!(
            item_in(&chain, &image(), Some(ObjectId::new(7, 0)), images),
            f
        );

        // Pages 3 and 4, which an object stream's header starts at one
        // offset, and the tree names 4: one span, told apart by their
        // numbers; given none, 3 is known by its span alone, 4's.
        let at = Span::new(Some(ObjectId::new(9, 0)), 8, 80);
        let twins = tagged(
            Object::reference(4),
            Object::reference(6),
            [
                (3, page().with_span(at)),
                (4, page().with_span(at)),
                (6, image()),
            ],
        );
        assert_eq!(
            item_in(&twins, &object(&twins, 4), Some(ObjectId::new(4, 0)), pages),
            t
        );
        assert_eq!(
            item_in(&twins, &object(&twins, 3), Some(ObjectId::new(3, 0)), pages),
            f
        );
        assert_eq!(
            item_in(&twins, &page(), Some(ObjectId::new(3, 0)), pages),
            f
        );
        assert_eq!(item_in(&twins, &object(&twins, 3), None, pages), t);

        // The element's /Pg written directly, at bytes where an object
        // stream's header starts page 3 too: one span, but a value written
        // directly is never page 3.
        let inside = tagged(
            page().with_span(at),
            Object::reference(6),
            [(3, page().with_span(at)), (6, image())],
        );
        assert_eq!(
            item_in(
                &inside,
                &object(&inside, 3),
                Some(ObjectId::new(3, 0)),
                pages
            ),
            f
        );
        assert_eq!(item_in(&inside, &page().with_span(at), None, pages), t);
    }

    #[test]
    fn a_page_written_directly_as_an_elements_pg_is_known_by_where_it_was_written() {
        // The element's /Pg is the page itself: its MCIDs are on that page,
        // which only where it was written can name.
        let page = || Object::from(dict! { "Type" => Object::name("Page") });
        let pages = "fn:PageContainsStructContentItems()";
        let image = Object::from(dict! { "Subtype" => Object::name("Image") });
        let file = |pg: &Object| {
            let objects = [
                (2, page().with_span(written(20))),
                (6, image.clone().with_span(written(60))),
            ];
            tagged(pg.clone(), Object::reference(6), objects)
        };
        // The page as the walk reaches it in the tree: the same span.
        let inline = page().with_span(written(80));
        let placed = file(&inline);
        assert_eq!(item_in(&placed, &inline, None, pages), Truth::True);
        let two = placed.objects.get(&ObjectId::new(2, 0)).unwrap();
        assert_eq!(
            item_in(&placed, two, Some(ObjectId::new(2, 0)), pages),
            Truth::False
        );
        // Not placed, it's known by neither, but written directly, it isn't
        // page 2; a page nothing identifies could be it.
        let unplaced = file(&page());
        let two = unplaced.objects.get(&ObjectId::new(2, 0)).unwrap();
        assert_eq!(
            item_in(&unplaced, two, Some(ObjectId::new(2, 0)), pages),
            Truth::False
        );
        assert_eq!(
            item_in(&unplaced, &page(), None, pages),
            unknown("fn:PageContainsStructContentItems")
        );
    }

    #[test]
    fn an_object_streams_member_isnt_what_the_file_has_at_its_offsets() {
        // Image 6 is in object stream 9, at bytes 20 to 21 of its decoded
        // data; an image written at bytes 20 to 21 of the file isn't it.
        let images = "fn:ImageIsStructContentItem()";
        let image = || Object::from(dict! { "Subtype" => Object::name("Image") });
        let member = image().with_span(Span::new(Some(ObjectId::new(9, 0)), 20, 21));
        let page = Object::from(dict! { "Type" => Object::name("Page") }).with_span(written(40));
        let file = tagged(
            Object::reference(2),
            Object::reference(6),
            [(2, page), (6, member.clone())],
        );
        assert_eq!(item_in(&file, &member, None, images), Truth::True);
        let at_its_offsets = image().with_span(written(20));
        assert_eq!(item_in(&file, &at_its_offsets, None, images), Truth::False);
    }

    /// A boxed resolver over `file`'s objects. Written in a `let`, its type
    /// would need the objects' lifetime, which only a signature can name.
    fn boxed<'f>(file: &'f File) -> Box<dyn Resolve<'f> + 'f> {
        Box::new(resolve_fn(|id| file.objects.get(&id)))
    }

    /// Whether `file`'s catalog, by reference, has `/X`, and has `/Y`,
    /// through a `FileCx` over any resolver.
    fn present(file: &FileCx) -> (Truth, Truth) {
        let row = |text| holds(text, &file.at(&Object::null(), At::Key(b"X")));
        let (x, y) = (
            "fn:IsPresent(trailer::Catalog::X)",
            "fn:IsPresent(trailer::Catalog::Y)",
        );
        (row(x), row(y))
    }

    #[test]
    fn a_file_resolves_through_a_closure_a_dyn_fn_or_a_box() {
        let catalog = dict! { "Type" => Object::name("Catalog"), "X" => 7 };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [(1, catalog.into())],
        );
        let (t, f) = (Truth::True, Truth::False);
        let by_map = FileCx::new(&file.trailer, v("1.7"), &file.objects);
        assert_eq!(present(&by_map), (t.clone(), f.clone()));
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let by_value = FileCx::new(&file.trailer, v("1.7"), resolve);
        assert_eq!(present(&by_value), (t.clone(), f.clone()));
        let by_reference = FileCx::new(&file.trailer, v("1.7"), &resolve);
        assert_eq!(present(&by_reference), (t.clone(), f.clone()));
        let dynamic = FileCx::new(&file.trailer, v("1.7"), &resolve as &dyn Resolve<'_>);
        assert_eq!(present(&dynamic), (t.clone(), f.clone()));
        let boxed = FileCx::new(&file.trailer, v("1.7"), boxed(&file));
        assert_eq!(present(&boxed), (t, f));
    }

    #[test]
    fn a_file_over_a_sync_resolver_is_send_and_sync() {
        fn shared<T: Send + Sync + ?Sized>(_: &T) {}
        let file = bare();
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        shared(&FileCx::new(&file.trailer, v("1.7"), &file.objects));
        shared(&FileCx::new(&file.trailer, v("1.7"), resolve));
        shared(&FileCx::new(&file.trailer, v("1.7"), &resolve));
        // Given a model, which keeps its rows' predicates parsed.
        let model = Grammar::embedded();
        shared(model);
        shared(&FileCx::new(&file.trailer, v("1.7"), &resolve).grammar(model));
    }

    /// How many times [`parse`] has run on this thread so far.
    fn parsed_so_far() -> usize {
        PARSED.with(|n| n.get())
    }

    /// The model in `model/tsv/latest`, upstream's as it is, read anew: so
    /// what it keeps parsed is its own, of no other test's asking.
    fn loaded() -> Grammar {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("model/tsv/latest");
        grammar::from_folder(&dir)
    }

    /// The heap `e` holds, by its allocations' capacities.
    fn heap(e: &Expr) -> usize {
        let each = |items: &[Expr]| items.iter().map(heap).sum::<usize>();
        match e {
            Expr::Call(f, args) => f.capacity() + args.capacity() * size_of::<Expr>() + each(args),
            Expr::Group(inner) => size_of::<Expr>() + heap(inner),
            Expr::And(items) | Expr::Or(items) => {
                items.capacity() * size_of::<Expr>() + each(items)
            }
            Expr::Cmp(_, a, b) => 2 * size_of::<Expr>() + heap(a) + heap(b),
            Expr::Arith(first, rest) => {
                let terms = rest.iter().map(|(_, e)| heap(e)).sum::<usize>();
                size_of::<Expr>()
                    + heap(first)
                    + rest.capacity() * size_of::<(Arith, Expr)>()
                    + terms
            }
            Expr::Path(p) => {
                let keys = p.keys.iter().map(String::capacity).sum::<usize>();
                p.keys.capacity() * size_of::<String>() + keys + p.text.capacity()
            }
            Expr::Real(s) | Expr::Str(s) => s.capacity(),
            Expr::Int(_) | Expr::Bool(_) | Expr::Null => 0,
        }
    }

    /// Every text the seven functions parse from `model`'s rows' cells, as
    /// the model splits them: its SinceVersion but a version, its Required
    /// and each IndirectReference but `TRUE` and `FALSE`, each SpecialCase,
    /// and each PossibleValues item, the version predicates around it taken
    /// off.
    fn texts(model: &Grammar) -> BTreeSet<&str> {
        let asked = |cell: &&String| !matches!(cell.as_str(), "TRUE" | "FALSE");
        let mut texts = BTreeSet::new();
        for row in model.tables().flat_map(|table| &table.rows) {
            let since = Some(&row.since_version).filter(|cell| version(cell).is_none());
            let values = row.possible_values.iter().flatten();
            let cells = (since.into_iter())
                .chain(Some(&row.required).filter(asked))
                .chain(row.indirect_reference.iter().filter(asked))
                .chain(&row.special_case)
                .chain(values.map(|value| &value.item));
            texts.extend(cells.map(String::as_str));
        }
        texts
    }

    /// What a model keeps of its rows' predicates is what parsing each
    /// again gives, an error too, for the embedded model and for upstream's
    /// as it is; and how many there are, that it has room for them, and
    /// what they take. Upstream's, read anew, keeps those it's asked and no
    /// other.
    #[test]
    fn a_models_parses_are_its_rows_predicates_parsed_afresh() {
        let upstream = loaded();
        for (name, model, count, fresh) in [
            ("upstream's", &upstream, 1491, true),
            ("embedded", Grammar::embedded(), 1492, false),
        ] {
            let parses = model.parses();
            let texts = texts(model);
            let (mut keys, mut held, mut failed) = (0, 0, 0);
            for &text in &texts {
                let fresh = parse(text);
                let first = fresh.as_ref().ok().and_then(unsupported);
                let found = parses.find(text).unwrap();
                assert_eq!(found.unsupported.as_deref(), first, "{name}: {text:?}");
                let kept = parses.get(text).unwrap();
                assert_eq!(*kept, fresh, "{name}: {text:?}");
                keys += text.len();
                match kept {
                    Ok(e) => held += heap(e),
                    // About what an error's strings hold.
                    Err(e) => {
                        failed += 1;
                        held += e.to_string().len();
                    }
                }
            }
            if fresh {
                assert_eq!(parses.kept(), texts, "{name}");
            }
            let slot = size_of::<OnceLock<Box<Kept>>>();
            println!(
                "{name} model: {} predicates kept, {failed} that don't parse, room for {}; their \
                 texts {keys} bytes, the slots {} bytes ({} of {slot}), what's kept of each {} \
                 bytes, their parses about {held} bytes",
                texts.len(),
                parses.room,
                parses.slots.len() * slot,
                parses.slots.len(),
                size_of::<Kept>(),
            );
            assert_eq!(texts.len(), count, "{name}");
            assert!(parses.room >= 2 * count, "{name}: room for {}", parses.room);
        }
    }

    /// An object of `table`'s kind with a value for each of its rows, each
    /// 1: an array of an element each, or a dictionary of each key.
    fn filled(table: &Table) -> Object {
        if table.rows.iter().any(|row| index(row).is_some()) {
            return integers(table.rows.iter().map(|_| 1));
        }
        let keys = table.rows.iter().filter(|row| row.key != "*");
        keys.map(|row| (row.key.as_bytes(), 1))
            .collect::<Dict>()
            .into()
    }

    /// The element a table's row of an array is, a repeating row's first.
    fn index(row: &Row) -> Option<usize> {
        let n = row.key.strip_suffix('*').unwrap_or(&row.key);
        let digits = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| n.parse().unwrap())
    }

    /// What each of the seven functions says of each text `row`'s cells
    /// give it, as `Debug` writes it, in a row of `file` at `at` in
    /// `container`, with `defaults`: its SinceVersion through the file
    /// ([`FileCx::since`]); its Required; each IndirectReference; each
    /// SpecialCase by [`holds`], [`holds_fully`] and [`ignored`]; and each
    /// PossibleValues item by [`required_value`] and [`holds_fully`]. Beside
    /// each, how many times it parsed, and whether it parses its text when
    /// it parses afresh (but `TRUE` and `FALSE`, and a version).
    fn asked(
        row: &Row,
        file: &FileCx,
        container: &Object,
        at: At,
        defaults: Option<&Table>,
    ) -> Vec<(String, usize, bool)> {
        let cx = file.at(container, at).defaults(defaults);
        let mut said = Vec::new();
        let mut ask = |text: &str, answer: &dyn Fn(&str) -> String, parses: bool| {
            let before = parsed_so_far();
            let answer = answer(text);
            said.push((answer, parsed_so_far() - before, parses));
        };
        let cell = |text: &str| !matches!(text, "TRUE" | "FALSE");
        let since = &row.since_version;
        ask(
            since,
            &|t| format!("{:?}", file.since(t)),
            version(since).is_none(),
        );
        ask(
            &row.required,
            &|t| format!("{:?}", required(t, &cx)),
            cell(&row.required),
        );
        for text in &row.indirect_reference {
            ask(text, &|t| format!("{:?}", reference(t, &cx)), cell(text));
        }
        for text in &row.special_case {
            ask(text, &|t| format!("{:?}", holds(t, &cx)), true);
            ask(text, &|t| format!("{:?}", holds_fully(t, &cx)), true);
            ask(text, &|t| format!("{:?}", ignored(t, &cx)), true);
        }
        for item in row.possible_values.iter().flatten() {
            ask(
                &item.item,
                &|t| format!("{:?}", required_value(t, &cx)),
                true,
            );
            ask(&item.item, &|t| format!("{:?}", holds_fully(t, &cx)), true);
        }
        said
    }

    /// [`asked`] of every row of every table of `model`, each in a
    /// container [`filled`] for its table, or empty, at `version`, under
    /// `extensions`, through a [`FileCx`] given `model`, or none.
    fn asked_of_every_row(
        model: &Grammar,
        given: bool,
        filled_in: bool,
        version: &str,
        extensions: &BTreeSet<String>,
        defaults: bool,
    ) -> Vec<(String, usize, bool)> {
        let file = bare();
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let cx = FileCx::new(&file.trailer, v(version), &resolve).extensions(extensions);
        let cx = if given { cx.grammar(model) } else { cx };
        let mut said = Vec::new();
        for table in model.tables() {
            let container = match filled_in {
                true => filled(table),
                false => Dict::new().into(),
            };
            for row in &table.rows {
                let at = match index(row) {
                    Some(i) => At::Index(i),
                    None if container.as_array().is_some() => At::Index(table.rows.len()),
                    None => At::Key(row.key.as_bytes()),
                };
                let defaults = defaults.then_some(table);
                said.extend(asked(row, &cx, &container, at, defaults));
            }
        }
        said
    }

    /// Each of the seven functions says the same of every text of every
    /// row of every table through a [`FileCx`] given the model and one
    /// given none, filled in or not, under no extension or every one the
    /// model names; and through the model it parses each text the first
    /// time any file asks, and then never, where without it each is parsed
    /// every time. Upstream's model, read anew, parses each of its texts
    /// once the first time through, and keeps them and no other.
    #[test]
    fn the_seven_say_the_same_of_every_row_through_the_models_parses_and_without() {
        let upstream = loaded();
        for (name, model, fresh) in [
            ("upstream's", &upstream, true),
            ("embedded", Grammar::embedded(), false),
        ] {
            let all = model.extensions();
            let none = none();
            // The first time through: each text parsed once at most, and
            // a model no other test asks parses each of its texts once.
            let first = asked_of_every_row(model, true, true, "2.0", &all, false);
            let parsed: usize = first.iter().map(|(_, n, _)| n).sum();
            assert!(first.iter().all(|(_, n, _)| *n <= 1), "{name}");
            if fresh {
                assert_eq!(parsed, texts(model).len(), "{name}");
                assert_eq!(model.parses().kept(), texts(model), "{name}");
            }
            for (filled_in, version, extensions, defaults) in [
                (true, "2.0", &all, true),
                (false, "1.7", &none, false),
                (true, "1.4", &none, true),
            ] {
                let at = format!("{name}, {version}, {} extensions", extensions.len());
                let given =
                    asked_of_every_row(model, true, filled_in, version, extensions, defaults);
                let alone =
                    asked_of_every_row(model, false, filled_in, version, extensions, defaults);
                assert_eq!(given.len(), alone.len(), "{at}");
                for ((given, n, _), (alone, m, parses)) in given.iter().zip(&alone) {
                    assert_eq!(given, alone, "{at}");
                    if !defaults {
                        assert_eq!(*n, 0, "{at}: {given} parsed through the model");
                        assert_eq!(*m, usize::from(*parses), "{at}: {alone} parsed afresh");
                    }
                }
            }
        }
    }

    /// A SinceVersion read through a [`FileCx`] is read under its
    /// extensions as [`since`] reads it under them, given the model or
    /// not: under none, each the model names alone, and all of them.
    #[test]
    fn a_files_since_is_since_under_its_extensions() {
        let model = Grammar::embedded();
        let all = model.extensions();
        let each = all.iter().map(|e| BTreeSet::from([e.clone()]));
        let sets: Vec<BTreeSet<String>> = [none(), all.clone()].into_iter().chain(each).collect();
        let file = bare();
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let mut extended = 0;
        for extensions in &sets {
            let alone = FileCx::new(&file.trailer, v("2.0"), &resolve).extensions(extensions);
            let given = FileCx::new(&file.trailer, v("2.0"), &resolve)
                .extensions(extensions)
                .grammar(model);
            for row in model.tables().flat_map(|table| &table.rows) {
                let cell = &row.since_version;
                let said = since(cell, extensions);
                assert_eq!(alone.since(cell), said, "{cell} under {extensions:?}");
                assert_eq!(given.since(cell), said, "{cell} under {extensions:?}");
                extended += usize::from(said != since(cell, &none()));
            }
        }
        assert!(extended > 0, "an extension moves some row's SinceVersion");
    }

    /// A model of the test's own, whose cells' predicates don't parse:
    /// each kept as the error parsing it gives, and each function answers
    /// through it as without it, unknown by the text, or nothing for
    /// `fn:RequiredValue` and the notes to readers.
    #[test]
    fn a_models_predicates_that_dont_parse_answer_through_it_as_without() {
        let dir = tempfile::Builder::new()
            .prefix("pdf-arlington-parses-")
            .tempdir()
            .unwrap();
        let cells = [
            "Rotate",
            "integer",
            "fn:Extension(A=1)",
            "",
            "fn:IsRequired(@Rotate=1)",
            "fn:MustBeDirect(@Rotate=1)",
            "FALSE",
            "0",
            "[fn:Eval(@Rotate=1),fn:RequiredValue(@Rotate=1,90),a:b,90]",
            "[fn:Eval(@Rotate=0)]",
            "",
            "",
        ];
        let header = grammar::HEADER.join("\t");
        let text = format!("{header}\n{}\n", cells.join("\t"));
        std::fs::write(dir.path().join("T.tsv"), text).unwrap();
        let model = grammar::from_folder(dir.path());
        let row = model.table("T").unwrap().row(At::Key(b"Rotate")).unwrap();
        let values: Vec<&str> = (row.possible_values[0].iter())
            .map(|v| v.item.as_str())
            .collect();
        let (eval, value, plain) = (values[0], values[1], values[2]);
        let special = row.special_case[0].as_str();
        let unread = [
            row.since_version.as_str(),
            &row.required,
            &row.indirect_reference[0],
            special,
            eval,
            value,
            plain,
        ];
        for text in unread {
            assert!(parse(text).is_err(), "{text:?} parses");
            assert_eq!(model.parses().get(text), Some(&parse(text)), "{text:?}");
        }
        assert_eq!(model.parses().kept(), BTreeSet::from(unread));

        let page = Object::from(dict! { "Rotate" => 90 });
        let trailer = Dict::new();
        let resolve = resolve_fn(|_: ObjectId| None);
        let alone = FileCx::new(&trailer, v("2.0"), &resolve);
        let given = FileCx::new(&trailer, v("2.0"), &resolve).grammar(&model);
        for file in [&alone, &given] {
            let cx = file
                .at(&page, At::Key(b"Rotate"))
                .defaults(Some(model.table("T").unwrap()));
            assert_eq!(
                file.since(&row.since_version),
                Since::Unknown(row.since_version.clone())
            );
            assert_eq!(required(&row.required, &cx), unknown(&row.required));
            let indirect = &row.indirect_reference[0];
            assert_eq!(
                reference(indirect, &cx),
                Reference::Unknown(indirect.clone())
            );
            assert_eq!(holds(special, &cx), unknown(special));
            assert_eq!(holds_fully(special, &cx), unknown(special));
            assert_eq!(ignored(special, &cx), None);
            assert_eq!(holds_fully(eval, &cx), unknown(eval));
            for item in [eval, value, plain] {
                assert_eq!(required_value(item, &cx), None, "{item}");
            }
        }
    }

    /// An empty text, which no cell of a model that loads asks but a caller
    /// may, is unknown by `an empty predicate`, through a model and not, so
    /// that what's unknown says why; one that doesn't parse, by its text.
    #[test]
    fn an_empty_text_is_unknown_for_a_reason() {
        let page = Object::from(dict! { "Rotate" => 90 });
        let trailer = Dict::new();
        let resolve = resolve_fn(|_: ObjectId| None);
        let model = loaded();
        let alone = FileCx::new(&trailer, v("2.0"), &resolve);
        let given = FileCx::new(&trailer, v("2.0"), &resolve).grammar(&model);
        let why = "an empty predicate";
        for file in [&alone, &given] {
            let cx = file.at(&page, At::Key(b"Rotate"));
            assert_eq!(required("", &cx), unknown(why));
            assert_eq!(holds("", &cx), unknown(why));
            assert_eq!(holds_fully("", &cx), unknown(why));
            assert_eq!(reference("", &cx), Reference::Unknown(why.to_string()));
            assert_eq!(file.since(""), Since::Unknown(why.to_string()));
            assert_eq!(since("", &none()), Since::Unknown(why.to_string()));
            assert_eq!(required_value("", &cx), None);
            assert_eq!(ignored("", &cx), None);
            for text in ["@", "fn:", "(Rotate", " "] {
                assert_eq!(required(text, &cx), unknown(text));
                assert_eq!(holds(text, &cx), unknown(text));
                assert_eq!(holds_fully(text, &cx), unknown(text));
                assert_eq!(reference(text, &cx), Reference::Unknown(text.to_string()));
                assert_eq!(file.since(text), Since::Unknown(text.to_string()));
            }
        }
    }

    /// A text that isn't one of the model's rows' predicates, asked through
    /// a [`FileCx`] given the model, is kept as a row's is: parsed the first
    /// time, and never again.
    #[test]
    fn a_text_not_of_the_models_rows_is_kept_as_a_rows_is() {
        let model = loaded();
        let file = bare();
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let given = FileCx::new(&file.trailer, v("1.7"), &resolve).grammar(&model);
        let catalog = &file.objects[&ObjectId::new(1, 0)];
        let text = "fn:Eval(@Type==Catalog) && fn:IsPresent(Nonesuch)";
        assert!(!texts(&model).contains(text), "{text} is a row's");
        for n in [1, 0, 0] {
            let before = parsed_so_far();
            let cx = given.at(catalog, At::Key(b"Type"));
            assert_eq!(holds(text, &cx), Truth::False);
            assert_eq!(parsed_so_far() - before, n);
        }
        assert_eq!(model.parses().kept(), BTreeSet::from([text]));
    }

    /// A model keeps as many texts as it has room for, and past that
    /// parses each it hasn't every time it's asked, and keeps it not,
    /// those it has still read as kept.
    #[test]
    fn past_its_room_a_model_parses_a_text_each_time_and_keeps_it_not() {
        let dir = tempfile::Builder::new()
            .prefix("pdf-arlington-room-")
            .tempdir()
            .unwrap();
        let cells = [
            "Rotate", "integer", "1.0", "", "FALSE", "FALSE", "FALSE", "0", "", "", "", "",
        ];
        let header = grammar::HEADER.join("\t");
        let text = format!("{header}\n{}\n", cells.join("\t"));
        std::fs::write(dir.path().join("T.tsv"), text).unwrap();
        let model = grammar::from_folder(dir.path());
        let room = model.parses().room;
        assert_eq!(room, 32, "a model of one row");
        let page = Object::from(dict! { "Rotate" => 90 });
        let trailer = Dict::new();
        let resolve = resolve_fn(|_: ObjectId| None);
        let given = FileCx::new(&trailer, v("2.0"), &resolve).grammar(&model);
        let cx = given.at(&page, At::Key(b"Rotate"));
        let texts: Vec<String> = (0..=room).map(|n| format!("@Rotate=={n}")).collect();
        let ask = |text: &str| {
            let before = parsed_so_far();
            let truth = match text {
                "@Rotate==90" => Truth::True,
                _ => Truth::False,
            };
            assert_eq!(holds(text, &cx), truth, "{text}");
            parsed_so_far() - before
        };
        for text in &texts[..room] {
            assert_eq!(ask(text), 1, "{text}");
        }
        let past = &texts[room];
        for _ in 0..3 {
            assert_eq!(ask(past), 1, "{past}");
        }
        for text in &texts[..room] {
            assert_eq!(ask(text), 0, "{text}");
        }
        let kept: BTreeSet<&str> = texts[..room].iter().map(String::as_str).collect();
        assert_eq!(model.parses().kept(), kept);
    }

    /// Eight threads asking one text of a model at once, through one
    /// [`FileCx`] given it, parse it once between them, and each reads the
    /// one parse kept.
    #[test]
    fn threads_asking_one_text_of_a_model_at_once_parse_it_once() {
        let model = loaded();
        let rotate = model.table("PageObject").unwrap().row(At::Key(b"Rotate"));
        let text = rotate.unwrap().possible_values[0][0].item.as_str();
        assert_eq!(text, "fn:Eval((@Rotate mod 90)==0)");
        let file = bare();
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let shared = FileCx::new(&file.trailer, v("2.0"), &resolve).grammar(&model);
        let page = Object::from(dict! { "Type" => Object::name("Page"), "Rotate" => 180 });
        let start = Barrier::new(8);
        let said: Vec<(usize, usize)> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        let before = parsed_so_far();
                        let cx = shared.at(&page, At::Key(b"Rotate"));
                        assert_eq!(holds_fully(text, &cx), Truth::True);
                        let kept = model.parses().get(text).unwrap();
                        (parsed_so_far() - before, kept as *const _ as usize)
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(said.iter().map(|&(n, _)| n).sum::<usize>(), 1, "{said:?}");
        assert!(said.iter().all(|&(_, at)| at == said[0].1), "{said:?}");
    }

    /// The rows a thread makes of `file`, each by [`FileCx::at`]: three keys
    /// asked of the catalog's `/Dests` tree; an image and pages asked of
    /// the structure tree's content items; and three names of the form's
    /// fields.
    fn rows<'a, R: Resolve<'a>>(
        file: &FileCx<'a, R>,
        objects: &BTreeMap<ObjectId, Object>,
    ) -> Vec<Truth> {
        let row = |text: &str, value: &str| {
            let container = Object::from(dict! { "X" => Object::text(value) });
            holds(text, &file.at(&container, At::Key(b"X")))
        };
        let item = |text: &str, n: u32| {
            let container = &objects[&ObjectId::new(n, 0)];
            holds(
                text,
                &file.at(container, At::Key(b"X")).id(ObjectId::new(n, 0)),
            )
        };
        let dests = "fn:InNameTree(trailer::Catalog::Names::Dests)";
        let (images, pages) = (
            "fn:ImageIsStructContentItem()",
            "fn:PageContainsStructContentItems()",
        );
        let fqn = "fn:IsFullyQualifiedFieldName(@X)";
        vec![
            row(dests, "a"),
            row(dests, "b"),
            row(dests, "c"),
            item(images, 6),
            item(images, 5),
            item(pages, 4),
            item(pages, 5),
            row(fqn, "a.b"),
            row(fqn, "a"),
            row(fqn, "b"),
        ]
    }

    #[test]
    fn one_file_shared_by_threads_reads_each_tree_at_most_once_a_thread() {
        // A name tree over a kid, 3; a structure tree over an element, 8,
        // which puts marked content on page 4 and points at image 6; and a
        // form over a field, 9, with a kid, 10. Only reading its tree
        // resolves each of 3, 8 and 10.
        let names = dict! { "Dests" => Object::reference(2) };
        let form = dict! { "Fields" => vec![Object::reference(9)] };
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "Names" => names,
            "StructTreeRoot" => Object::reference(7),
            "AcroForm" => form,
        };
        let objr =
            Object::from(dict! { "Type" => Object::name("OBJR"), "Obj" => Object::reference(6) });
        let element = dict! {
            "S" => Object::name("P"),
            "Pg" => Object::reference(4),
            "K" => vec![Object::from(0), objr],
        };
        let page = |n| Object::from(dict! { "Type" => Object::name("Page") }).with_span(written(n));
        let image =
            Object::from(dict! { "Subtype" => Object::name("Image") }).with_span(written(60));
        let root = dict! { "Type" => Object::name("StructTreeRoot"), "K" => Object::reference(8) };
        let a = dict! { "T" => Object::text("a"), "Kids" => vec![Object::reference(10)] };
        let b = dict! { "T" => Object::text("b"), "Parent" => Object::reference(9) };
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [
                (1, Object::from(catalog)),
                (2, dict! { "Kids" => vec![Object::reference(3)] }.into()),
                (3, leaf(&["a", "b"])),
                (4, page(40)),
                (5, page(50)),
                (6, image),
                (7, root.into()),
                (8, element.into()),
                (9, a.into()),
                (10, b.into()),
            ],
        );
        // Each object resolved, counted by the thread that resolved it.
        let counts = Mutex::new(HashMap::new());
        let resolve = resolve_fn(|id: ObjectId| {
            let thread = std::thread::current().id();
            *counts.lock().unwrap().entry((thread, id)).or_insert(0) += 1;
            file.objects.get(&id)
        });
        let read = |counts: &HashMap<_, usize>, thread, id| counts.get(&(thread, id)).copied();
        let kids = [
            ObjectId::new(3, 0),
            ObjectId::new(8, 0),
            ObjectId::new(10, 0),
        ];

        // One thread alone: each tree read once.
        let alone = rows(
            &FileCx::new(&file.trailer, v("1.7"), &resolve),
            &file.objects,
        );
        let (t, f) = (Truth::True, Truth::False);
        let (dests, images, pages) = (
            [t.clone(), t.clone(), f.clone()],
            [t.clone(), f.clone()],
            [t.clone(), f.clone()],
        );
        assert_eq!(
            alone,
            [&dests[..], &images, &pages, &[t.clone(), t, f]].concat()
        );
        let mut said = std::mem::take(&mut *counts.lock().unwrap());
        let here = std::thread::current().id();
        for id in kids {
            assert_eq!(read(&said, here, id), Some(1), "{id:?}");
        }

        // Eight, sharing one FileCx: each makes its own rows and says what
        // one alone does, and reads each tree at most once.
        let shared = FileCx::new(&file.trailer, v("1.7"), &resolve);
        let start = Barrier::new(8);
        let threads: Vec<ThreadId> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        assert_eq!(rows(&shared, &file.objects), alone);
                        std::thread::current().id()
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        said = counts.into_inner().unwrap();
        for id in kids {
            let each: Vec<usize> = (threads.iter())
                .map(|&thread| read(&said, thread, id).unwrap_or(0))
                .collect();
            assert!(each.iter().all(|&n| n <= 1), "{id:?}: {each:?}");
            assert!(each.contains(&1), "{id:?}: {each:?}");
        }
    }

    #[test]
    fn a_note_to_readers_holds_and_says_when_they_ignore_the_row() {
        let file = bare();
        let x = |entries: Dict| Object::from(entries);
        let ignored = |o: &Object, version: &str, text: &str| {
            file.eval(o, At::Key(b"X"), &[], version, |cx| {
                (holds_fully(text, cx), ignored(text, cx))
            })
        };
        let some = Some(Truth::True);
        let none = Some(Truth::False);
        let flate = |p: i64| x(dict! { "Predictor" => p });
        assert_eq!(
            ignored(&flate(1), "1.7", "fn:Ignore(@Predictor<=1)"),
            (Truth::True, some.clone())
        );
        assert_eq!(
            ignored(&flate(12), "1.7", "fn:Ignore(@Predictor<=1)"),
            (Truth::True, none.clone())
        );
        assert_eq!(
            ignored(&x(dict! {}), "1.7", "fn:Ignore(@Predictor<=1)"),
            (Truth::True, Some(unknown("@Predictor")))
        );
        assert_eq!(
            ignored(&x(dict! {}), "1.7", "fn:Ignore()"),
            (Truth::True, some.clone())
        );
        // Only meaningful in a reply: ignored outside one.
        let reply = "fn:IsMeaningful(fn:IsPresent(IRT))";
        assert_eq!(
            ignored(&x(dict! { "IRT" => 1 }), "1.7", reply),
            (Truth::True, none.clone())
        );
        assert_eq!(
            ignored(&x(dict! {}), "1.7", reply),
            (Truth::True, some.clone())
        );
        // Where its version doesn't reach, it says nothing.
        let border = "fn:SinceVersion(1.2,fn:Ignore(fn:IsPresent(BS)))";
        let bs = x(dict! { "BS" => dict! {} });
        assert_eq!(ignored(&bs, "1.7", border), (Truth::True, some));
        assert_eq!(ignored(&bs, "1.1", border), (Truth::True, none));
        // A condition that calls what isn't supported never decides the
        // note, and leaves whether it's ignored unknown.
        assert_eq!(
            ignored(&x(dict! {}), "1.7", "fn:Ignore(fn:IsEncryptedWrapper())"),
            (Truth::True, Some(unknown("fn:IsEncryptedWrapper")))
        );
        assert_eq!(ignored(&x(dict! {}), "1.7", "fn:Eval(@A==1)").1, None);
    }

    #[test]
    fn a_required_value_says_its_condition_and_value() {
        let file = bare();
        let required = |o: Object, text: &str| {
            file.eval(&o, At::Key(b"Length"), &[], "1.7", |cx| {
                required_value(text, cx)
            })
        };
        let aes = "fn:RequiredValue(@CFM==AESV2,128)";
        let filter =
            |cfm: &str| Object::from(dict! { "CFM" => Object::name(cfm), "Length" => 128 });
        assert_eq!(
            required(filter("AESV2"), aes),
            Some((Truth::True, "128".to_string()))
        );
        assert_eq!(
            required(filter("V2"), aes),
            Some((Truth::False, "128".to_string()))
        );
        assert_eq!(
            required(Object::from(dict! {}), aes),
            Some((unknown("@CFM"), "128".to_string()))
        );
        assert_eq!(
            required(
                filter("V2"),
                "fn:RequiredValue(fn:IsEncryptedWrapper(),128)"
            ),
            Some((unknown("fn:IsEncryptedWrapper"), "128".to_string()))
        );
        assert_eq!(required(filter("V2"), "fn:Eval(@Length>=40)"), None);
    }

    #[test]
    fn a_special_cases_absent_key_takes_its_default() {
        let file = bare();
        let table = |name: &str| Grammar::embedded().table(name).unwrap();
        let special = |table: Option<&Table>, container: &Object, text: &str| {
            file.eval_with(table, container, At::Key(b"X"), &[], "1.7", |cx| {
                holds(text, cx)
            })
        };
        // An image's /ColorSpace, which an image mask mustn't have: its
        // /ImageMask false unless it says.
        let mask_free = "fn:Not(fn:IsPresent(@ImageMask==true))";
        let image = Object::from(dict! { "ColorSpace" => Object::name("DeviceRGB") });
        let images = Some(table("XObjectImage"));
        assert_eq!(special(images, &image, mask_free), Truth::True);
        assert_eq!(
            special(None, &image, mask_free),
            unknown("@ImageMask"),
            "a column without defaults"
        );
        let null = Object::from(dict! { "ImageMask" => Object::null() });
        assert_eq!(
            special(images, &null, mask_free),
            Truth::True,
            "null is absent"
        );
        let mask = Object::from(dict! { "ImageMask" => true });
        assert_eq!(special(images, &mask, mask_free), Truth::False);
        // No default, or not the key's own: none stands in.
        let none = |text: &str| special(images, &image, text);
        assert_eq!(none("fn:Eval(@Width>0)"), unknown("@Width"));
        assert_eq!(
            none("fn:Eval(parent::@ImageMask==false)"),
            unknown("parent::@ImageMask")
        );
        assert_eq!(
            none("fn:Eval(SMask::@ImageMask==false)"),
            unknown("SMask::@ImageMask")
        );
        let three_d = Some(table("Annot3D"));
        assert_eq!(
            special(three_d, &image, "fn:Eval(@ca==1.0)"),
            unknown("@ca"),
            "another key's value"
        );
        // A key of more than one type: the default its types give.
        let empty = Object::from(dict! {});
        let sort = Some(table("CollectionSort"));
        assert_eq!(special(sort, &empty, "fn:Eval(@A==true)"), Truth::True);
        let cid = Some(table("FontCIDType0"));
        assert_eq!(special(cid, &empty, "fn:Eval(@DW==1000)"), Truth::True);
        let mode = Some(table("3DRenderMode"));
        assert_eq!(special(mode, &empty, "fn:Eval(@FC==BG)"), Truth::True);
        // Not a wildcard row's.
        let sub = Some(table("AppearanceSubDict"));
        assert_eq!(special(sub, &empty, "fn:Eval(@Off==1)"), unknown("@Off"));
    }

    #[test]
    fn comparisons_read_names_numbers_strings_and_booleans() {
        let file = bare();
        let utf16: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("Marked".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        let x = Object::from(dict! {
            "Type" => Object::name("Page"),
            "V" => 4.0,
            "CA" => 1,
            "StateModel" => Object::bytes(utf16),
            "ImageMask" => true,
            "Matrix" => integers([1, 0]),
        });
        let is = |text: &str| holds_in(&file, &x, "1.7", text);
        assert_eq!(is("fn:Eval(@Type==Page)"), Truth::True);
        assert_eq!(is("fn:Eval(@Type!=Page)"), Truth::False);
        assert_eq!(
            is("fn:Eval(@V==4)"),
            Truth::True,
            "an integer stands for a number"
        );
        assert_eq!(is("fn:Eval((@CA>=0.0) && (@CA<=1.0))"), Truth::True);
        assert_eq!(is("fn:Eval(@CA<1)"), Truth::False);
        assert_eq!(
            is("fn:Eval(@StateModel=='Marked')"),
            Truth::True,
            "a text string's text"
        );
        assert_eq!(is("fn:Eval(@ImageMask==true)"), Truth::True);
        assert_eq!(
            is("fn:Eval(@Type==4)"),
            unknown("@Type==4"),
            "a name isn't a number"
        );
        assert_eq!(
            is("fn:Eval(@Type<Page)"),
            unknown("@Type<Page"),
            "names aren't in order"
        );
        assert_eq!(
            is("fn:Eval(@Matrix==1)"),
            unknown("@Matrix"),
            "an array isn't compared"
        );
        assert_eq!(is("fn:Eval(fn:ArrayLength(Matrix)==2)"), Truth::True);
        assert_eq!(
            is("fn:Eval(fn:ArrayLength(Nonesuch)==2)"),
            unknown("Nonesuch")
        );

        // A key a parent has: a VRI's CRL is required when the DSS's CRLs has
        // any.
        let crl = &row("VRI", b"CRL").required;
        let dss = |n: usize| Object::from(dict! { "CRLs" => vec![Object::null(); n] });
        let vri = Object::from(dict! {});
        let required_under =
            |dss: &Object| file.eval(&vri, At::Key(b"CRL"), &[dss], "1.7", |cx| required(crl, cx));
        assert_eq!(required_under(&dss(2)), Truth::True);
        assert_eq!(required_under(&dss(0)), Truth::False);
        assert_eq!(
            file.eval(&vri, At::Key(b"CRL"), &[], "1.7", |cx| required(crl, cx)),
            unknown("parent::CRLs")
        );

        // A soft mask with a Matte is the size of its image.
        let width = &row("XObjectImageSoftMask", b"Width").special_case[0];
        let image = Object::from(dict! { "Width" => 10 });
        let mask = |w: i64, matte: bool| {
            let mut mask = dict! { "Width" => w };
            if matte {
                mask.set("Matte", integers([0]));
            }
            Object::stream(mask)
        };
        let met = |mask: &Object| {
            file.eval(mask, At::Key(b"Width"), &[&image], "1.7", |cx| {
                holds(width, cx)
            })
        };
        assert_eq!(met(&mask(10, true)), Truth::True);
        assert_eq!(met(&mask(11, true)), Truth::False);
        assert_eq!(
            met(&mask(11, false)),
            Truth::True,
            "without a Matte it asks nothing"
        );
    }

    #[test]
    fn a_wildcard_first_is_the_rows_own_value() {
        let file = bare();
        let array = integers([1, 2, -1]);
        let at = |i: usize, text: &str| {
            file.eval(&array, At::Index(i), &[], "1.7", |cx| holds(text, cx))
        };
        assert_eq!(at(1, "fn:Eval(@*>0)"), Truth::True);
        assert_eq!(at(2, "fn:Eval(@*>0)"), Truth::False);
        assert_eq!(at(2, "fn:Eval(@1*>=0)"), Truth::False);
        assert_eq!(at(0, "fn:Eval(@0<=@1)"), Truth::True, "indices");
        let urls = Object::from(vec![Object::from(dict! { "FS" => Object::name("URL") })]);
        let url = file.eval(&urls, At::Index(0), &[], "2.0", |cx| {
            holds("fn:Eval(fn:IsPresent(*::FS) && (*::@FS==URL))", cx)
        });
        assert_eq!(url, Truth::True);
        // `*` past the start is any entry, which only presence reads.
        assert_eq!(at(0, "fn:Eval(A::@*==1)"), unknown("A::@*"));
    }

    #[test]
    fn a_predicate_that_isnt_one_doesnt_parse() {
        let nested = |n: usize| format!("{}fn:IsPresent(X){}", "fn:Not(".repeat(n), ")".repeat(n));
        assert!(parse(&nested(20)).is_ok());
        let Err(e) = parse(&nested(40)) else {
            panic!("40 deep parsed");
        };
        assert!(format!("{e:#}").contains("nested deeper"), "{e:#}");
        for bad in [
            "(@A==1) && (@B==2) || (@C==3)",
            "fn:Not(a,b,c)",
            "fn:eval(@A==1)",
            "@A=='open",
            "@A==''",
            "@A == 1",
            "fn:IsPresent(A)x",
            "fn:IsPresent(A::parent::B)",
            "fn:IsPresent(trailer)",
            "fn:IsPresent(A:B)",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} parsed");
        }
    }

    /// A predicate that doesn't parse says so word for word: the predicate,
    /// then what stopped it and where.
    #[test]
    fn a_predicate_that_doesnt_parse_says_where_and_why() {
        let nested = format!("{}fn:IsPresent(X){}", "fn:Not(".repeat(40), ")".repeat(40));
        let range = "99999999999999999999".parse::<i64>().unwrap_err();
        let cases = [
            (
                "fn:Not(a,b,c)",
                r#""fn:Not(a,b,c)": ")" expected at 10, not ",c)""#.to_string(),
            ),
            (
                "(@A==1) && (@B==2) || (@C==3)",
                r#""(@A==1) && (@B==2) || (@C==3)": && and || mixed without brackets at 18"#
                    .to_string(),
            ),
            (&nested, format!("{nested:?}: nested deeper than 32 at 224")),
            (
                "@A=='open",
                r#""@A=='open": a string left open"#.to_string(),
            ),
            ("@A==''", r#""@A==''": an empty string at 5"#.to_string()),
            (
                "@A==)",
                r#""@A==)": a term expected at 4, not ")""#.to_string(),
            ),
            (
                "fn:eval(@A==1)",
                r#""fn:eval(@A==1)": fn: and a CamelCase name expected at 3"#.to_string(),
            ),
            (
                "@A==99999999999999999999",
                format!(
                    r#""@A==99999999999999999999": 99999999999999999999 is out of range: {range}"#
                ),
            ),
            (
                "fn:IsPresent(trailer)",
                r#""fn:IsPresent(trailer)": "trailer": a path to nothing"#.to_string(),
            ),
            (
                "fn:IsPresent(A:B)",
                r#""fn:IsPresent(A:B)": "A:B": "A:B" isn't a key"#.to_string(),
            ),
            (
                "fn:IsPresent(A)x",
                r#""fn:IsPresent(A)x": "x" after a whole predicate"#.to_string(),
            ),
        ];
        for (text, said) in cases {
            let Err(e) = parse(text) else {
                panic!("{text:?} parsed");
            };
            // std's error, where there's one, is its source, after it.
            assert_eq!(pdf_objects::chain(&e).to_string(), said);
            let source = std::error::Error::source(&e).map(ToString::to_string);
            match &e {
                Error::Range { error, .. } => {
                    assert_eq!(source, Some(error.to_string()));
                    assert_eq!(format!("{e}: {error}"), said);
                }
                _ => assert_eq!((source, e.to_string()), (None, said)),
            }
        }
    }

    #[test]
    fn a_simple_fonts_widths_are_required_but_of_the_standard_14_before_2_0() {
        let file = bare();
        let cell = &row("FontType1", b"Widths").required;
        let font = |base: &str| {
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("Type1"),
                "BaseFont" => Object::name(base),
            })
        };
        let at = |font: &Object, version| required_in(&file, font, version, cell);
        assert_eq!(at(&font("Helvetica"), "1.7"), Truth::False, "{cell}");
        assert_eq!(at(&font("Helvetica"), "2.0"), Truth::True);
        assert_eq!(at(&font("ArialMT"), "1.7"), Truth::True);
        let untyped = Object::from(dict! {
            "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("ArialMT"),
        });
        assert_eq!(at(&untyped, "1.7"), Truth::False, "not /Type /Font");
    }

    /// A DeviceN space of `names` over DeviceCMYK, its attributes
    /// `attributes`.
    fn device_n(names: Object, attributes: Dict) -> Object {
        let tint = dict! { "FunctionType" => 2, "Domain" => integers([0, 1]), "N" => 1 };
        let space = vec![
            Object::name("DeviceN"),
            names,
            Object::name("DeviceCMYK"),
            tint.into(),
            attributes.into(),
        ];
        space.into()
    }

    /// Names, as an array.
    fn names(names: &[&str]) -> Object {
        let names: Vec<Object> = names.iter().map(|&n| Object::name(n)).collect();
        names.into()
    }

    /// `text` held of the attributes dictionary of `space`, a DeviceN
    /// space, at `key`, reached through the space, in `file` at `version`.
    fn of_attributes(file: &File, space: &Object, key: &[u8], version: &str, text: &str) -> Truth {
        let attributes = &space.as_array().unwrap()[4];
        file.eval(attributes, At::Key(key), &[space], version, |cx| {
            holds(text, cx)
        })
    }

    /// `fn:HasSpotColorants` and `fn:HasProcessColorants` read a DeviceN
    /// space's names, `parent::1` from its attributes, each through its
    /// references: a spot colorant any name but the four of CMYK, `All` and
    /// `None`, and those the attributes' process dictionary lists; a
    /// process one the four. Each true where a name is one, false where
    /// every element is a name and none is, and unknown where one isn't a
    /// name.
    #[test]
    fn a_device_n_space_s_names_say_its_spot_and_process_colorants() {
        let file = File::new(
            dict! { "Root" => Object::reference(1) },
            [
                (1, dict! { "Type" => Object::name("Catalog") }.into()),
                (2, Object::name("PANTONE 300 C")),
                (3, names(&["Cyan", "Spot"])),
            ],
        );
        let (spot, process) = (
            "fn:Eval(fn:HasSpotColorants(parent::1))",
            "fn:Eval(fn:HasProcessColorants(parent::1))",
        );
        let both = |names: Object, attributes: Dict| {
            let space = device_n(names, attributes);
            let is = |text| of_attributes(&file, &space, b"X", "1.7", text);
            (is(spot), is(process))
        };
        let (t, f) = (Truth::True, Truth::False);
        let cmyk = ["Cyan", "Magenta", "Yellow", "Black"];
        assert_eq!(both(names(&cmyk), dict! {}), (f.clone(), t.clone()));
        assert_eq!(
            both(names(&["Cyan", "PANTONE 300 C"]), dict! {}),
            (t.clone(), t.clone())
        );
        assert_eq!(both(names(&["Orange"]), dict! {}), (t.clone(), f.clone()));
        assert_eq!(
            both(names(&["All", "None"]), dict! {}),
            (f.clone(), f.clone()),
            "All and None name no colorant"
        );
        assert_eq!(
            both(vec![Object::reference(2)].into(), dict! {}),
            (t.clone(), f.clone()),
            "a name through its reference"
        );
        assert_eq!(
            both(Object::reference(3), dict! {}),
            (t.clone(), t.clone()),
            "the names through their reference"
        );
        assert_eq!(both(names(&[]), dict! {}), (f.clone(), f.clone()));
        // An element that isn't a name can't be told, unless another
        // element decides.
        let unknown_both = (
            unknown("fn:HasSpotColorants"),
            unknown("fn:HasProcessColorants"),
        );
        let odd = |name: &str| vec![Object::from(1), Object::name(name)].into();
        assert_eq!(
            both(odd("Black"), dict! {}),
            (unknown_both.0.clone(), t.clone())
        );
        assert_eq!(
            both(odd("Orange"), dict! {}),
            (t.clone(), unknown_both.1.clone())
        );
        assert_eq!(
            both(vec![Object::reference(9)].into(), dict! {}),
            unknown_both,
            "a reference to nothing"
        );
        assert_eq!(
            both(Object::name("Cyan"), dict! {}),
            unknown_both,
            "no array"
        );

        // The names a process dictionary lists are the space's process
        // colorants, not spot ones: an RGB process's Red, Green and Blue.
        let rgb = ["Red", "Green", "Blue"];
        let process_of = |components: Object| {
            dict! {
                "Subtype" => Object::name("NChannel"),
                "Process" => dict! {
                    "ColorSpace" => Object::name("DeviceRGB"),
                    "Components" => components,
                },
            }
        };
        assert_eq!(
            both(names(&rgb), process_of(names(&rgb))),
            (f.clone(), f.clone())
        );
        assert_eq!(
            both(
                names(&["Red", "Green", "Blue", "Gold"]),
                process_of(names(&rgb))
            ),
            (t.clone(), f.clone()),
            "Gold isn't listed"
        );
        assert_eq!(
            both(names(&rgb), dict! {}),
            (t.clone(), f.clone()),
            "nothing lists them"
        );
        assert_eq!(
            both(names(&rgb), process_of(Object::reference(9))),
            (t.clone(), f.clone()),
            "Components that doesn't read lists none"
        );
        let unread = dict! { "Process" => Object::reference(9) };
        assert_eq!(both(names(&rgb), unread), (t.clone(), f.clone()));
        let named = dict! { "Process" => dict! { "Components" => Object::reference(3) } };
        assert_eq!(
            both(names(&["Spot", "Gold"]), named),
            (t, f),
            "Spot listed, through its reference; Gold not"
        );
    }

    /// The model's DeviceN attributes ask `/Colorants` where an NChannel
    /// space names a spot colorant, and `/Process` where it names a process
    /// one (ISO 32000-2, 8.6.6.5, Table 70): neither where it names none,
    /// or where its process dictionary lists the names. `/Colorants`'
    /// version predicate is vacant before PDF 1.6, which leaves the
    /// function alone, as the evaluator reduces it everywhere: there a spot
    /// asks it of any DeviceN space.
    #[test]
    fn a_device_n_space_s_colorants_and_process_are_required_by_its_names() {
        let file = bare();
        let (colorants, process) = (
            &row("DeviceNDict", b"Colorants").required,
            &row("DeviceNDict", b"Process").required,
        );
        let at = |names: &[&str], attributes: Dict, version: &str| {
            let space = device_n(self::names(names), attributes);
            let required = |key: &[u8], cell: &str| {
                let attributes = &space.as_array().unwrap()[4];
                file.eval(attributes, At::Key(key), &[&space], version, |cx| {
                    required(cell, cx)
                })
            };
            (
                required(b"Colorants", colorants),
                required(b"Process", process),
            )
        };
        let nchannel = || dict! { "Subtype" => Object::name("NChannel") };
        let (t, f) = (Truth::True, Truth::False);
        assert_eq!(
            at(&["Cyan", "Gold"], nchannel(), "1.7"),
            (t.clone(), t.clone()),
            "{colorants}; {process}"
        );
        let cmyk = ["Cyan", "Magenta", "Yellow", "Black"];
        assert_eq!(at(&cmyk, nchannel(), "1.7"), (f.clone(), t.clone()));
        assert_eq!(
            at(&["PANTONE 300 C", "PANTONE 485 C"], nchannel(), "2.0"),
            (t.clone(), f.clone())
        );
        let rgb = ["Red", "Green", "Blue"];
        let over_rgb = dict! {
            "Subtype" => Object::name("NChannel"),
            "Process" => dict! {
                "ColorSpace" => Object::name("DeviceRGB"),
                "Components" => names(&rgb),
            },
        };
        assert_eq!(
            at(&rgb, over_rgb, "1.7"),
            (f.clone(), f.clone()),
            "the process dictionary lists them"
        );
        // A DeviceN space, not NChannel: neither, from 1.6.
        let device_n = || dict! { "Subtype" => Object::name("DeviceN") };
        assert_eq!(at(&["Gold"], device_n(), "1.7"), (f.clone(), f.clone()));
        // No /Subtype, which a Required cell takes no default for: what the
        // names decide, else unknown.
        assert_eq!(
            at(&rgb, dict! {}, "1.7"),
            (unknown("@Subtype"), f.clone()),
            "no process colorant"
        );
        assert_eq!(
            at(&["Cyan"], dict! {}, "1.7"),
            (f.clone(), unknown("@Subtype")),
            "no spot colorant"
        );
        // Before 1.6, the function alone.
        assert_eq!(at(&["Gold"], dict! {}, "1.3"), (t, f.clone()));
        assert_eq!(at(&cmyk, device_n(), "1.3"), (f.clone(), f));
    }

    /// `fn:KeyNameIsColorant()` holds for a Type 5 halftone's other keys
    /// where they name a colorant, a primary component or a spot one, by
    /// name: any but `All` and `None` (ISO 32000-2, 10.6.5.6). At an
    /// array's element, its value's name; unknown where it's no name.
    #[test]
    fn a_halftone_s_keys_name_colorants_but_all_and_none() {
        let file = bare();
        let special = &row("HalftoneType5", b"*").special_case[0];
        let halftone = Object::from(dict! {
            "Type" => Object::name("Halftone"),
            "HalftoneType" => 5,
            "Default" => dict! {},
            "Cyan" => dict! {},
        });
        let at =
            |key: &[u8]| file.eval(&halftone, At::Key(key), &[], "1.7", |cx| holds(special, cx));
        for key in ["Cyan", "Black", "Gray", "Red", "Spot1", "PANTONE 300 C"] {
            assert_eq!(at(key.as_bytes()), Truth::True, "{special}: {key}");
        }
        assert_eq!(at(b"All"), Truth::False);
        assert_eq!(at(b"None"), Truth::False);

        let elements = vec![Object::name("Cyan"), Object::name("All"), Object::from(1)].into();
        let at = |i| {
            file.eval(&elements, At::Index(i), &[], "1.7", |cx| {
                holds("fn:Eval(fn:KeyNameIsColorant())", cx)
            })
        };
        assert_eq!(
            [at(0), at(1), at(2)],
            [Truth::True, Truth::False, unknown("fn:KeyNameIsColorant")]
        );
    }

    /// `fn:FontHasLatinChars()` says what a [`FileCx`] is told of the
    /// descriptor, the row's container ([`Latin`]): by its number where
    /// [`Cx::id`] gives it, else by where it was written; true where either
    /// telling of it twice says so. Unknown where it isn't told, as it is
    /// where nothing is given, and of a descriptor told of by its number
    /// alone where the row gives none; and the model's TrueType
    /// descriptor's `/CapHeight` required by it. What's said is what
    /// [`Latin::get`] finds again, in a copy too.
    #[test]
    fn a_font_has_latin_characters_as_its_file_is_told() {
        let file = bare();
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let descriptor = |at: usize| {
            Object::from(dict! {
                "Type" => Object::name("FontDescriptor"),
                "FontName" => Object::name("F"),
            })
            .with_span(Span::new(None, at, at + 10))
        };
        let (indirect, direct, other, unplaced) = (
            descriptor(10),
            descriptor(30),
            descriptor(50),
            Object::from(dict! {}),
        );
        let mut latin = Latin::default();
        latin.insert(Some(ObjectId::new(5, 0)), indirect.at(), true);
        latin.insert(None, direct.at(), false);
        latin.insert(Some(ObjectId::new(6, 0)), other.at(), false);
        latin.insert(Some(ObjectId::new(6, 0)), other.at(), true);
        latin.insert(Some(ObjectId::new(6, 0)), other.at(), false);
        latin.insert(None, unplaced.at(), true);
        // What's said is found again, in a copy too.
        let copy = latin.clone();
        assert_eq!(copy.get(Some(ObjectId::new(5, 0)), None), Some(true));
        assert_eq!(copy.get(None, direct.at()), Some(false));
        assert_eq!(
            copy.get(Some(ObjectId::new(6, 0)), descriptor(90).at()),
            Some(true)
        );
        assert_eq!(copy.get(None, indirect.at()), None);
        assert_eq!(copy.get(None, None), None);
        let text = "fn:Eval(fn:FontHasLatinChars())";
        let has = |file: &FileCx, container: &Object, id: Option<ObjectId>| {
            let cx = file.at(container, At::Key(b"CapHeight"));
            holds(text, &id.map_or(cx, |id| cx.id(id)))
        };
        let told = FileCx::new(&file.trailer, v("1.7"), &resolve).latin(&latin);
        assert_eq!(
            has(&told, &indirect, Some(ObjectId::new(5, 0))),
            Truth::True
        );
        assert_eq!(has(&told, &direct, None), Truth::False);
        assert_eq!(
            has(&told, &other, Some(ObjectId::new(6, 0))),
            Truth::True,
            "said twice"
        );
        let none = unknown("fn:FontHasLatinChars");
        assert_eq!(
            has(&told, &direct, Some(ObjectId::new(7, 0))),
            none,
            "by its number alone"
        );
        assert_eq!(
            has(&told, &indirect, None),
            none,
            "by its number, not its span"
        );
        assert_eq!(has(&told, &unplaced, None), none, "of no number or span");
        assert_eq!(has(&told, &descriptor(70), None), none, "not told");
        let untold = FileCx::new(&file.trailer, v("1.7"), &resolve);
        assert_eq!(has(&untold, &indirect, Some(ObjectId::new(5, 0))), none);
        assert!(format!("{told:?}").contains("latin: true"), "{told:?}");
        assert!(format!("{untold:?}").contains("latin: false"));

        let cell = &row("FontDescriptorTrueType", b"CapHeight").required;
        let required = |container: &Object, id| {
            let cx = told.at(container, At::Key(b"CapHeight")).id(id);
            super::required(cell, &cx)
        };
        assert_eq!(
            required(&indirect, ObjectId::new(5, 0)),
            Truth::True,
            "{cell}"
        );
        assert_eq!(required(&other, ObjectId::new(8, 0)), none);
    }

    #[test]
    fn bits_are_the_rows_own_values() {
        let file = bare();
        // A button field is a push button, a checkbox or a radio button by
        // its /Ff's bits 16 and 17 (ISO 32000-2, 12.7.5.2).
        let ff = |table: &str| &row(table, b"Ff").special_case[0];
        let field = |ff: i64| Object::from(dict! { "FT" => Object::name("Btn"), "Ff" => ff });
        let at = |table: &str, flags: i64| {
            file.eval(&field(flags), At::Key(b"Ff"), &[], "1.7", |cx| {
                holds(ff(table), cx)
            })
        };
        for (flags, push, checkbox, radio) in [
            (0, false, true, false),
            (1 << 16, true, false, false),
            ((1 << 15) | (1 << 14), false, false, true),
        ] {
            let expected =
                [push, checkbox, radio].map(|b| if b { Truth::True } else { Truth::False });
            let got = ["FieldBtnPush", "FieldBtnCheckbox", "FieldBtnRadio"].map(|t| at(t, flags));
            assert_eq!(got, expected, "/Ff {flags}");
        }

        // An encryption dictionary's /P is negative: its bits 13 to 32 set.
        let p = &row("EncryptionStandard", b"P").special_case[0];
        let allowed = |value: i64| {
            let encrypt = Object::from(dict! { "P" => value });
            file.eval(&encrypt, At::Key(b"P"), &[], "1.7", |cx| holds(p, cx))
        };
        assert_eq!(allowed(-3904), Truth::True, "{p}");
        assert_eq!(allowed(-3901), Truth::False, "bits 1 and 2 set");
        assert_eq!(allowed(3904), Truth::False, "bits 13 to 32 clear");
        assert_eq!(allowed(1 << 40), Truth::False, "past 32 bits");

        let x = Object::from(dict! { "F" => 4 });
        let is = |text: &str| file.eval(&x, At::Key(b"F"), &[], "1.7", |cx| holds(text, cx));
        assert_eq!(is("fn:Eval(fn:BitSet(3))"), Truth::True);
        assert_eq!(is("fn:Eval(fn:BitsSet(2,3))"), Truth::False);
        assert_eq!(is("fn:Eval(fn:BitSet(33))"), unknown("fn:BitSet"));
    }

    /// A `FileCx`'s and a `Cx`'s `Debug` are bounded: a trailer's string, a
    /// name tree's key and a field's name once they're read and kept, and a
    /// row's container's string or a parent's, each of 2,000 bytes, are
    /// never whole in them. The trailer is its count of entries, the tree
    /// and the fields their counts, the model its digest, and the container
    /// and the parent their kinds and where they were written.
    #[test]
    fn a_debug_of_a_files_values_is_bounded() {
        let long = |tag: &str| format!("{tag}{}STRING_END", "s".repeat(1990));
        let text = |tag: &str| Object::text(&long(tag));
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "Names" => dict! { "Dests" => Object::reference(2) },
            "AcroForm" => dict! { "Fields" => vec![Object::reference(3)] },
        };
        let trailer = dict! {
            "Root" => Object::reference(1),
            "ID" => vec![Object::bytes(long("I").into_bytes()), Object::bytes(long("I").into_bytes())],
            "Info" => dict! { "Title" => text("T") },
        };
        let file = File::new(
            trailer,
            [
                (1, catalog.into()),
                (2, leaf(&[long("K").as_str()])),
                (
                    3,
                    dict! { "T" => text("F"), "FT" => Object::name("Tx") }.into(),
                ),
            ],
        );
        let resolve = resolve_fn(|id: ObjectId| file.objects.get(&id));
        let model = Grammar::embedded();
        let read = FileCx::new(&file.trailer, v("2.0"), &resolve).grammar(model);
        let container = Object::from(dict! { "X" => text("C") }).with_span(Span::new(None, 40, 80));
        let parent = Object::from(dict! { "Title" => text("P") });
        let parents = [&parent];
        let cx = read
            .at(&container, At::Key(b"X"))
            .parents(&parents)
            .id(ObjectId::new(7, 0));
        let asked = [
            "fn:InNameTree(trailer::Catalog::Names::Dests)",
            "fn:IsFullyQualifiedFieldName(@X)",
        ];
        for text in asked {
            assert_eq!(holds(text, &cx), Truth::False, "{text}");
        }
        let unread = FileCx::new(&file.trailer, v("2.0"), &resolve);
        let each = [
            format!("{read:?}"),
            format!("{read:#?}"),
            format!("{cx:?}"),
            format!("{cx:#?}"),
            format!("{unread:?}"),
        ];
        for shown in &each {
            assert!(shown.len() < 2048, "{} bytes: {shown}", shown.len());
            assert!(!shown.contains("STRING_END"), "{shown}");
        }
        let shown = each.join(" ");
        let said = [
            "trailer: 3 entries".to_string(),
            "trees: [Tree { keys: 1, whole: true }]".to_string(),
            "fields: Some(Names { names: 1, whole: true })".to_string(),
            "structure: None".to_string(),
            format!("grammar: Some({})", model.digest()),
            "container: Dict { at: Some(Span { stream: None, start: 40, end: 80 }) }".to_string(),
            "parents: [Dict { at: None }]".to_string(),
            "defaults: None".to_string(),
        ];
        for said in said {
            assert!(shown.contains(&said), "{said} isn't in {shown}");
        }
        let unread = format!("{unread:?}");
        assert!(
            unread.contains("trees: [], structure: None, fields: None"),
            "{unread}"
        );
    }
}
