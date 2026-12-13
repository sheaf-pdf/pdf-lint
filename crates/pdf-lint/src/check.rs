// Parts of this file are adapted from TestGrammar, the Arlington PDF
// Model's checker (pdf-association/arlington-pdf-model, `TestGrammar/src`,
// Copyright 2020-2022 PDF Association, Inc.), under the Apache License,
// Version 2.0: `Walk::score` (from `CParsePDF::recommended_link_for_object`),
// `Walk::array_rows` (from `CParsePDF::parse_object`'s order), the tests'
// `test_grammar_is_date` (from `is_valid_pdf_date_string`) and `Class::of`
// (from `is_second_class_pdf_name` and `is_third_class_pdf_name`). Each
// one's doc says how it differs from TestGrammar. The notices of upstream's
// NOTICE.txt (pdf-arlington's `model/NOTICE.txt`) that pertain to them:
//
//     Copyright 2020 PDF Association, Inc. https://www.pdfa.org
//
//     This material is based upon work supported by the Defense Advanced
//     Research Projects Agency (DARPA) under Contract No. HR001119C0079.
//     Any opinions, findings and conclusions or recommendations expressed
//     in this material are those of the author(s) and do not necessarily
//     reflect the views of the Defense Advanced Research Projects Agency
//     (DARPA). Approved for public release.

//! The walk: from the trailer as the file writes it, every object it
//! reaches, each checked against the table it's reached as. Links are
//! followed as TestGrammar follows them (upstream's
//! `TestGrammar/src/ParseObjects.cpp`, Apache-2.0): an object reached as
//! an annotation is held to the annotation table its keys fit best, and an
//! object is checked once, as the first table it's reached as (reached
//! again as another, it's counted: [`Report::two_contexts`]). But a
//! `_Universal` table, which fits anything (the model's link where it says
//! only "a dictionary", as for a structure element's `/OBJR /Obj`), comes
//! last: an object reached as one is checked as it only when the walk
//! reaches it as no other table. TestGrammar checks an object as the first
//! table it reaches it as, whichever, so a widget its structure tree
//! reaches before its page is checked against no annotation's table.
//!
//! Unlike TestGrammar (unless [`Options::one_table`]), a field and its
//! widget merged in one dictionary (ISO 32000-2 12.5.6.19), which the
//! model splits between two tables, is checked as both at once, and so is
//! what both link a key of theirs to, as the triggers of its `/AA`: each
//! key against the row of each table that lists it, unlisted only if
//! neither does ([`Report::two_tables`]). And a key of an object reached
//! again as another table, which it isn't checked as, is unlisted only if
//! that table doesn't list it either.
//!
//! Then every object stream of the file (ISO 32000-2, 7.5.7), from its
//! number, as `ObjectStream`, and what it links to: nothing in the model
//! links to one but another's `/Extends`, so the walk from the trailer
//! reaches none. Each is visited after that walk, so what it reaches is
//! the table it was, and all of them are reached before any is visited, so
//! each is visited from its own number, an `/Extends` meeting the one it
//! names reached already.
//!
//! Then the file's linearization dictionary (ISO 32000-2, F.3.3), from its
//! number, as `LinearizationParameterDict`: the object whose record starts
//! first in the file's bytes, where it's a dictionary with `/Linearized`,
//! which nothing may refer to. Its values are held to Table F.1 as the
//! model has it, whether or not the linearization holds. Another dictionary
//! with `/Linearized`, later in the file or in an object stream, is no
//! file's linearization dictionary, and isn't visited, nor told unreached.
//!
//! Then each earlier revision's trailer (ISO 32000-2, 7.5.6), the newest
//! first, as the newest is: a table's from `trailer 1`, the first's, a
//! cross-reference stream's from its number. Each goes on to nothing
//! indirect and marks nothing it refers to, as what a revision refers to is
//! the file's where no later revision wrote it again, which the walk from
//! the trailer checks. A reference in it to an object a later revision
//! wrote over or freed is read as that revision had it, from the file as
//! the revision was written, its bytes up to where it ends, and is checked
//! as its row asks; where the revision's end isn't known, or the object
//! doesn't read there, what needs the object is counted as not made. To its
//! predicates the file's length (`fn:FileSize`) is where its revision ends,
//! where that's known, as the file was that long once the revision was
//! written.
//!
//! Then, of each object stream held, what it holds that it mustn't
//! ([`Rule::Packed`]): what ISO 32000-2 7.5.7 keeps out of one, and in a
//! file that encrypts its strings, its objects' strings left in the clear,
//! its data not encrypted. After the walk, which tells which objects are
//! pages.
//!
//! Then the content of each page, form, pattern and Type 3 glyph the walk
//! reached, its streams' data decoded as the file's reading gives it: each
//! unit of it read once, within [`Options::content_budget`], as PDFium
//! reads content, and held to ISO 32000-2 where it's held: its `q`s and
//! `Q`s balanced ([`Rule::Balance`]), its marked content ended
//! ([`Rule::Marked`]), each operator where it may be used
//! ([`Rule::Operator`]) and with the operands it takes
//! ([`Rule::Operands`]), each resource name it uses in its resources
//! ([`Rule::Resource`]), and read as ISO reads it, to its end
//! ([`Rule::Content`]). One that isn't read is counted as not checked: its
//! data not given, or past the budget or what's read of one unit, or not
//! decoded cleanly, but for a Flate checksum alone, which is read past and
//! found as the reader's ([`Rule::Reader`]); or, where it may hold an
//! inline image, the color spaces it may use, or its resources, not read
//! for the reader's own reason, so that where an image's data ends can't be
//! told. Then what the resources of the content read hold that none of it
//! uses ([`Rule::Unused`]), when asked for ([`Options::unused`]), else
//! counted only ([`Report::unused`]).
//!
//! The common structures are read through pdf-semantics: before the walk,
//! the page tree (ISO 32000-2, 7.7.3), by ISO's rules and by PDFium's, from
//! the catalog the trailer as written leads to, the pages ISO's reads given
//! to the predicates (`fn:NumberOfPages`, `fn:PageProperty`); after the
//! content, what ISO's walk told of the tree that the walk can't say a
//! [`Rule::PageTree`] finding, then each name and number tree the walk
//! reached in the newest revision (7.9.6, 7.9.7), from its root, what that
//! tells of it that the walk doesn't say a [`Rule::Tree`] finding; each
//! kind once in each object it's in, at its first place there, with how
//! many times, and a tree not read whole for what isn't the file's fault,
//! or with what a check reads that a password or a cap keeps unread,
//! counted as not checked. Between the two, where PDFium's pages part from
//! ISO's, a viewer's reading, not ISO 32000-2's, is a [`Rule::Viewer`]
//! finding, each kind once in a file; where an object of the page tree
//! doesn't read, or a password or a cap stops PDFium's walk alone, the two
//! aren't set side by side, which is counted as not checked. Last, the
//! catalog's XMP packet, as it's read for the extensions the file declares
//! (14.3.2): its metadata stream's data, decrypted and decoded through its
//! filters. What that read tells of it, and XML that stops it, a
//! [`Rule::Xmp`] finding in its metadata stream, at the bytes in its data,
//! each kind once; a packet longer, deeper or binding more namespaces at
//! once than is read counted as not checked, as is one whose stream isn't
//! known, and one not read for what isn't the file's fault, its stream's
//! data not given whole or the way to it not read.
//!
//! Then each color space and font the walk reached in the newest revision,
//! as one of the model's color space or font tables, is read again, in the
//! order it reached them: each space through pdf-color, as ISO 32000-2 has
//! it (8.6), and each font through pdf-fonts, for its text, no program read
//! (9.5 to 9.10), its streams decoded within [`Options::font_budget`]. What
//! a space's read tells that the walk can't say, where it found nothing by
//! the model's rules in that object at that key, is a [`Rule::ColorSpace`]
//! finding, and what a font's tells a [`Rule::Font`] finding, each kind
//! once in each object it's in, at its first place there, with how many
//! times; a space or a font not read whole for a password or a cap, or a
//! font past the budget, is counted as not checked. The fonts a
//! descriptor's `/CapHeight` is asked of are read before the walk, within
//! the same budget, each once: a TrueType font, or a Type 0 font's first
//! descendant, whose descriptor lacks it, which ISO 32000-2 requires of a
//! font with Latin characters (9.8.1, Table 120). It has them where a code
//! it draws has a letter of the Latin script in its text; the predicates
//! read that (`fn:FontHasLatinChars`), and where the fonts don't say, a
//! `/ToUnicode` not read among it, it's counted as not checked, as before.
//! The model's colorant functions read a DeviceN space's names and a
//! halftone's keys as pdf-color reads a colorant's name.
//!
//! Then whether a file that says it's linearized holds (ISO 32000-2, Annex
//! F), as pdf-linearize's check judges it from the file's bytes: its
//! sections, its hint tables, its first page and what each page reaches,
//! held to what they say of each other. What a reader relying on the file
//! gets wrong is a [`Rule::Linearization`] finding, and so is a departure
//! from Annex F that readers get past when asked for
//! ([`Options::departures`]), else it's counted only
//! ([`Report::departures`]): each kind once, in the linearization
//! dictionary's object, at its first place, with how many times. What it
//! says of the dictionary's values gives way to what the walk found there
//! by the model's rules. A file linearized as first written, its `/L` its
//! first revision's length, and updated after, has that found, in the
//! newest trailer ([`Rule::Updated`]), as an update voids a linearization
//! (F.1), and its linearization as first written judged as a linearized
//! file's is, of the file's bytes up to `/L` read as a file of their own.
//! Whether the linearization holds is [`Report::linearized`].
//!
//! A file is checked under the extensions it declares, as the model
//! names them, from its trailer's `/Root` and its catalog's XMP packet: what's
//! under another is as if it weren't in the model, as in TestGrammar
//! without that extension in its `--extensions` ([`Report::extensions`]).
//!
//! Only the objects held ([`Hold`]: what the caller wrote) give findings
//! and counts; the rest are walked so the held ones get their tables.
//!
//! The rules here: a value's type ([`Rule::Type`]); a required key or
//! element ([`Rule::Missing`]), found through `/Parent` for an inheritable
//! key (and a field's `/DA` in the form, its document-wide default); a key
//! from a later version than the file's ([`Rule::TooNew`]); a key, type or
//! value deprecated by the file's version, when asked for
//! ([`Rule::Deprecated`], [`Options::deprecations`], else counted only:
//! [`Report::deprecated`]); a value its row doesn't list ([`Rule::Value`]);
//! a value direct where it must be an indirect reference, or the reverse
//! ([`Rule::Indirect`], [`Rule::Direct`]); a SpecialCase that comes to
//! false ([`Rule::Special`]); a reference to no object
//! ([`Rule::Unresolved`]); a malformed name or number tree
//! ([`Rule::Tree`]); a page tree that breaks 7.7.3 where the model can't
//! say so ([`Rule::PageTree`]), and where a viewer's pages part from it
//! ([`Rule::Viewer`]); XMP metadata that breaks 14.3.2 ([`Rule::Xmp`]); a
//! color space that breaks 8.6 where the model can't say so
//! ([`Rule::ColorSpace`]), and a font that breaks 9.6 to 9.10
//! ([`Rule::Font`]); a held object the walk never reached
//! ([`Rule::Unreached`]); in an object built whole (or as
//! [`Options::unlisted`] says), a key the model doesn't list that isn't
//! exempt ([`Rule::Unlisted`]); a key written twice ([`Rule::Duplicate`]);
//! what the reader had to choose how to read ([`Rule::Reader`]); what an
//! object stream holds that it mustn't ([`Rule::Packed`]); and in content,
//! `q`s left open or a `Q` with nothing saved ([`Rule::Balance`]), marked
//! content left open or an `EMC` ending none ([`Rule::Marked`]), an
//! operator where the graphics object content is in doesn't allow it, a
//! word that's no operator outside `BX` and `EX`, or content ending inside
//! an object ([`Rule::Operator`]), operands not as many or not of the types
//! their operator takes ([`Rule::Operands`]), a resource name its resources
//! lack ([`Rule::Resource`]), and where ISO 32000-2 reads it otherwise than
//! PDFium, or what stops reading it ([`Rule::Content`]), each kind once in
//! each stream of a unit of content; a resource none of the content read
//! uses, when asked for ([`Rule::Unused`]). A check whose predicate can't
//! be told, or uses a function the evaluator doesn't support, or reads a
//! string's bytes the reader didn't give, is counted as not made
//! ([`Report::unchecked`]), and every key the model doesn't list is counted
//! with what kind of name it is ([`Report::unlisted`]); in an object merged
//! over a source's, by default never failed, as TestGrammar reports it as
//! information: it may be the source's.
//!
//! Each finding says where its bytes were written ([`Finding::at`]), when
//! the reader knows: a key and its value, an array's element, a dictionary
//! that lacks a key, an object nothing reaches.
//!
//! What a finding shows of the file's text is bounded: a name, a key, a
//! string or a tree's entry in its value or path by its first 80 bytes, cut
//! at a whole character and marked `…`. Its line in the text report
//! ([`Finding`]'s `Display`) writes each control or format character, line
//! or paragraph separator the file gives it escaped ([`escaped`]), so the
//! file never writes to the terminal that shows it.
//!
//! [`Report::beyond`] says which findings a writer answers for, given the
//! reports of the files it merged objects from, and
//! [`Allowances`](crate::Allowances) which of those are known and held.
//!
//! Every input is walked in bounded work: from a queue, never recursion on
//! the file (the way to an object, as long as the file makes it, is
//! dropped a step at a time too); each indirect object once; direct
//! objects nested at most [`NESTING`] deep in one; `/Parent` chains at most
//! the page tree's depth.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::{self, Write as _};
use std::num::ParseIntError;
use std::rc::Rc;

use pdf_objects::access;
use pdf_objects::limits::{Bounds, Budget, HOPS, LOOP_HOPS};
use pdf_objects::{Resolve, Rules, Unreadable};
use pdf_semantics::PAGE_DEPTH;
use pdf_semantics::date::Date;
use pdf_structure::pdf_filters;
use pdf_structure::write::KeptOut;

use crate::bytes::{self, ByteSource, WithReading};
use crate::bytes::{Fault, FaultKind};
use crate::grammar::{ArlType, At, Grammar, Row, Table, WrapFn, Wrapped, version};
use crate::object::{Dict, Entry, Object, ObjectId, Span, Str, Value};
use crate::predicate::{self, Cx, FileCx, Gate, Reference, Since, TOLERANCE, Truth};
use crate::source::{Origin, Revision, RevisionEnd, Source, Trailer};
use crate::version::Version;

mod code;
mod color;
mod content;
mod fonts;
mod kept;
mod linearization;
mod model;
mod open;
pub(crate) mod own;
mod reading;
mod rows;
mod shown;
mod structure;
mod told;

pub use code::Code;
#[cfg(any(test, fuzzing))]
pub(crate) use code::held as codes_held;
pub use model::{Digest, Model};
pub use open::{OpenError, Password, Snippets, check, file_version};
use own::{ObjectRef, Own};
use reading::{Readings, Reads};
use rows::Rows;
pub use shown::escaped;
#[cfg(any(test, fuzzing))]
pub(crate) use shown::escapes;
use shown::{Escaping, cut_to_shown, push_word, word};
pub(crate) use structure::{Packet, read_packet};

/// How deeply direct objects may nest in an indirect one before the walk
/// stops going in. A real file nests a few.
pub const NESTING: usize = 64;

/// How many of the objects on the walk's way to one `parent::` may reach
/// back through: the model's deepest is `parent::parent::parent::`.
const PARENTS: usize = 8;

/// How many steps a finding's path shows: its last ones.
const PATH: usize = 24;

/// How many characters of a finding's value its display shows.
const SHOWN: usize = 80;

/// How many bytes of a name or string a finding's value shows.
const TOKEN: usize = 80;

/// How many bytes of content streams a check of a file decodes in all,
/// unless [`Options::content_budget`] says another: 2 GiB. Past it, no more
/// content is read.
pub const CONTENT_BUDGET: usize = 2 << 30;

/// How many bytes of fonts' streams a check of a file decodes in all, their
/// `/ToUnicode`s, embedded CMaps and Type 3 glyphs, unless
/// [`Options::font_budget`] says another: 256 MiB, the memory of one budget
/// (pdf-objects' `Budget`, of [`Bounds::DEFAULT`] otherwise) the file's fonts
/// are read within, carried from one font to the next. A font whose streams
/// decode past what's left of it, or whose reading runs out of the budget's
/// work, isn't read whole: what it told before the budget ran out is found,
/// and it's counted as not checked.
pub const FONT_BUDGET: usize = 256 << 20;

/// How many bytes one stream of a file may decode to, unless
/// [`Options::stream_bytes`] says another: 256 MiB, the reader's own
/// default.
pub const STREAM_BYTES: usize = Bounds::DEFAULT.stream_bytes;

/// How many bytes of the streams it decodes to read a file the file's
/// reading keeps in all, unless [`Options::memory`] says another: 2 GiB,
/// the reader's own default.
pub const MEMORY: usize = Bounds::DEFAULT.memory;

/// What the predicates read the file's trees within, a budget of these each
/// walk they keep the result of (a name tree's, the form's fields' or the
/// structure tree's): 1,000,000 nodes of work, and 16 MiB of memory, of the
/// fields' fully qualified names or of what reading the structure tree's
/// arrays again under other pages holds, numbers of ours, which ISO 32000-2
/// doesn't set. Past them, what wasn't read is unknown, never false.
const PREDICATE_BOUNDS: Bounds = Bounds::DEFAULT.with_work(1_000_000).with_memory(16 << 20);

/// How a writer made an object it wrote.
///
/// Exhaustive on purpose: an object a writer wrote is built whole or
/// written over a source's, as a hold file says (`built`, `merged`), so a
/// match on both is checked by the compiler; another would be a breaking
/// release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Made {
    /// Built whole: every key in it is the writer's.
    Built,
    /// Emitted over a source's dictionary, whose keys it may keep.
    Merged,
}

/// The objects held to the grammar: what a writer wrote. The trailer as
/// written is always held, as [`Made::Merged`]. An earlier revision's
/// trailer is held as merged too, however the objects are made: each one
/// with every object ([`Hold::All`]); with some ([`Hold::Only`]), a
/// cross-reference stream's where its number is among them, as a hold names
/// objects by number, and a table's never, as it has no number.
///
/// Exhaustive on purpose: a hold is every object or the ones it names, so
/// a match on both is checked by the compiler; another would be a breaking
/// release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// Every object in the file.
    All(Made),
    /// These.
    Only(BTreeMap<ObjectRef, Made>),
}

impl Hold {
    /// The objects a hold file names: a line each, its object's number,
    /// generation and how it was made (`12 0 built`, `3 0 merged`), and
    /// `#` lines and blank ones besides.
    ///
    /// # Errors
    ///
    /// A [`HoldError`] names the line that doesn't read, or that names an
    /// object a second time.
    pub fn parse(text: &str) -> Result<Hold, HoldError> {
        let mut objects = BTreeMap::new();
        for (i, line) in text.lines().enumerate() {
            let line_number = i + 1;
            let words: Vec<&str> = line.split_whitespace().collect();
            let (n, g, made) = match words[..] {
                [] => continue,
                [first, ..] if first.starts_with('#') => continue,
                [n, g, made] => (n, g, made),
                _ => return Err(HoldError::Words { line: line_number }),
            };
            let n: u32 = n.parse().map_err(|error| HoldError::Number {
                line: line_number,
                number: n.to_string(),
                error,
            })?;
            let g: u16 = g.parse().map_err(|error| HoldError::Generation {
                line: line_number,
                generation: g.to_string(),
                error,
            })?;
            let made = match made {
                "built" => Made::Built,
                "merged" => Made::Merged,
                other => {
                    return Err(HoldError::Made {
                        line: line_number,
                        made: other.to_string(),
                    });
                }
            };
            if objects.insert(ObjectRef::new(n, g), made).is_some() {
                return Err(HoldError::Again {
                    line: line_number,
                    id: ObjectRef::new(n, g),
                });
            }
        }
        Ok(Hold::Only(objects))
    }
}

/// Why a hold file's text doesn't read ([`Hold::parse`]): the rule a line
/// breaks, after the line. The std error under one is its source, which
/// its words don't repeat: a walk of `source()`, as anyhow's `{:#}` makes,
/// writes both.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HoldError {
    /// A line of other than three words, neither blank nor a `#` line.
    #[error("line {line}: not a number, a generation and built or merged")]
    Words {
        /// Its line.
        line: usize,
    },
    /// An object number that isn't one: not digits, or over 32 bits.
    #[error("line {line}: {number:?} isn't an object number")]
    Number {
        /// Its line.
        line: usize,
        /// The number, as written.
        number: String,
        /// Why, as std says.
        #[source]
        error: ParseIntError,
    },
    /// A generation that isn't one: not digits, or over 16 bits.
    #[error("line {line}: {generation:?} isn't a generation")]
    Generation {
        /// Its line.
        line: usize,
        /// The generation, as written.
        generation: String,
        /// Why, as std says.
        #[source]
        error: ParseIntError,
    },
    /// A third word that's neither `built` nor `merged`.
    #[error("line {line}: {made:?} isn't built or merged")]
    Made {
        /// Its line.
        line: usize,
        /// The word.
        made: String,
    },
    /// An object a line before holds.
    #[error("line {line}: {n} {g} is held a second time", n = .id.number, g = .id.generation)]
    Again {
        /// Its line.
        line: usize,
        /// The object.
        id: ObjectRef,
    },
}

/// What a check is told besides the file and what it holds. Outside the
/// crate, one starts from [`Options::default`] and its fields are set on
/// it, so that an option to come isn't a breaking change.
///
/// Its `Debug` gives its model by its digest and no byte of a password.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Options {
    /// The model to check against: the embedded one ([`Model::embedded`])
    /// unless another is given, one read from a folder ([`Model::load`]).
    pub model: &'static Model,
    /// The passwords to open an encrypted file with, user or owner, each
    /// tried in turn, and each in its SASLprep form (RFC 4013) and as
    /// UTF-8, then in PDFDocEncoding, WinAnsiEncoding and MacRomanEncoding;
    /// none for the empty password alone, which is always tried. A file
    /// none of them opens isn't checked ([`OpenError::Locked`]).
    pub passwords: Vec<Password>,
    /// Check the newest incremental update alone: hold only the objects
    /// it wrote, those it rewrote as merged and new ones as built, whatever
    /// the hold given says, and check the revision before it too, every
    /// object held as merged, at the same version and options but
    /// [`Options::exempt`]'s keys, which only the update's objects take.
    /// The update's report is the one given, with the earlier revision's in
    /// it ([`Report::before`]), for [`Report::since`]. A file with no
    /// update isn't checked ([`OpenError::NoUpdate`]).
    pub last_update: bool,
    /// Check at this version, not the file's (its header's, or its
    /// catalog's `/Version` when later: [`file_version`]). A file a writer
    /// emitted objects over, checked at the version of the file it wrote
    /// them in, has the faults its objects have there
    /// ([`Report::beyond`]), as a key that came in at a version between
    /// the two, or one a key then requires.
    pub version: Option<own::Version>,
    /// Keys never found unlisted in a built object: a writer's own private
    /// keys.
    pub exempt: Vec<Exempt>,
    /// Record the path of every held value the walk reaches
    /// ([`Report::paths`]), as [`Report::by_path`] needs of a baseline.
    pub paths: bool,
    /// Check each object as one table, as TestGrammar does: a field and
    /// its widget merged in one dictionary as whichever of the two fits
    /// it best, and a key of an object reached as two tables unlisted
    /// when the first doesn't list it.
    pub one_table: bool,
    /// Which held objects a key the model doesn't list is a finding in
    /// ([`Rule::Unlisted`]); in any, it's counted ([`Report::unlisted`]).
    pub unlisted: UnlistedIn,
    /// Find what the version checked at deprecates, a key, a type or a
    /// value ([`Rule::Deprecated`]); else it's counted only
    /// ([`Report::deprecated`]).
    pub deprecations: bool,
    /// Find each resource nothing in the content read uses
    /// ([`Rule::Unused`]); else it's counted only ([`Report::unused`]).
    pub unused: bool,
    /// Find a linearized file's departures from ISO 32000-2's Annex F that
    /// readers get past ([`Rule::Linearization`]), as its errors are; else
    /// they're counted only ([`Report::departures`]).
    pub departures: bool,
    /// Extensions to check the file under, as the model names them
    /// (`ETSI_PAdES`, one of [`Model::extensions`]), besides those it
    /// declares, in its catalog's `/Extensions` and its XMP packet.
    pub extensions: BTreeSet<String>,
    /// How many bytes of content streams to decode in all, for the
    /// content the walk reaches: none for [`CONTENT_BUDGET`].
    pub content_budget: Option<usize>,
    /// How many bytes of fonts' streams to decode in all, for the fonts the
    /// walk reaches and those read before it to tell which have Latin
    /// characters: none for [`FONT_BUDGET`]. A font whose streams decode
    /// past what's left of it isn't read whole: what it told before the
    /// budget ran out is found ([`Rule::Font`]), and it's counted as not
    /// checked.
    pub font_budget: Option<usize>,
    /// How many bytes one stream of the file may decode to: none for
    /// [`STREAM_BYTES`]. One that decodes to more is cut off there. Of an
    /// object stream or a cross-reference stream, which the reader decodes
    /// to read the file, that's the reader's finding ([`Rule::Reader`]),
    /// and the objects past the cut aren't read; of content, a font's
    /// stream or the XMP packet, which a check decodes, it's counted as
    /// not checked.
    pub stream_bytes: Option<usize>,
    /// How many bytes of the streams the reader decodes to read the file,
    /// its object streams and cross-reference streams, the file's reading
    /// keeps in all: none for [`MEMORY`]. One that decodes past them is cut
    /// off, as one past [`Options::stream_bytes`] is. An earlier revision
    /// read for its trailer's check is read under a 64th of it. What a
    /// check decodes isn't kept, and has budgets of its own
    /// ([`Options::content_budget`], [`Options::font_budget`]).
    pub memory: Option<usize>,
}

/// A check against the embedded model ([`Model::embedded`]), of the whole
/// file at its own version, with no password but the empty one, nothing
/// exempt, no paths recorded, each object as each table it's reached as, a
/// key the model doesn't list found in built objects alone, and
/// deprecations, unused resources and a linearization's departures counted
/// only, under the extensions the file declares, within the budgets' and
/// the reading's bounds' defaults.
impl Default for Options {
    fn default() -> Options {
        Options {
            model: Model::embedded(),
            passwords: Vec::new(),
            last_update: false,
            version: None,
            exempt: Vec::new(),
            paths: false,
            one_table: false,
            unlisted: UnlistedIn::default(),
            deprecations: false,
            unused: false,
            departures: false,
            extensions: BTreeSet::new(),
            content_budget: None,
            font_budget: None,
            stream_bytes: None,
            memory: None,
        }
    }
}

/// Which held objects a key the model doesn't list is a finding in.
///
/// Exhaustive on purpose: built objects, every held one, or none, as the
/// command line's `--unlisted` names them, so a match on the three is
/// checked by the compiler; another would be a breaking release.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnlistedIn {
    /// Built objects only: a merged object's may be its source's.
    #[default]
    Built,
    /// Every held object, built or merged: with a baseline, or an update
    /// set against the revision before it, a merged object's that the
    /// source had is carried, and the rest are the writer's.
    All,
    /// None.
    Never,
}

impl UnlistedIn {
    /// As the command line names it: `built`, `all` or `never`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            UnlistedIn::Built => "built",
            UnlistedIn::All => "all",
            UnlistedIn::Never => "never",
        }
    }

    /// The one `name` names.
    #[must_use]
    pub fn named(name: &str) -> Option<UnlistedIn> {
        [UnlistedIn::Built, UnlistedIn::All, UnlistedIn::Never]
            .into_iter()
            .find(|u| u.name() == name)
    }
}

/// A key a writer writes on purpose that the model doesn't list.
///
/// Exhaustive on purpose: a name and whether it's a prefix, which a caller
/// may gather by hand as well as [`Exempt::parse`] reads them, so it's
/// built by its fields; a field more would be a breaking release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exempt {
    /// The key: a name's bytes, without its `/`, its `#xx` escapes
    /// decoded.
    pub name: Vec<u8>,
    /// Whether any key it begins is exempt too.
    pub prefix: bool,
}

impl Exempt {
    /// The keys an exempt file names: a line each, a name as a PDF file
    /// writes one, its `#xx` escapes decoded (`/MyKey`), or with a `*`
    /// after it for every key it begins (`/My*`; a name that ends in a
    /// star is written `/My#2A`); and `#` lines and blank ones besides.
    ///
    /// # Errors
    ///
    /// An [`ExemptError`] names the line that doesn't read, or that names a
    /// key a second time.
    pub fn parse(text: &str) -> Result<Vec<Exempt>, ExemptError> {
        use pdf_tokenizer::decode::How;
        use pdf_tokenizer::{Kind, Tokenizer};
        let mut keys = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line_number = i + 1;
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (written, prefix) = match line.strip_suffix('*') {
                Some(written) => (written, true),
                None => (line, false),
            };
            let tokens: Vec<_> = Tokenizer::new(written.as_bytes()).collect();
            let token = match tokens[..] {
                [token] if matches!(token.kind, Kind::Name) => token,
                _ => {
                    return Err(ExemptError::Name {
                        line: line_number,
                        written: line.to_string(),
                    });
                }
            };
            for piece in token.pieces().into_iter().flatten() {
                match piece.how {
                    How::StrayHash => {
                        return Err(ExemptError::Hash {
                            line: line_number,
                            written: line.to_string(),
                        });
                    }
                    How::NulEscape => {
                        return Err(ExemptError::Nul {
                            line: line_number,
                            written: line.to_string(),
                        });
                    }
                    _ => {}
                }
            }
            let name: Vec<u8> = token.pieces().into_iter().flat_map(|p| p.bytes()).collect();
            if name.is_empty() {
                return Err(ExemptError::Empty { line: line_number });
            }
            let key = Exempt { name, prefix };
            if keys.contains(&key) {
                return Err(ExemptError::Again {
                    line: line_number,
                    written: line.to_string(),
                });
            }
            keys.push(key);
        }
        Ok(keys)
    }
}

/// Why an exempt file's text doesn't read ([`Exempt::parse`]): the rule a
/// line breaks, after the line.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExemptError {
    /// A line that isn't a name, or a name and a `*`.
    #[error("line {line}: {written:?} isn't a name, as /MyKey, or /My*")]
    Name {
        /// Its line.
        line: usize,
        /// The line as written, its white space at either end off.
        written: String,
    },
    /// A name with a `#` without two hex digits after it.
    #[error("line {line}: {written:?} has a # without two hex digits after it")]
    Hash {
        /// Its line.
        line: usize,
        /// The line as written, its white space at either end off.
        written: String,
    },
    /// A name with `#00`, NUL, which a name may not hold (ISO 32000-2,
    /// 7.3.5).
    #[error("line {line}: {written:?} has #00, which a name may not hold")]
    Nul {
        /// Its line.
        line: usize,
        /// The line as written, its white space at either end off.
        written: String,
    },
    /// A name of no bytes: `/`, or `/*`.
    #[error("line {line}: an empty name")]
    Empty {
        /// Its line.
        line: usize,
    },
    /// A key, or a prefix, a line before exempts.
    #[error("line {line}: {written:?} is exempt a second time")]
    Again {
        /// Its line.
        line: usize,
        /// The line as written, its white space at either end off.
        written: String,
    },
}

/// What a finding breaks.
///
/// Not exhaustive: a rule can come in a minor release, so a match on them
/// takes a wildcard. [`Rule::ALL`] lists every one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Rule {
    /// A value of none of the types its row allows at the file's version.
    Type,
    /// A required key or element that's absent, and for an inheritable
    /// key, on no `/Parent` either.
    Missing,
    /// A key or element whose SinceVersion is later than the file's
    /// version.
    TooNew,
    /// A key or element whose DeprecatedIn is the file's version or
    /// earlier; or a type or value its row allows at the file's version
    /// only as deprecated (`fn:Deprecated`). Found with
    /// [`Options::deprecations`], else counted only.
    Deprecated,
    /// A value none of its row's PossibleValues for its type is, of those
    /// the file's version lets in.
    Value,
    /// A direct value where its row's IndirectReference asks for an
    /// indirect reference.
    Indirect,
    /// An indirect reference where its row's IndirectReference asks for a
    /// direct value.
    Direct,
    /// A value its row's SpecialCase comes to false for.
    Special,
    /// A held object the walk never reached, and not under a key the
    /// model doesn't list, nor a linearized file's hint stream, which its
    /// linearization dictionary names by where it's written (ISO 32000-2,
    /// F.3.6), or what it refers to. An object that is only a reference, on
    /// a chain of them the walk followed, is reached with the value the
    /// chain comes to; what a chain past those the walk follows goes on to
    /// isn't known to be unreached.
    Unreached,
    /// A reference to an object the file hasn't, or that doesn't read, or a
    /// loop of references, at the one met again; or a trailer the file's
    /// newest cross-reference section doesn't give. A chain of more
    /// references than the walk follows, 32, isn't one: what it comes to
    /// isn't known, and its checks are counted as not made.
    Unresolved,
    /// A name or number tree's node that breaks ISO 32000-2 7.9.6 or 7.9.7.
    /// As the walk reads the tree: a root with neither `/Kids` nor its
    /// entries, or with `/Limits`; a node with both, or under the root
    /// without `/Limits`; an odd last key, a key of another type than the
    /// tree's, a value of no table; `/Kids` or the entries not an array, a
    /// kid that isn't a dictionary. And of what pdf-semantics' walk of the
    /// tree tells, what the walk doesn't say: a node reached again, by a loop
    /// or from two parents, in the node that lists it; a kid written in
    /// place, not as a reference; `/Limits` that aren't the node's least and
    /// greatest keys; a key not past the one before it, or outside the
    /// `/Limits` of a node over it; and a node with neither `/Kids` nor
    /// entries, null or a reference to nothing being none: under the root, or
    /// the root where one of them is written but comes to nothing. Each of
    /// those once in each object it's in, at its first place there, its value
    /// pdf-semantics' words with how many times; what's in a root written in
    /// place is in the object that holds it, and held where that is. Its
    /// table and key the row's whose value the root is, its path the root's.
    /// A tree pdf-semantics doesn't read whole for what isn't the file's
    /// fault, an object that takes a password or is past a cap, a key whose
    /// bytes the reader didn't give, a tree deeper or with more nodes than it
    /// reads, and one whose `/Limits` don't read for a password or a cap, so
    /// aren't checked, is counted as not checked, once for each, where its
    /// root is held; what was read of it is found all the same.
    Tree,
    /// A key or element of a [`Made::Built`] object that the model
    /// doesn't list ([`Unlisted`]), and isn't a second- or third-class
    /// name nor exempt ([`Options::exempt`]), in a table that says what
    /// the object is (not a `_Universal` one, nor the plain `Stream` one
    /// such a table links a stream to): the writer builds the object whole,
    /// so it's a key PDF doesn't define, misspelled or misplaced. In a
    /// merged object too, or in none, as [`Options::unlisted`] says.
    Unlisted,
    /// A dictionary's key written again later in it (ISO 32000-2, 7.3.7:
    /// "no two entries in the same dictionary should have the same key"):
    /// the earlier entry, which readers leave for the later.
    Duplicate,
    /// Something the reader had to choose how to read: a stream whose
    /// `/Length` doesn't end at `endstream`, a lone CR after `stream`, an
    /// object without `endobj`, a name's stray `#` or `#00`, a
    /// cross-reference table's rows not 20 bytes, a file whose last line
    /// isn't `%%EOF` alone, an object an object stream's header starts
    /// inside another's bytes, and the like ([`Fault`]), in its words. Not
    /// bytes before the header, which ISO 32000-2 allows (7.5.2): the file's
    /// offsets count from the header, so nothing is chosen there. And a
    /// content or metadata stream whose Flate checksum doesn't match, which
    /// the check reads whole past that, in the reader's
    /// words for it, where the check reads it: a content stream where its
    /// unit is read, not where another fault leaves the unit unread.
    Reader,
    /// What an object stream holds that it mustn't: what ISO 32000-2 7.5.7
    /// keeps out of one ([`KeptOut`]), a stream, the file's encryption
    /// dictionary (the newest trailer's `/Encrypt`, or an earlier
    /// revision's where no later revision wrote the number over or freed
    /// it), what an object stream's `/Length` refers to, a linearization
    /// dictionary, and in a file whose linearization holds, its catalog and
    /// page objects; or, in a file that encrypts its strings, its objects'
    /// strings in the clear, its data not encrypted (7.6.6). In the object
    /// stream, `ObjectStream` and `-` its table and key, at the object's
    /// bytes in its data, its value the object and what it is; the strings
    /// counted, at the first. An object of a generation other than 0, which
    /// 7.5.7 keeps out too, can't be read from one: its entry has no
    /// generation (7.5.8.3).
    Packed,
    /// Content whose `q`s and `Q`s don't balance (ISO 32000-2, 8.4.2: a
    /// page's streams read as one, a form's, a pattern's or a glyph's
    /// alone): `q`s left open at the end, counted, at the first of them, and
    /// a `Q` with nothing saved to restore, at the first, with how many;
    /// each once in each of a page's streams it's in, so what one stream
    /// leaves open, or closes with nothing open, is its own. Not where
    /// reading stopped short of the end ([`Rule::Content`]), for what's left
    /// open there: the end isn't known. Its table and key are those of what
    /// holds the content, `PageObject` and `Contents`, a form's or a
    /// pattern's and `-`, a Type 3 font's and the glyph's name; in the
    /// stream its bytes are in, at them in its decoded data. Held where what
    /// holds the content is, or a stream of it, or, as merged, what its
    /// resources are written in.
    Balance,
    /// Marked content that doesn't end (ISO 32000-2, 14.6.1), a `BMC` or
    /// `BDC` left open at the end, counted, at the first of them; and an
    /// `EMC` ending none, at the first, with how many. Where and as
    /// [`Rule::Balance`].
    Marked,
    /// An operator where content is that ISO 32000-2 doesn't allow it in,
    /// among the graphics objects of 8.2 (Figure 9: a path object, a text
    /// object, the content stream level between them), and `d0` or `d1`
    /// anywhere but first in a Type 3 glyph description (9.6.4), or another
    /// operator there; a word Annex A doesn't name, outside `BX` and `EX`
    /// (7.8.2); an `EX` with no `BX` open, and `BX` left open at the end;
    /// and content that ends inside a graphics object, at where it began,
    /// or a glyph description with no `d0` or `d1`, all of it. Each kind
    /// once in each stream of a unit of content, by the operator and where
    /// content is, a word by itself, with how many times, at its first;
    /// past 32 kinds in a unit, one finding more says how many more. After
    /// an operator that's refused, content is where it was, but that a
    /// glyph description goes on at the content stream level, `ET` ends
    /// what it's in, and `BT`, `m` or `re` in a path object begins its own,
    /// the path abandoned. The end isn't found where reading stopped short
    /// of it ([`Rule::Content`]). Where and as [`Rule::Balance`].
    Operator,
    /// An operation whose operands aren't as many as its operator takes, or
    /// one of which isn't of the type it takes (ISO 32000-2, Annex A, and
    /// the clause defining each operator; 7.8.2, that none is left over),
    /// as written: an integer is a number without a point; `SC` and `sc`
    /// take 1, 3 or 4 numbers, as a color space they may set has
    /// components, and `SCN` and `scn` one operand at least, numbers but a
    /// pattern's name last. Each kind once in each stream of a unit, by the
    /// operator and whether it's the count or a type, its value the
    /// first's, with how many times; past 32 kinds in a unit, one finding
    /// more says how many more. Where and as [`Rule::Balance`].
    Operands,
    /// A resource name content uses that its resources don't have in that
    /// category (ISO 32000-2, 7.8.3, Table 34): `Tf`'s font, `Do`'s
    /// XObject, `gs`'s graphics state, `sh`'s shading, `cs`'s, `CS`'s and
    /// an inline image's color space but the device spaces and `/Pattern`,
    /// `scn`'s and `SCN`'s pattern, and `BDC`'s and `DP`'s property list.
    /// The name is read as ISO 32000-2 reads it, as written, and the
    /// resources' keys too, so a name PDFium reads otherwise (`/F#3G`,
    /// which it reads as `F0`) is looked up as ISO reads it, a `content`
    /// finding saying where the readings part. The resources are a page's,
    /// its own or inherited, a form's or a pattern's own, and a glyph's own
    /// or its font's; a page with none lacks every name, its value saying
    /// so. Where they can't be told, a form, a pattern or a glyph with none
    /// of its own (which would use the page's), resources or a category
    /// that isn't a dictionary, or a reference to nothing, the name isn't
    /// found lacking, and is counted as not checked. Each name once in each
    /// stream of a unit of content, at its first use, its value the name as
    /// written and the operator (`/F1 (Tf)`); past 32 in a unit, one finding
    /// more, its key `-`, says how many more. Its table `Resource` and its
    /// key the category; in the stream, at the path and held as
    /// [`Rule::Balance`].
    Resource,
    /// A resource nothing in the content read uses: a name in a category of
    /// resources (ISO 32000-2, 7.8.3) that no unit of content they're the
    /// resources of names. Found with [`Options::unused`], else counted
    /// only ([`Report::unused`]). A category is one dictionary however many
    /// units of content name it, by the object it is, else by the
    /// resources' object and its key, else by where it was written, so a
    /// name used by any of them is used. `DefaultGray`, `DefaultRGB` and
    /// `DefaultCMYK` are used without being named (8.6.5.6); a name that
    /// content with resources that can't be told uses is used in every
    /// category of its kind; and a category one of whose units isn't read,
    /// or isn't read to its end, can't be told, its names counted as not
    /// checked, nor can any category such a unit's names could be in, where
    /// its resources, or a category of them, can't be told. In the
    /// category's object, else its resources', else the object they're in,
    /// held where that is, or, as merged, where a unit of content held has
    /// it; its table `Resource` and its key the category, at the name's
    /// key, its value the name.
    Unused,
    /// Content as ISO 32000-2 reads it otherwise than it's read, as PDFium
    /// reads it, each kind of place once in each stream of a unit of
    /// content, its value the first's (pdf-content-streams' `Fault`), with
    /// how many, past 32 kinds in a unit one finding more saying how many
    /// more; and what stops content's reading, a string, an array, a
    /// dictionary or an inline image that doesn't end and the like, at it,
    /// after which no more is read. Where and as [`Rule::Balance`].
    Content,
    /// A page tree that breaks ISO 32000-2 7.7.3, as pdf-semantics' walk of
    /// it by ISO's rules reads it, from the catalog the trailer as written
    /// leads to, where the model can't say so: a page or a node the tree
    /// lists again, or a node listed inside itself, in the node that lists
    /// it, its key `Kids`; and a `/Parent` chain that loops, `Parent`. A
    /// chain of references is followed, as an object may be a reference
    /// alone (7.3.10), and a loop of them is the walk's
    /// [`Rule::Unresolved`]. And where the walk found nothing by the model's
    /// rules ([`Rule::Missing`], [`Rule::Type`], [`Rule::Value`],
    /// [`Rule::Indirect`], [`Rule::Direct`], [`Rule::Special`],
    /// [`Rule::Unresolved`], [`Rule::Unlisted`]) in that object at that
    /// key: a `/Parent` on the root, or one that isn't the node listing it,
    /// where that has a number, `Parent`; a `/Type` that doesn't say what's
    /// there, `Type`; a tree with no pages, `Kids`; and a node's `/Count`
    /// that's an integer other than the pages under it, `Count`. What the
    /// walk says of each other fault, or of the object's own there, isn't
    /// told again: a root or a kid written in place, a kid that isn't a
    /// dictionary, a node with no kids, a `/Parent` written in place, a
    /// page with no `/MediaBox`, an object that doesn't read. Each kind once
    /// in each object it's in, at its first place there, its value
    /// pdf-semantics' words with how many times; what's in no object, the
    /// root written in the catalog, in the catalog's. Its path and table
    /// the object's where the walk first visited it as `PageTreeNodeRoot`,
    /// `PageTreeNode` or `PageObject`, `-` and `-` where it didn't. A tree
    /// pdf-semantics doesn't read whole for what isn't the file's fault, an
    /// object of it that takes a password or is past a cap, a tree deeper
    /// or with more pages than it reads, and a node's `/Count` or `/Parent`
    /// that doesn't read for a password or a cap, so isn't checked, is
    /// counted as not checked, once for each, its column `-`, its table
    /// `PageTreeNodeRoot` and its key `-`, where the catalog is held; what
    /// was read of it is found all the same.
    PageTree,
    /// Where a viewer's pages part from the page tree's: PDFium's, at the
    /// build pdf-semantics' tests hold its walk by PDFium's rules to, as
    /// that walk reads them, set beside its walk by ISO's
    /// ([`Rule::PageTree`]'s), a viewer's reading, not ISO 32000-2's. A
    /// viewer's boxes are as PDFium takes them: a media box of no area US
    /// Letter, a crop box of no area the media box. Each kind once in a
    /// file: the count, how many
    /// pages a viewer counts where the tree lists another number, at the
    /// root's `/Count`, else the root, its key `Count`; the pages, the
    /// first page, of those both count, that a viewer has another object at
    /// or no page, with how many, at the tree's page there, else the root,
    /// its key `-`; and the sizes, the first page that's the same object to
    /// both, a viewer loading it, whose media box, crop box or rotation a
    /// viewer reads otherwise, with how many, at that page, its key the
    /// first of `MediaBox`, `CropBox` and `Rotate` that's read otherwise.
    /// Held where it is, its path and table as a [`Rule::PageTree`]
    /// finding's. Compared only where both walks read a table of pages, or
    /// a viewer's finds no page under the root, which it counts all the
    /// same, by the root's `/Count` or a node's under it: a viewer's walk
    /// that stops at a node listed inside itself or a `/Parent` chain that
    /// loops is pdf-semantics' choice, not PDFium's reading, and compares
    /// nothing; `/UserUnit`, which both read alike, isn't compared. Where an
    /// object of the tree doesn't read, what either makes of it is the
    /// reader's, and they aren't set side by side; nor where a cap or a
    /// password stops a viewer's walk alone. Each is counted as not
    /// checked, its column `-`, its table `PageTreeNodeRoot` and its key
    /// `-`, where the catalog is held.
    Viewer,
    /// XMP metadata that breaks ISO 32000-2 14.3.2, as pdf-semantics reads
    /// the packet of the catalog's metadata stream for the extensions a
    /// file declares, whatever the file's version, as content is: the
    /// stream's data decrypted and decoded through its filters, where the
    /// source gives that, as a reading does, a stream whose only fault is
    /// its Flate checksum whole; else the packet a document holds in plain
    /// view, unfiltered and not encrypted. An encoding
    /// other than UTF-8, where it's to be UTF-8 (with its erratum 296), as a
    /// mark of UTF-16 or UTF-32 it begins with says, or a zero byte among
    /// its first four, at those bytes, after which nothing of it is read; an
    /// attribute that doesn't read as XML, a claim's value that
    /// doesn't, and a claim's value that holds an element beside its text,
    /// each kind once, at its first place, its value
    /// pdf-semantics' words with how many times; and XML that
    /// stops it being read, at the byte it stops at, its value the XML
    /// reader's words, after which nothing more is read. In the metadata
    /// stream, held where that is, at the bytes in its data; its path the
    /// stream's where the walk first visited it as `Metadata`, its table
    /// `Metadata` and its key `-`, `-` and `-` where it didn't. A packet
    /// longer, nested deeper or binding more namespaces at once than
    /// pdf-semantics reads is counted as not checked, its column and key
    /// `-`, its table `Metadata`, where the stream is held, and what was read
    /// before is found all the same. One not read, for what isn't the
    /// file's fault, is counted so too, where the stream is held, else
    /// where the catalog is: its stream's data not given whole (a fault but
    /// its checksum, filters the reader doesn't take, a password, or the
    /// reader's own cap on a stream's data, which cuts it off no further
    /// than what's read of a packet), or an object on the way to it, the
    /// catalog among them, not read for a password, a cap or the source. A
    /// packet whose stream isn't known, as a document's given its packet
    /// with no `/Metadata` to name the stream, has what it tells counted
    /// so, once, and what stops it too, where the catalog is held, never
    /// found in no object. What it claims is read the same whatever it
    /// tells.
    Xmp,
    /// A color space that breaks ISO 32000-2 (8.6.3 to 8.6.6.5, 8.7.3.3),
    /// as pdf-color reads each the walk reached in the newest revision as
    /// one of the model's color space tables, where the model can't say so:
    /// an Indexed space's lookup table a string not as long as its base and
    /// high value say, a profile's `/Alternate` of another count of
    /// components, a tint transform that doesn't take and give what its
    /// space does, a space that reaches itself, elements past a family's, a
    /// `/WhitePoint`, `/BlackPoint`, `/Gamma`, `/Matrix` or Lab `/Range`
    /// that isn't what its family has, a colorant named twice, `All` in a
    /// DeviceN space, `None` in an NChannel one, an NChannel space's spot
    /// colorant that `/Colorants` has no entry for, a `/Colorants` entry
    /// that's a Separation space of another colorant, and a process
    /// dictionary's `/Components` not a name for each of its space's
    /// components. Each where the walk found nothing by the model's rules
    /// ([`Rule::Missing`], [`Rule::Type`], [`Rule::Value`],
    /// [`Rule::Indirect`], [`Rule::Direct`], [`Rule::Special`],
    /// [`Rule::Unresolved`], [`Rule::Unlisted`]) in that object at that
    /// key, so that what the model says, a profile without `/N`, an Indexed
    /// space's high value past 255, a family of no name, a reference to
    /// nothing, isn't told again; nor what an object reached through a
    /// reference is as a whole, a profile that isn't a stream, where the
    /// walk found something at a reference to it; nor what an array at its
    /// key is, its count and its elements, a `/WhitePoint`, `/BlackPoint`,
    /// `/Gamma` or `/Matrix`, a Lab or a profile's `/Range`, or a process
    /// dictionary's `/Components`, where the walk found something at or
    /// inside the array, whose elements the model checks each; nor a space
    /// of a family that may not be where it is, an Indexed space's base, an
    /// alternate or a Pattern space's underlying space that's a special
    /// space, Lab for a process, written as an array, where the walk found
    /// its family's name one the table it takes it for hasn't; nor an
    /// object that doesn't read, which is the reader's, nor what a read
    /// tells of it, a tint transform with a subfunction that doesn't read,
    /// which doesn't load. Its key is the dictionary's key the kind is
    /// about, where it's one (`WhitePoint`, `N` for a profile's count,
    /// `Alternate`, `Range`, `ColorSpace` and `Components` of a process
    /// dictionary, `Colorants`, `Subtype` of an attributes dictionary),
    /// told there though the key is absent, an element the space lacks at
    /// that element, a family's name told at an array at `0`, and any other
    /// at the entry or element whose value holds its bytes, in its object,
    /// `-` where none does or they aren't known. Each kind once in each
    /// object it's in, whichever space's read tells it, at its first place
    /// there, its value pdf-color's words with how many times it's told
    /// there, what the walk found among them, so that where the walk found
    /// something at its first place, it isn't told in that object, and one
    /// after that the model can't say is missed; in the object it's in,
    /// else the space's, else the one the space is written in, held where
    /// that is. Its path and table those of what its key is written in, a
    /// dictionary or an array, written in place too, where the walk first
    /// visited it as a color space table or one of what a space holds (a
    /// profile stream, a CIE-based space's dictionary, a DeviceN space's
    /// attributes, process, colorants and mixing hints, a function), else
    /// the object's, else the space's. A space nested deeper than pdf-color
    /// reads one, or looking up more, and one with an object that takes a
    /// password, is past a cap or whose bytes the source didn't give, so
    /// isn't read whole, is counted as not checked, once for each, its
    /// column and key `-`, its table the space's, where the space, or the
    /// object it's written in, is held; what was read of it is found all
    /// the same.
    ColorSpace,
    /// A font that breaks ISO 32000-2 (9.6.2.1, 9.6.5, 9.7.4.3, 9.7.5.3,
    /// 9.7.6.1, 9.10.3), as pdf-fonts reads each the walk reached in the
    /// newest revision as one of the model's font tables, for its text, no
    /// program read, each entry through its chain of references (7.3.10),
    /// where the model can't say so: a simple font with no `/Widths` that
    /// isn't one of the standard 14, where the model doesn't ask one, as of
    /// a TrueType font before PDF 2.0; a `/Widths`
    /// of another length than `/FirstChar` and `/LastChar` say, where the
    /// model doesn't hold it, as of a TrueType or MMType1 font; a
    /// `/FirstChar` that's no byte's code, or none where a `/Widths` is; a
    /// `/Differences` name at a code past 255; a `/DescendantFonts` that's
    /// not one CIDFont; a `/W` or `/W2` cut short by an array where a
    /// range's last CID goes; a `/ToUnicode` stream that doesn't decode; a
    /// CMap's `/UseCMap` chain that comes back to a CMap of it, or with a
    /// stream that doesn't decode, in that stream. Each where the walk
    /// found nothing by the model's rules ([`Rule::Missing`],
    /// [`Rule::Type`], [`Rule::Value`], [`Rule::Indirect`],
    /// [`Rule::Direct`], [`Rule::Special`], [`Rule::Unresolved`],
    /// [`Rule::Unlisted`]) in that object at that key, so that what the
    /// model says, a Type 1 font's `/Widths` missing or of another length,
    /// an `/Encoding` or `/BaseEncoding` that's no encoding's name, a
    /// `/Differences` value that's a string, a metric that's no number, a
    /// `/ToUnicode` that's no stream, a `/Subtype` that's no font's, a
    /// reference to nothing, isn't told again; nor what an object reached
    /// through a reference is as a whole, an `/Encoding` that's a reference
    /// to another name, where the walk found something at a reference to
    /// it; nor a `/DescendantFonts` that's not one CIDFont, empty, of a
    /// number or of a reference to nothing, where the walk found something
    /// at or inside the array. Never told: an object that doesn't read,
    /// which is the reader's, nor what's told of a value that refers to
    /// one, a `/DescendantFonts` naming a CIDFont that doesn't read, or to
    /// a reference, which PDFium follows no further where ISO 32000-2
    /// follows it to its end; a `/ToUnicode` or a CMap through filters the
    /// reader doesn't take, as one that doesn't decode or a chain that
    /// can't be read whole, the font counted instead; a `/UseCMap` to what
    /// isn't a stream the file has, which the walk says at the `/UseCMap`;
    /// a predefined CMap the reading hasn't, the build's or PDFium's, a
    /// name no CMap has being the model's `value`. Nor is a font read whose
    /// `/Subtype` names no kind of font as ISO 32000-2 and pdf-fonts both
    /// read it, absent, no font's or a string, which the walk says, or a
    /// reference to a reference, which ISO 32000-2 follows to its end and
    /// pdf-fonts no further than the first: what pdf-fonts would read it
    /// as, a Type 1 font, as PDFium does, or the kind a string spells, is a
    /// guess, so what it would tell, a Type 0 font's `/Widths` missing,
    /// isn't of the font the walk took it for. Its key is the font
    /// dictionary's key the kind is about, where it's one (`Widths`,
    /// `FirstChar`, `Subtype`, `ToUnicode`, `DescendantFonts`, `Encoding`
    /// for a Type 0 font's CMap), told there though the key is absent, and
    /// any other at the entry or element whose value holds its bytes, in
    /// its object, `-` where none does or they aren't known. Each kind once
    /// in each object it's in, whichever font's read tells it, at its first
    /// place there, its value pdf-fonts' words with how many times it's
    /// told there, what the walk found among them, so that where the walk
    /// found something at its first place, it isn't told in that object,
    /// and one after that the model can't say is missed; in the object it's
    /// in, a descriptor, a CIDFont, an encoding, a CMap, else the font's,
    /// else the one the font is written in, held where that is. Its path
    /// and table those of what its key is written in, a dictionary or an
    /// array, written in place too, where the walk first visited it as a
    /// font table or one of what a font holds (a descriptor, a Type 0
    /// font's descendants, a CIDFont and its widths, a CMap, an encoding
    /// and its differences, widths, a `/ToUnicode`), else the object's,
    /// else the font's. A font with an object that takes a password, is
    /// past a cap or whose bytes the source didn't give, whose streams
    /// decode past what's left of the file's budget for them
    /// ([`Options::font_budget`]), with a stream through filters the reader
    /// doesn't take, or with a CMap chain longer than pdf-fonts reads, so
    /// isn't read whole, is counted as not checked, once for each, its
    /// column and key `-`, its table the font's, where the font, or the
    /// object it's written in, is held; what was read of it before is found
    /// all the same, and pdf-fonts tells nothing after. A font that asks a
    /// stream's data of a source that doesn't hold it, as a document read
    /// from a file, isn't read, nor counted.
    Font,
    /// A linearized file that doesn't hold to ISO 32000-2's Annex F, as
    /// pdf-linearize's check judges it from the file's reading, where the
    /// check has one, as [`check`] has: a file whose first object, a
    /// dictionary, not a stream, with `/Linearized`, starting within 1,024
    /// bytes of the header, says it's linearized, and whose `/Linearized` is
    /// a number whose integer part is 1 and `/L` its length, its sections,
    /// hint tables, first page, numbers and what each page reaches held to
    /// what they say of each other. What a reader relying on the file gets
    /// wrong, a position, a length, a count, an identifier past its table, a
    /// value it can't read, is found; a departure that readers get past, as
    /// writers do it, only with [`Options::departures`], else counted
    /// ([`Report::departures`]). Of a file linearized as first written and
    /// updated after ([`Rule::Updated`]), the same of the file as first
    /// written, its bytes up to `/L`, read as a file of their own, where a
    /// place in a stream's data has bytes only where no later revision lists
    /// its number and the file still decodes or holds it to the same bytes;
    /// and where a later
    /// revision wrote the dictionary's number again, so that the object
    /// there is another, the first revision's, in no object
    /// ([`Finding::revision`] 1), held where every object is, as merged. Of
    /// a file whose first object says so but isn't taken for linearized
    /// otherwise, a `/Linearized` that isn't a number whose integer part is
    /// 1, an `/L` that's no direct integer, or an `/L` that's neither the
    /// file's length nor its first revision's, is found, and where an update
    /// follows, that it does, a departure. Each kind once, at its first
    /// place, its value pdf-linearize's words, which cite the clause, with
    /// how many times it's told; in the linearization dictionary's object,
    /// its table `LinearizationParameterDict` and its path the dictionary's,
    /// held where that is. Its key is the dictionary's key it's of, a value
    /// of it wrong (`/O`, `/H`'s length) among it, at that entry's bytes, or
    /// the dictionary's where it's absent; `H` for what's of the hint
    /// stream, a page's entries in its tables among it, at the byte of its
    /// decoded data a table it's of starts at, at its dictionary's entry, or
    /// at the file's byte a position it gives is at; and `-` for what's of
    /// an object, at its record, an attribute a page doesn't say itself at
    /// the page's, of a byte of the file, at that byte, and of the file as a
    /// whole, at the dictionary. What's wrong with `/Linearized`, `/L`,
    /// `/O`, `/E`, `/N`, `/T` or `/H` as a value, missing, of another type
    /// or a reference, is found only where the walk found nothing by the
    /// model's rules ([`Rule::Missing`], [`Rule::Type`], [`Rule::Value`],
    /// [`Rule::Indirect`], [`Rule::Direct`], [`Rule::Special`],
    /// [`Rule::Unresolved`], [`Rule::Unlisted`]) in the dictionary at that
    /// key; and `/H`'s count of items only where it found nothing at `H` or
    /// at or inside the array, whose elements the model checks each. A hint
    /// stream whose data is encrypted and not decrypted, so not read, is
    /// counted as not checked, its column and key `-`, where the dictionary
    /// is held, as is a file whose bytes the source didn't give. Of a file
    /// no password given opens, where each page's objects are isn't judged,
    /// as its page tree isn't read, which is counted so too; its sections
    /// are, and its hint data where that's in the clear.
    Linearization,
    /// A file linearized as first written and updated after, where the
    /// check has its reading, as [`check`] has: its first object, a
    /// dictionary, not a stream, with `/Linearized`, a number whose integer
    /// part is 1, starting within 1,024 bytes of the header, says it's
    /// linearized, its `/L` isn't the file's length but its first
    /// revision's, from its header to the `%%EOF` that ends it or past the
    /// line end right after ([`Revision::end`]), and a later revision
    /// follows. An update voids a linearization, and the file is read as
    /// an ordinary one (ISO 32000-2, F.1, Table F.1). Found once, in the
    /// newest trailer, its table and key `-`, at its bytes, so that the
    /// update answers for it, held as the trailer is, alike whichever
    /// trailer's table it's in; and what's wrong with the linearization as
    /// first written is found as a linearized file's is
    /// ([`Rule::Linearization`]).
    Updated,
}

/// A rule a held object breaks.
///
/// Not exhaustive: read by its fields, and made only by a check, so a
/// field more is a minor release. Its `Debug` gives its parts as they are,
/// its key by its first 64 bytes.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Finding {
    /// The indirect object it's in: none for a table's trailer, the file
    /// as a whole, or a linearization dictionary as first written whose
    /// number a later revision wrote again ([`Rule::Linearization`]).
    pub object: Option<ObjectRef>,
    /// How the writer made the object it's in, as the hold says; the
    /// trailer's, an earlier revision's and the file's as a whole merged.
    pub made: Made,
    /// Where the walk reached it: from the trailer,
    /// `Root/Pages/Kids[0]/Annots[2]`, `trailer` for the trailer; from an
    /// earlier revision's, `trailer 1/ID` for the first's, a table's; from
    /// an object stream's number, or an earlier revision's cross-reference
    /// stream's, `12 0 R/DecodeParms`, `12 0 R` for the stream; `-` for an
    /// object it never reached. A key, or a tree's entry, of more than 80
    /// bytes is shown by its first 80, cut at a whole character, and `…`.
    pub path: String,
    /// The table and key of the row it breaks; for an unreached object,
    /// those of the object that references it, `-` for none; `-` and `-`
    /// for the reader's; `ObjectStream` and `-` for a [`Rule::Packed`]
    /// one; for content's, those of what holds the content, `PageObject`
    /// and `Contents`, a form's or a pattern's table and `-`, `FontType3`
    /// and the glyph's name; and `Resource` and the category for a
    /// [`Rule::Resource`] or [`Rule::Unused`] one, `-` for the finding past
    /// a unit's 32 names.
    pub table: String,
    /// The key of the row it breaks, as [`Finding::table`] says, whole;
    /// its display shows the first 80 characters.
    pub key: String,
    /// The rule it breaks.
    pub rule: Rule,
    /// What kind of thing it says, as a name that stays as it is: its
    /// rule's name, and, in the words of a crate whose reading told it, the
    /// kind of that crate's fault after it, as `font/widths-length`
    /// ([`Code`]).
    pub code: Code,
    /// The value as written (its first entries; names, keys and strings by
    /// their first 80 bytes, cut at a whole character, or a whole code unit
    /// of a string's encoding, and `…`), and what's wrong with it; its
    /// display shows the first 80 characters.
    pub value: String,
    /// Where its bytes were written, when the reader knows: a key and its
    /// value, an array's element, the dictionary that lacks a key, the
    /// object nothing reaches; or an operation or a name in a content
    /// stream, or what's wrong in an XMP packet in its metadata stream, at
    /// its bytes in the stream's decoded data, decrypted and decoded
    /// through its filters, a stream whose only fault is its Flate checksum
    /// whole. [`Snippets`] gives the bytes, of either.
    pub at: Option<own::Span>,
    /// The earlier revision whose trailer it's in, a table's or a
    /// cross-reference stream, or in what's direct in it, counted from the
    /// first as 1, as its path names a table's (`trailer 1`); none for the
    /// newest trailer's and for an object's.
    pub revision: Option<usize>,
}

/// A key or element of held objects that the model doesn't list: no row
/// has it, and its table has no wildcard.
///
/// Not exhaustive: read by its fields, and made only by a check, so a
/// field more is a minor release. Its `Debug` gives its key by its first
/// 64 bytes, as [`Finding`]'s does.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Unlisted {
    /// The table of the object it's in.
    pub table: String,
    /// The key, or an array's element's index, as findings write it.
    pub key: String,
    /// What kind of name it is.
    pub class: Class,
}

/// Its parts as a derive gives them, but its key, a name the file gives,
/// of any length: by its first 64 bytes and its length, as [`Finding`]'s
/// prints.
impl fmt::Debug for Unlisted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Unlisted { table, key, class } = self;
        f.debug_struct("Unlisted")
            .field("table", table)
            .field("key", &Capped(key))
            .field("class", class)
            .finish()
    }
}

/// What kind of name a key the model doesn't list is (ISO 32000-2 Annex
/// E), as TestGrammar tells (`is_second_class_pdf_name` and
/// `is_third_class_pdf_name`, `TestGrammar/src/Utils.cpp`).
///
/// Exhaustive on purpose: Annex E's second and third classes, a key the
/// model has under an extension, and any other, so a match on the four is
/// checked by the compiler; another would be a breaking release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// A second-class name: a registered prefix of four or five letters,
    /// digits, `_` or `-`, then `_` or `:` (`ABCD_x`).
    Second,
    /// A third-class name, free for anyone's use: `XX` first.
    Third,
    /// A key the model has under this extension, which the file isn't
    /// checked under ([`Report::extensions`]).
    Extension(String),
    /// Any other: a first-class name the model doesn't define, an array's
    /// element past its table's rows, or a writer's own key.
    Other,
}

/// A check a predicate that can't be told stood in the way of; or an
/// earlier revision's trailer that can't be checked, its column and key
/// `-`; or content that can't be, its column `-`: a unit of it not read,
/// its table and key a finding in it would have, a resource name that
/// can't be looked up, the holder's table and `Resources`, and a resource
/// that can't be told used or not, `Resource` and its category; or a name
/// or number tree not read whole for what isn't the file's fault, its
/// column `-`, its table and key the row's whose value its root is; or the
/// page tree not read so, or a viewer's pages not set beside it, its column
/// and key `-`, its table `PageTreeNodeRoot`; or an XMP packet not read,
/// or not read whole, or whose stream isn't known, its column and key `-`,
/// its table `Metadata`; or a color space or a font not read whole for what
/// isn't the file's fault, its column and key `-`, its table the space's or
/// the font's.
///
/// Not exhaustive: read by its fields, and made only by a check, so a
/// field more is a minor release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Unchecked {
    /// The column whose cell it is.
    pub column: &'static str,
    /// What's in the way ([`Truth::Unknown`]'s): a function
    /// (`fn:IsMeaningful`), a value that can't be read (`@Type`), or a
    /// string's bytes the reader didn't give; for a trailer, why it can't
    /// be checked: a later revision whose numbers aren't known, or the
    /// revisions not kept; for content, why it isn't read (a content
    /// stream that doesn't decode cleanly, content past the file's
    /// budget), or why a name in it can't be looked up, or a resource told;
    /// for a tree, or the page tree, why it isn't read whole (an object of
    /// it that takes a password), or why a viewer's pages aren't set beside
    /// the page tree's (an object of it that doesn't read); for an XMP
    /// packet, why it isn't read (its stream's data doesn't decode cleanly,
    /// an object on the way to it takes a password), or isn't read whole
    /// (it nests deeper than is read), or that what it tells can't be
    /// placed, its stream not known; for a color space or a font, why it
    /// isn't read whole (an object of it that takes a password, a font's
    /// streams past the file's budget for them).
    pub why: String,
    /// The table it's counted under: the row's whose check it is, or as
    /// said above of each kind.
    pub table: String,
    /// The key it's counted under: the row's whose check it is, or as said
    /// above of each kind.
    pub key: String,
}

/// What a check of a file found in its held objects.
///
/// Not exhaustive: read by its fields, and made only by a check, so a
/// field more is a minor release. Its `Debug` gives its findings as
/// [`Finding`]'s does, and its paths, every held value's, a document's
/// worth, by their count.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Report {
    /// The file's own version: its header's (1.4 when it has none that
    /// reads), or its catalog's `/Version` when that's later, whatever
    /// version it was checked at ([`Options::version`]).
    pub version: own::Version,
    /// With [`Options::last_update`], the report of the revision before
    /// the newest update, every object of it held as merged, which
    /// [`Report::since`] sets this one against; none otherwise.
    pub before: Option<Box<Report>>,
    /// What it found, in the order the check found it.
    pub findings: Vec<Finding>,
    /// Held objects checked, by table; tree nodes as `name-tree` and
    /// `number-tree`.
    pub checked: BTreeMap<String, usize>,
    /// Keys and elements of held objects checked against their rows.
    pub keys: usize,
    /// Checks not made, for a predicate that can't be told; earlier
    /// revisions' trailers held that can't be checked; content held that
    /// can't be: units of it not read, resource names in it that can't be
    /// looked up, and resources that can't be told used or not; name and
    /// number trees whose roots are held not read whole for what isn't the
    /// file's fault, and the page tree, or a viewer's pages not set beside
    /// it, where its catalog is held; the XMP packet not read, or not read
    /// whole, where its stream is held, else where the catalog is, or whose
    /// stream isn't known, where the catalog is; and color spaces and fonts
    /// not read whole for what isn't the file's fault, where each, or what
    /// it's written in, is held; by why.
    pub unchecked: BTreeMap<Unchecked, usize>,
    /// Keys and elements of held objects the model doesn't list.
    pub unlisted: BTreeMap<Unlisted, usize>,
    /// Keys and elements of held objects that the version checked at
    /// deprecates, or deprecates the type or value of, by table and key:
    /// findings too with [`Options::deprecations`].
    pub deprecated: BTreeMap<(String, String), usize>,
    /// Keys and elements of held objects that the model says readers
    /// ignore there, by table and key: a SpecialCase's `fn:Ignore` whose
    /// condition holds, or `fn:IsMeaningful` whose condition doesn't.
    pub ignored: BTreeMap<(String, String), usize>,
    /// Held objects reached through a type with no table to check them as.
    pub no_table: usize,
    /// Held objects two tables fit best, the first taken.
    pub ties: usize,
    /// Direct objects in held ones nested past [`NESTING`], not walked.
    pub truncated: usize,
    /// Held objects reached again as another table, kept as the first;
    /// a key the first doesn't list is unlisted only if none of them does
    /// (unless [`Options::one_table`]).
    pub two_contexts: usize,
    /// The extensions the file was checked under, as the model names
    /// them: those it declares, and [`Options::extensions`]. What's under
    /// another is as if it weren't in the model, as in TestGrammar
    /// without `--extensions`.
    pub extensions: BTreeSet<String>,
    /// Held objects checked as two tables at once, and counted in
    /// [`Report::checked`] as each: a field and its widget merged in one
    /// dictionary, and what both tables link a key of theirs to, as its
    /// `/AA` (unless [`Options::one_table`]).
    pub two_tables: usize,
    /// The cross-reference stream the trailer is, when it's one: a finding
    /// in the trailer is in it, or in no object; one in an earlier
    /// revision's says which ([`Finding::revision`]).
    pub trailer: Option<ObjectRef>,
    /// With [`Options::paths`], the path of every held value the walk
    /// reached, as a finding's is written.
    pub paths: BTreeSet<String>,
    /// Units of content read, of those held: a page's streams as one, or a
    /// form's, a pattern's or a Type 3 glyph's alone. One isn't read, and is
    /// counted in [`Report::unchecked`], so that none read is told from none
    /// found in, where a stream of it doesn't decode cleanly, but for its
    /// Flate checksum alone, or isn't given, or it's past what's
    /// read of one unit or past [`Options::content_budget`]; or where it may
    /// hold an inline image, and the color spaces its resources name, or
    /// the resources themselves, don't read for the reader's own reason (a
    /// password, a cap, the source), so where an image's data ends can't be
    /// told. Resources that don't read otherwise leave it read, its names
    /// not looked up, which is counted there too.
    pub content: usize,
    /// Resources of held objects that nothing in the content read uses, by
    /// table and key, `Resource` and the category: findings too with
    /// [`Options::unused`].
    pub unused: BTreeMap<(String, String), usize>,
    /// A linearized file's departures from ISO 32000-2's Annex F that
    /// readers get past, where its linearization dictionary is held, by
    /// table and key, `LinearizationParameterDict` and the key each is told
    /// at, each departure once: findings too with [`Options::departures`]
    /// ([`Rule::Linearization`]).
    pub departures: BTreeMap<(String, String), usize>,
    /// Whether the file is linearized (ISO 32000-2, Annex F), and whether
    /// its linearization holds ([`Rule::Linearization`]), or was linearized
    /// as first written and updated after ([`Rule::Updated`]), and whether
    /// it held then, or isn't taken for linearized, whatever's held: none
    /// where its first object doesn't say it's linearized.
    pub linearized: Option<Linearized>,
}

/// A report of nothing: no finding, and nothing counted, of a file of
/// version 1.4, the version of a file whose header doesn't read.
impl Default for Report {
    fn default() -> Report {
        Report {
            version: own::Version::new(1, 4),
            before: None,
            findings: Vec::new(),
            checked: BTreeMap::new(),
            keys: 0,
            unchecked: BTreeMap::new(),
            unlisted: BTreeMap::new(),
            deprecated: BTreeMap::new(),
            ignored: BTreeMap::new(),
            no_table: 0,
            ties: 0,
            truncated: 0,
            two_contexts: 0,
            extensions: BTreeSet::new(),
            two_tables: 0,
            trailer: None,
            paths: BTreeSet::new(),
            content: 0,
            unused: BTreeMap::new(),
            departures: BTreeMap::new(),
            linearized: None,
        }
    }
}

/// What a file that says it's linearized is (ISO 32000-2, Annex F), as
/// [`Report::linearized`] has it.
///
/// Not exhaustive: a check may come to tell another state of a
/// linearization in a minor release, so a match on them takes a wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Linearized {
    /// Linearized, and no error found in its linearization.
    Holds,
    /// Linearized, and an error found in its linearization
    /// ([`Rule::Linearization`]).
    Fails,
    /// Linearized as first written, and voided by an update after it
    /// ([`Rule::Updated`]): what's wrong with it as first written is
    /// found, where that's held.
    Updated {
        /// Whether it held as first written, no error found in it then,
        /// whatever's held: false too where the file as first written
        /// wasn't read, as the source didn't give its bytes.
        held: bool,
    },
    /// Its first object says it's linearized, and it isn't taken for one,
    /// nor was it as first written.
    NotTaken,
}

impl Linearized {
    /// Its name, as the JSON report writes it: `holds`, `fails`, `updated`
    /// or `not-taken`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Linearized::Holds => "holds",
            Linearized::Fails => "fails",
            Linearized::Updated { .. } => "updated",
            Linearized::NotTaken => "not-taken",
        }
    }
}

/// The objects of `source` that `hold` names, held to the model: each
/// reached from the trailer as the file's newest cross-reference section
/// writes it, and then from each object stream and from a linearized
/// file's linearization dictionary, its first object (ISO 32000-2, F.3.3),
/// at the file's version unless `options` says another; and each earlier
/// revision's trailer ([`Source::revisions`]) when every object is held,
/// or, a cross-reference stream, when `hold` names its number; what each
/// object stream held holds that it mustn't ([`Rule::Packed`]); and, where
/// `source` gives streams' data decoded ([`Source::decoded_within`]), the
/// content of what's held ([`Rule::Balance`], [`Rule::Marked`],
/// [`Rule::Operator`], [`Rule::Operands`], [`Rule::Resource`],
/// [`Rule::Content`]) and the resources it doesn't use ([`Rule::Unused`]);
/// and the common structures, read through pdf-semantics: the page tree,
/// from the catalog the trailer as written leads to, by ISO's rules
/// ([`Rule::PageTree`]) and set beside PDFium's ([`Rule::Viewer`]), each
/// name and number tree the walk reaches, read again from its root
/// ([`Rule::Tree`]), and the catalog's XMP packet ([`Rule::Xmp`]); and each
/// color space and font the walk reaches, read again through pdf-color
/// ([`Rule::ColorSpace`]) and pdf-fonts ([`Rule::Font`]), the fonts'
/// streams within [`Options::font_budget`], those whose descriptor lacks
/// `/CapHeight` read before the walk, as the predicates read which fonts
/// have Latin characters (`fn:FontHasLatinChars`).
/// A trailer the reader couldn't read so is a finding, and the walk starts
/// from what it made of the file instead. What only a file's reading gives,
/// what an earlier revision had at a number a later one wrote over or
/// freed, and whether a linearized file's linearization holds,
/// [`check_with_reading`] reads too, as the crate's [`check`] of a file's
/// bytes does: this is the walk's entry for a source that isn't a file read
/// beside its reading, as a document made in memory, which the crate's
/// tests check.
///
/// What's read of streams is what `source` gives. Content is read from the
/// reader's own account of a stream's decode, every fault of it
/// ([`Source::decoded_within`]), a stream whose only fault is its Flate
/// checksum read whole ([`checksummed`]), which a file's reading gives, and
/// a document read beside it ([`WithReading`]), and a document alone
/// doesn't: of one, no content is read, which [`Report::content`] says, as
/// 0. So is the catalog's XMP packet, decrypted and decoded through its
/// filters; of a document alone, the packet it holds in plain view,
/// unfiltered and not encrypted, as one read from a file holds it and one
/// made in memory is given it
/// ([`extension::read`](crate::extension::read)). A font's streams are read
/// as a viewer takes them
/// ([`Streams::decoded`](pdf_objects::Streams::decoded)), which a document
/// gives of each stream it holds as bytes, as one made in memory holds
/// them, and not of a stream whose data is where its file wrote it, as a
/// document read from a file has every stream but the object streams it
/// decoded whole: a font that asks one of those isn't read, and nothing in
/// the report counts it. A file's reading itself, a
/// [`Reading`](crate::bytes::Reading) given here as the source, answers of
/// what it has read when it's asked, not of the whole read: its faults
/// ([`Source::faults`], the [`Rule::Reader`] findings) and an object
/// stream's data ([`Source::held`]) are those of what it has read by then.
/// [`check`] checks a [`WithReading`], the file read whole beside its
/// reading, through [`check_with_reading`].
#[cfg(any(test, fuzzing))]
#[must_use]
pub(crate) fn check_source(source: &dyn Source, hold: &Hold, options: &Options) -> Report {
    check_in(source, None, hold, options)
}

/// [`check_source`] of `file`, and what only its reading gives a check: in
/// an earlier revision's trailer (ISO 32000-2, 7.5.6), what that revision
/// had at a number a later revision wrote over or freed, read from the file
/// as the revision was written, its bytes up to where it ends
/// ([`Revision::end`]), as
/// [`Reading::prefix`](crate::bytes::Reading::prefix) opens them; so its
/// type, and what follows from it, is checked, where [`check_source`]
/// counts it as not checked. Each revision's is opened the first time one
/// of its objects is asked for, and dropped once its trailer's walk is
/// over, what was asked of it kept for the check: at most 256 of them, the
/// newest first, their cross-reference entries in all at most four times
/// what the file's reading may list
/// ([`Reading::listable`](crate::bytes::Reading::listable)), each under the
/// file's reading's bounds but a 64th of its memory
/// ([`Bounds::memory`](crate::bytes::Bounds::memory)), so that what they
/// decode and keep is at most four times what the file's may. Past either,
/// for a revision whose end isn't known, and where the object doesn't read
/// there, it's counted as not checked, as [`check_source`] counts it.
///
/// And whether a file that says it's linearized holds (ISO 32000-2, Annex
/// F), as pdf-linearize's check judges it from the file's reading and the
/// document read whole beside it (pdf-linearize's
/// `family::facts_with_reading`), within a budget of
/// [`Bounds::DEFAULT`](crate::bytes::Bounds::DEFAULT) for the facts and
/// another for the check, so the file isn't read whole again
/// ([`Rule::Linearization`], [`Report::linearized`]); or, of one linearized
/// as first written and updated after, that it was ([`Rule::Updated`]), and
/// whether it held as first written, judged so of the file's first bytes, up
/// to where its `/L` says, read as a file of their own under the file's
/// reading's own bounds.
#[must_use]
pub(crate) fn check_with_reading<S: ByteSource>(
    file: &WithReading<S>,
    hold: &Hold,
    options: &Options,
) -> Report {
    let readings = Readings::new(file);
    check_in(file, Some(&readings), hold, options)
}

/// [`check_source`] of `source`, with what `reads` gives of what only a
/// file's reading has, where it's given ([`check_with_reading`]).
fn check_in(
    source: &dyn Source,
    reads: Option<&dyn Reads>,
    hold: &Hold,
    options: &Options,
) -> Report {
    let report = walking(source, reads, hold, options, |walk, font_budget| {
        walk.run();
        walk.object_streams();
        walk.run();
        walk.linearization_dictionary();
        walk.run();
        walk.revisions();
        walk.excuse();
        walk.packed();
        walk.content(options.content_budget.unwrap_or(CONTENT_BUDGET));
        walk.structures();
        walk.graphics(font_budget);
        walk.linearized();
        walk.unreached();
        walk.read_as(&source.faults());
        std::mem::take(&mut walk.report)
    });
    // Each finding's code is its rule's, and one of the list's.
    #[cfg(any(test, fuzzing))]
    code::held(&report.findings);
    report
}

/// `f` of the walk of `source` that [`check_in`] makes, its trailer queued
/// and nothing visited yet, and of what the file's font budget has left once
/// the fonts are read for which have Latin characters.
fn walking<R>(
    source: &dyn Source,
    reads: Option<&dyn Reads>,
    hold: &Hold,
    options: &Options,
    f: impl FnOnce(&mut Walk, Budget) -> R,
) -> R {
    let version = (options.version).map_or_else(|| file_version_of(source), own::Version::lower);
    let written = source.trailer();
    let mut findings = Vec::new();
    if let Some(why) = &written.unwritten {
        findings.push(Finding {
            object: None,
            made: Made::Merged,
            path: "trailer".to_string(),
            table: "FileTrailer".to_string(),
            key: "-".to_string(),
            rule: Rule::Unresolved,
            code: Code::of(Rule::Unresolved),
            value: pdf_objects::chain(why).to_string(),
            at: None,
            revision: None,
        });
    }
    let object = &written.object;
    let (trailer, name) = match object.value() {
        Value::Stream(s) => (&s.dict, "XRefStream"),
        Value::Dict(d) => (d, "FileTrailer"),
        _ => (&Dict::EMPTY, "FileTrailer"),
    };
    let table = options
        .model
        .grammar()
        .table(name)
        .expect("the model has the trailers' tables");
    let id = written.stream;
    // The page tree, by ISO's rules and by PDFium's, before the walk: what
    // ISO's tells, and its pages, where it read them, which the predicates
    // read.
    let (page_tree, pages) = structure::page_trees(source, trailer);
    // The packet, read once: for the extensions declared, and its faults.
    let (mut extensions, packet) = crate::extension::read(source);
    extensions.extend(options.extensions.iter().cloned());
    let checked_under = extensions.clone();
    // Which fonts have Latin characters, before the walk, which the
    // predicates read; the fonts read for it, within the file's budget, are
    // the pass's after.
    let memory = options.font_budget.unwrap_or(FONT_BUDGET);
    let mut font_budget = Bounds::DEFAULT.with_memory(memory).budget();
    let (latin, fonts_read) = fonts::latin(source, &mut font_budget);
    // What every predicate of the file is evaluated in, once.
    let file = FileCx::new(trailer, version, source)
        .size(source.size())
        .extensions(&extensions)
        .latin(&latin)
        .bounds(PREDICATE_BOUNDS)
        .grammar(options.model.grammar());
    let file = match &pages {
        Some(pages) => file.pages(pages),
        None => file,
    };
    // The earlier revisions' trailers held, and what each one's predicates
    // are evaluated in: its trailer, the objects that revision had, and its
    // length, where it ends, else the file's. Those before a revision whose
    // numbers aren't known are counted as not checked, as are a file's
    // whose revisions the reader didn't keep.
    let revisions = source.revisions();
    let first = first_known(revisions);
    let (held, untold): (Vec<_>, Vec<_>) =
        (held_revisions(revisions, hold).into_iter()).partition(|&(revision, _)| revision > first);
    let mut unchecked = BTreeMap::new();
    for (_, trailer) in untold {
        let table = match trailer.object.value() {
            Value::Stream(_) => "XRefStream",
            _ => "FileTrailer",
        };
        *unchecked.entry(not_checked(table, UNTOLD)).or_default() += 1;
    }
    let unkept = source
        .facts()
        .is_some_and(|f| f.newest.is_some() && f.sections > 1);
    if revisions.is_empty() && unkept && matches!(hold, Hold::All(_)) {
        unchecked.insert(not_checked("-", UNKEPT), 1);
    }
    // Each number a later revision lists, where an earlier trailer is held
    // or names an encryption dictionary (`Walk::packed`).
    let encrypts = (revisions.split_last())
        .is_some_and(|(_, earlier)| earlier.iter().any(|r| r.trailer.dict().has(b"Encrypt")));
    let written_since = match held.is_empty() && !encrypts {
        true => HashMap::new(),
        false => listed_last(revisions),
    };
    let marked = Cell::new(false);
    let empty = Dict::EMPTY;
    let earlier = (held.into_iter())
        .map(|(revision, trailer)| {
            let dict = match trailer.object.value() {
                Value::Stream(s) => &s.dict,
                Value::Dict(d) => d,
                _ => &empty,
            };
            let as_of = AsOf {
                source,
                reads,
                written: &written_since,
                revision,
                marked: &marked,
            };
            let end = revisions[revision - 1].end.map(RevisionEnd::line);
            let file = FileCx::new(dict, version, as_of)
                .size(end.or(source.size()))
                .extensions(&extensions)
                .bounds(PREDICATE_BOUNDS)
                .grammar(options.model.grammar());
            Earlier {
                revision,
                trailer,
                file,
            }
        })
        .collect();
    let mut walk = Walk {
        source,
        model: options.model,
        trailer,
        trailer_id: id,
        version,
        hold,
        exempt: &options.exempt,
        paths: options.paths,
        queue: VecDeque::new(),
        later: VecDeque::new(),
        waiting: HashSet::new(),
        reached: HashMap::new(),
        referrers: HashMap::new(),
        under_unlisted: HashSet::new(),
        passed: RefCell::new(HashSet::new()),
        hint_streams: HashSet::new(),
        one_table: options.one_table,
        unlisted_findings: options.unlisted,
        extensions: &extensions,
        deprecations: options.deprecations,
        unused: options.unused,
        departures: options.departures,
        field_keys: match options.one_table {
            true => Vec::new(),
            false => field_keys(options.model.grammar()),
        },
        also_of: HashMap::new(),
        again: HashMap::new(),
        unlisted_in: Vec::new(),
        file,
        earlier,
        written: &written_since,
        reads,
        marked: &marked,
        revision: None,
        containers: Vec::new(),
        holders: Vec::new(),
        resources_at: HashMap::new(),
        // The packet's stream, read whole past its checksum, is found so
        // with content's.
        checksums: (packet.stream.filter(|_| packet.checksummed))
            .into_iter()
            .collect(),
        page_tree,
        page_tree_at: HashMap::new(),
        roots: Vec::new(),
        packet,
        packet_at: None,
        spaces: Vec::new(),
        spaces_at: HashMap::new(),
        fonts: Vec::new(),
        fonts_at: HashMap::new(),
        parts_in: HashMap::new(),
        fonts_read,
        report: Report {
            findings,
            unchecked,
            trailer: id.own(),
            extensions: checked_under,
            version: file_version_of(source).own(),
            ..Report::default()
        },
    };
    if let Some(id) = id {
        walk.reached.insert(id, Some(table.name.as_str()));
    }
    let trail = Rc::new(Trail {
        up: None,
        step: Step::Trailer,
        object,
    });
    walk.queue.push_back(Visit {
        object,
        holder: id,
        table,
        trail,
        depth: 0,
        loose: false,
        also: None,
    });
    f(&mut walk, font_budget)
}

impl Report {
    /// The held objects checked: those [`Report::checked`] counts, each
    /// once though it counts one checked as two tables as each.
    #[must_use]
    pub fn objects(&self) -> usize {
        self.checked.values().sum::<usize>() - self.two_tables
    }

    /// The findings a writer answers for, given `sources`, the reports of
    /// the files it emitted objects over: every finding in a
    /// [`Made::Built`] object, and those in [`Made::Merged`] objects and
    /// the trailer that no source has one like, of the same table, key,
    /// rule and value, the value's references' numbers aside, which a
    /// rewrite renumbers (and a reader's finding's numbers aside, its
    /// offsets; a content finding's counts, offsets and how many times, but
    /// an operator's name; a page tree, a viewer, an XMP, a color space, a
    /// font or a linearization finding's numbers and how many times; a tree
    /// finding's how many times); for a key that came in later than the
    /// file's version, any value, as its value isn't what's wrong. A merged
    /// object keeps the keys of the source dictionary it's emitted over,
    /// faults and all, and a fault the source has is the file's, carried; a
    /// built object is the writer's whole, and never excused. The sources are best checked
    /// at this file's version ([`Options::version`]). A like finding in any
    /// object of a source carries it, not only in the one the merged object
    /// was emitted over, which no [`Hold`] records: a fault written into a
    /// merged object is missed when some object of the same table in a
    /// source has it.
    ///
    /// The trailer is written anew by every save, in the file's form: its
    /// `/Size`, `/Prev`, `/Index` and `/W` are the save's own. A key too new
    /// for the file's version in it is carried when a source's trailer has
    /// one too: what's too new is the form, as a cross-reference stream
    /// below PDF 1.5 is, which an incremental update goes on writing.
    #[must_use]
    pub fn beyond<'a>(&'a self, sources: &[&Report]) -> Vec<&'a Finding> {
        let carried: HashSet<_> = (sources.iter())
            .flat_map(|source| &source.findings)
            .map(like)
            .collect();
        let too_new = |report: &Report, f: &Finding| f.rule == Rule::TooNew && report.in_trailer(f);
        let form = (sources.iter()).any(|s| s.findings.iter().any(|f| too_new(s, f)));
        (self.findings.iter())
            .filter(|f| {
                f.made == Made::Built || !(carried.contains(&like(f)) || (form && too_new(self, f)))
            })
            .collect()
    }

    /// The findings an incremental update answers for, given `before`, the
    /// report of the revision it updates, best checked at this file's
    /// version ([`Options::version`]): every finding in a [`Made::Built`]
    /// object, and in a [`Made::Merged`] object or the trailer those that
    /// the object of the same number, or the trailer, had no like finding
    /// in before, alike as [`Report::beyond`] has them. An update keeps its
    /// objects' numbers, so a fault is carried only from the object it was
    /// in. It leaves the revisions before it as they were, so a finding in
    /// an earlier revision's trailer ([`Finding::revision`]) is carried by
    /// a like one in any of `before`'s trailers; one in the newest trailer
    /// only by one in `before`'s newest, so that a fault the update brings
    /// back, which the revision before it had mended, is the update's.
    #[must_use]
    pub fn since<'a>(&'a self, before: &Report) -> Vec<&'a Finding> {
        let carried: HashSet<_> = (before.findings.iter())
            .map(|f| (before.place(f), like(f)))
            .collect();
        (self.findings.iter())
            .filter(|f| {
                let like = like(f);
                let carried = match self.place(f) {
                    Place::Earlier => {
                        carried.contains(&(Place::Earlier, like.clone()))
                            || carried.contains(&(Place::Trailer, like))
                    }
                    place => carried.contains(&(place, like)),
                };
                f.made == Made::Built || !carried
            })
            .collect()
    }

    /// The findings a rewrite answers for, given `baseline`, the report of
    /// the file it rewrote, checked with [`Options::paths`] and best at this
    /// file's version: every finding in a [`Made::Built`] object, and in a
    /// [`Made::Merged`] object or the trailer those the baseline had no like
    /// finding at the same path for, alike as [`Report::beyond`] has them;
    /// or, where the baseline reached nothing at that path, as where a page
    /// moved, no like finding anywhere. A rewrite renumbers objects, but
    /// most stay where they were. A path from an object's number, an
    /// object stream's or an earlier revision's cross-reference stream's
    /// (`12 0 R/DecodeParms`), is no place a rewrite keeps, as it's the
    /// number it renumbers: a finding there is carried by a like one
    /// anywhere.
    #[must_use]
    pub fn by_path<'a>(&'a self, baseline: &Report) -> Vec<&'a Finding> {
        let at_path: HashSet<_> = (baseline.findings.iter())
            .map(|f| (f.path.as_str(), like(f)))
            .collect();
        let anywhere: HashSet<_> = baseline.findings.iter().map(like).collect();
        (self.findings.iter())
            .filter(|f| {
                let placed = baseline.paths.contains(&f.path) && !from_number(&f.path);
                let carried = match placed {
                    true => at_path.contains(&(f.path.as_str(), like(f))),
                    false => anywhere.contains(&like(f)),
                };
                f.made == Made::Built || !carried
            })
            .collect()
    }

    /// Whether `finding` is in a trailer as written: an earlier revision's,
    /// or the newest, in its cross-reference stream or in no object.
    fn in_trailer(&self, finding: &Finding) -> bool {
        finding.revision.is_some() || finding.object.is_none() || finding.object == self.trailer
    }

    /// Where `finding` is, as [`Report::since`] carries it.
    fn place(&self, finding: &Finding) -> Place {
        match (finding.revision, finding.object) {
            (Some(_), _) => Place::Earlier,
            (None, Some(id)) if Some(id) != self.trailer => Place::Object(id),
            (None, _) => Place::Trailer,
        }
    }
}

/// Where a finding is, as [`Report::since`] carries it: in an object, the
/// newest trailer, or an earlier revision's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Object(ObjectRef),
    Trailer,
    Earlier,
}

/// What a finding is, for [`Report::beyond`], [`Report::since`] and
/// [`Report::by_path`]: its table, key, rule and value, the value's
/// references' numbers aside, which a rewrite renumbers, and a reader's
/// finding's numbers aside, its offsets, and a content finding's, its
/// counts, offsets and lengths, and how many times its kind was found, but
/// an operator's name, `d0` not `d1`, in an operator's or operands', and
/// in either the digits of a character its quote escapes ([`escaped_digits`]),
/// `\u{1}` not `\u{2}`, which say what the file holds; a
/// tree finding's references' numbers and how many times its kind was
/// found; and a page tree, a viewer, an XMP, a color space, a font or a
/// linearization finding's numbers, and how many times its kind was found;
/// for a key that came in later than the file's version, any value, as its
/// value isn't what's wrong; for an object nothing reaches, the object
/// alone, as which object's reference to it is named follows the objects'
/// numbers and keys' order; and for an update that voids a linearization,
/// not which trailer's table it's in, a table's or a cross-reference
/// stream's, as each update chooses its own.
fn like(f: &Finding) -> (String, String, Rule, String) {
    let value = match f.rule {
        Rule::TooNew => String::new(),
        Rule::Reader => (escaped_digits(&f.value))
            .filter(|&(c, escaped)| escaped || !c.is_ascii_digit())
            .map(|(c, _)| c)
            .collect(),
        Rule::Tree => numberless(structure::uncounted(&f.value)),
        Rule::PageTree
        | Rule::Viewer
        | Rule::Xmp
        | Rule::ColorSpace
        | Rule::Font
        | Rule::Linearization
        | Rule::Updated => content::uncounted(f.rule, &f.value),
        rule if content::counted(rule, &f.key) => content::uncounted(rule, &f.value),
        _ => numberless(&f.value),
    };
    match f.rule {
        Rule::Unreached | Rule::Updated => ("-".to_string(), "-".to_string(), f.rule, value),
        _ => (f.table.clone(), f.key.clone(), f.rule, value),
    }
}

/// Each character of `value`, and whether it's a digit of an escape, the
/// `1b` of `\u{1b}`: a lower crate's quote of the file
/// ([`pdf_objects::fault::quote`]) writes a control or format character so,
/// as Rust's `{:?}` writes it, and `\\` for a `\`. [`like`] keeps such a
/// digit where it sets a value's numbers aside, as it says which character
/// the file holds, where a count or an offset says nothing of what's wrong.
fn escaped_digits(value: &str) -> impl Iterator<Item = (char, bool)> + '_ {
    /// Where the characters before leave off: outside an escape, or past
    /// its `\`, its `u`, or its `{` and any digits after it.
    #[derive(Clone, Copy)]
    enum Escape {
        Out,
        Backslash,
        U,
        Digits,
    }
    let mut escape = Escape::Out;
    value.chars().map(move |c| {
        let (next, escaped) = match (escape, c) {
            (Escape::Out, '\\') => (Escape::Backslash, false),
            (Escape::Backslash, 'u') => (Escape::U, false),
            (Escape::U, '{') => (Escape::Digits, false),
            (Escape::Digits, c) if c.is_ascii_hexdigit() => (Escape::Digits, true),
            _ => (Escape::Out, false),
        };
        escape = next;
        (c, escaped)
    })
}

/// The model's rules that say what's wrong at a key, which a fault told of
/// a file's part read again, only where the walk found nothing in its
/// object at its key, gives way to: a page tree's ([`Walk::structures`]), a
/// color space's and a font's ([`Walk::graphics`]).
const MODEL: [Rule; 8] = [
    Rule::Missing,
    Rule::Type,
    Rule::Value,
    Rule::Indirect,
    Rule::Direct,
    Rule::Special,
    Rule::Unresolved,
    Rule::Unlisted,
];

/// `source`'s file's version: its header's (1.4 when it has none that
/// reads), or its catalog's `/Version` when that's later. The trailer's
/// `/Root` is a reference, and it and the `/Version` are each read through
/// their chain of references, as ISO 32000-2 reads a value (7.3.10;
/// [`access::follow_non_null`], [`access::name_for_with`]).
#[must_use]
pub(crate) fn file_version_of(source: &dyn Source) -> Version {
    let header = source.header_version().unwrap_or(Version::new(1, 4));
    let catalog = (source.trailer().dict().get(b"Root"))
        .filter(|root| root.as_reference().is_some())
        .and_then(|root| access::follow_non_null(source, root).ok().flatten())
        .and_then(|catalog| catalog.object.as_dict())
        .and_then(|catalog| {
            let version = b"Version";
            access::name_for_with(source, catalog, None, version, Rules::Iso, &mut ())
                .ok()
                .flatten()
        })
        .and_then(Version::parse);
    header.max(catalog.unwrap_or(header))
}

/// A stream's data as a check reads it, where its decode
/// ([`Source::decoded_within`]) gave `error`: of a stream whose every fault
/// is that its Flate data's Adler-32 checksum doesn't match what it
/// decompressed to (pdf-filters' `Fault::Checksum`), which leaves nothing
/// out, the data whole, as a viewer reads it. A check reads content and the
/// XMP packet so, past the checksum, which it finds of the stream as a
/// [`Rule::Reader`] finding; so a finding's bytes in such a stream
/// ([`Finding::at`]) are in what this gives.
///
/// # Errors
///
/// `error` itself, given back, where it isn't a decode's
/// ([`Error::Decode`](bytes::Error::Decode)), or a
/// fault besides the checksum is among its faults.
pub(crate) fn checksummed(error: bytes::Error) -> Result<Vec<u8>, bytes::Error> {
    match error {
        bytes::Error::Decode(cut)
            if !cut.faults.is_empty()
                && (cut.faults.iter()).all(|&(_, f)| f == pdf_filters::Fault::Checksum) =>
        {
            Ok(cut.data)
        }
        error => Err(error),
    }
}

/// What the check does with a kind of the reader's fault
/// ([`read_placement`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadPlacement {
    /// A [`Rule::Reader`] finding, in the reader's words. A fault that
    /// holds another crate's (the parser's, a filter's, a decryption's) is
    /// one kind, the held one's words in its value.
    Found,
    /// Not found: bytes before the header, which ISO 32000-2 allows
    /// (7.5.2), and which the reader reads past.
    Allowed,
    /// A [`Rule::Reader`] finding too, of a kind the reader tells only of
    /// a document that a decoder decrypted for it, which only tests give
    /// one: no check of a file's bytes finds it, so its code isn't among
    /// those a finding of a file can have ([`Code::all`]).
    Decoded,
    /// A kind no arm of [`read_placement`] names, which a test fails on:
    /// found, as [`ReadPlacement::Found`].
    Unplaced,
}

/// What the check does with `kind`, each kind of the reader's faults
/// named: one its list gains is [`ReadPlacement::Unplaced`] until it's
/// named here.
pub(crate) fn read_placement(kind: FaultKind) -> ReadPlacement {
    use FaultKind as K;
    match kind {
        K::HeaderAt => ReadPlacement::Allowed,
        K::EofNotAlone
        | K::AfterEof
        | K::EofFar
        | K::NoEof
        | K::NoHeader
        | K::Version
        | K::Loop
        | K::Sections
        | K::Section
        | K::StreamRows
        | K::XrefStm
        | K::Moved
        | K::Shifted
        | K::Members
        | K::Renumbered
        | K::StreamEnd
        | K::Unclosed
        | K::Earlier
        | K::InString
        | K::Entries
        | K::FreeRow
        | K::Rows
        | K::StreamEntries
        | K::Unlisted
        | K::ObjectZero
        | K::Taken
        | K::NoEncrypt
        | K::Unopened
        | K::NoId
        | K::Dictionary
        | K::Parse
        | K::Length
        | K::XrefLength
        | K::Decode
        | K::Decrypt
        | K::Inside
        | K::Strings => ReadPlacement::Found,
        K::Ciphertext | K::Undecrypted => ReadPlacement::Decoded,
        _ => ReadPlacement::Unplaced,
    }
}

/// The code of a finding of `kind` of the reader's faults: `reader/` and
/// the kind's name.
fn read_code(kind: FaultKind) -> Code {
    Code::kind(Rule::Reader, kind.name())
}

/// The code of a finding of `kind`, where the check of a file makes one
/// ([`read_placement`]).
pub(crate) fn found_read(kind: FaultKind) -> Option<Code> {
    let found = matches!(
        read_placement(kind),
        ReadPlacement::Found | ReadPlacement::Unplaced
    );
    found.then(|| read_code(kind))
}

/// The codes of the reader's kinds that only a document a decoder read for
/// it has ([`ReadPlacement::Decoded`]), which a check of one, as the
/// crate's tests make, may find beside those of a file's.
#[cfg(any(test, fuzzing))]
pub(crate) fn decoded_alone() -> impl Iterator<Item = Code> {
    let kinds = FaultKind::ALL.iter().copied();
    let decoded = kinds.filter(|&kind| read_placement(kind) == ReadPlacement::Decoded);
    decoded.map(read_code)
}

/// What the check does with one of what ISO 32000-2 keeps out of an
/// object stream, pdf-structure's list ([`packed_placement`]). The check
/// tells each itself, of an object stream's members, so nothing it does
/// turns on one's placement: it's what the codes a finding can have
/// ([`Code::all`]) are made from, and what the tests hold the list to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PackedPlacement {
    /// A [`Rule::Packed`] finding of a member the check tells is one, in
    /// the list's words for it.
    Found,
    /// A [`Rule::Packed`] finding in the checker's own words, which name
    /// the object stream whose `/Length` the member is, its code the
    /// rule's alone.
    Own,
    /// Never told: a generation other than 0, as an object in an object
    /// stream is read at generation 0, its entry having none (7.5.8.3).
    Unread,
    /// One no arm of [`packed_placement`] names, which a test fails on:
    /// the check doesn't look for it.
    Unplaced,
}

/// What the check does with `kind`, each of the list named: one it gains
/// is [`PackedPlacement::Unplaced`] until it's named here.
pub(crate) fn packed_placement(kind: KeptOut) -> PackedPlacement {
    match kind {
        KeptOut::Stream
        | KeptOut::Encryption
        | KeptOut::Linearization
        | KeptOut::Catalog
        | KeptOut::Page => PackedPlacement::Found,
        KeptOut::Length => PackedPlacement::Own,
        KeptOut::Generation => PackedPlacement::Unread,
        _ => PackedPlacement::Unplaced,
    }
}

/// The code of a finding of a member that's `kind` of what's kept out:
/// `packed/` and the kind's name.
fn packed_code(kind: KeptOut) -> Code {
    Code::kind(Rule::Packed, kind.name())
}

/// The code of a finding of `kind`, where the check makes one in the
/// list's words ([`packed_placement`]).
pub(crate) fn found_packed(kind: KeptOut) -> Option<Code> {
    (packed_placement(kind) == PackedPlacement::Found).then(|| packed_code(kind))
}

/// A member that's `kind` of what's kept out, as a [`Rule::Packed`]
/// finding says it: its code, and the list's words for it.
fn kept_out(kind: KeptOut) -> (Code, String) {
    #[cfg(any(test, fuzzing))]
    assert_eq!(packed_placement(kind), PackedPlacement::Found, "{kind:?}");
    (packed_code(kind), kind.to_string())
}

/// The fault the reader tells of a stream it decodes whose Flate data's
/// checksum doesn't match, in its words, which a check tells of a stream it
/// read past that ([`checksummed`]).
pub(crate) const CHECKSUM: Fault = Fault::Decode {
    filter: "FlateDecode",
    fault: pdf_filters::Fault::Checksum,
};

/// A file's objects as an earlier revision had them, as the predicates of
/// its trailer resolve a reference: the file's, where no later revision
/// lists the number, as none wrote it over or freed it; else what the
/// file's reading gives of the file as that revision was written
/// ([`Walk::reads`]), and where it gives none, none, and the evaluation
/// marked, which can't then be told, as what the revision had there isn't
/// read.
struct AsOf<'a> {
    source: &'a dyn Source,
    /// [`Walk::reads`].
    reads: Option<&'a dyn Reads>,
    /// [`Walk::written`].
    written: &'a HashMap<u32, usize>,
    /// Which revision, counted from the first as 1.
    revision: usize,
    /// Set when an object written over since is asked for and isn't read.
    marked: &'a Cell<bool>,
}

impl<'a> Resolve<'a> for AsOf<'a> {
    /// The file's object, or why it doesn't read, as the reading says of the
    /// last revision (`Unread::unreadable`): so a predicate that asks why,
    /// such as `fn:InNameTree`, can't tell of an earlier revision what it
    /// can't of the last.
    fn resolve(&self, id: ObjectId) -> Result<Option<&'a Object>, Unreadable> {
        if written_since(self.written, self.revision, id) {
            let earlier = (self.reads).and_then(|reads| reads.earlier(self.revision, id));
            if earlier.is_none() {
                self.marked.set(true);
            }
            return Ok(earlier);
        }
        match self.source.get(id) {
            Ok(object) => Ok(Some(object)),
            Err(unread) => unread.unreadable(id).map_or(Ok(None), Err),
        }
    }
}

/// Whether a revision after `revision` (counted from the first as 1) lists
/// `id`'s number, as `written` has them ([`Walk::written`]): then it wrote
/// the object over or freed it.
fn written_since(
    written: &HashMap<u32, usize>,
    revision: usize,
    ObjectId { number: n, .. }: ObjectId,
) -> bool {
    written.get(&n).is_some_and(|&last| last > revision)
}

/// What [`Walk::resolve`] doesn't come to an object through: a reference
/// it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gone {
    /// A reference to no object: one the file hasn't, or that doesn't
    /// read, whatever the reason, or one met again on the way, a loop of
    /// them; in an earlier revision's trailer, one written over or freed
    /// since that isn't read too.
    To(ObjectId),
    /// The first reference past a chain of [`HOPS`], which isn't followed:
    /// what the value comes to isn't known.
    Past(ObjectId),
}

impl Gone {
    /// The reference.
    fn id(self) -> ObjectId {
        match self {
            Gone::To(id) | Gone::Past(id) => id,
        }
    }
}

/// An earlier revision's trailer, held, to visit ([`Walk::revisions`]):
/// which revision it is, counted from the first as 1, its trailer, and what
/// its predicates are evaluated in.
struct Earlier<'a> {
    revision: usize,
    trailer: &'a Trailer,
    file: FileCx<'a, AsOf<'a>>,
}

/// The earlier revisions whose trailers `hold` holds, each counted from the
/// first as 1, with its trailer, the newest first: with every object held,
/// every one; else a cross-reference stream whose number `hold` names, as
/// merged, and never a table's, as a hold names what a writer wrote, and
/// `--last-update` the last revision's.
fn held_revisions<'s>(revisions: &'s [Revision], hold: &Hold) -> Vec<(usize, &'s Trailer)> {
    let Some((_, earlier)) = revisions.split_last() else {
        return Vec::new();
    };
    (earlier.iter().enumerate().rev())
        .filter(|(_, revision)| match (hold, revision.trailer.stream) {
            (Hold::All(_), _) => true,
            (Hold::Only(objects), Some(id)) => objects.contains_key(&id.own()),
            (Hold::Only(_), None) => false,
        })
        .map(|(i, revision)| (i + 1, &revision.trailer))
        .collect()
}

/// How many of `revisions`, the first first, come before the last after
/// the first whose numbers aren't known ([`Revision::numbers`]): what it
/// wrote over of theirs can't be told, so their trailers can't be checked,
/// nor what they name told. 0 where every one's are.
fn first_known(revisions: &[Revision]) -> usize {
    (1..revisions.len())
        .rev()
        .find(|&i| revisions[i].numbers.is_none())
        .unwrap_or(0)
}

/// Why an earlier revision's trailer held isn't checked, before a revision
/// whose numbers aren't known ([`first_known`]).
const UNTOLD: &str = "an earlier revision's trailer, before a revision whose numbers aren't known";

/// Why the earlier revisions' trailers of a file aren't checked, every
/// object held, when the reader read more than one cross-reference section
/// but kept no revisions: their numbers are more in all than it reads
/// entries ([`Reading::listable`](crate::bytes::Reading::listable)).
const UNKEPT: &str = "the earlier revisions' trailers, which the reader didn't keep";

/// An earlier revision's trailer, as `table`, not checked for `why`.
fn not_checked(table: &str, why: &str) -> Unchecked {
    Unchecked {
        column: "-",
        why: why.to_string(),
        table: table.to_string(),
        key: "-".to_string(),
    }
}

/// Each number a revision after the first lists, in use or free, with the
/// last that lists it, counted from the first as 1.
fn listed_last(revisions: &[Revision]) -> HashMap<u32, usize> {
    let mut last = HashMap::new();
    for (i, revision) in revisions.iter().enumerate().skip(1) {
        for &n in revision.numbers.iter().flatten() {
            last.insert(n, i + 1);
        }
    }
    last
}

/// What a predicate comes to where an evaluation in an earlier revision's
/// trailer met an object written over or freed since: it can't be told,
/// for `why`.
trait Untold {
    fn untold(why: String) -> Self;
}

impl Untold for Truth {
    fn untold(why: String) -> Truth {
        Truth::Unknown(why)
    }
}

impl Untold for Reference {
    fn untold(why: String) -> Reference {
        Reference::Unknown(why)
    }
}

impl Untold for Values {
    fn untold(why: String) -> Values {
        Values::Unknown(why)
    }
}

/// A SpecialCase's truth, and whether readers ignore its key.
impl Untold for (Truth, Option<Truth>) {
    fn untold(why: String) -> (Truth, Option<Truth>) {
        (Truth::Unknown(why), None)
    }
}

/// Why a check on an earlier revision's trailer isn't made, when it needs
/// an object a later revision wrote over or freed, which isn't read as
/// that revision had it.
pub(crate) const WRITTEN_OVER: &str = "an earlier revision's object, written over or freed since";

/// Why a check of an entry isn't made, when its value is a chain of
/// references past [`HOPS`], which the walk doesn't follow: ISO 32000-2
/// allows one (7.3.10), and what it comes to isn't known.
pub(crate) const CHAIN: &str = "a value through a chain of references past those followed";

/// A walk of one file.
struct Walk<'a> {
    source: &'a dyn Source,
    /// The model the walk reads ([`Options::model`]).
    model: &'static Model,
    /// The trailer as written (`trailer::`).
    trailer: &'a Dict,
    /// The cross-reference stream the trailer is, when it is one.
    trailer_id: Option<ObjectId>,
    version: Version,
    hold: &'a Hold,
    exempt: &'a [Exempt],
    /// Whether to record each held value's path.
    paths: bool,
    queue: VecDeque<Visit<'a>>,
    /// Indirect objects reached as a `_Universal` table, which fits
    /// anything, to visit as that once the queue is empty, unless one is
    /// reached as another table first; and which of them haven't been.
    later: VecDeque<Visit<'a>>,
    waiting: HashSet<ObjectId>,
    /// Each indirect object reached, with the table it was given; none for
    /// one with no table, a value of a simple type.
    reached: HashMap<ObjectId, Option<&'static str>>,
    /// The table and key each object was first seen referenced under in an
    /// object walked.
    referrers: HashMap<ObjectId, (&'static str, String)>,
    /// The objects referenced under keys the model doesn't list.
    under_unlisted: HashSet<ObjectId>,
    /// The objects a chain of references passed through on the walk's way
    /// to an object, to a reference that names none, or to one past
    /// [`HOPS`] of them, each only a reference ([`Walk::resolve`]): reached,
    /// as the object at its end is. And what a
    /// chain past [`HOPS`] goes on to, and what that refers to, in turn
    /// ([`Walk::beyond`]): the walk doesn't follow it, so what it would
    /// reach isn't known, and isn't found unreached.
    passed: RefCell<HashSet<ObjectId>>,
    /// The hint streams the file's linearization dictionary names by where
    /// they're written, which nothing refers to, and what they refer to
    /// ([`hint_streams`]).
    hint_streams: HashSet<ObjectId>,
    /// [`Options::one_table`].
    one_table: bool,
    /// [`Options::unlisted`].
    unlisted_findings: UnlistedIn,
    /// [`Options::deprecations`].
    deprecations: bool,
    /// [`Options::unused`].
    unused: bool,
    /// [`Options::departures`].
    departures: bool,
    /// [`Report::extensions`].
    extensions: &'a BTreeSet<String>,
    /// The keys only field tables list, not the widget's: a widget with
    /// one of them, or `/T`, is a field too.
    field_keys: Vec<&'static [u8]>,
    /// The other table each indirect object checked as two is checked as.
    also_of: HashMap<ObjectId, &'static str>,
    /// The tables each indirect object was reached again as, other than
    /// those it's checked as.
    again: HashMap<ObjectId, Vec<&'static Table>>,
    /// Each held indirect object's own keys found unlisted: the object,
    /// the key, its count, and its finding, if one was made.
    unlisted_in: Vec<(ObjectId, Vec<u8>, Unlisted, Option<usize>)>,
    /// What the predicates are evaluated in: the file's parts, and the name
    /// trees' keys, the structure tree's content items and the form's
    /// fields' names, as they read them.
    file: FileCx<'a, &'a dyn Source>,
    /// The earlier revisions' trailers held, the newest first, visited
    /// after the object streams ([`Walk::revisions`]).
    earlier: Vec<Earlier<'a>>,
    /// Each number a revision after the first lists, in use or free, with
    /// the last that lists it, counted from the first as 1: an earlier
    /// revision's object at that number was written over or freed since.
    /// Only where an earlier trailer is held, or names an encryption
    /// dictionary.
    written: &'a HashMap<u32, usize>,
    /// What the file's reading gives of each earlier revision's objects at
    /// those numbers, read from the file as it was written, where the
    /// check has one ([`check_with_reading`]).
    reads: Option<&'a dyn Reads>,
    /// Set when an evaluation in an earlier revision's trailer asks for an
    /// object written over or freed since that isn't read ([`AsOf`]).
    marked: &'a Cell<bool>,
    /// Which of [`Walk::earlier`] the walk is in the trailer of, while it
    /// visits it: a reference resolves to the object that revision had, a
    /// predicate is evaluated in its trailer, and it goes on to nothing
    /// indirect and marks nothing it refers to. None for the rest of the
    /// walk.
    revision: Option<usize>,
    /// The file's object streams, by number ([`Walk::object_streams`]),
    /// which [`Walk::packed`] looks in.
    containers: Vec<ObjectId>,
    /// What the walk reached that holds content, in the order it reached
    /// them, which [`Walk::content`] reads.
    holders: Vec<content::Holder<'a>>,
    /// Where the walk reached each resources dictionary, by where the
    /// source holds it, which [`Walk::content`] tells `unused` by.
    resources_at: HashMap<*const Object, content::Reached<'a>>,
    /// The streams whose data a pass read whole though its Flate checksum
    /// doesn't match ([`checksummed`]), of the units of content it read and
    /// the XMP packet, in the order first read, which [`Walk::read_as`]
    /// finds, each once.
    checksums: Vec<ObjectId>,
    /// What the page tree's walk by ISO's rules told, and where the walk by
    /// PDFium's parts from it, which [`Walk::structures`] finds in.
    page_tree: structure::PageTree<'a>,
    /// Where the walk first visited each object of the page tree as one of
    /// its tables, by number, and its root written in place, by none, which
    /// [`Walk::structures`] gives the page tree's findings the paths of.
    page_tree_at: HashMap<Option<ObjectId>, structure::Visited<'a>>,
    /// Each name and number tree's root the walk reached, in the order it
    /// reached them, which [`Walk::structures`] reads again.
    roots: Vec<structure::Root<'a>>,
    /// What the catalog's XMP packet told, read for the extensions the file
    /// declares, which [`Walk::structures`] finds in.
    packet: structure::Packet,
    /// Where the walk first visited the packet's stream, when it did so as
    /// `Metadata`: the path of the packet's findings.
    packet_at: Option<Rc<Trail<'a>>>,
    /// Each color space the walk reached as one of the model's color space
    /// tables in the newest revision, in the order it reached them, which
    /// [`Walk::graphics`] reads again.
    spaces: Vec<Graphic<'a>>,
    /// Where the walk first visited each object as one of the model's color
    /// space tables or of what a space holds, by number, which
    /// [`Walk::graphics`] gives what it finds in the object the path and
    /// table of.
    spaces_at: HashMap<ObjectId, Visited<'a>>,
    /// Each font the walk reached as one of the model's font tables in the
    /// newest revision, in the order it reached them, which
    /// [`Walk::graphics`] reads again.
    fonts: Vec<Graphic<'a>>,
    /// Where the walk first visited each object as one of the model's font
    /// tables or of what a font holds, by number, which [`Walk::graphics`]
    /// gives what it finds in the object the path and table of.
    fonts_at: HashMap<ObjectId, Visited<'a>>,
    /// Where the walk first visited each value written in place as one of
    /// the model's color space or font tables, or of what a space or a font
    /// holds, by the numbered object it's written in and its bytes, which
    /// [`Walk::graphics`] gives what it finds in the value the path and
    /// table of.
    parts_in: HashMap<(Option<ObjectId>, Span), Visited<'a>>,
    /// The fonts read before the walk, for which fonts have Latin
    /// characters, which [`Walk::graphics`] takes as read.
    fonts_read: fonts::Read,
    report: Report,
}

/// A color space or a font the walk reached ([`Walk::note_graphics`]),
/// which [`Walk::graphics`] reads again.
struct Graphic<'a> {
    /// The value it was reached as, as written.
    object: &'a Object,
    /// Its number, where it's an indirect object.
    id: Option<ObjectId>,
    /// The numbered object it is or is written in: none for a table's
    /// trailer.
    holder: Option<ObjectId>,
    /// The table it was reached as.
    table: &'static str,
    /// The walk's way to it.
    trail: Rc<Trail<'a>>,
}

/// Where the walk first visited an object as a color space or font table,
/// or one of what a space or a font holds ([`Walk::note_graphics`]).
struct Visited<'a> {
    /// The table.
    table: &'static str,
    /// The walk's way to it, the path of its findings.
    trail: Rc<Trail<'a>>,
}

/// A dictionary, stream or array to check, as a table.
struct Visit<'a> {
    object: &'a Object,
    /// The indirect object it is, or is in: none for a table's trailer.
    holder: Option<ObjectId>,
    table: &'static Table,
    trail: Rc<Trail<'a>>,
    /// How deeply it's nested in its holder, direct.
    depth: usize,
    /// Whether its table says only what kind of object it is: a
    /// `_Universal` one, or the plain `Stream` one a `_Universal` one links
    /// a stream to. No key is one such a table doesn't list.
    loose: bool,
    /// The other table a dictionary or stream is checked as too: a
    /// field's or its widget's, the two merged ([`Walk::merged`]), or what
    /// the other of its holder's two tables links its key to. Each key is
    /// checked against the row of each table that lists it, and is
    /// unlisted only if neither does.
    also: Option<&'static Table>,
}

impl<'a> Visit<'a> {
    /// The number of the indirect object it is, not one it's nested in:
    /// its holder's when it's that object; none for a direct object, and
    /// for a trailer that isn't a cross-reference stream.
    fn id(&self) -> Option<ObjectId> {
        self.holder.filter(|_| self.depth == 0)
    }

    /// The same visit as `table`, with this one's table the other.
    fn as_(&self, table: &'static Table) -> Visit<'a> {
        Visit {
            table,
            also: Some(self.table),
            trail: self.trail.clone(),
            ..*self
        }
    }
}

/// The walk's way to an object: each step's object, and how it was
/// reached from the one before.
struct Trail<'a> {
    up: Option<Rc<Trail<'a>>>,
    step: Step<'a>,
    object: &'a Object,
}

impl Drop for Trail<'_> {
    /// Unlinks the way back a step at a time, as far as no other trail
    /// shares it: dropped whole, a way as long as the file makes it (an
    /// outline's `/Next` siblings, a thread's beads) would drop
    /// recursively, a step deeper each, and overflow the stack.
    fn drop(&mut self) {
        let mut up = self.up.take();
        while let Some(trail) = up {
            up = match Rc::try_unwrap(trail) {
                Ok(mut trail) => trail.up.take(),
                Err(_) => None,
            };
        }
    }
}

/// How an object was reached from the one before it.
#[derive(Clone)]
enum Step<'a> {
    Trailer,
    /// An earlier revision's trailer, a table's, counted from the first as
    /// 1.
    Revision(usize),
    /// An object stream, or an earlier revision's cross-reference stream,
    /// from its number.
    Object(ObjectId),
    Key(&'a [u8]),
    Index(usize),
    /// A name or number tree's entry.
    Entry(String),
}

/// A value's type among its row's.
enum Typed {
    /// The type its row's `i`th is; and when the row allows it at the
    /// file's version only as deprecated, from which version.
    Is(usize, Option<Version>),
    /// Of a type its row allows only at other versions, or under an
    /// extension.
    Excluded(ArlType),
    Not,
}

/// What a value's row's PossibleValues for its type make of it.
enum Values {
    /// One of them; or any, none being listed.
    Allowed,
    /// One of them only as deprecated (`fn:Deprecated`), from this
    /// version.
    Deprecated(Version),
    /// None of them: those the file's version lets in, as the model
    /// writes them.
    Not(Vec<&'static str>),
    /// Not the value an `fn:RequiredValue` whose condition holds requires:
    /// that value, and the item, as the model writes it.
    Required(String, &'static str),
    /// It can't be told, for one of them that's a predicate that can't be
    /// ([`Truth::Unknown`]'s).
    Unknown(String),
}

/// Where an entry's key and value were written, the two together.
fn entry_at(entry: &Entry) -> Option<Span> {
    match (entry.key_at(), entry.value().at()) {
        (Some(key), Some(value)) => Some(Span::new(key.stream(), key.start(), value.end())),
        (key, value) => value.or(key),
    }
}

impl<'a> Walk<'a> {
    /// Visits what's queued, and what waits to be visited as a
    /// `_Universal` table once the queue is empty, unless it was reached
    /// as another meanwhile, until neither is left.
    fn run(&mut self) {
        loop {
            while let Some(visit) = self.queue.pop_front() {
                self.visit(visit);
            }
            let Some(visit) = self.later.pop_front() else {
                break;
            };
            if visit.holder.is_some_and(|id| self.waiting.remove(&id)) {
                self.visit(visit);
            }
        }
    }

    /// Queues each of the file's object streams ([`object_stream`]), by
    /// number, as `ObjectStream`, each from its own number: all marked
    /// reached before any is visited, so that an `/Extends` meets the one
    /// it names reached already. One the walk reached as another table
    /// stays that, reached again as this, as any object is.
    fn object_streams(&mut self) {
        let table = self
            .model
            .grammar()
            .table("ObjectStream")
            .expect("the model has the object streams' table");
        let source = self.source;
        for id in source.ids() {
            let Ok(object) = source.get(id) else {
                continue;
            };
            if !object_stream(object) {
                continue;
            }
            self.containers.push(id);
            if let Some(first) = self.reached.get(&id).copied().flatten() {
                if self.made(Some(id)).is_some() {
                    self.reached_again(id, first, table);
                }
                continue;
            }
            self.reached.insert(id, Some(table.name.as_str()));
            let trail = Rc::new(Trail {
                up: None,
                step: Step::Object(id),
                object,
            });
            self.queue.push_back(Visit {
                object,
                holder: Some(id),
                table,
                trail,
                depth: 0,
                loose: false,
                also: None,
            });
        }
    }

    /// Queues the file's linearization dictionary (ISO 32000-2, F.3.3) as
    /// `LinearizationParameterDict`, from its number: the object whose
    /// record starts first in the file's bytes ([`first_object`]), where
    /// it's a dictionary with `/Linearized` ([`linearization()`]). Nothing may
    /// refer to it, so the walk from the trailer reaches none. One the walk
    /// reached as another table stays that, reached again as this, as an
    /// object stream does. Any other dictionary with `/Linearized` isn't
    /// visited, nor unreached ([`left_out`]); nor are the hint streams this
    /// one names by where they're written ([`hint_streams`]).
    fn linearization_dictionary(&mut self) {
        let source = self.source;
        let Some((id, object)) = first_object(source) else {
            return;
        };
        if !linearization(object) {
            return;
        }
        self.hint_streams = hint_streams(source, object);
        let table = self
            .model
            .grammar()
            .table("LinearizationParameterDict")
            .expect("the model has the linearization dictionary's table");
        if let Some(first) = self.reached.get(&id).copied().flatten() {
            if self.made(Some(id)).is_some() {
                self.reached_again(id, first, table);
            }
            return;
        }
        self.reached.insert(id, Some(table.name.as_str()));
        let trail = Rc::new(Trail {
            up: None,
            step: Step::Object(id),
            object,
        });
        self.queue.push_back(Visit {
            object,
            holder: Some(id),
            table,
            trail,
            depth: 0,
            loose: false,
            also: None,
        });
    }

    /// Visits each earlier revision's trailer held ([`Walk::earlier`]), the
    /// newest first, as `FileTrailer`, or as `XRefStream` when it's a
    /// stream, as the newest is: a table's from `trailer K`, K its revision
    /// counted from the first, a cross-reference stream's from its number,
    /// each walked through what's direct in it before the next. A stream is
    /// marked reached where the file's object at its number is that stream,
    /// read where the section is; a newer object at the number stays as it
    /// was.
    fn revisions(&mut self) {
        let source = self.source;
        for i in 0..self.earlier.len() {
            let (revision, trailer) = (self.earlier[i].revision, self.earlier[i].trailer);
            let object = &trailer.object;
            let name = match object.value() {
                Value::Stream(_) => "XRefStream",
                _ => "FileTrailer",
            };
            let table = self
                .model
                .grammar()
                .table(name)
                .expect("the model has the trailers' tables");
            let step = match trailer.stream {
                Some(id) => {
                    let here = source.get(id).ok().and_then(|o| o.at());
                    if here.is_some() && here == object.at() {
                        self.reached.entry(id).or_insert(Some(table.name.as_str()));
                    }
                    Step::Object(id)
                }
                None => Step::Revision(revision),
            };
            let trail = Rc::new(Trail {
                up: None,
                step,
                object,
            });
            self.revision = Some(i);
            self.queue.push_back(Visit {
                object,
                holder: trailer.stream,
                table,
                trail,
                depth: 0,
                loose: false,
                also: None,
            });
            self.run();
            // Nothing asks for the revision's objects again.
            if let Some(reads) = self.reads {
                reads.done(revision);
            }
        }
        self.revision = None;
    }

    /// How the object `holder` was made, when it's held: the trailer as
    /// [`Made::Merged`], and an earlier revision's, which is visited only
    /// where it's held ([`held_revisions`]).
    fn made(&self, holder: Option<ObjectId>) -> Option<Made> {
        if self.revision.is_some() {
            return Some(Made::Merged);
        }
        match holder {
            None => Some(Made::Merged),
            Some(id) if Some(id) == self.trailer_id => Some(Made::Merged),
            Some(id) => match self.hold {
                Hold::All(made) => Some(*made),
                Hold::Only(objects) => objects.get(&id.own()).copied(),
            },
        }
    }

    /// Checks `v`'s keys or elements, and when it's held, that it has those
    /// its table requires and no key twice.
    fn visit(&mut self, v: Visit<'a>) {
        self.note_content(&v);
        self.note_structure(&v);
        self.note_graphics(&v);
        let made = self.made(v.holder);
        let also = v.also.map(|table| v.as_(table));
        if made.is_some() {
            *self.report.checked.entry(v.table.name.clone()).or_default() += 1;
            if let Some(also) = &also {
                *self
                    .report
                    .checked
                    .entry(also.table.name.clone())
                    .or_default() += 1;
                self.report.two_tables += 1;
            }
            if self.paths {
                self.report.paths.insert(v.trail.path());
            }
        }
        let parents = v.trail.parents();
        if let Some(dict) = v.object.as_dict() {
            let (keyed, also_keyed) = (
                self.model.rows(v.table),
                also.as_ref().map(|also| self.model.rows(also.table)),
            );
            for entry in dict.last_entries() {
                let at = At::Key(entry.key());
                let row = keyed.row(entry.key());
                let also = (also.as_ref().zip(also_keyed))
                    .map(|(also, keyed)| (also, keyed.row(entry.key())));
                let (raw, written) = (entry.value(), entry_at(entry));
                self.entry(&v, at, row, raw, written, made, &parents, also);
            }
            if let Some(made) = made {
                for twice in dict.duplicates() {
                    let key = String::from_utf8_lossy(twice.key()).into_owned();
                    let value = format!("{} (its key written again later)", render(twice.value()));
                    let table = &v.table.name;
                    self.find(
                        &v,
                        made,
                        Rule::Duplicate,
                        table,
                        &key,
                        value,
                        entry_at(twice),
                    );
                }
                let first = self.report.findings.len();
                self.required_keys(&v, dict, made, &parents);
                if let Some(also) = &also {
                    self.required_keys(also, dict, made, &parents);
                    self.once(first);
                }
            }
        } else if let Value::Array(array) = v.object.value() {
            let rows = self.array_rows(v.table, array);
            for (i, (value, row)) in array.iter().zip(rows).enumerate() {
                let at = At::Index(i);
                self.entry(&v, at, row, value, value.at(), made, &parents, None);
            }
            if let Some(made) = made {
                self.required_elements(&v, array.len(), made, &parents);
            }
        }
    }

    /// The rows `array`'s elements fall on in `table`, as TestGrammar's
    /// walk assigns them (`CParsePDF::parse_object`, ParseObjects.cpp): in
    /// order, round and round from the first row with a `*` (a repeating
    /// set's, or the wildcard); and where some rows aren't required, an
    /// element at or past the first of those that isn't of its type starts
    /// again from the first row with a `*`. None for an element past every
    /// row, which TestGrammar notes and checks no further.
    fn array_rows(&self, table: &'static Table, array: &[Object]) -> Vec<Option<&'static Row>> {
        let rows = &table.rows;
        let wildcard = rows
            .last()
            .filter(|row| row.key == "*")
            .map(|_| rows.len() - 1);
        let repeat = rows.iter().position(|row| row.key.contains('*'));
        let optional = rows.iter().position(|row| row.required != "TRUE");
        let mut next = 0;
        let mut assigned = Vec::with_capacity(array.len());
        for (i, element) in array.iter().enumerate() {
            let at = match (wildcard, repeat, optional) {
                (Some(wildcard), _, _) if i >= wildcard => wildcard,
                (_, Some(repeat), None) if next >= repeat && next < rows.len() => next,
                (_, Some(repeat), None) if next >= repeat => repeat,
                (_, Some(repeat), Some(optional)) if next >= optional => {
                    let fits = match &rows[optional].r#type[..] {
                        [ty] if ty.wraps.is_empty() => (self.resolve(element))
                            .is_ok_and(|(_, value)| self.matches(value, ty.item)),
                        _ => false,
                    };
                    if fits { next } else { repeat }
                }
                _ => next,
            };
            next = at + 1;
            assigned.push(rows.get(at));
        }
        assigned
    }

    /// The entry `raw` at `at` in `v`'s object, on `row` of its table, and
    /// on `also`'s row of the other table it's checked as, if any, written
    /// at `written`: checked against each row that lists it (a finding both
    /// make made once, as the first's), and followed to the tables they
    /// link to.
    #[allow(clippy::too_many_arguments)]
    fn entry(
        &mut self,
        v: &Visit<'a>,
        at: At<'a>,
        row: Option<&'static Row>,
        raw: &'a Object,
        written: Option<Span>,
        made: Option<Made>,
        parents: &[&'a Object],
        also: Option<(&Visit<'a>, Option<&'static Row>)>,
    ) {
        let key = at_str(at);
        let step = match at {
            At::Key(key) => Step::Key(key),
            At::Index(i) => Step::Index(i),
        };
        let (id, value) = match self.resolve(raw) {
            Ok(found) => found,
            Err(Gone::To(gone)) if self.written_since(gone) => {
                if let Some(made) = made {
                    self.unread(v, at, row, raw, written, made, parents, WRITTEN_OVER);
                }
                return;
            }
            Err(Gone::Past(_)) => {
                if let Some(made) = made {
                    self.unread(v, at, row, raw, written, made, parents, CHAIN);
                }
                return;
            }
            Err(Gone::To(gone)) => {
                if let Some(made) = made {
                    let value = format!("{gone} R");
                    let table = &v.table.name;
                    self.find(v, made, Rule::Unresolved, table, &key, value, written);
                }
                return;
            }
        };
        let (row, extension) = walked(v.table, row, &self.file);
        let also =
            (also).and_then(|(also, row)| Some((also, walked(also.table, row, &self.file).0?)));
        let (v, row, also) = match (row, also) {
            (Some(row), also) => (v, row, also),
            (None, Some((other, row))) => (other, row, None),
            (None, None) => {
                // Metadata streams may be anywhere from PDF 1.4 (ISO 32000-2
                // 14.3.2), and associated files from 2.0 (14.13), which
                // TestGrammar checks as such where the model has no row.
                let table = match (at, value.value()) {
                    (At::Key(b"Metadata"), Value::Stream(_)) => "Metadata",
                    (At::Key(b"AF"), Value::Array(_)) => "ArrayOfFileSpecifications",
                    _ => {
                        if let Some(made) = made {
                            let key = key.into_owned();
                            self.unlisted(v, at, key, extension, value, written, made);
                        }
                        if self.revision.is_none() {
                            each_reference(raw, |to| {
                                self.under_unlisted.insert(to);
                            });
                        }
                        return;
                    }
                };
                if made.is_some() {
                    self.report.keys += 1;
                }
                self.refer(raw, v.table, &key);
                let table = self
                    .model
                    .grammar()
                    .table(table)
                    .expect("the model has the table");
                self.reach(
                    v,
                    step,
                    (id, value),
                    &[self.model.rows(table)],
                    parents,
                    &[],
                );
                return;
            }
        };
        self.refer(raw, v.table, &key);
        // A dictionary's null entry is no entry (ISO 32000-2, 7.3.7), unless
        // its row allows null.
        let null = |row: &Row| row.r#type.iter().any(|t| t.item == ArlType::Null);
        if matches!((at, value.value()), (At::Key(_), Value::Null))
            && !null(row)
            && also.is_none_or(|(_, row)| !null(row))
        {
            return;
        }
        if made.is_some() {
            self.report.keys += 1;
        }
        let first = self.report.findings.len();
        let found = (raw, value);
        let typed = self.against(v, at, row, found, &key, written, made, parents);
        let also = also.map(|(also, row)| {
            let typed = self.against(also, at, row, found, &key, written, made, parents);
            (also, row, typed)
        });
        self.once(first);
        let found = (id, value);
        match (typed, also) {
            (Some(i), Some((also, other, Some(j)))) => {
                let links = match other.r#type[j].item {
                    ArlType::Array | ArlType::Dictionary | ArlType::Stream => {
                        self.links(also.table, other, j)
                    }
                    _ => Vec::new(),
                };
                self.follow(v, step, found, row, i, parents, &links);
            }
            (Some(i), _) => self.follow(v, step, found, row, i, parents, &[]),
            (None, Some((also, other, Some(j)))) => {
                self.follow(also, step, found, other, j, parents, &[]);
            }
            (None, _) => {}
        }
    }

    /// The entry `raw` at `at`, `v`'s held object's, on `row` of its table,
    /// written at `written`: a reference whose object isn't read, as `why`
    /// says: in an earlier revision's trailer, one to an object a later
    /// revision wrote over or freed, which isn't read as the revision had it
    /// (no reading of the file is given, or none of the revision is, or it
    /// doesn't read there, [`WRITTEN_OVER`]); or a chain of references past
    /// [`HOPS`], which isn't followed ([`CHAIN`]). What doesn't need the
    /// object is checked, the key's versions and whether it may be a
    /// reference (where the row's types ask the same); its type, and so all
    /// that follows from it, is counted as not made.
    #[allow(clippy::too_many_arguments)]
    fn unread(
        &mut self,
        v: &Visit<'a>,
        at: At<'a>,
        row: Option<&'static Row>,
        raw: &'a Object,
        written: Option<Span>,
        made: Made,
        parents: &[&'a Object],
        why: &str,
    ) {
        let key = at_text(at);
        let table = &v.table.name;
        let row = match walked(v.table, row, &self.file) {
            (Some(row), _) => row,
            (None, extension) => {
                self.unlisted(v, at, key, extension, raw, written, made);
                return;
            }
        };
        self.report.keys += 1;
        self.versions(v, made, row, &key, raw, written);
        let cells = &row.indirect_reference;
        match cells.split_first() {
            Some((cell, rest)) if rest.iter().all(|c| c == cell) => {
                match self.with_cx((v.id(), v.object), at, parents, None, |cx| {
                    predicate::reference(cell, cx)
                }) {
                    Reference::Direct => {
                        self.find(v, made, Rule::Direct, table, &key, render(raw), written);
                    }
                    Reference::Unknown(why) => {
                        self.unchecked("IndirectReference", why, table, &key)
                    }
                    _ => {}
                }
            }
            _ => self.unchecked("IndirectReference", why.to_string(), table, &key),
        }
        self.unchecked("Type", why.to_string(), table, &key);
    }

    /// The key or element at `at` of `v`'s object, `value`, that no row
    /// lists, counted by its kind of name, `extension`'s when an
    /// extension's row has it; in a built object (or as
    /// [`Options::unlisted`] says), unless `v`'s table says only what kind
    /// of object it is, or the key is exempt, a finding, but a name that's
    /// second or third class.
    #[allow(clippy::too_many_arguments)]
    fn unlisted(
        &mut self,
        v: &Visit<'a>,
        at: At<'a>,
        key: String,
        extension: Option<String>,
        value: &Object,
        written: Option<Span>,
        made: Made,
    ) {
        let class = match (extension, at) {
            (Some(name), _) => Class::Extension(name),
            (None, At::Key(key)) => Class::of(key),
            (None, At::Index(_)) => Class::Other,
        };
        let exempt = matches!(at, At::Key(key) if self.exempt(key));
        let mut finding = None;
        let held = match self.unlisted_findings {
            UnlistedIn::Built => made == Made::Built,
            UnlistedIn::All => true,
            UnlistedIn::Never => false,
        };
        if held && matches!(class, Class::Other | Class::Extension(_)) && !exempt && !v.loose {
            finding = Some(self.report.findings.len());
            let value = render(value);
            let table = &v.table.name;
            self.find(v, made, Rule::Unlisted, table, &key, value, written);
        }
        let unlisted = Unlisted {
            table: v.table.name.clone(),
            key,
            class,
        };
        // An indirect object's own key: unlisted only if no other table
        // it's reached as lists it either, which the walk's end tells. An
        // earlier revision's cross-reference stream is as it was, whatever
        // the file's object at its number is reached as now.
        if let (At::Key(name), Some(id), 0, false, None) =
            (at, v.holder, v.depth, self.one_table, self.revision)
        {
            (self.unlisted_in).push((id, name.to_vec(), unlisted.clone(), finding));
        }
        *self.report.unlisted.entry(unlisted).or_default() += 1;
    }

    /// `value` (`raw`, its references followed) at `at` in `v`'s object,
    /// written at `written`, checked against `row` when the object is
    /// held: its versions, its type, and the rules on a value of it. Its
    /// type among the row's, when it's of one the file's version lets in,
    /// to follow.
    #[allow(clippy::too_many_arguments)]
    fn against(
        &mut self,
        v: &Visit<'a>,
        at: At<'a>,
        row: &'static Row,
        (raw, value): (&'a Object, &'a Object),
        key: &str,
        written: Option<Span>,
        made: Option<Made>,
        parents: &[&'a Object],
    ) -> Option<usize> {
        let Some(made) = made else {
            return match self.typed(row, value) {
                Typed::Is(i, _) => Some(i),
                _ => None,
            };
        };
        self.versions(v, made, row, key, value, written);
        match self.typed(row, value) {
            Typed::Is(i, deprecated) => {
                let ty = row.r#type[i].item;
                if unknown_bytes(value, ty) {
                    let why = "the string's bytes".to_string();
                    self.unchecked("Type", why, &v.table.name, key);
                }
                if let Some(from) = deprecated {
                    let value = format!("{} ({} deprecated in {from})", render(value), ty.name());
                    let table = &v.table.name;
                    self.deprecated(v, made, table, key, value, written);
                }
                self.rules(v, at, made, row, i, (raw, value), written, parents);
                Some(i)
            }
            Typed::Excluded(ty) => {
                let value = format!(
                    "{} ({} isn't allowed at {})",
                    render(value),
                    ty.name(),
                    self.version
                );
                self.find(v, made, Rule::Type, &v.table.name, key, value, written);
                None
            }
            Typed::Not => {
                let value = render(value);
                self.find(v, made, Rule::Type, &v.table.name, key, value, written);
                None
            }
        }
    }

    /// Leaves out each finding from `first` on that one before it, from
    /// `first` on, makes but for its table: a rule of both tables an
    /// object is checked as, broken once.
    fn once(&mut self, first: usize) {
        let findings = &mut self.report.findings;
        let mut i = first + 1;
        while i < findings.len() {
            if findings[first..i].iter().any(|f| same(f, &findings[i])) {
                findings.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Whether `row`'s key or element, with `value` in a held object `v`,
    /// came in by the file's version (its SinceVersion; an extension's row
    /// never gets here) and isn't deprecated by it (its DeprecatedIn), as
    /// TestGrammar's `ArlVersion` reads the two (ArlVersion.cpp).
    fn versions(
        &mut self,
        v: &Visit,
        made: Made,
        row: &Row,
        key: &str,
        value: &Object,
        written: Option<Span>,
    ) {
        match self.file.since(&row.since_version) {
            Since::In(since) if since > self.version => {
                let value = format!("{} (since {since})", render(value));
                self.find(v, made, Rule::TooNew, &v.table.name, key, value, written);
            }
            Since::In(_) | Since::Extension(_) => {}
            Since::Unknown(why) => self.unchecked("SinceVersion", why, &v.table.name, key),
        }
        if let Some(from) = version(&row.deprecated_in)
            && from <= self.version
        {
            let value = format!("{} (deprecated in {from})", render(value));
            self.deprecated(v, made, &v.table.name, key, value, written);
        }
    }

    /// The rules on `raw` (`value`, its references followed) at `at` in
    /// the held object `v`, of its row's `i`th type: what its
    /// IndirectReference, PossibleValues and SpecialCase ask (TestGrammar's
    /// `check_everything`, ParseObjects.cpp, which asks only for indirect
    /// references; here direct values too).
    #[allow(clippy::too_many_arguments)]
    fn rules(
        &mut self,
        v: &Visit<'a>,
        at: At<'a>,
        made: Made,
        row: &'static Row,
        i: usize,
        (raw, value): (&'a Object, &'a Object),
        written: Option<Span>,
        parents: &[&'a Object],
    ) {
        let key = at_text(at);
        let table = &v.table.name;
        // A tree's IndirectReference is its values' (INTERNAL_GRAMMAR.md,
        // "Column 6 - IndirectReference"), which the model asks of none
        // but under an extension (a test says so): unread.
        if !matches!(row.r#type[i].item, ArlType::NameTree | ArlType::NumberTree) {
            let asked = self.with_cx((v.id(), v.object), at, parents, None, |cx| {
                predicate::reference(&row.indirect_reference[i], cx)
            });
            let referenced = matches!(raw.value(), Value::Ref(_));
            match asked {
                Reference::Indirect if !referenced && !value.is_null() => {
                    self.find(v, made, Rule::Indirect, table, &key, render(value), written);
                }
                Reference::Direct if referenced => {
                    self.find(v, made, Rule::Direct, table, &key, render(raw), written);
                }
                Reference::Unknown(why) => self.unchecked("IndirectReference", why, table, &key),
                _ => {}
            }
        }
        match self.with_cx((v.id(), v.object), at, parents, Some(v.table), |cx| {
            self.values(row, i, value, cx)
        }) {
            Values::Allowed => {}
            Values::Deprecated(from) => {
                let value = format!("{} (deprecated in {from})", render(value));
                self.deprecated(v, made, table, &key, value, written);
            }
            Values::Not(listed) => {
                let value = format!("{} (not one of {})", render(value), listed.join(", "));
                self.find(v, made, Rule::Value, table, &key, value, written);
            }
            Values::Required(required, item) => {
                let value = format!("{} (not {required}, as {item} requires)", render(value));
                self.find(v, made, Rule::Value, table, &key, value, written);
            }
            Values::Unknown(why) => self.unchecked("PossibleValues", why, table, &key),
        }
        let special = &row.special_case[i];
        if !special.is_empty() {
            let (holds, ignored) =
                self.with_cx((v.id(), v.object), at, parents, Some(v.table), |cx| {
                    (
                        predicate::holds_fully(special, cx),
                        predicate::ignored(special, cx),
                    )
                });
            if ignored == Some(Truth::True) {
                *self
                    .report
                    .ignored
                    .entry((table.clone(), key.clone()))
                    .or_default() += 1;
            }
            match holds {
                Truth::True => {}
                Truth::False => {
                    let value = format!("{} ({special})", render(value));
                    self.find(v, made, Rule::Special, table, &key, value, written);
                }
                Truth::Unknown(why) => self.unchecked("SpecialCase", why, table, &key),
            }
        }
    }

    /// Notes that `raw`, when it's a reference, was seen under `key` of
    /// an object walked as `table`; not in an earlier revision's trailer,
    /// which marks nothing it refers to.
    fn refer(&mut self, raw: &Object, table: &'static Table, key: &str) {
        if self.revision.is_some() {
            return;
        }
        if let Value::Ref(to) = *raw.value() {
            (self.referrers.entry(to)).or_insert_with(|| (table.name.as_str(), key.to_string()));
        }
    }

    /// Goes on from `found`, the entry at `step` of `v`'s object (and the
    /// number of the object it's in), of its row's `i`th type: to the
    /// table of its links it fits best (and of `also`, the other table's
    /// row's links, if another), or through its tree. From an earlier
    /// revision's trailer, to nothing indirect, and marking nothing.
    #[allow(clippy::too_many_arguments)]
    fn follow(
        &mut self,
        v: &Visit<'a>,
        step: Step<'a>,
        found: (Option<ObjectId>, &'a Object),
        row: &'static Row,
        i: usize,
        parents: &[&'a Object],
        also: &[&'static Rows],
    ) {
        if self.revision.is_some() && found.0.is_some() {
            return;
        }
        match row.r#type[i].item {
            ArlType::NameTree | ArlType::NumberTree => self.tree(v, step, found, row, i, parents),
            ArlType::Array | ArlType::Dictionary | ArlType::Stream => {
                let links = self.links(v.table, row, i);
                self.reach(v, step, found, &links, parents, also)
            }
            _ => {
                if let (Some(id), _) = found {
                    self.reached.entry(id).or_insert(None);
                }
            }
        }
    }

    /// The tables of the links of `row`'s `i`th type, `row` one of
    /// `table`'s, that their version predicates let in at the file's
    /// version; all of them when those let in none, as TestGrammar's walk
    /// always takes all (its `get_full_linkset`).
    fn links(&self, table: &'static Table, row: &'static Row, i: usize) -> Vec<&'static Rows> {
        let (links, tables) = (&row.link[i], self.model.rows(table).links(row, i));
        let allowed: Vec<&'static Rows> = (links.iter().zip(tables))
            .filter(|(l, _)| {
                predicate::gate(&l.wraps, self.version, self.extensions) != Gate::Excluded
            })
            .map(|(_, &table)| table)
            .collect();
        if allowed.is_empty() {
            tables.to_vec()
        } else {
            allowed
        }
    }

    /// Goes on to `found`, a dictionary, stream or array at `step` from
    /// `from`'s object (with its number, when it's an indirect object), as
    /// the table of `links` it fits best: queued, unless it was reached
    /// already or is nested past [`NESTING`]. An indirect object reached as
    /// a `_Universal` table waits for the queue to empty, and reached as
    /// another table meanwhile, is queued as that. Unless
    /// [`Options::one_table`], it's checked as two tables at once when the
    /// table of `also` it fits best is another, or when it's a field and
    /// its widget merged ([`Walk::merged`]). From an earlier revision's
    /// trailer, an indirect object isn't gone on to, nor marked.
    fn reach(
        &mut self,
        from: &Visit<'a>,
        step: Step<'a>,
        (id, value): (Option<ObjectId>, &'a Object),
        links: &[&'static Rows],
        parents: &[&'a Object],
        also: &[&'static Rows],
    ) {
        if self.revision.is_some() && id.is_some() {
            return;
        }
        let held = self.made(id.or(from.holder)).is_some();
        let first = id.and_then(|id| self.reached.get(&id).copied().flatten());
        let waiting = id.is_some_and(|id| self.waiting.contains(&id));
        if first.is_some() && !held && !waiting {
            return;
        }
        let mut up = Vec::with_capacity(PARENTS);
        up.push(from.object);
        up.extend(parents.iter().take(PARENTS - 1));
        let Some((table, tie)) = self.choose((id, value), links, &up) else {
            if held && id.is_none_or(|id| !self.reached.contains_key(&id)) {
                self.report.no_table += 1;
            }
            if let Some(id) = id {
                self.reached.entry(id).or_insert(None);
            }
            return;
        };
        if let (Some(first), Some(id)) = (first, id) {
            // Reached as a `_Universal` table and not visited yet, it's this
            // one's instead. TestGrammar visits it as the first table, and
            // doesn't count `_Universal` ones, which fit anything.
            let instead = waiting && !universal(&table.name);
            if !instead {
                self.reached_again(id, first, table);
                return;
            }
            self.waiting.remove(&id);
        }
        // Only a dictionary or stream is checked as two tables at once.
        let dict = matches!(value.value(), Value::Dict(_) | Value::Stream(_));
        let also = match dict && !self.one_table && !universal(&table.name) {
            false => None,
            true => (self.choose((id, value), also, &up))
                .map(|(also, _)| also)
                .filter(|also| also.name != table.name && !universal(&also.name))
                .or_else(|| self.merged((id, value), table, &up)),
        };
        if tie && held {
            self.report.ties += 1;
        }
        let trail = Rc::new(Trail {
            up: Some(from.trail.clone()),
            step,
            object: value,
        });
        let loose =
            universal(&table.name) || (universal(&from.table.name) && table.name == "Stream");
        let visit = match id {
            Some(id) => {
                self.reached.insert(id, Some(table.name.as_str()));
                if let Some(also) = also {
                    self.also_of.insert(id, also.name.as_str());
                }
                Visit {
                    object: value,
                    holder: Some(id),
                    table,
                    trail,
                    depth: 0,
                    loose,
                    also,
                }
            }
            None if from.depth < NESTING => Visit {
                object: value,
                holder: from.holder,
                table,
                trail,
                depth: from.depth + 1,
                loose,
                also,
            },
            None => {
                if held {
                    self.report.truncated += 1;
                }
                return;
            }
        };
        match id {
            Some(id) if universal(&table.name) => {
                self.waiting.insert(id);
                self.later.push_back(visit);
            }
            _ => self.queue.push_back(visit),
        }
    }

    /// `id`, a held object reached first as `first`, reached again as
    /// `table`: counted in [`Report::two_contexts`] when that's another
    /// table, neither `_Universal` nor the other it's checked as, and kept
    /// among those it was reached again as, for [`Walk::excuse`] (unless
    /// [`Options::one_table`]).
    fn reached_again(&mut self, id: ObjectId, first: &'static str, table: &'static Table) {
        if first != table.name
            && self.also_of.get(&id) != Some(&table.name.as_str())
            && !universal(first)
            && !universal(&table.name)
        {
            self.report.two_contexts += 1;
            if !self.one_table {
                let again = self.again.entry(id).or_default();
                if !again.iter().any(|t| t.name == table.name) {
                    again.push(table);
                }
            }
        }
    }

    /// The other table `object`, reached as `table`, is checked as too
    /// when it's a field and its widget merged in one dictionary (ISO
    /// 32000-2 12.5.6.19; and a dictionary without `/T` under a field is
    /// another of the field's, which differs from it only in how it looks,
    /// 12.7.4.2). A widget is a field too when it has `/T`, its partial
    /// name, or a key only field tables list ([`Walk::field_keys`]): as the
    /// field table [`Walk::field_table`] says. A field whose `/Subtype` is
    /// `/Widget` is a widget too. The model's widget table lists the keys
    /// all fields have, but not a field type's (`/FT`, `/V`, `/DA`...); a
    /// field's tables, none of a widget's. `id` is the indirect object
    /// `object` is, when it's one.
    fn merged(
        &self,
        (id, object): (Option<ObjectId>, &'a Object),
        table: &'static Table,
        parents: &[&'a Object],
    ) -> Option<&'static Table> {
        let Value::Dict(dict) = object.value() else {
            return None;
        };
        if table.name == "AnnotWidget" {
            let field = self.present(dict.get(b"T"))
                || (self.field_keys.iter()).any(|key| self.present(dict.get(key)));
            return field.then(|| self.field_table((id, object), dict, parents));
        }
        let subtype = (dict.get(b"Subtype").and_then(|o| self.resolve(o).ok()))
            .and_then(|(_, o)| o.as_name());
        (FIELDS.contains(&table.name.as_str()) && subtype == Some(b"Widget")).then(|| {
            self.model
                .grammar()
                .table("AnnotWidget")
                .expect("the model has the widget's table")
        })
    }

    /// The field table `object`, `dict`, is checked as: the one its field
    /// type, `/FT`, says, and a button's flags, `/Ff` (ISO 32000-2 Tables
    /// 226 and 227: bit 17 a push button, else bit 16 a radio button, else
    /// a checkbox), each its own or inherited; else the field table it
    /// fits best. `id` is the indirect object it is, when it's one.
    fn field_table(
        &self,
        (id, object): (Option<ObjectId>, &'a Object),
        dict: &'a Dict,
        parents: &[&'a Object],
    ) -> &'static Table {
        let ff = (self.inheritable(dict, b"Ff").and_then(Object::as_integer))
            .and_then(|ff| {
                (u32::try_from(ff).ok()).or_else(|| i32::try_from(ff).ok().map(i32::cast_unsigned))
            })
            .unwrap_or(0);
        let name = match self.inheritable(dict, b"FT").and_then(Object::as_name) {
            Some(b"Tx") => Some("FieldTx"),
            Some(b"Ch") => Some("FieldChoice"),
            Some(b"Sig") => Some("FieldSig"),
            Some(b"Btn") if ff & 1 << 16 != 0 => Some("FieldBtnPush"),
            Some(b"Btn") if ff & 1 << 15 != 0 => Some("FieldBtnRadio"),
            Some(b"Btn") => Some("FieldBtnCheckbox"),
            _ => None,
        };
        let table = |name| {
            self.model
                .grammar()
                .table(name)
                .expect("the model has the field tables")
        };
        match name {
            Some(name) => table(name),
            None => {
                let fields: Vec<&'static Rows> =
                    FIELDS.map(|name| self.model.rows(table(name))).into();
                (self.choose((id, object), &fields, parents)).map_or(table("Field"), |(t, _)| t)
            }
        }
    }

    /// The table of `links` that `object` fits best, and whether another
    /// fit as well, the first of them taken; none when there are none.
    /// TestGrammar's `recommended_link_for_object` (ParseObjects.cpp),
    /// ported: see [`Walk::score`]. `id` is the indirect object `object`
    /// is, when it's one.
    fn choose(
        &self,
        (id, object): (Option<ObjectId>, &'a Object),
        links: &[&'static Rows],
        parents: &[&'a Object],
    ) -> Option<(&'static Table, bool)> {
        // Where TestGrammar scores an array against a dictionary's table
        // too, and one as long as the table has rows took it (a structure
        // parent tree's array of 19, a structure element's 19 rows), only
        // the tables of the object's kind are scored, when there are any.
        let fitting: Vec<&'static Rows> = (links.iter().copied())
            .filter(|keyed| fits(object, keyed))
            .collect();
        let links = if fitting.is_empty() { links } else { &fitting };
        if let [only] = links {
            return Some((only.table(), false));
        }
        let mut best: Option<(&'static Table, i32)> = None;
        let mut tie = false;
        for &keyed in links {
            let (table, score) = (keyed.table(), self.score((id, object), keyed, parents));
            #[cfg(any(test, fuzzing))]
            assert_eq!(
                score,
                self.score_by_rows((id, object), table, parents),
                "{}: the score as each row's key is looked up",
                table.name
            );
            match best {
                Some((_, least)) if score > least => {}
                Some((_, least)) if score == least => tie = true,
                _ => {
                    best = Some((table, score));
                    tie = false;
                }
            }
        }
        best.map(|(table, _)| (table, tie))
    }

    /// How well `object` fits `table`, lower better (like golf): ported
    /// from `CParsePDF::recommended_link_for_object` in TestGrammar's
    /// `src/ParseObjects.cpp`, Copyright 2020-2022 PDF Association, Inc.,
    /// Apache-2.0 (pdf-arlington's `model/NOTICE.txt`), its weights kept.
    /// Each row's entry scores: a disambiguating key's (`Type`, `Subtype`,
    /// `S`, `Parent`, `TransformMethod`) value of an allowed type and
    /// value -80, an array's first element's -60 required or -20,
    /// another's -10 required or -4; a value it doesn't allow +10, +7 or
    /// +5, a type it doesn't +20, +3 or +1; a deprecated key's +8 more.
    /// All required entries good, -8 for each entry found; and -10 times
    /// the share of rows found. An array as long as the table has rows -20.
    ///
    /// Where its code departs from what its comments say, this follows
    /// the comments: the array bonus goes to tables without repeating or
    /// wildcard rows ("but not for wildcards or repeating sets", where its
    /// code tests that the last row has a `*`); and a key is deprecated
    /// when the file's version is at or past its DeprecatedIn (its
    /// `IsDeprecated` tests the reverse). A required entry that's absent
    /// scores nothing, as in its code, which works out whether an entry is
    /// required only for entries present and so never reaches the +12 its
    /// comment gives one: a key required and inherited (a field's `/DA`,
    /// from the form's) is absent from the right table's object. And a
    /// value it allows meets its row's SpecialCase too, where TestGrammar
    /// reads PossibleValues alone: button fields differ only in their
    /// `/Ff` bits, which the model checks in SpecialCase, and would tie,
    /// the push button taken. Both are read as the rules read them: what
    /// can't be told counts as allowed.
    fn score(
        &self,
        (id, object): (Option<ObjectId>, &'a Object),
        keyed: &'static Rows,
        parents: &[&'a Object],
    ) -> i32 {
        let table = keyed.table();
        let (dict, array) = match object.value() {
            Value::Dict(d) => (Some(d), None),
            Value::Stream(s) => (Some(&s.dict), None),
            Value::Array(a) => (None, Some(a)),
            _ => return 0,
        };
        // Each row's entry, the dictionary's entries walked once.
        let entries = dict.map(|dict| keyed.entries(dict));
        let rows = &table.rows;
        let mut score = 0;
        if let Some(array) = array
            && array.len() == rows.len()
            && rows.last().is_some_and(|row| !row.key.contains('*'))
        {
            score -= 20;
        }
        let mut found = 0;
        let mut bad = false;
        for (place, row) in rows.iter().enumerate() {
            let (at, entry) = match (&entries, array) {
                (Some(entries), _) => (At::Key(row.key.as_bytes()), entries.get(place)),
                (_, Some(array)) => match index(&row.key) {
                    Some(i) => (At::Index(i), array.get(i)),
                    None => continue,
                },
                (None, None) => return 0,
            };
            let entry = (entry.and_then(|e| self.resolve(e).ok()))
                .map(|(_, e)| e)
                .filter(|e| array.is_some() || !e.is_null());
            let Some(entry) = entry else {
                continue;
            };
            found += 1;
            let required = self
                .with_cx((id, object), at, parents, None, |cx| self.required(row, cx))
                == Truth::True;
            let decisive = matches!(row.key.as_str(), "Type" | "Subtype" | "S");
            let first = array.is_some() && row.key == "0";
            let typed = row.r#type.iter().position(|t| {
                (t.wraps.iter())
                    .all(|w| w.func != WrapFn::Extension || self.extensions.contains(&w.arg))
                    && self.matches(entry, t.item)
            });
            let Some(i) = typed else {
                score += if decisive {
                    20
                } else if first {
                    3
                } else {
                    1
                };
                bad |= required;
                continue;
            };
            let special = &row.special_case[i];
            let allowed = !matches!(
                self.with_cx((id, object), at, parents, Some(table), |cx| {
                    self.values(row, i, entry, cx)
                }),
                Values::Not(_)
            ) && (special.is_empty()
                || self.with_cx((id, object), at, parents, Some(table), |cx| {
                    predicate::holds_fully(special, cx)
                }) != Truth::False);
            if allowed {
                score += if decisive || matches!(row.key.as_str(), "Parent" | "TransformMethod") {
                    -80
                } else if first && required {
                    -60
                } else if first {
                    -20
                } else if required {
                    -10
                } else {
                    -4
                };
            } else {
                score += if decisive {
                    10
                } else if first {
                    7
                } else {
                    5
                };
                bad |= required;
            }
            if version(&row.deprecated_in).is_some_and(|v| self.version >= v) {
                score += 8;
            }
        }
        if !bad {
            score -= 8 * found;
        }
        score + (-10.0 * f64::from(found) / rows.len() as f64) as i32
    }

    /// [`Walk::score`] as it was first written, each row's entry looked up
    /// by its key in the dictionary: kept for the tests and the fuzz
    /// target, which hold the two to the same score at every table the
    /// walk chooses among.
    #[cfg(any(test, fuzzing))]
    fn score_by_rows(
        &self,
        (id, object): (Option<ObjectId>, &'a Object),
        table: &'static Table,
        parents: &[&'a Object],
    ) -> i32 {
        let rows = &table.rows;
        let (dict, array) = match object.value() {
            Value::Dict(d) => (Some(d), None),
            Value::Stream(s) => (Some(&s.dict), None),
            Value::Array(a) => (None, Some(a)),
            _ => return 0,
        };
        let mut score = 0;
        if let Some(array) = array
            && array.len() == rows.len()
            && rows.last().is_some_and(|row| !row.key.contains('*'))
        {
            score -= 20;
        }
        let mut found = 0;
        let mut bad = false;
        for row in rows {
            let (at, entry) = match (dict, array) {
                (Some(dict), _) => {
                    let key = row.key.as_bytes();
                    (At::Key(key), dict.get(key))
                }
                (_, Some(array)) => match index(&row.key) {
                    Some(i) => (At::Index(i), array.get(i)),
                    None => continue,
                },
                (None, None) => return 0,
            };
            let entry = (entry.and_then(|e| self.resolve(e).ok()))
                .map(|(_, e)| e)
                .filter(|e| array.is_some() || !e.is_null());
            let Some(entry) = entry else {
                continue;
            };
            found += 1;
            let required = self
                .with_cx((id, object), at, parents, None, |cx| self.required(row, cx))
                == Truth::True;
            let decisive = matches!(row.key.as_str(), "Type" | "Subtype" | "S");
            let first = array.is_some() && row.key == "0";
            let typed = row.r#type.iter().position(|t| {
                (t.wraps.iter())
                    .all(|w| w.func != WrapFn::Extension || self.extensions.contains(&w.arg))
                    && self.matches(entry, t.item)
            });
            let Some(i) = typed else {
                score += if decisive {
                    20
                } else if first {
                    3
                } else {
                    1
                };
                bad |= required;
                continue;
            };
            let special = &row.special_case[i];
            let allowed = !matches!(
                self.with_cx((id, object), at, parents, Some(table), |cx| {
                    self.values(row, i, entry, cx)
                }),
                Values::Not(_)
            ) && (special.is_empty()
                || self.with_cx((id, object), at, parents, Some(table), |cx| {
                    predicate::holds_fully(special, cx)
                }) != Truth::False);
            if allowed {
                score += if decisive || matches!(row.key.as_str(), "Parent" | "TransformMethod") {
                    -80
                } else if first && required {
                    -60
                } else if first {
                    -20
                } else if required {
                    -10
                } else {
                    -4
                };
            } else {
                score += if decisive {
                    10
                } else if first {
                    7
                } else {
                    5
                };
                bad |= required;
            }
            if version(&row.deprecated_in).is_some_and(|v| self.version >= v) {
                score += 8;
            }
        }
        if !bad {
            score -= 8 * found;
        }
        score + (-10.0 * f64::from(found) / rows.len() as f64) as i32
    }

    /// Walks the name or number tree `root` (with its number, when it's an
    /// indirect object), the value of `row`'s key at `step` from `from`'s
    /// object, of the row's `i`th type: each node through its `/Kids`, its
    /// `/Names` or `/Nums` pairs' values as the table of the type's links
    /// they fit best, as TestGrammar's `parse_name_tree` and
    /// `parse_number_tree` do. A node that breaks ISO 32000-2 7.9.6 or
    /// 7.9.7 is a [`Rule::Tree`] finding. Each node is held, and found in,
    /// as the object it's written in: its own, or for a kid written in place,
    /// its parent's, which is the root's holder only for a kid of a root
    /// written there.
    fn tree(
        &mut self,
        from: &Visit<'a>,
        step: Step<'a>,
        (id, root): (Option<ObjectId>, &'a Object),
        row: &'static Row,
        i: usize,
        parents: &[&'a Object],
    ) {
        let ty = row.r#type[i].item;
        let links = self.links(from.table, row, i);
        let (entries, names): (&[u8], _) = match ty {
            ArlType::NameTree => (b"Names", true),
            _ => (b"Nums", false),
        };
        let mut up = Vec::with_capacity(PARENTS);
        up.push(from.object);
        up.extend(parents.iter().take(PARENTS - 1));
        let depth = if id.is_some() { 0 } else { from.depth + 1 };
        // Each node with the object it's written in.
        let mut nodes = vec![(root, id, id.or(from.holder), depth, true)];
        while let Some((node, node_id, holder, depth, is_root)) = nodes.pop() {
            if let Some(n) = node_id {
                // An earlier revision's trailer goes on to nothing indirect.
                if self.revision.is_some() || self.reached.get(&n).copied().flatten().is_some() {
                    continue;
                }
                self.reached.insert(n, Some(ty.name()));
            }
            let Value::Dict(dict) = node.value() else {
                continue;
            };
            let here = Visit {
                object: node,
                holder,
                table: from.table,
                trail: Rc::new(Trail {
                    up: Some(from.trail.clone()),
                    step: step.clone(),
                    object: node,
                }),
                depth,
                loose: from.loose,
                also: None,
            };
            if is_root {
                self.note_root(&here, names, &row.key);
            }
            let made = self.made(here.holder);
            // What's wrong with the node, as a tree finding unless said; and
            // how many of its values are through a chain of references past
            // those followed, which can't be checked.
            let mut wrong = Vec::new();
            let mut past = 0;
            let gone = |what: &str, id: ObjectId| {
                (Rule::Unresolved, format!("its {what} is {id} R, no object"))
            };
            if made.is_some() {
                *self
                    .report
                    .checked
                    .entry(ty.name().to_string())
                    .or_default() += 1;
                let has = |k: &[u8]| dict.get(k).is_some_and(|o| !o.is_null());
                let entries_name = String::from_utf8_lossy(entries);
                let (kids, leaves, limits) = (has(b"Kids"), has(entries), has(b"Limits"));
                if is_root && !kids && !leaves {
                    let what = format!("a root with neither /Kids nor /{entries_name}");
                    wrong.push((Rule::Tree, what));
                }
                if kids && leaves {
                    let what = format!("a node with both /Kids and /{entries_name}");
                    wrong.push((Rule::Tree, what));
                }
                if is_root && limits {
                    wrong.push((Rule::Tree, "a root with /Limits".to_string()));
                }
                if !is_root && !limits {
                    let what = "a node under the root without /Limits".to_string();
                    wrong.push((Rule::Tree, what));
                }
            }
            if let Some(raw) = dict.get(entries) {
                self.refer(raw, from.table, &row.key);
                match self.resolve(raw).map(|(_, o)| o.value()) {
                    Ok(Value::Array(pairs)) => {
                        for (k, pair) in pairs.chunks(2).enumerate() {
                            let (label, value) = match pair {
                                [label, value] => (label, value),
                                _ => {
                                    let what = format!("its last key, [{}], has no value", 2 * k);
                                    wrong.push((Rule::Tree, what));
                                    continue;
                                }
                            };
                            let label = match self.resolve(label).map(|(_, o)| o.value()) {
                                Ok(Value::String(s, _)) if names => {
                                    s.text().unwrap_or_else(|| "…".to_string())
                                }
                                Ok(Value::Integer(n)) if !names => n.to_string(),
                                _ => {
                                    let kind = if names { "a string" } else { "an integer" };
                                    let what = format!("its key [{}] isn't {kind}", 2 * k);
                                    wrong.push((Rule::Tree, what));
                                    continue;
                                }
                            };
                            self.refer(value, from.table, &row.key);
                            match self.resolve(value) {
                                Ok((vid, v))
                                    if matches!(
                                        v.value(),
                                        Value::Dict(_) | Value::Stream(_) | Value::Array(_)
                                    ) =>
                                {
                                    self.reach(
                                        &here,
                                        Step::Entry(label),
                                        (vid, v),
                                        &links,
                                        &up,
                                        &[],
                                    )
                                }
                                // The key as the path shows it, by its
                                // first bytes: a file's key is any length.
                                Ok((vid, v)) => {
                                    if !links.is_empty() {
                                        let what = format!(
                                            "its {} is {}, of no table",
                                            word(label.as_bytes()),
                                            render(v)
                                        );
                                        wrong.push((Rule::Tree, what));
                                    }
                                    if let Some(vid) = vid.filter(|_| self.revision.is_none()) {
                                        self.reached.entry(vid).or_insert(None);
                                    }
                                }
                                Err(Gone::To(to)) => {
                                    wrong.push(gone(&word(label.as_bytes()), to));
                                }
                                Err(Gone::Past(_)) => past += 1,
                            }
                        }
                    }
                    Ok(Value::Null) => {}
                    Ok(_) => {
                        let what =
                            format!("its /{} isn't an array", String::from_utf8_lossy(entries));
                        wrong.push((Rule::Tree, what));
                    }
                    Err(Gone::To(to)) => {
                        wrong.push(gone(&format!("/{}", String::from_utf8_lossy(entries)), to))
                    }
                    Err(Gone::Past(_)) => past += 1,
                }
            }
            if let Some(raw) = dict.get(b"Kids") {
                self.refer(raw, from.table, &row.key);
                match self.resolve(raw).map(|(_, o)| o.value()) {
                    Ok(Value::Array(kids)) => {
                        for (i, kid) in kids.iter().enumerate() {
                            self.refer(kid, from.table, &row.key);
                            match self.resolve(kid) {
                                Ok((kid_id, kid)) if matches!(kid.value(), Value::Dict(_)) => {
                                    let depth = if kid_id.is_some() { 0 } else { depth + 1 };
                                    if depth <= NESTING {
                                        let kid_holder = kid_id.or(holder);
                                        nodes.push((kid, kid_id, kid_holder, depth, false));
                                    } else if made.is_some() {
                                        self.report.truncated += 1;
                                    }
                                }
                                Ok((_, other)) => {
                                    let what = format!(
                                        "its /Kids[{i}] is {}, not a dictionary",
                                        render(other)
                                    );
                                    wrong.push((Rule::Tree, what));
                                }
                                Err(Gone::To(to)) => {
                                    wrong.push(gone(&format!("/Kids[{i}]"), to));
                                }
                                Err(Gone::Past(_)) => past += 1,
                            }
                        }
                    }
                    Ok(Value::Null) => {}
                    Ok(_) => wrong.push((Rule::Tree, "its /Kids isn't an array".to_string())),
                    Err(Gone::To(to)) => wrong.push(gone("/Kids", to)),
                    Err(Gone::Past(_)) => past += 1,
                }
            }
            if let Some(made) = made {
                let table = &from.table.name;
                for (rule, what) in wrong {
                    self.find(&here, made, rule, table, &row.key, what, node.at());
                }
                for _ in 0..past {
                    self.unchecked("-", CHAIN.to_string(), table, &row.key);
                }
            }
        }
    }

    /// Whether `v`'s dictionary has each key its table requires, for an
    /// inheritable one on a `/Parent` if not on it.
    fn required_keys(&mut self, v: &Visit<'a>, dict: &'a Dict, made: Made, parents: &[&'a Object]) {
        let entries = self.model.rows(v.table).entries(dict);
        for (place, row) in v.table.rows.iter().enumerate() {
            // A wildcard is never required (INTERNAL_GRAMMAR.md, "Column 5
            // - Required").
            let key = row.key.as_bytes();
            if row.key.ends_with('*') || self.present(entries.get(place)) {
                continue;
            }
            match self.with_cx((v.id(), v.object), At::Key(key), parents, None, |cx| {
                self.required(row, cx)
            }) {
                Truth::True if row.inheritable && self.inherited(dict, key) => {}
                Truth::True => {
                    let (table, at) = (&v.table.name, v.object.at());
                    let absent = "absent".to_string();
                    self.find(v, made, Rule::Missing, table, &row.key, absent, at);
                }
                Truth::False => {}
                Truth::Unknown(why) => self.unchecked("Required", why, &v.table.name, &row.key),
            }
        }
    }

    /// Whether `v`'s array, `n` long, has each element its table requires:
    /// those before its repeating rows, and of its repeating rows, those
    /// of the last set it starts (or the first).
    fn required_elements(&mut self, v: &Visit<'a>, n: usize, made: Made, parents: &[&'a Object]) {
        let set = v.table.repeating().len();
        let first = v.table.rows.len() - set;
        for (p, row) in v.table.rows.iter().enumerate() {
            let i = if p < first {
                match row.key.parse::<usize>() {
                    Ok(i) => i,
                    // A wildcard is never required.
                    Err(_) => continue,
                }
            } else {
                let sets = n.saturating_sub(first).div_ceil(set).max(1);
                first + (sets - 1) * set + (p - first)
            };
            if i < n {
                continue;
            }
            match self.with_cx((v.id(), v.object), At::Index(i), parents, None, |cx| {
                self.required(row, cx)
            }) {
                Truth::True => {
                    let (table, at) = (&v.table.name, v.object.at());
                    let absent = "absent".to_string();
                    self.find(v, made, Rule::Missing, table, &row.key, absent, at);
                }
                Truth::False => {}
                Truth::Unknown(why) => self.unchecked("Required", why, &v.table.name, &row.key),
            }
        }
    }

    /// Whether `row`'s key is required where `cx` is: never before its
    /// SinceVersion, nor an extension's key (TestGrammar's
    /// `IsValidForPDFVersion`); else as its Required cell says.
    fn required(&self, row: &Row, cx: &Cx) -> Truth {
        match self.file.since(&row.since_version) {
            Since::In(v) if self.version >= v => predicate::required(&row.required, cx),
            _ => Truth::False,
        }
    }

    /// Whether an entry is there: not absent, and not null, which a
    /// dictionary's entry may be (ISO 32000-2, 7.3.7) through a reference
    /// too. A reference to no object is there, found unresolved.
    fn present(&self, entry: Option<&Object>) -> bool {
        match entry.map(|e| self.resolve(e)) {
            None => false,
            Some(Ok((_, o))) => !o.is_null(),
            Some(Err(_)) => true,
        }
    }

    /// Whether a `/Parent` up from `dict` has `key`. Or, for `/DA`, which
    /// only fields inherit, whether the interactive form dictionary has it:
    /// its `/DA` is the document-wide default (ISO 32000-2, 12.7.4, Table
    /// 224), where TestGrammar looks up the `/Parent`s alone.
    fn inherited(&self, dict: &'a Dict, key: &[u8]) -> bool {
        self.up(dict, |parent| self.present(parent.get(key)).then_some(()))
            .is_some()
            || key == b"DA" && (self.form()).is_some_and(|form| self.present(form.get(key)))
    }

    /// `dict`'s `key`, its references followed, else the nearest
    /// `/Parent`'s up from it that has it; null is none.
    fn inheritable(&self, dict: &'a Dict, key: &[u8]) -> Option<&'a Object> {
        let value = |dict: &'a Dict| {
            (dict.get(key).and_then(|o| self.resolve(o).ok()))
                .map(|(_, o)| o)
                .filter(|o| !o.is_null())
        };
        value(dict).or_else(|| self.up(dict, value))
    }

    /// The first of `f` of the `/Parent`s up from `dict` that's some: each
    /// once, and no more of them than the page tree's depth.
    fn up<T>(&self, dict: &'a Dict, mut f: impl FnMut(&'a Dict) -> Option<T>) -> Option<T> {
        let mut seen = HashSet::new();
        let mut at = dict;
        for _ in 0..PAGE_DEPTH {
            let (id, parent) = match at.get(b"Parent").map(|p| self.resolve(p)) {
                Some(Ok((id, parent))) => match parent.value() {
                    Value::Dict(parent) => (id, parent),
                    _ => break,
                },
                _ => break,
            };
            if let Some(id) = id
                && !seen.insert(id)
            {
                break;
            }
            if let Some(found) = f(parent) {
                return Some(found);
            }
            at = parent;
        }
        None
    }

    /// The interactive form dictionary: the catalog's `/AcroForm`.
    fn form(&self) -> Option<&'a Dict> {
        let dict = |o: &'a Object| self.resolve(o).ok()?.1.as_dict();
        let catalog = dict(self.trailer.get(b"Root")?)?;
        dict(catalog.get(b"AcroForm")?)
    }

    /// `value`'s type among `row`'s: the first it is that the file's
    /// version lets in, and not as deprecated if one is.
    fn typed(&self, row: &Row, value: &Object) -> Typed {
        let (mut deprecated, mut excluded) = (None, None);
        for (i, ty) in row.r#type.iter().enumerate() {
            if !self.matches(value, ty.item) {
                continue;
            }
            match predicate::gate(&ty.wraps, self.version, self.extensions) {
                Gate::Allowed => return Typed::Is(i, None),
                Gate::AllowedDeprecated(from) => {
                    deprecated.get_or_insert(Typed::Is(i, Some(from)));
                }
                Gate::Excluded => {
                    excluded.get_or_insert(Typed::Excluded(ty.item));
                }
            }
        }
        deprecated.or(excluded).unwrap_or(Typed::Not)
    }

    /// Whether `o` is of the type `ty`, as TestGrammar's `ArlVersion` tells
    /// (ArlVersion.cpp): an integer is an integer, a bitmask or a number,
    /// a string any string or a date, an array an array, a rectangle or a
    /// matrix, and a dictionary a dictionary or a tree. Refined as the
    /// model's types are (INTERNAL_GRAMMAR.md, "Column 2 - Type"): a
    /// rectangle is four numbers and a matrix six (ISO 32000-2 7.9.5 and
    /// 8.3.4), a string-ascii printable ASCII, and a date reads as
    /// [`is_date`] reads one. A string whose bytes the reader didn't give
    /// is taken to be what it may be ([`unknown_bytes`]).
    fn matches(&self, o: &Object, ty: ArlType) -> bool {
        use ArlType as T;
        match (o.value(), ty) {
            (Value::Integer(_), T::Integer | T::Bitmask | T::Number)
            | (Value::Real(_), T::Number)
            | (Value::Bool(_), T::Boolean)
            | (Value::Name(_), T::Name)
            | (Value::Null, T::Null)
            | (Value::Stream(_), T::Stream)
            | (Value::String(..), T::String | T::StringByte | T::StringText)
            | (Value::Array(_), T::Array)
            | (Value::Dict(_), T::Dictionary | T::NameTree | T::NumberTree) => true,
            (Value::String(s, _), T::StringAscii) => {
                (s.as_bytes()).is_none_or(|b| b.iter().all(|b| (0x20..=0x7E).contains(b)))
            }
            (Value::String(s, _), T::Date) => s.text().is_none_or(|t| is_date(&t)),
            (Value::Array(a), T::Rectangle) => self.numbers(a, 4),
            (Value::Array(a), T::Matrix) => self.numbers(a, 6),
            _ => false,
        }
    }

    /// Whether `a` is `n` numbers.
    fn numbers(&self, a: &[Object], n: usize) -> bool {
        a.len() == n
            && (a.iter()).all(|e| {
                (self.resolve(e))
                    .is_ok_and(|(_, o)| matches!(o.value(), Value::Integer(_) | Value::Real(_)))
            })
    }

    /// What `row`'s PossibleValues for its `i`th type make of `value`,
    /// of those the file's version lets in: each a constant
    /// ([`is_value`]), the wildcard `*` for any name, or a predicate
    /// ([`predicate::holds_fully`]). A predicate that can't be told makes
    /// them all unknown, met or not; so does ciphertext.
    ///
    /// `fn:RequiredValue(condition,value)` is its value, listed, when the
    /// condition doesn't hold, and the value required, whatever else is
    /// listed, when it does ([`predicate::required_value`]): the first
    /// one that holds says, and when one can't be told, a value other
    /// than its own can't be either. TestGrammar's `ReducePVRow` takes
    /// whichever item a value matches first, so that a later one lets
    /// through a value an earlier one's condition rules out;
    /// INTERNAL_GRAMMAR.md's "must be" is followed here.
    fn values(&self, row: &'static Row, i: usize, value: &Object, cx: &Cx) -> Values {
        let items = &row.possible_values[i];
        if items.is_empty() {
            return Values::Allowed;
        }
        if matches!(value.value(), Value::String(Str::Encrypted(_), _)) {
            return Values::Unknown("the string's bytes".to_string());
        }
        let (mut met, mut unknown) = (None, None);
        let mut required = None;
        let gate =
            |item: &Wrapped<String>| predicate::gate(&item.wraps, self.version, self.extensions);
        for item in items {
            let gate = gate(item);
            if gate == Gate::Excluded {
                continue;
            }
            // A constant is no `fn:RequiredValue`, which is a predicate.
            let function = item.item.starts_with("fn:");
            let truth = if !function {
                match is_value(&item.item, value) {
                    true => Truth::True,
                    false => Truth::False,
                }
            } else if let Some((holds, needed)) = predicate::required_value(&item.item, cx) {
                let is = is_value(&needed, value);
                match holds {
                    Truth::True if required.is_none() => {
                        required = Some((is, needed, item.item.as_str()));
                    }
                    Truth::Unknown(why) if !is => {
                        unknown.get_or_insert(why);
                    }
                    _ => {}
                }
                if is { Truth::True } else { Truth::False }
            } else {
                predicate::holds_fully(&item.item, cx)
            };
            match (truth, gate) {
                (Truth::True, Gate::AllowedDeprecated(from)) => {
                    met.get_or_insert(Values::Deprecated(from));
                }
                (Truth::True, _) => met = Some(Values::Allowed),
                (Truth::False, _) => {}
                (Truth::Unknown(why), _) => {
                    unknown.get_or_insert(why);
                }
            }
        }
        match (required, unknown, met) {
            (Some((false, needed, item)), _, _) => Values::Required(needed, item),
            (_, Some(why), _) => Values::Unknown(why),
            (_, None, Some(met)) => met,
            (_, None, None) => Values::Not(
                (items.iter())
                    .filter(|item| gate(item) != Gate::Excluded)
                    .map(|item| item.item.as_str())
                    .collect(),
            ),
        }
    }

    /// `f` of the predicates' view of the row at `at` in `container`, the
    /// indirect object `id` when it's one, with `defaults`, the
    /// container's table for a SpecialCase or PossibleValues. In an earlier
    /// revision's trailer, in that revision's: what met an object written
    /// over or freed since can't be told ([`AsOf`]).
    fn with_cx<R: Untold>(
        &self,
        (id, container): (Option<ObjectId>, &Object),
        at: At,
        parents: &[&Object],
        defaults: Option<&'static Table>,
        f: impl FnOnce(&Cx) -> R,
    ) -> R {
        let row = match self.revision {
            None => self.file.at(container, at),
            Some(i) => {
                self.marked.set(false);
                self.earlier[i].file.at(container, at)
            }
        };
        let row = row.parents(parents).defaults(defaults);
        let said = f(&id.map_or(row, |id| row.id(id)));
        match self.revision.is_some() && self.marked.get() {
            true => R::untold(WRITTEN_OVER.to_string()),
            false => said,
        }
    }

    /// `raw` with its chain of references followed, as ISO 32000-2 reads a
    /// value (7.3.10), each through [`access::resolve_with`] over the file as
    /// the walk reads it ([`AsOf`]): the number of the object it's in, if
    /// it's an indirect object, and it. In an earlier revision's trailer,
    /// each that a later revision wrote over or freed is followed in that
    /// revision as it was written, where the file's reading gives it
    /// ([`Walk::reads`]). What it doesn't come to an object through is
    /// [`Gone`]: a reference to no object, as one the file hasn't, one that
    /// doesn't read, one met again on the way, however far past [`HOPS`]
    /// ([`Walk::looped`]), and in an earlier revision's trailer one written
    /// over or freed since that isn't read; or one past [`HOPS`] references
    /// that meets none again, which isn't followed. Outside an earlier
    /// revision's trailer, the objects a chain passed through, each only a
    /// reference, are kept as passed ([`Walk::passed`]), wherever it ends:
    /// reached, the reference that names no object found once, where it's
    /// written; and past [`HOPS`], what the chain goes on to
    /// ([`Walk::beyond`]).
    fn resolve<'o>(&self, raw: &'o Object) -> Result<(Option<ObjectId>, &'o Object), Gone>
    where
        'a: 'o,
    {
        let as_of = AsOf {
            source: self.source,
            reads: self.reads,
            written: self.written,
            revision: self
                .revision
                .map_or(usize::MAX, |i| self.earlier[i].revision),
            marked: self.marked,
        };
        let mut chain: Vec<ObjectId> = Vec::new();
        let mut at = raw;
        while let Value::Ref(to) = *at.value() {
            if chain.contains(&to) {
                self.pass(&chain);
                return Err(Gone::To(to));
            }
            if chain.len() == HOPS {
                self.pass(&chain);
                if let Some(met) = self.looped(&as_of, &chain, to) {
                    return Err(Gone::To(met));
                }
                self.beyond(to);
                return Err(Gone::Past(to));
            }
            at = match access::resolve_with(&as_of, to, chain.last().copied(), None, &mut ()) {
                Ok(Some(object)) => object,
                Ok(None) | Err(_) => {
                    self.pass(&chain);
                    return Err(Gone::To(to));
                }
            };
            chain.push(to);
        }
        let id = chain.pop();
        self.pass(&chain);
        Ok((id, at))
    }

    /// Where a chain of [`HOPS`] references, `chain`, that goes on to `to`
    /// meets a reference again, read on a reference at a time through
    /// [`LOOP_HOPS`] references in all: the reference met again, the objects
    /// read on through kept as passed ([`Walk::pass`]), a loop however long
    /// it is, which names no object (ISO 32000-2, 7.3.10). None where the
    /// chain ends, or doesn't read, first, or meets none again within them:
    /// a chain past [`HOPS`], which isn't followed.
    fn looped(&self, as_of: &AsOf<'_>, chain: &[ObjectId], mut to: ObjectId) -> Option<ObjectId> {
        let mut seen: HashSet<ObjectId> = chain.iter().copied().collect();
        let mut more = Vec::new();
        for _ in HOPS..LOOP_HOPS {
            seen.insert(to);
            more.push(to);
            let object = access::resolve_with(as_of, to, None, None, &mut ())
                .ok()
                .flatten()?;
            let Value::Ref(next) = *object.value() else {
                return None;
            };
            if seen.contains(&next) {
                self.pass(&more);
                return Some(next);
            }
            to = next;
        }
        None
    }

    /// Keeps `chain`, objects a chain of references passed through, as
    /// passed ([`Walk::passed`]), outside an earlier revision's trailer.
    fn pass(&self, chain: &[ObjectId]) {
        if self.revision.is_none() && !chain.is_empty() {
            self.passed.borrow_mut().extend(chain);
        }
    }

    /// Keeps `from`, where a chain past [`HOPS`] references stopped, and
    /// each object it refers to, in turn, as passed ([`Walk::passed`]),
    /// outside an earlier revision's trailer: the walk doesn't follow the
    /// chain, so none of them is known to be unreached. Each is read once,
    /// whatever refers to it, and one that doesn't read is no further.
    fn beyond(&self, from: ObjectId) {
        if self.revision.is_some() {
            return;
        }
        let mut passed = self.passed.borrow_mut();
        let mut next = vec![from];
        while let Some(id) = next.pop() {
            if !passed.insert(id) {
                continue;
            }
            if let Ok(object) = self.source.get(id) {
                each_reference(object, |to| next.push(to));
            }
        }
    }

    /// Whether, in an earlier revision's trailer, `id` names an object a
    /// later revision wrote over or freed.
    fn written_since(&self, id: ObjectId) -> bool {
        (self.revision).is_some_and(|i| written_since(self.written, self.earlier[i].revision, id))
    }

    /// Whether `key` is exempt from being found unlisted.
    fn exempt(&self, key: &[u8]) -> bool {
        (self.exempt.iter()).any(|e| match e.prefix {
            true => key.starts_with(&e.name),
            false => key == e.name.as_slice(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn find(
        &mut self,
        visit: &Visit,
        made: Made,
        rule: Rule,
        table: &str,
        key: &str,
        value: String,
        at: Option<Span>,
    ) {
        self.report.findings.push(Finding {
            object: visit.holder.own(),
            made,
            path: visit.trail.path(),
            table: table.to_string(),
            key: key.to_string(),
            rule,
            code: Code::of(rule),
            value,
            at: at.own(),
            revision: self.revision.map(|i| self.earlier[i].revision),
        });
    }

    /// What the version checked at deprecates at `key` of `v`'s held
    /// object, `value` and why: counted, and with [`Options::deprecations`]
    /// a finding.
    fn deprecated(
        &mut self,
        v: &Visit,
        made: Made,
        table: &str,
        key: &str,
        value: String,
        written: Option<Span>,
    ) {
        let at = (table.to_string(), key.to_string());
        *self.report.deprecated.entry(at).or_default() += 1;
        if self.deprecations {
            self.find(v, made, Rule::Deprecated, table, key, value, written);
        }
    }

    fn unchecked(&mut self, column: &'static str, why: String, table: &str, key: &str) {
        let unchecked = Unchecked {
            column,
            why,
            table: table.to_string(),
            key: key.to_string(),
        };
        *self.report.unchecked.entry(unchecked).or_default() += 1;
    }

    /// Leaves out of the unlisted keys, and their findings, each held
    /// indirect object's own that a table it was reached again as lists:
    /// it's both, and the first its keys were checked against.
    fn excuse(&mut self) {
        let mut gone = HashSet::new();
        for (id, key, unlisted, finding) in std::mem::take(&mut self.unlisted_in) {
            let Some(again) = self.again.get(&id) else {
                continue;
            };
            let at = At::Key(&key);
            if !(again.iter()).any(|t| walked(t, t.row(at), &self.file).0.is_some()) {
                continue;
            }
            if let Some(n) = self.report.unlisted.get_mut(&unlisted) {
                *n -= 1;
                if *n == 0 {
                    self.report.unlisted.remove(&unlisted);
                }
            }
            gone.extend(finding);
        }
        let mut i = 0;
        self.report.findings.retain(|_| {
            i += 1;
            !gone.contains(&(i - 1))
        });
    }

    /// What each held object stream holds that it mustn't, each a
    /// [`Rule::Packed`] finding in the object stream, from its number, at
    /// the object's bytes in its data where it reads, its value the object
    /// and what it is: what ISO 32000-2 7.5.7 keeps out of one
    /// ([`KeptOut`]), and, in a file that encrypts its strings, its
    /// objects' strings left in the clear ([`Source::in_the_clear`]),
    /// counted, at the first. After the walk, which tells the pages; the
    /// object streams by number, each one's objects by number, its strings
    /// last. Its objects are those read from it ([`Source::record`]), and
    /// those that don't read for it or for their place in it
    /// ([`Unread::container`](crate::source::Unread::container)); an
    /// object stream not held is passed over before they're looked at.
    ///
    /// A stream is told by the keyword `stream` after its dictionary in the
    /// object stream's data, as a reader tells one in the file, as an
    /// object in one is read as a value; the encryption dictionary by what
    /// the trailers name ([`encryption_dictionaries`]); the catalog by the
    /// trailer's `/Root`, and the pages by the table the walk reached them
    /// as, where the file's linearization holds
    /// ([`Facts::linearized`](crate::source::Facts::linearized)).
    fn packed(&mut self) {
        let source = self.source;
        let held: BTreeMap<u32, Made> = (self.containers.iter())
            .filter(|id| id.generation == 0)
            .filter_map(|&id| Some((id.number, self.made(Some(id))?)))
            .collect();
        if held.is_empty() {
            return;
        }
        let mut members: BTreeMap<u32, Vec<ObjectId>> = BTreeMap::new();
        for id in source.ids() {
            let container = match source.record(id) {
                Some(record) => match record.origin {
                    Origin::Stream { stream, .. } => Some(stream),
                    _ => None,
                },
                None => source.get(id).err().and_then(|why| why.container()),
            };
            if let Some(n) = container.filter(|n| held.contains_key(n)) {
                members.entry(n).or_default().push(id);
            }
        }
        let encryption = encryption_dictionaries(source, self.written);
        let mut lengths: BTreeMap<ObjectId, Vec<ObjectId>> = BTreeMap::new();
        for &stream in &self.containers {
            let length = (source.get(stream).ok())
                .and_then(|object| object.as_dict()?.get(b"Length")?.as_reference());
            if let Some(to) = length {
                lengths.entry(to).or_default().push(stream);
            }
        }
        let linearized = source.facts().is_some_and(|facts| facts.linearized);
        let catalog = (source.trailer().dict().get(b"Root"))
            .and_then(Object::as_reference)
            .filter(|_| linearized);
        for (n, ids) in members {
            let stream = ObjectId::new(n, 0);
            let made = held[&n];
            let data = source.held(stream);
            let clear = source.in_the_clear(stream);
            let (mut strings, mut first) = (0, None);
            for id in ids {
                let object = source.get(id).ok();
                let at = (source.record(id).map(|record| record.at))
                    .or_else(|| object.and_then(|o| o.at()));
                // Each with its code: a kind's of the list's, in the list's
                // words for it, or the rule's alone in the checker's own.
                let mut kept: Vec<(Code, String)> = Vec::new();
                let streamed = (data.zip(at)).is_some_and(|(data, at)| {
                    at.stream() == Some(stream) && stream_follows(data, at.end())
                });
                if object.is_some() && streamed {
                    kept.push(kept_out(KeptOut::Stream));
                }
                if encryption.contains(&id) {
                    kept.push(kept_out(KeptOut::Encryption));
                }
                for &ObjectId {
                    number: m,
                    generation: g,
                } in lengths.get(&id).into_iter().flatten()
                {
                    let what = format!("object stream {m} {g} R's /Length");
                    kept.push((Code::of(Rule::Packed), what));
                }
                if object.is_some_and(linearization) {
                    kept.push(kept_out(KeptOut::Linearization));
                }
                if catalog == Some(id) {
                    kept.push(kept_out(KeptOut::Catalog));
                }
                if linearized && self.reached.get(&id) == Some(&Some("PageObject")) {
                    kept.push(kept_out(KeptOut::Page));
                }
                for (code, what) in kept {
                    let value = format!("{id} R, {what}");
                    self.report
                        .findings
                        .push(packed_in(stream, made, code, value, at));
                }
                if let Some(object) = object.filter(|_| clear) {
                    let (count, at) = strings_in(object);
                    if strings == 0 && count > 0 {
                        first = at;
                    }
                    strings += count;
                }
            }
            if strings > 0 {
                let s = if strings == 1 { "" } else { "s" };
                let value = format!(
                    "{strings} string{s} in the clear: its data isn't encrypted, where the file's \
                     strings are"
                );
                let code = Code::of(Rule::Packed);
                self.report
                    .findings
                    .push(packed_in(stream, made, code, value, first));
            }
        }
    }

    /// Keeps `v` for [`Walk::graphics`] when it's a visit of one of the
    /// model's color space tables, or of its font tables: by the value, its
    /// number, what it's written in, its table and the walk's way to it.
    /// And keeps where the walk first visited an object, by its number, as
    /// a color space table or one of what a space holds ([`color::PARTS`]),
    /// and as a font table or one of what a font holds ([`fonts::PARTS`]),
    /// and a value written in place as one of those, by the object it's in
    /// and its bytes: the path and table of what's found in it. Not in an
    /// earlier revision's trailer, whose objects are the file's where no
    /// later revision wrote them, as the walk from the trailer reaches
    /// them.
    fn note_graphics(&mut self, v: &Visit<'a>) {
        if self.revision.is_some() {
            return;
        }
        let table = v.table.name.as_str();
        let reached = || Graphic {
            object: v.object,
            id: v.id(),
            holder: v.holder,
            table,
            trail: v.trail.clone(),
        };
        let space = color::SPACES.contains(&table);
        let font = fonts::FONTS.contains(&table);
        if space {
            self.spaces.push(reached());
        } else if font {
            self.fonts.push(reached());
        }
        let visited = || Visited {
            table,
            trail: v.trail.clone(),
        };
        let of_a_space = space || color::PARTS.contains(&table);
        let of_a_font = font || fonts::PARTS.contains(&table);
        match (v.id(), v.object.at()) {
            (Some(id), _) if of_a_space => {
                self.spaces_at.entry(id).or_insert_with(visited);
            }
            (Some(id), _) if of_a_font => {
                self.fonts_at.entry(id).or_insert_with(visited);
            }
            (None, Some(at)) if of_a_space || of_a_font => {
                self.parts_in.entry((v.holder, at)).or_insert_with(visited);
            }
            _ => {}
        }
    }

    /// Reads again each color space and font the walk reached, in the
    /// order it reached them, the spaces first, through pdf-color and
    /// pdf-fonts, the fonts' streams within `budget` bytes decoded in all:
    /// see the module's documentation.
    fn graphics(&mut self, budget: Budget) {
        self.spaces();
        self.fonts(budget);
    }

    /// The held objects the walk never reached, each a [`Rule::Unreached`]
    /// finding but those referenced under a key the model doesn't list,
    /// a linearized file's hint streams and what they refer to
    /// ([`hint_streams`]), and the file's own structures it doesn't visit
    /// ([`left_out`]): an
    /// object stream it visits, and what it refers to is reached through
    /// it, as through any object. Its table and key are those it was
    /// referenced under in an object walked, else the key of a held object
    /// unreached too, else `-`. One the file hasn't, or that doesn't read,
    /// is [`Rule::Unresolved`].
    fn unreached(&mut self) {
        let held: Vec<(ObjectId, Made)> = match self.hold {
            Hold::All(made) => (self.source.ids().into_iter())
                .map(|id| (id, *made))
                .collect(),
            Hold::Only(objects) => (objects.iter())
                .map(|(&id, &made)| (id.id(), made))
                .collect(),
        };
        let mut left = Vec::new();
        for (id, made) in held {
            if self.reached.contains_key(&id)
                || self.passed.get_mut().contains(&id)
                || self.under_unlisted.contains(&id)
                || self.hint_streams.contains(&id)
            {
                continue;
            }
            match self.source.get(id) {
                Ok(object) if left_out(object) => {}
                Ok(object) => left.push((id, made, object)),
                Err(why) => self.report.findings.push(Finding {
                    object: Some(id).own(),
                    made,
                    path: "-".to_string(),
                    table: "-".to_string(),
                    key: "-".to_string(),
                    rule: Rule::Unresolved,
                    code: Code::of(Rule::Unresolved),
                    value: pdf_objects::chain(&why).to_string(),
                    at: None,
                    revision: None,
                }),
            }
        }
        let mut among = HashMap::new();
        for &(_, _, object) in &left {
            let entries: Vec<(String, &Object)> = if let Some(d) = object.as_dict() {
                (d.iter())
                    .map(|(k, v)| (String::from_utf8_lossy(k).into_owned(), v))
                    .collect()
            } else if let Some(a) = object.as_array() {
                a.iter()
                    .enumerate()
                    .map(|(i, v)| (i.to_string(), v))
                    .collect()
            } else {
                Vec::new()
            };
            for (key, value) in entries {
                each_reference(value, |to| {
                    among.entry(to).or_insert_with(|| key.clone());
                });
            }
        }
        for (id, made, object) in left {
            let (table, key) = match self.referrers.get(&id) {
                Some((table, key)) => (table.to_string(), key.clone()),
                None => (
                    "-".to_string(),
                    among.get(&id).cloned().unwrap_or("-".to_string()),
                ),
            };
            self.report.findings.push(Finding {
                object: Some(id).own(),
                made,
                path: "-".to_string(),
                table,
                key,
                rule: Rule::Unreached,
                code: Code::of(Rule::Unreached),
                value: render(object),
                at: object.at().own(),
                revision: None,
            });
        }
    }

    /// The reader's faults in held objects, and those of the file as a
    /// whole as the trailer's, each a [`Rule::Reader`] finding in its
    /// words, its code the fault's kind's ([`read_code`]); but bytes before
    /// the header (`HeaderAt`), which ISO 32000-2
    /// allows (7.5.2), and which the reader reads past, counting the
    /// file's offsets from the header, with nothing to choose
    /// ([`ReadPlacement::Allowed`]). Then each
    /// held stream a pass read whole past its checksum
    /// ([`Walk::checksums`]), once, in the reader's words for that fault,
    /// at the stream's data as written, where the reader places it too, but
    /// one the reader told itself.
    fn read_as(&mut self, faults: &[(pdf_objects::fault::Place, Fault)]) {
        for (place, fault) in faults {
            if read_placement(fault.kind()) == ReadPlacement::Allowed {
                continue;
            }
            let Some(made) = self.made(place.object) else {
                continue;
            };
            self.report.findings.push(Finding {
                object: place.object.own(),
                made,
                path: "-".to_string(),
                table: "-".to_string(),
                key: "-".to_string(),
                rule: Rule::Reader,
                code: read_code(fault.kind()),
                value: fault.to_string(),
                at: place.at().own(),
                revision: None,
            });
        }
        // Each once, and none the reader told.
        let checksums = std::mem::take(&mut self.checksums);
        let mut seen: HashSet<ObjectId> = match checksums.is_empty() {
            true => HashSet::new(),
            false => (faults.iter())
                .filter(|(_, fault)| *fault == CHECKSUM)
                .filter_map(|(place, _)| place.object)
                .collect(),
        };
        for id in checksums {
            if !seen.insert(id) {
                continue;
            }
            let Some(made) = self.made(Some(id)) else {
                continue;
            };
            let at = match self.source.get(id).map(Object::value) {
                Ok(Value::Stream(stream)) => stream.data.at(),
                _ => None,
            };
            self.report.findings.push(Finding {
                object: Some(id).own(),
                made,
                path: "-".to_string(),
                table: "-".to_string(),
                key: "-".to_string(),
                rule: Rule::Reader,
                code: read_code(CHECKSUM.kind()),
                value: CHECKSUM.to_string(),
                at: at.own(),
                revision: None,
            });
        }
    }
}

impl<'a> Trail<'a> {
    /// The objects the walk came through to this one, nearest first, as
    /// many as `parent::` reaches.
    fn parents(&self) -> Vec<&'a Object> {
        let mut parents = Vec::with_capacity(PARENTS);
        let mut at = self.up.as_deref();
        while let Some(trail) = at
            && parents.len() < PARENTS
        {
            parents.push(trail.object);
            at = trail.up.as_deref();
        }
        parents
    }

    /// The way from the trailer, from an earlier revision's, or from an
    /// object stream's or an earlier cross-reference stream's number, its
    /// last [`PATH`] steps: `Root/Pages/Kids[0]/Annots[2]`, a tree's
    /// entries in braces; `trailer 1/ID`; `12 0 R/DecodeParms`. A key, and
    /// a tree's entry, of more than [`TOKEN`] bytes is shown as a name is,
    /// its first ones and `…` ([`word`]), so a path is bounded by its
    /// steps.
    fn path(&self) -> String {
        let mut steps = Vec::new();
        let mut at = Some(self);
        while let Some(trail) = at
            && steps.len() <= PATH
        {
            steps.push(&trail.step);
            at = trail.up.as_deref();
        }
        let mut path = String::new();
        if steps.len() > PATH {
            steps.truncate(PATH);
            path.push('…');
        }
        for step in steps.into_iter().rev() {
            match step {
                Step::Trailer => {}
                Step::Revision(revision) => {
                    let _ = write!(path, "trailer {revision}");
                }
                Step::Object(id) => path.push_str(&object_path(*id)),
                Step::Key(key) => {
                    if !path.is_empty() {
                        path.push('/');
                    }
                    push_word(&mut path, key);
                }
                Step::Index(i) => {
                    let _ = write!(path, "[{i}]");
                }
                Step::Entry(entry) => {
                    path.push('{');
                    push_word(&mut path, entry.as_bytes());
                    path.push('}');
                }
            }
        }
        if path.is_empty() {
            "trailer".to_string()
        } else {
            path
        }
    }
}

/// Whether a value of type `ty` is a string whose bytes the reader didn't
/// give, so that whether it's of the type can't be told: a string-ascii or
/// date read as ciphertext.
fn unknown_bytes(value: &Object, ty: ArlType) -> bool {
    matches!(
        (value.value(), ty),
        (
            Value::String(Str::Encrypted(_), _),
            ArlType::StringAscii | ArlType::Date
        )
    )
}

/// Whether `object` is one of the file's own structures, which nothing
/// reaches and the walk doesn't visit: a cross-reference stream, a
/// linearization dictionary. An object stream it visits
/// ([`Walk::object_streams`]), and the file's own linearization
/// dictionary, its first object ([`Walk::linearization_dictionary`]).
fn left_out(object: &Object) -> bool {
    match object.value() {
        Value::Stream(s) => s.dict.get(b"Type").and_then(Object::as_name) == Some(b"XRef"),
        _ => linearization(object),
    }
}

/// Whether `object` is an object stream: a stream whose `/Type` is
/// `/ObjStm`, written direct, as the reader reads one (ISO 32000-2,
/// 7.5.7). A `/Type` that's a string, or a reference, makes no object
/// stream, to the reader or here.
fn object_stream(object: &Object) -> bool {
    match object.value() {
        Value::Stream(s) => s.dict.get(b"Type").and_then(Object::as_name) == Some(b"ObjStm"),
        _ => false,
    }
}

/// Whether `object` is a linearization dictionary (ISO 32000-2, Annex F):
/// a dictionary with `/Linearized`, as the writer tells one it keeps out of
/// an object stream ([`kept_out`](pdf_structure::write::kept_out)'s
/// [`KeptOut::Linearization`]). Asked apart from `kept_out`, which gives
/// one reason an object is kept out and asks an encryption dictionary's
/// shape first, where the check tells the encryption dictionary by what
/// the trailers name instead.
fn linearization(object: &Object) -> bool {
    matches!(object.value(), Value::Dict(d) if d.has(b"Linearized"))
}

/// The hint streams `dict`, a file's linearization dictionary, names by
/// where they're written, the offsets `/H` gives first and third (ISO
/// 32000-2, F.3.6, Table F.1): each stream whose record starts at one of
/// those bytes of the file's own, past its header, as offsets count from
/// there (7.5.2); and what their dictionaries refer to, a `/Length` written
/// indirect. Nothing refers to a hint stream, and the walk visits none.
fn hint_streams(source: &dyn Source, dict: &Object) -> HashSet<ObjectId> {
    let items = (dict.as_dict())
        .and_then(|d| d.get(b"H"))
        .and_then(Object::as_array)
        .unwrap_or_default();
    let header = source.facts().and_then(|f| f.header_offset).unwrap_or(0);
    let offsets: Vec<usize> = (items.iter().step_by(2).take(2))
        .filter_map(|item| usize::try_from(item.as_integer()?).ok())
        .map(|at| at.saturating_add(header))
        .collect();
    if offsets.is_empty() {
        return HashSet::new();
    }
    let mut found = HashSet::new();
    for id in source.ids() {
        let at = source.record(id).map(|r| r.at);
        if !at.is_some_and(|at| at.stream().is_none() && offsets.contains(&at.start())) {
            continue;
        }
        let object = source.get(id).ok();
        if let Some(stream) = object.filter(|o| matches!(o.value(), Value::Stream(_))) {
            found.insert(id);
            each_reference(stream, |id| {
                found.insert(id);
            });
        }
    }
    found
}

/// The object whose record starts first in the file's own bytes, not an
/// object stream's data, with the number it's at: where a linearized
/// file's linearization dictionary is, the first object in its body (ISO
/// 32000-2, F.3.3). None where the source records no object's place
/// ([`Source::record`]), as a document built doesn't.
fn first_object(source: &dyn Source) -> Option<(ObjectId, &Object)> {
    let ids = source.ids();
    let first = (ids.into_iter())
        .filter_map(|id| {
            let at = source.record(id)?.at;
            at.stream().is_none().then_some((at.start(), id))
        })
        .min()?;
    Some((first.1, source.get(first.1).ok()?))
}

/// Whether the keyword `stream` comes next in `data` from `end`, past
/// white-space and comments: an object read from an object stream, as a
/// value, that's a stream's dictionary, as a reader tells a stream in the
/// file (ISO 32000-2, 7.3.8.1).
fn stream_follows(data: &[u8], end: usize) -> bool {
    use pdf_tokenizer::Tokenizer;
    (Tokenizer::at(data, end).next_significant()).is_some_and(|token| token.is_keyword(b"stream"))
}

/// The objects the trailers name as the file's encryption dictionary, by
/// reference (`/Encrypt`): the newest's, and each earlier revision's where
/// no later revision lists its number, as `written` has them
/// ([`Walk::written`]), as one that wrote the number over or freed it put
/// another object there, or none; where a later revision's numbers aren't
/// known, nor those before it ([`first_known`]).
fn encryption_dictionaries(
    source: &dyn Source,
    written: &HashMap<u32, usize>,
) -> BTreeSet<ObjectId> {
    let named = |trailer: &Trailer| trailer.dict().get(b"Encrypt")?.as_reference();
    let mut named_by: BTreeSet<ObjectId> = named(source.trailer()).into_iter().collect();
    let revisions = source.revisions();
    if let Some((_, earlier)) = revisions.split_last() {
        let known = earlier.iter().enumerate().skip(first_known(revisions));
        named_by.extend(
            known
                .filter_map(|(i, revision)| Some((i + 1, named(&revision.trailer)?)))
                .filter(|&(revision, id)| !written_since(written, revision, id))
                .map(|(_, id)| id),
        );
    }
    named_by
}

/// How many strings `o` holds, in it and in the direct objects it holds,
/// no deeper than [`NESTING`], every entry as written, a key written twice
/// among them; and where the first was written, in the order written.
fn strings_in(o: &Object) -> (usize, Option<Span>) {
    let (mut count, mut first) = (0, None);
    let mut stack = vec![(o, 0)];
    while let Some((o, depth)) = stack.pop() {
        match o.value() {
            Value::String(..) => {
                if count == 0 {
                    first = o.at();
                }
                count += 1;
            }
            _ if depth >= NESTING => {}
            Value::Array(a) => stack.extend(a.iter().rev().map(|e| (e, depth + 1))),
            Value::Dict(d) => {
                stack.extend(d.entries().iter().rev().map(|e| (e.value(), depth + 1)))
            }
            Value::Stream(s) => {
                let entries = s.dict.entries().iter().rev();
                stack.extend(entries.map(|e| (e.value(), depth + 1)));
            }
            _ => {}
        }
    }
    (count, first)
}

/// A [`Rule::Packed`] finding in object stream `stream`, made as `made`,
/// from its number.
fn packed_in(stream: ObjectId, made: Made, code: Code, value: String, at: Option<Span>) -> Finding {
    Finding {
        object: Some(stream).own(),
        made,
        path: object_path(stream),
        table: "ObjectStream".to_string(),
        key: "-".to_string(),
        rule: Rule::Packed,
        code,
        value,
        at: at.own(),
        revision: None,
    }
}

/// An object as a path from its number starts: `12 0 R`.
fn object_path(id: ObjectId) -> String {
    format!("{id} R")
}

/// Whether `path` starts from an object's number, as [`object_path`]
/// writes it: `12 0 R`, `12 0 R/DecodeParms`. A path cut short to its last
/// steps, from `…`, names no number.
fn from_number(path: &str) -> bool {
    let first = path.split(['/', '[', '{']).next().unwrap_or_default();
    let digits = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
    match first.split(' ').collect::<Vec<_>>()[..] {
        [n, g, "R"] => digits(n) && digits(g),
        _ => false,
    }
}

/// The field tables, as a widget's `/Parent` links them.
const FIELDS: [&str; 7] = [
    "FieldTx",
    "FieldBtnPush",
    "FieldBtnCheckbox",
    "FieldBtnRadio",
    "FieldChoice",
    "FieldSig",
    "Field",
];

/// The keys only field tables list, not the widget's ([`Walk::merged`]).
fn field_keys(grammar: &'static Grammar) -> Vec<&'static [u8]> {
    let table = |name| grammar.table(name).expect("the model has the field tables");
    let widget = table("AnnotWidget");
    let mut keys: Vec<&'static [u8]> = (FIELDS.into_iter().map(table))
        .flat_map(|t| &t.rows)
        .map(|row| row.key.as_bytes())
        .filter(|&key| key != b"*" && !widget.rows.iter().any(|row| row.key.as_bytes() == key))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// `table`'s `row` as the walk takes it, under the extensions `file` is
/// checked under: the row of another extension is no row (TestGrammar
/// without it in its `--extensions`), but the table's wildcard, if it has
/// one; and that extension's name.
fn walked(
    table: &'static Table,
    row: Option<&'static Row>,
    file: &FileCx,
) -> (Option<&'static Row>, Option<String>) {
    let since = |row: &Row| file.since(&row.since_version);
    match row.map(|row| (row, since(row))) {
        Some((_, Since::Extension(name))) => {
            let wildcard = (table.row(At::Key(b"*")))
                .filter(|row| row.key == "*" && !matches!(since(row), Since::Extension(_)));
            (wildcard, Some(name))
        }
        row => (row.map(|(row, _)| row), None),
    }
}

/// Whether two findings are the same but for their tables.
fn same(a: &Finding, b: &Finding) -> bool {
    (a.object, a.made, &a.path, &a.key, a.rule, &a.value, a.at)
        == (b.object, b.made, &b.path, &b.key, b.rule, &b.value, b.at)
}

/// Whether `table` is one of the model's `_Universal` tables, which fit
/// anything.
fn universal(table: &str) -> bool {
    table.starts_with("_Universal")
}

/// Whether `object` can be of `table`'s kind: an array of a table of
/// elements (its keys indices, repeating rows' `1*` or the wildcard), a
/// dictionary or stream of a table of keys; a table of the wildcard alone,
/// either.
fn fits(object: &Object, rows: &Rows) -> bool {
    match object.value() {
        Value::Array(_) => !rows.keyed,
        Value::Dict(_) | Value::Stream(_) => !rows.elements,
        _ => true,
    }
}

/// The array index a row's key names: `0`, or a repeating row's `1*`;
/// none for the wildcard (TestGrammar's `key_to_array_index`).
fn index(key: &str) -> Option<usize> {
    let digits = key.bytes().take_while(u8::is_ascii_digit).count();
    key[..digits].parse().ok()
}

/// A key or element as findings name it, borrowed where it can be.
fn at_str(at: At<'_>) -> Cow<'_, str> {
    match at {
        At::Key(key) => String::from_utf8_lossy(key),
        At::Index(i) => Cow::Owned(i.to_string()),
    }
}

/// A key or element as findings name it.
fn at_text(at: At) -> String {
    match at {
        At::Key(key) => String::from_utf8_lossy(key).into_owned(),
        At::Index(i) => i.to_string(),
    }
}

/// Whether `value` is the PossibleValues constant `text`
/// (INTERNAL_GRAMMAR.md, "PDF Object conventions" and "Column 9 -
/// PossibleValues"): a name, or any name for `*`; a string in single
/// quotes; a number, near enough; `true` or `false`; an array in square
/// brackets, its elements apart by spaces (an image mask's `[0 1]`). A
/// null, a dictionary or a stream is any.
fn is_value(text: &str, value: &Object) -> bool {
    match value.value() {
        Value::Array(elements) => {
            let inner = text.strip_prefix('[').and_then(|t| t.strip_suffix(']'));
            inner.is_some_and(|inner| {
                let items: Vec<&str> = inner.split_ascii_whitespace().collect();
                items.len() == elements.len()
                    && (items.iter().zip(elements)).all(|(item, e)| is_value(item, e))
            })
        }
        Value::Name(name) => text == "*" || name.as_bytes() == text.as_bytes(),
        Value::String(s, _) => {
            let quoted = text.strip_prefix('\'').and_then(|t| t.strip_suffix('\''));
            quoted.is_some_and(|quoted| s.text().as_deref() == Some(quoted))
        }
        Value::Integer(_) | Value::Real(_) => {
            let n = value.as_number().unwrap_or(f64::NAN);
            text.parse::<f64>()
                .is_ok_and(|t| (t - n).abs() <= TOLERANCE)
        }
        Value::Bool(b) => text == if *b { "true" } else { "false" },
        Value::Null | Value::Dict(_) | Value::Stream(_) | Value::Ref(_) => true,
    }
}

/// Each reference in `o`, and in the direct objects it holds, no deeper
/// than [`NESTING`].
pub(crate) fn each_reference(o: &Object, mut f: impl FnMut(ObjectId)) {
    let mut stack = vec![(o, 0)];
    while let Some((o, depth)) = stack.pop() {
        match o.value() {
            Value::Ref(id) => f(*id),
            _ if depth >= NESTING => {}
            Value::Array(a) => stack.extend(a.iter().map(|e| (e, depth + 1))),
            Value::Dict(d) => stack.extend(d.iter().map(|(_, v)| (v, depth + 1))),
            Value::Stream(s) => stack.extend(s.dict.iter().map(|(_, v)| (v, depth + 1))),
            _ => {}
        }
    }
}

/// Whether `text` is a date (ISO 32000-2, 7.9.4): whether
/// [`Date::read`](pdf_semantics::date::Date::read) reads one, which reads past
/// what follows the date and what else departs from the clause, and not a
/// field out of its range. A test holds it to TestGrammar's
/// `is_valid_pdf_date_string`.
#[must_use]
pub fn is_date(text: &str) -> bool {
    Date::read(text).is_ok()
}

/// `value` with each reference in it, `12 0 R`, as `R`.
#[must_use]
pub fn numberless(value: &str) -> String {
    let b = value.as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut out = String::with_capacity(value.len());
    let (mut at, mut kept) = (0, 0);
    while at < b.len() {
        let starts = b[at].is_ascii_digit() && (at == 0 || !b[at - 1].is_ascii_alphanumeric());
        let number = if starts { digits(at) } else { 0 };
        let generation = match b.get(at + number) {
            Some(b' ') if number > 0 => digits(at + number + 1),
            _ => 0,
        };
        let r = at + number + 1 + generation;
        let reference = generation > 0
            && b.get(r..r + 2) == Some(b" R")
            && b.get(r + 2).is_none_or(|c| !c.is_ascii_alphanumeric());
        if reference {
            out.push_str(&value[kept..at]);
            out.push('R');
            at = r + 2;
            kept = at;
        } else {
            at += 1;
        }
    }
    out.push_str(&value[kept..]);
    out
}

/// `o` as a finding has it: its first entries, two deep, names, keys and
/// strings (as text) their first [`TOKEN`] bytes, cut at a whole character
/// and marked `…` ([`word`], [`shown::string`]).
/// A finding's value: `o`, its first entries and elements, names and
/// strings cut short. A dictionary's keys are in order, and a stream's
/// encoding (`/Length`, `/Filter`, `/DecodeParms`) left out, so that a
/// value is the same after a rewrite that sorts keys or encodes streams
/// anew, as a finding's must be to be carried ([`Report::beyond`]). Its
/// bytes as written are where its span is.
fn render(o: &Object) -> String {
    let mut out = String::new();
    write_value(&mut out, o, 2);
    out
}

fn write_value(out: &mut String, o: &Object, depth: usize) {
    match o.value() {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => {
            let _ = write!(out, "{b}");
        }
        Value::Integer(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Real(r) => {
            let _ = write!(out, "{r}");
        }
        Value::Name(name) => {
            out.push('/');
            push_word(out, name.as_bytes());
        }
        Value::String(s, _) => {
            let text = match s {
                Str::Bytes(bytes) => shown::string(bytes),
                Str::Encrypted(_) => "ciphertext".to_string(),
            };
            let _ = write!(out, "({text})");
        }
        Value::Ref(id) => {
            let _ = write!(out, "{id} R");
        }
        Value::Array(_) | Value::Dict(_) | Value::Stream(_) if depth == 0 => out.push('…'),
        Value::Array(a) => {
            out.push('[');
            for (i, e) in a.iter().take(6).enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_value(out, e, depth - 1);
            }
            if a.len() > 6 {
                out.push_str(" …");
            }
            out.push(']');
        }
        Value::Dict(d) => write_dictionary(out, d, depth, false),
        Value::Stream(s) => {
            out.push_str("stream ");
            write_dictionary(out, &s.dict, depth, true);
        }
    }
}

fn write_dictionary(out: &mut String, d: &Dict, depth: usize, stream: bool) {
    let encoding = |key: &[u8]| stream && matches!(key, b"Length" | b"Filter" | b"DecodeParms");
    let mut entries: Vec<_> = d.iter().filter(|(key, _)| !encoding(key)).collect();
    entries.sort_by_key(|&(key, _)| key);
    out.push_str("<<");
    for &(key, value) in entries.iter().take(4) {
        out.push_str(" /");
        push_word(out, key);
        out.push(' ');
        write_value(out, value, depth - 1);
    }
    if entries.len() > 4 {
        out.push_str(" …");
    }
    out.push_str(" >>");
}

impl Made {
    /// Its name, as a hold file and findings write it: `built` or
    /// `merged`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Made::Built => "built",
            Made::Merged => "merged",
        }
    }
}

impl Rule {
    /// Every rule: a slice, not an array of a fixed length, so a rule can
    /// come without a breaking release.
    pub const ALL: &'static [Rule] = &[
        Rule::Type,
        Rule::Missing,
        Rule::TooNew,
        Rule::Deprecated,
        Rule::Value,
        Rule::Indirect,
        Rule::Direct,
        Rule::Special,
        Rule::Unreached,
        Rule::Unresolved,
        Rule::Tree,
        Rule::Unlisted,
        Rule::Duplicate,
        Rule::Reader,
        Rule::Packed,
        Rule::Balance,
        Rule::Marked,
        Rule::Operator,
        Rule::Operands,
        Rule::Resource,
        Rule::Unused,
        Rule::Content,
        Rule::PageTree,
        Rule::Viewer,
        Rule::Xmp,
        Rule::ColorSpace,
        Rule::Font,
        Rule::Linearization,
        Rule::Updated,
    ];

    /// Its name, as findings and allowances write it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Rule::Type => "type",
            Rule::Missing => "missing",
            Rule::TooNew => "too-new",
            Rule::Deprecated => "deprecated",
            Rule::Value => "value",
            Rule::Indirect => "indirect",
            Rule::Direct => "direct",
            Rule::Special => "special",
            Rule::Unreached => "unreached",
            Rule::Unresolved => "unresolved",
            Rule::Tree => "tree",
            Rule::Unlisted => "unlisted",
            Rule::Duplicate => "duplicate",
            Rule::Reader => "reader",
            Rule::Packed => "packed",
            Rule::Balance => "balance",
            Rule::Marked => "marked",
            Rule::Operator => "operator",
            Rule::Operands => "operands",
            Rule::Resource => "resource",
            Rule::Unused => "unused",
            Rule::Content => "content",
            Rule::PageTree => "page-tree",
            Rule::Viewer => "viewer",
            Rule::Xmp => "xmp",
            Rule::ColorSpace => "color-space",
            Rule::Font => "font",
            Rule::Linearization => "linearization",
            Rule::Updated => "updated",
        }
    }

    /// The rule named `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Rule> {
        Rule::ALL.iter().copied().find(|r| r.name() == name)
    }
}

impl Class {
    /// The kind of name `key` is: [`Class::Second`] or [`Class::Third`] by
    /// TestGrammar's expressions for them (`^([a-zA-Z0-9_\-]{4,5}(_|:))`
    /// and `^XX`), else [`Class::Other`].
    #[must_use]
    pub fn of(key: &[u8]) -> Class {
        let prefix = |n: usize| {
            key.len() > n
                && (key[..n].iter()).all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                && matches!(key[n], b'_' | b':')
        };
        if prefix(4) || prefix(5) {
            Class::Second
        } else if key.starts_with(b"XX") {
            Class::Third
        } else {
            Class::Other
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Class::Second => f.write_str("second-class"),
            Class::Third => f.write_str("third-class"),
            Class::Extension(name) => write!(f, "{name}'s"),
            Class::Other => f.write_str("other"),
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The finding as the text report has it, on one line: its rule, table and
/// key, path, object, how it's held and value, then its bytes, where it has
/// them. Its key and value of more than 80 characters are each cut to their
/// first 79 and `…`, and the line is escaped as [`escaped`] escapes it, so
/// what the file gives it writes no control or format character and no
/// line break.
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let object = match (self.object, self.revision) {
            (Some(id), _) => format!("{id} R"),
            (None, Some(revision)) => format!("trailer {revision}"),
            (None, None) => "the trailer".to_string(),
        };
        write!(
            Escaping(&mut *f),
            "{}: {}/{} at {}, in {object} ({}): {}",
            self.rule,
            self.table,
            cut_to_shown(&self.key),
            self.path,
            self.made.name(),
            cut_to_shown(&self.value),
        )?;
        if let Some(at) = self.at {
            let (start, end) = (at.start(), at.end());
            match at.stream() {
                None => write!(f, " [bytes {start}..{end}]")?,
                Some(stream) => write!(f, " [bytes {start}..{end} of {stream} R's data]")?,
            }
        }
        Ok(())
    }
}

/// Its parts as they are, as a derive gives them, but its key: a name the
/// file gives, of any length, by its first 64 bytes, cut before a character
/// they'd split, then `...(N bytes)` where there's more, as the family's
/// crates print a name. Its path and its value are bounded where they're
/// made, a path's last 24 steps of at most 80 bytes each and a value's
/// names, keys, strings and tree entries by their first 80 bytes, and
/// print whole; the value may quote a string the reader decrypted, as the
/// report does.
impl fmt::Debug for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Finding {
            object,
            made,
            path,
            table,
            key,
            rule,
            code,
            value,
            at,
            revision,
        } = self;
        f.debug_struct("Finding")
            .field("object", object)
            .field("made", made)
            .field("path", path)
            .field("table", table)
            .field("key", &Capped(key))
            .field("rule", rule)
            .field("code", code)
            .field("value", value)
            .field("at", at)
            .field("revision", revision)
            .finish()
    }
}

/// A key's `Debug`, bounded: `{:?}` of its first 64 bytes, cut before a
/// character they'd split, then `...(N bytes)` where there's more, as
/// pdf-objects prints a decoded text.
struct Capped<'a>(&'a str);

impl fmt::Debug for Capped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.0;
        let mut end = text.len().min(64);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        fmt::Debug::fmt(&text[..end], f)?;
        if end < text.len() {
            write!(f, "...({} bytes)", text.len())?;
        }
        Ok(())
    }
}

/// Its parts as they are, its findings as [`Finding`]'s `Debug` gives them,
/// and the report before an update's as this one, but its paths, every
/// held value's the walk reached, a document's worth, by their count: a
/// type that holds a whole document's prints counts.
impl fmt::Debug for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Report {
            version,
            before,
            findings,
            checked,
            keys,
            unchecked,
            unlisted,
            deprecated,
            ignored,
            no_table,
            ties,
            truncated,
            two_contexts,
            extensions,
            two_tables,
            trailer,
            paths,
            content,
            unused,
            departures,
            linearized,
        } = self;
        f.debug_struct("Report")
            .field("version", version)
            .field("before", before)
            .field("findings", findings)
            .field("checked", checked)
            .field("keys", keys)
            .field("unchecked", unchecked)
            .field("unlisted", unlisted)
            .field("deprecated", deprecated)
            .field("ignored", ignored)
            .field("no_table", no_table)
            .field("ties", ties)
            .field("truncated", truncated)
            .field("two_contexts", two_contexts)
            .field("extensions", extensions)
            .field("two_tables", two_tables)
            .field("trailer", trailer)
            .field("paths", &format_args!("{} paths", paths.len()))
            .field("content", content)
            .field("unused", unused)
            .field("departures", departures)
            .field("linearized", linearized)
            .finish()
    }
}

/// The report as the text report's `--full` has it: its counts, a line
/// each, then its findings, a line each as [`Finding`]'s `Display` writes
/// them. A key of more than 80 characters is cut to its first 79 and `…`,
/// as a finding's is, and each line is escaped as [`escaped`] escapes it,
/// so a key or a name the file gives writes no control or format character
/// and no line break.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// A line, escaped, and its line feed.
        fn line(f: &mut fmt::Formatter<'_>, text: fmt::Arguments<'_>) -> fmt::Result {
            Escaping(&mut *f).write_fmt(text)?;
            f.write_char('\n')
        }
        let objects = self.objects();
        let unchecked: usize = self.unchecked.values().sum();
        let unlisted: usize = self.unlisted.values().sum();
        let ignored: usize = self.ignored.values().sum();
        let deprecated: usize = self.deprecated.values().sum();
        writeln!(
            f,
            "Arlington: {objects} held objects checked as {} tables, {} keys; {} findings; \
             {unchecked} checks not made for predicates that can't be told; {unlisted} keys \
             the model doesn't list; {deprecated} deprecated; {ignored} that readers ignore; \
             {} with no table, {} ties, \
             {} truncated, {} in two contexts, {} as two tables",
            self.checked.len(),
            self.keys,
            self.findings.len(),
            self.no_table,
            self.ties,
            self.truncated,
            self.two_contexts,
            self.two_tables
        )?;
        if !self.extensions.is_empty() {
            let names: Vec<&str> = self.extensions.iter().map(String::as_str).collect();
            line(f, format_args!("  under extensions: {}", names.join(", ")))?;
        }
        for (table, n) in &self.checked {
            line(f, format_args!("  checked as {table}: {n}"))?;
        }
        let mut by_why: BTreeMap<(&str, &str), (usize, Vec<String>)> = BTreeMap::new();
        for (u, n) in &self.unchecked {
            let (count, keys) = by_why.entry((u.column, &u.why)).or_default();
            *count += n;
            keys.push(format!("{}/{}", u.table, cut_to_shown(&u.key)));
        }
        for ((column, why), (n, keys)) in by_why {
            let more = if keys.len() > 3 { ", …" } else { "" };
            let some = keys[..keys.len().min(3)].join(", ");
            line(
                f,
                format_args!("  not checked, {column} {why}: {n} ({some}{more})"),
            )?;
        }
        for (u, n) in &self.unlisted {
            let key = cut_to_shown(&u.key);
            line(
                f,
                format_args!("  unlisted: {}/{key} ({}): {n}", u.table, u.class),
            )?;
        }
        for ((table, key), n) in &self.deprecated {
            let key = cut_to_shown(key);
            line(f, format_args!("  deprecated: {table}/{key}: {n}"))?;
        }
        writeln!(f, "  content read: {}", self.content)?;
        if let Some(linearized) = self.linearized {
            writeln!(f, "  linearized: {}", linearized.name())?;
        }
        for ((table, key), n) in &self.unused {
            let key = cut_to_shown(key);
            line(f, format_args!("  unused: {table}/{key}: {n}"))?;
        }
        for ((table, key), n) in &self.departures {
            let key = cut_to_shown(key);
            line(f, format_args!("  departures: {table}/{key}: {n}"))?;
        }
        for ((table, key), n) in &self.ignored {
            let key = cut_to_shown(key);
            line(f, format_args!("  ignored: {table}/{key}: {n}"))?;
        }
        for finding in &self.findings {
            writeln!(f, "- {finding}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! The walk: a clean file reaches its tables with no findings, written
    //! with a table and with a cross-reference stream; each rule's finding
    //! on a fault planted in one, and where its bytes are; links chosen as
    //! TestGrammar chooses them; only held objects found in; and every walk
    //! bounded, on cycles and on deep nesting.

    use pdf_fixtures::fixture::{self, Body, Xref};
    use pdf_objects::access;
    use pdf_objects::limits::HOPS;
    use pdf_objects::{Unreadable, dict};
    use pdf_structure::pdf_crypt;

    use super::check_source as check;
    use super::*;
    use crate::bytes;
    use crate::source::Document;

    /// `objects`, the catalog object 1, written at `version` with a
    /// section of `kind`.
    fn written(version: &str, objects: &[(u32, Body)], kind: Xref) -> Vec<u8> {
        written_with(version, objects, kind, Dict::new())
    }

    /// [`written`], with `trailer`'s entries in the trailer too.
    fn written_with(version: &str, objects: &[(u32, Body)], kind: Xref, trailer: Dict) -> Vec<u8> {
        let mut trailer = trailer;
        trailer.set("Root", r(1));
        fixture::file(version, objects, trailer, kind)
    }

    /// `bytes` read and checked, holding what `hold` does.
    fn checked_as(bytes: &[u8], hold: &Hold) -> Report {
        check(
            &bytes::document(bytes, &bytes::Options::DEFAULT),
            hold,
            &Options::default(),
        )
    }

    /// `objects` written at 1.7 with a table and checked, every object held
    /// as built.
    fn checked(objects: &[(u32, Body)]) -> Report {
        let bytes = written("1.7", objects, Xref::Table);
        checked_as(&bytes, &Hold::All(Made::Built))
    }

    fn r(n: u32) -> Object {
        Object::reference(n)
    }

    fn numbers(n: &[i64]) -> Object {
        n.iter()
            .map(|&n| Object::from(n))
            .collect::<Vec<_>>()
            .into()
    }

    fn text(s: &str) -> Object {
        Object::text(s)
    }

    /// Where the last `startxref` points, in `bytes`.
    fn startxref(bytes: &[u8]) -> usize {
        let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 9;
        let digits: String = (bytes[at..].iter())
            .skip_while(|b| b.is_ascii_whitespace())
            .take_while(|b| b.is_ascii_digit())
            .map(|&b| b as char)
            .collect();
        digits.parse().unwrap()
    }

    fn find(haystack: &[u8], needle: &[u8]) -> usize {
        haystack
            .windows(needle.len())
            .position(|w| w == needle)
            .unwrap()
    }

    /// The tables `checked` has, and how many of each.
    fn tables(checked: &[(&str, usize)]) -> BTreeMap<String, usize> {
        (checked.iter())
            .map(|&(table, n)| (table.to_string(), n))
            .collect()
    }

    /// A clean file: a catalog, its page tree, a page with a Text
    /// annotation, and the annotation's appearance stream with its
    /// resources.
    fn clean() -> Vec<(u32, Body)> {
        let form = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "BBox" => numbers(&[0, 0, 20, 20]),
            "Resources" => dict! { "ProcSet" => vec![Object::name("PDF")] },
        };
        vec![
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }.into(),
            ),
            (
                2,
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 }
                    .into(),
            ),
            (
                3,
                dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => r(2),
                    "MediaBox" => numbers(&[0, 0, 612, 792]),
                    "Resources" => dict! {},
                    "Annots" => vec![r(4)],
                }
                .into(),
            ),
            (
                4,
                dict! {
                    "Type" => Object::name("Annot"),
                    "Subtype" => Object::name("Text"),
                    "Rect" => numbers(&[100, 100, 120, 120]),
                    "Contents" => text("A note"),
                    "AP" => dict! { "N" => r(5) },
                }
                .into(),
            ),
            (5, Body::stream(form, b"0 0 m 20 20 l S")),
        ]
    }

    /// `objects` with object `n`'s dictionary as `f` changes it.
    fn changed(
        mut objects: Vec<(u32, Body)>,
        n: u32,
        f: impl FnOnce(&mut Dict),
    ) -> Vec<(u32, Body)> {
        match objects.iter_mut().find(|(m, _)| *m == n).map(|(_, b)| b) {
            Some(Body::Object(o)) => match o.value_mut() {
                Value::Dict(d) => f(d),
                _ => panic!("no dictionary {n}"),
            },
            Some(Body::Stream(d, _)) => f(d),
            _ => panic!("no dictionary {n}"),
        }
        objects
    }

    /// A finding in object `n` (built), as the tests expect one, not
    /// saying where its bytes are, which [`placeless`] leaves out.
    fn finding(n: u32, path: &str, (table, key): (&str, &str), rule: Rule, value: &str) -> Finding {
        Finding {
            object: Some(ObjectRef::new(n, 0)),
            made: Made::Built,
            path: path.to_string(),
            table: table.to_string(),
            key: key.to_string(),
            rule,
            code: Code::of(rule),
            value: value.to_string(),
            at: None,
            revision: None,
        }
    }

    /// The report's findings without where their bytes are, which the
    /// tests of the rules compare apart.
    fn placeless(report: &Report) -> Vec<Finding> {
        (report.findings.iter())
            .map(|f| Finding {
                at: None,
                ..f.clone()
            })
            .collect()
    }

    fn unlisted(table: &str, key: &str, class: Class) -> Unlisted {
        Unlisted {
            table: table.to_string(),
            key: key.to_string(),
            class,
        }
    }

    /// Each finding's object, table, key, rule and value.
    fn found(report: &Report) -> Vec<(Option<u32>, &str, &str, Rule, &str)> {
        (report.findings.iter())
            .map(|f| {
                let object = f.object.map(|id| id.number);
                (
                    object,
                    f.table.as_str(),
                    f.key.as_str(),
                    f.rule,
                    f.value.as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn a_clean_file_reaches_its_tables_with_no_findings() {
        let common = [
            ("Catalog", 1),
            ("PageTreeNodeRoot", 1),
            ("ArrayOfPageTreeNodeKids", 1),
            ("PageObject", 1),
            ("Resource", 2),
            ("ArrayOfAnnots", 1),
            ("AnnotText", 1),
            ("Appearance", 1),
            ("XObjectFormType1", 1),
            ("ArrayOfNamesForProcSet", 1),
        ];
        // Each key and element: the trailer's two, the catalog's 2, the
        // page tree's 3 and its kid, the page's 5 and its annotation, the
        // annotation's 5 and its appearance, the form's 5, its resources' 1
        // and its ProcSet's 1. A cross-reference stream has 4 more keys than
        // a table's trailer, and its /W's 3 elements and /Index's 2.
        for (kind, trailer, keys) in [
            (Xref::Table, &[("FileTrailer", 1)][..], 27),
            (
                Xref::Stream,
                &[
                    ("XRefStream", 1),
                    ("ArrayOfXRefWIntegers", 1),
                    ("ArrayOfXRefIndexIntegers", 1),
                ][..],
                36,
            ),
        ] {
            let bytes = written("1.7", &clean(), kind);
            let report = checked_as(&bytes, &Hold::All(Made::Built));
            assert_eq!(report.findings, [], "{kind:?}:\n{report}");
            assert_eq!(report.unlisted, BTreeMap::new(), "{kind:?}:\n{report}");
            let mut expected = tables(&common);
            expected.extend(tables(trailer));
            assert_eq!(report.checked, expected, "{kind:?}:\n{report}");
            assert_eq!(report.keys, keys, "{kind:?}:\n{report}");
            let counts = (
                report.ties,
                report.no_table,
                report.truncated,
                report.two_contexts,
            );
            assert_eq!(counts, (0, 0, 0, 0), "{report}");
        }
    }

    #[test]
    fn a_value_of_a_type_its_row_doesnt_allow_is_found() {
        let bogus = changed(clean(), 4, |annot| annot.set("Rect", Object::name("Bogus")));
        assert_eq!(
            placeless(&checked(&bogus)),
            [finding(
                4,
                "Root/Pages/Kids[0]/Annots[0]",
                ("AnnotText", "Rect"),
                Rule::Type,
                "/Bogus"
            )]
        );

        // A rectangle is four numbers, and a date a date.
        let refined = changed(clean(), 4, |annot| annot.set("Rect", numbers(&[1, 2, 3])));
        let refined = changed(refined, 3, |page| {
            page.set("LastModified", text("D:20261324"))
        });
        let report = checked(&refined);
        assert_eq!(
            found(&report),
            [
                (
                    Some(3),
                    "PageObject",
                    "LastModified",
                    Rule::Type,
                    "(D:20261324)"
                ),
                (Some(4), "AnnotText", "Rect", Rule::Type, "[1 2 3]"),
            ],
            "{report}"
        );

        // A type its row allows only from a version later than the file's.
        let states = changed(clean(), 4, |annot| {
            annot.set("AP", dict! { "N" => dict! { "Off" => r(5) } });
            annot.set("AS", Object::name("Off"));
        });
        let bytes = written("1.2", &states, Xref::Table);
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let types: Vec<_> = (found(&report).into_iter())
            .filter(|f| f.3 == Rule::Type)
            .collect();
        assert_eq!(
            types,
            [(
                Some(4),
                "Appearance",
                "N",
                Rule::Type,
                "<< /Off 5 0 R >> (dictionary isn't allowed at 1.2)"
            )],
            "{report}"
        );
    }

    #[test]
    fn a_cross_reference_streams_keys_are_checked_as_the_trailer() {
        let mut bytes = written("1.7", &clean(), Xref::Stream);
        let start = startxref(&bytes);
        let dict = start + find(&bytes[start..], b"<<") + 2;
        bytes.splice(dict..dict, b" /Prev /Bogus".iter().copied());
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let mut expected = finding(6, "trailer", ("XRefStream", "Prev"), Rule::Type, "/Bogus");
        expected.made = Made::Merged;
        assert_eq!(placeless(&report), [expected], "{report}");
    }

    #[test]
    fn a_trailer_that_doesnt_read_is_found_and_the_file_walked_as_read() {
        // `startxref` pointing past the file: the reader finds the objects
        // by scanning, and the trailer after the last `trailer`.
        let open_yes = changed(clean(), 4, |annot| annot.set("Open", text("yes")));
        let mut bytes = written("1.7", &open_yes, Xref::Table);
        let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 9;
        let end = at + bytes[at..].iter().position(|b| b.is_ascii_digit()).unwrap();
        let digits = bytes[end..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        bytes.splice(end..end + digits, b"99999999".iter().copied());
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let rules: Vec<_> = (report.findings.iter())
            .map(|f| (f.object, f.table.as_str(), f.key.as_str(), f.rule))
            .collect();
        assert_eq!(
            rules,
            [
                (None, "FileTrailer", "-", Rule::Unresolved),
                (Some(ObjectRef::new(4, 0)), "AnnotText", "Open", Rule::Type),
            ],
            "{report}"
        );
        for table in ["FileTrailer", "Catalog", "PageObject", "AnnotText"] {
            assert_eq!(report.checked.get(table), Some(&1), "{table}: {report}");
        }

        // A cross-reference stream its own section doesn't list, past its
        // `/Size` and `/Index`, as some writers leave it: read at
        // `startxref` as written, and said so.
        let mut bytes = written("1.7", &open_yes, Xref::Stream);
        let start = startxref(&bytes);
        let dict = start..start + find(&bytes[start..], b">>");
        let text = String::from_utf8(bytes[dict.clone()].to_vec()).unwrap();
        let fewer = text
            .replace("/Size 7", "/Size 6")
            .replace("/Index [0 7]", "/Index [0 6]");
        assert_ne!(fewer, text);
        bytes.splice(
            dict,
            format!("{fewer:<width$}", width = text.len()).into_bytes(),
        );
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let rules: Vec<_> = (report.findings.iter())
            .map(|f| (f.object, f.table.as_str(), f.key.as_str(), f.rule))
            .collect();
        assert_eq!(
            rules,
            [
                (Some(ObjectRef::new(4, 0)), "AnnotText", "Open", Rule::Type),
                (Some(ObjectRef::new(6, 0)), "-", "-", Rule::Reader),
            ],
            "{report}"
        );
        assert_eq!(report.findings[1].made, Made::Merged, "the trailer's");
        assert_eq!(report.trailer, Some(ObjectRef::new(6, 0)), "{report}");
        assert_eq!(report.checked.get("XRefStream"), Some(&1), "{report}");
    }

    #[test]
    fn a_required_key_absent_is_found_unless_inherited() {
        let no_rect = changed(clean(), 4, |annot| {
            annot.remove(b"Rect");
        });
        assert_eq!(
            placeless(&checked(&no_rect)),
            [finding(
                4,
                "Root/Pages/Kids[0]/Annots[0]",
                ("AnnotText", "Rect"),
                Rule::Missing,
                "absent"
            )]
        );

        // A page's MediaBox is inheritable: its parent's will do.
        let no_box = changed(clean(), 3, |page| {
            page.remove(b"MediaBox");
        });
        assert_eq!(
            placeless(&checked(&no_box)),
            [finding(
                3,
                "Root/Pages/Kids[0]",
                ("PageObject", "MediaBox"),
                Rule::Missing,
                "absent"
            )]
        );
        let inherited = changed(no_box, 2, |pages| {
            pages.set("MediaBox", numbers(&[0, 0, 612, 792]))
        });
        let report = checked(&inherited);
        assert_eq!(report.findings, [], "{report}");

        // A text field's /DA is inheritable: its parent's will do, and so
        // will the form's, the document-wide default.
        let field = |form: Dict, parent: Dict| {
            let mut file = changed(clean(), 1, |catalog| {
                let mut form = form;
                form.set("Fields", vec![r(7)]);
                catalog.set("AcroForm", form);
            });
            let mut parent = parent;
            parent.set("FT", Object::name("Tx"));
            parent.set("T", text("p"));
            parent.set("Kids", vec![r(6)]);
            file.extend([
                (
                    6,
                    dict! { "FT" => Object::name("Tx"), "T" => text("t"), "Parent" => r(7) }.into(),
                ),
                (7, parent.into()),
            ]);
            checked(&file)
        };
        let report = field(dict! {}, dict! {});
        assert_eq!(
            found(&report),
            [
                (Some(7), "FieldTx", "DA", Rule::Missing, "absent"),
                (Some(6), "FieldTx", "DA", Rule::Missing, "absent"),
            ],
            "{report}"
        );
        let da = || dict! { "DA" => text("/Helv 0 Tf 0 g") };
        for report in [field(da(), dict! {}), field(dict! {}, da())] {
            assert_eq!(report.findings, [], "{report}");
        }

        // An array shorter than its table's required rows.
        let line = changed(clean(), 4, |annot| {
            annot.set("Subtype", Object::name("Line"));
            annot.set("L", numbers(&[1, 2, 3]));
        });
        let report = checked(&line);
        assert_eq!(
            found(&report),
            [(Some(4), "ArrayOf_4Numbers", "3", Rule::Missing, "absent")],
            "{report}"
        );
    }

    #[test]
    fn an_object_is_checked_as_the_table_it_fits_best() {
        let square = changed(clean(), 4, |annot| {
            annot.set("Subtype", Object::name("Square"))
        });
        let report = checked(&square);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("AnnotSquare"), Some(&1), "{report}");
        assert_eq!(report.checked.get("AnnotText"), None, "{report}");
        assert_eq!(report.ties, 0, "{report}");

        // Without its Subtype, a square's keys fit a circle's table as well:
        // the two have the same rows. The first listed is taken, and counted.
        let ambiguous = changed(clean(), 4, |annot| {
            annot.remove(b"Subtype");
            annot.set("IC", numbers(&[1, 0, 0]));
            annot.set("RD", numbers(&[1, 1, 1, 1]));
        });
        let report = checked(&ambiguous);
        assert_eq!(report.ties, 1, "{report}");
        assert_eq!(report.checked.get("AnnotSquare"), Some(&1), "{report}");

        // A button field is a push button, a checkbox or a radio button by
        // its /Ff's bits alone.
        for (flags, table) in [
            (1 << 16, "FieldBtnPush"),
            (0, "FieldBtnCheckbox"),
            (1 << 15, "FieldBtnRadio"),
        ] {
            let field = dict! { "FT" => Object::name("Btn"), "T" => text("b"), "Ff" => flags };
            let mut form = changed(clean(), 1, |catalog| {
                catalog.set("AcroForm", dict! { "Fields" => vec![r(6)] })
            });
            form.push((6, field.into()));
            let report = checked(&form);
            assert_eq!(report.checked.get(table), Some(&1), "{report}");
            assert_eq!(report.ties, 0, "{report}");
        }

        // A structure parent tree's array is an array's table, even as long
        // as a structure element's table has rows (19). The page has marked
        // content of the tree's, so its entry in the parent tree.
        let tree = changed(clean(), 1, |catalog| catalog.set("StructTreeRoot", r(6)));
        let mut tree = changed(tree, 3, |page| page.set("StructParents", 0));
        tree.extend([
            (
                6,
                dict! {
                    "Type" => Object::name("StructTreeRoot"),
                    "K" => r(7),
                    "ParentTree" => dict! { "Nums" => vec![Object::from(0), r(8)] },
                }
                .into(),
            ),
            (
                7,
                dict! {
                    "Type" => Object::name("StructElem"),
                    "S" => Object::name("P"),
                    "P" => r(6),
                    "Pg" => r(3),
                    "K" => 0,
                }
                .into(),
            ),
            (8, Object::from(vec![r(7); 19]).into()),
        ]);
        let report = checked(&tree);
        assert_eq!(report.findings, [], "{report}");
        let tables = ["ArrayOfStructElemParentTree", "StructElem"];
        for table in tables {
            assert_eq!(report.checked.get(table), Some(&1), "{table}: {report}");
        }
        assert_eq!(report.ties, 0, "{report}");

        // One dictionary reached as a page's resources and as a square's
        // border style keeps the first, counted.
        let shared = changed(square, 3, |page| page.set("Resources", r(6)));
        let mut shared = changed(shared, 4, |annot| annot.set("BS", r(6)));
        shared.push((6, dict! {}.into()));
        let report = checked(&shared);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.two_contexts, 1, "{report}");
        assert_eq!(report.checked.get("BorderStyle"), None, "{report}");
    }

    /// Random numbers, by xorshift from a seed, as the crates' tests have
    /// them.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, below: usize) -> usize {
            (self.next() % below as u64) as usize
        }
    }

    /// For `table`, `n` dictionaries and streams made by `random` of its
    /// rows' keys, the wildcard's, `0`, `1*` and keys of no row, some
    /// written twice: their values null, of each simple kind, one of the
    /// names its rows take, an array, a dictionary, or a reference to an
    /// object of [`scored_file`] or to none; each with a number or not.
    fn dictionaries(
        random: &mut Random,
        table: &Table,
        n: usize,
    ) -> Vec<(Option<ObjectId>, Object)> {
        let mut keys: Vec<&[u8]> = table.rows.iter().map(|row| row.key.as_bytes()).collect();
        keys.extend([&b"*"[..], b"0", b"1*", b"NoSuchKey", b"Type"]);
        let mut names: Vec<&str> = (table.rows.iter())
            .flat_map(|row| row.possible_values.iter().flatten())
            .map(|v| v.item.as_str())
            .filter(|v| !v.starts_with("fn:") && !v.starts_with(['\'', '[']))
            .collect();
        names.extend(["Catalog", "Page", "Annot", "Font", "XObject", "Form"]);
        let value = |random: &mut Random| -> Object {
            match random.below(12) {
                0 => Value::Null.into(),
                1 => Object::from(random.below(2) == 0),
                2 => Object::from(random.below(100) as i64 - 10),
                3 => Object::from(random.below(100) as f64 / 4.0),
                4 | 5 => Object::name(names[random.below(names.len())]),
                6 => text("a string"),
                7 => numbers(&[0, 0, 10, 10][..2 + 2 * random.below(2)]),
                8 => dict! { "Type" => Object::name(names[random.below(names.len())]) }.into(),
                // 2 a null, 3 an integer, 4 a dictionary; 9 none.
                _ => r([1, 2, 3, 4, 9][random.below(5)]),
            }
        };
        (0..n)
            .map(|_| {
                let mut dict = Dict::new();
                for _ in 0..random.below(14) {
                    let key = keys[random.below(keys.len())];
                    let v = value(random);
                    dict.push(key, v);
                    if random.below(6) == 0 {
                        let v = value(random);
                        dict.push(key, v);
                    }
                }
                let id = (random.below(2) == 0).then_some(ObjectId::new(5, 0));
                let object = match random.below(4) {
                    0 => Object::stream(dict),
                    _ => Object::from(dict),
                };
                (id, object)
            })
            .collect()
    }

    /// A file for [`dictionaries`]' references: object 2 is null, 3 an
    /// integer and 4 a dictionary.
    fn scored_file() -> Vec<u8> {
        let objects = vec![
            (
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => r(5) }.into(),
            ),
            (2, Object::from(Value::Null).into()),
            (3, Object::from(7).into()),
            (4, dict! { "Type" => Object::name("Font") }.into()),
            (
                5,
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![], "Count" => 0 }.into(),
            ),
        ];
        written("1.7", &objects, Xref::Table)
    }

    /// Every table scores dictionaries made from a seed as it did looking
    /// each row's key up: keys written twice (the last entry the row's),
    /// nulls (absent from a dictionary), references to nothing, the
    /// wildcard's and a repeating row's key written as such, and keys of no
    /// row; at three versions, under no extension and under every one the
    /// model names; given a parent or none.
    #[test]
    fn every_table_scores_a_dictionary_as_by_each_rows_key() {
        let bytes = scored_file();
        let doc = bytes::document(&bytes, &bytes::Options::DEFAULT);
        let catalog = doc.get(ObjectId::new(1, 0)).unwrap();
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let model = Model::embedded();
        let grammar = || model.grammar();
        let made: Vec<_> = (grammar().tables())
            .map(|table| (table, dictionaries(&mut random, table, 24)))
            .collect();
        let made = &made;
        for version in [Version::new(1, 4), Version::new(1, 7), Version::new(2, 0)] {
            for extensions in [BTreeSet::new(), model.extensions()] {
                let options = Options {
                    version: Some(version.own()),
                    extensions,
                    ..Options::default()
                };
                let mut scored = 0;
                walking(&doc, None, &Hold::All(Made::Built), &options, |walk, _| {
                    for (table, dictionaries) in made {
                        for (n, (id, object)) in dictionaries.iter().enumerate() {
                            let parents: &[&Object] = match n % 2 {
                                0 => &[],
                                _ => &[catalog],
                            };
                            let by_entries = walk.score((*id, object), model.rows(table), parents);
                            let by_rows = walk.score_by_rows((*id, object), table, parents);
                            let at = (&table.name, version, n);
                            assert_eq!(by_entries, by_rows, "{at:?}: {}", render(object));
                            scored += 1;
                        }
                    }
                });
                assert_eq!(scored, 24 * grammar().tables().count());
            }
        }
    }

    /// A PossibleValues item that's a constant, not a predicate, is no
    /// `fn:RequiredValue`, so the walk reads it as a constant alone: every
    /// such item of every row of the model.
    #[test]
    fn a_constant_among_the_models_possible_values_is_no_required_value() {
        let (trailer, resolve) = (Dict::new(), pdf_objects::resolve_fn(|_: ObjectId| None));
        let grammar = Model::embedded().grammar();
        let file = FileCx::new(&trailer, Version::new(2, 0), resolve).grammar(grammar);
        let container = Object::from(Dict::new());
        let mut constants = 0;
        for table in grammar.tables() {
            for row in &table.rows {
                let cx = file.at(&container, At::Key(row.key.as_bytes()));
                for item in row.possible_values.iter().flatten() {
                    if !item.item.starts_with("fn:") {
                        let at = (&table.name, &row.key, &item.item);
                        assert_eq!(predicate::required_value(&item.item, &cx), None, "{at:?}");
                        constants += 1;
                    }
                }
            }
        }
        assert!(constants > 1000, "{constants}");
    }

    #[test]
    fn an_object_a_universal_table_reaches_first_is_checked_as_another_that_reaches_it() {
        // The catalog's structure tree comes before its pages, and its
        // element marks the annotation (`/OBJR`), whose `/Obj` the model
        // links to `_UniversalDictionary` alone: the walk reaches the
        // annotation there first.
        let mut tree = clean();
        tree[0].1 = dict! {
            "Type" => Object::name("Catalog"), "StructTreeRoot" => r(6), "Pages" => r(2),
        }
        .into();
        tree.extend([
            (6, dict! { "Type" => Object::name("StructTreeRoot"), "K" => r(7) }.into()),
            (
                7,
                dict! {
                    "Type" => Object::name("StructElem"), "S" => Object::name("Annot"), "P" => r(6), "Pg" => r(3),
                    "K" => dict! { "Type" => Object::name("OBJR"), "Obj" => r(4), "Pg" => r(3) },
                }
                .into(),
            ),
        ]);
        let tree = changed(tree, 4, |annot| annot.set("Open", text("yes")));
        let report = checked(&tree);
        assert_eq!(report.checked.get("ObjectReference"), Some(&1), "{report}");
        assert_eq!(report.checked.get("AnnotText"), Some(&1), "{report}");
        assert_eq!(report.checked.get("_UniversalDictionary"), None, "{report}");
        assert_eq!(
            found(&report),
            [(Some(4), "AnnotText", "Open", Rule::Type, "(yes)")],
            "checked as the annotation it is: {report}"
        );

        // Reached as nothing else, it's checked as that table, last.
        let alone = changed(tree, 3, |page| {
            page.remove(b"Annots");
        });
        let report = checked(&alone);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("AnnotText"), None, "{report}");
        assert_eq!(
            report.checked.get("_UniversalDictionary"),
            Some(&2),
            "{report}"
        );
    }

    /// `objects` written at 1.7 with a table and checked as one table an
    /// object, every object held as built.
    fn checked_one_table(objects: &[(u32, Body)]) -> Report {
        let bytes = written("1.7", objects, Xref::Table);
        let options = Options {
            one_table: true,
            ..Options::default()
        };
        check(
            &bytes::document(&bytes, &bytes::Options::DEFAULT),
            &Hold::All(Made::Built),
            &options,
        )
    }

    /// [`clean`] with an interactive form whose fields are objects 6 on,
    /// `roots` its top ones, and `widgets` on the page too; and the
    /// form's `/DA` when `da`.
    fn form(fields: Vec<Dict>, roots: &[u32], widgets: &[u32], da: bool) -> Vec<(u32, Body)> {
        let objects = changed(clean(), 1, |catalog| {
            let mut form = dict! { "Fields" => roots.iter().map(|&n| r(n)).collect::<Vec<_>>() };
            if da {
                form.set("DA", text("/Helv 0 Tf 0 g"));
            }
            catalog.set("AcroForm", form);
        });
        let mut objects = changed(objects, 3, |page| {
            let annots = [r(4)].into_iter().chain(widgets.iter().map(|&n| r(n)));
            page.set("Annots", annots.collect::<Vec<_>>());
        });
        objects.extend((6..).zip(fields).map(|(n, field)| (n, field.into())));
        objects
    }

    /// A widget's keys, on the page, with `more`.
    fn widget(more: Dict) -> Dict {
        let mut widget = dict! {
            "Type" => Object::name("Annot"),
            "Subtype" => Object::name("Widget"),
            "Rect" => numbers(&[10, 10, 110, 30]),
            "P" => r(3),
        };
        for (key, value) in more.iter() {
            widget.set(key, value.clone());
        }
        widget
    }

    fn script(js: &str) -> Object {
        dict! { "S" => Object::name("JavaScript"), "JS" => text(js) }.into()
    }

    #[test]
    fn a_field_and_its_widget_merged_are_checked_as_both() {
        // A text field with its one widget, one dictionary (ISO 32000-2
        // 12.5.6.19), and its triggers a widget's (/E) and a field's (/K).
        let merged = widget(dict! {
            "FT" => Object::name("Tx"),
            "T" => text("name"),
            "DA" => text("/Helv 12 Tf 0 g"),
            "V" => text("Ann"),
            "MaxLen" => -1,
            "AA" => dict! { "E" => script("enter()"), "K" => script("key()") },
        });
        let objects = form(vec![merged.clone()], &[6], &[6], false);
        let report = checked(&objects);
        assert_eq!(
            found(&report),
            [(
                Some(6),
                "FieldTx",
                "MaxLen",
                Rule::Special,
                "-1 (fn:Eval(@MaxLen>=0))"
            )],
            "{report}"
        );
        assert_eq!(report.unlisted, BTreeMap::new(), "{report}");
        for table in [
            "AnnotWidget",
            "FieldTx",
            "AddActionWidgetAnnotation",
            "AddActionFormField",
        ] {
            assert_eq!(report.checked.get(table), Some(&1), "{table}: {report}");
        }
        assert_eq!(report.checked.get("ActionECMAScript"), Some(&2), "{report}");
        assert_eq!((report.two_tables, report.two_contexts), (2, 0), "{report}");
        let objects_checked = report.objects();

        // As one table, as TestGrammar checks it, it's the widget alone: the
        // field's keys and triggers are unlisted, and its rules unchecked.
        let report = checked_one_table(&objects);
        let unlisted: Vec<(&str, &str)> = (report.findings.iter())
            .map(|f| {
                assert_eq!(f.rule, Rule::Unlisted, "{report}");
                (f.table.as_str(), f.key.as_str())
            })
            .collect();
        assert_eq!(
            unlisted,
            [
                ("AnnotWidget", "FT"),
                ("AnnotWidget", "DA"),
                ("AnnotWidget", "V"),
                ("AnnotWidget", "MaxLen"),
                ("AddActionWidgetAnnotation", "K"),
            ],
            "{report}"
        );
        assert_eq!(report.checked.get("FieldTx"), None, "{report}");
        assert_eq!(report.two_tables, 0, "{report}");
        // The same objects, each once, but the script the field's trigger
        // has.
        assert_eq!(report.objects() + 1, objects_checked, "{report}");

        // A rule both tables have, broken, is found once, as the first's.
        let mut name = merged.clone();
        name.set("T", 5);
        name.remove(b"MaxLen");
        let report = checked(&form(vec![name], &[6], &[6], false));
        assert_eq!(
            found(&report),
            [(Some(6), "AnnotWidget", "T", Rule::Type, "5")],
            "{report}"
        );

        // Each table's required keys: a text field's /DA, absent here and
        // from the form, as a field's.
        let mut plain = merged.clone();
        plain.remove(b"DA");
        plain.remove(b"MaxLen");
        let report = checked(&form(vec![plain.clone()], &[6], &[6], false));
        assert_eq!(
            found(&report),
            [(Some(6), "FieldTx", "DA", Rule::Missing, "absent")],
            "{report}"
        );
        assert_eq!(checked(&form(vec![plain], &[6], &[6], true)).findings, []);
    }

    #[test]
    fn a_merged_fields_table_is_its_type_and_flags_own_or_inherited() {
        // A radio button group, and a button of it with its widget: /FT and
        // /Ff from the group.
        let group = dict! {
            "FT" => Object::name("Btn"),
            "Ff" => 1 << 15,
            "T" => text("group"),
            "Kids" => vec![r(7)],
        };
        let button = widget(dict! { "Parent" => r(6), "T" => text("a") });
        let report = checked(&form(vec![group.clone(), button.clone()], &[6], &[7], true));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("FieldBtnRadio"), Some(&2), "{report}");
        assert_eq!(report.checked.get("AnnotWidget"), Some(&1), "{report}");
        assert_eq!(report.two_tables, 1, "{report}");

        // A widget with neither /T nor a key only fields have is one of its
        // field's widgets, and only that (12.7.4.2).
        let mut only = button;
        only.remove(b"T");
        let report = checked(&form(vec![group, only], &[6], &[7], true));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("FieldBtnRadio"), Some(&1), "{report}");
        assert_eq!(report.two_tables, 0, "{report}");

        // A field reached as a field's table first, here as a widget's
        // /Parent, and a widget by its /Subtype, is checked as the widget
        // too.
        let field = widget(dict! {
            "FT" => Object::name("Tx"),
            "T" => text("text"),
            "DA" => text("/Helv 0 Tf 0 g"),
            "Kids" => vec![r(7)],
        });
        let kid = widget(dict! { "Parent" => r(6) });
        let report = checked(&form(vec![field, kid], &[], &[7], false));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("FieldTx"), Some(&1), "{report}");
        assert_eq!(report.checked.get("AnnotWidget"), Some(&2), "{report}");
        assert_eq!(report.two_tables, 1, "{report}");
    }

    #[test]
    fn a_hide_action_names_a_field_by_its_fully_qualified_name() {
        // The embedded model's correction: a hide action's /T is a field's
        // fully qualified name, `group.box` here, where the model asks a
        // partial one.
        let group = dict! { "T" => text("group"), "Kids" => vec![r(7)] };
        let hide = |name: &str| dict! { "S" => Object::name("Hide"), "T" => text(name) };
        let field = |name: &str| {
            widget(dict! {
                "Parent" => r(6),
                "T" => text("box"),
                "FT" => Object::name("Btn"),
                "A" => hide(name),
            })
        };
        let objects = form(vec![group.clone(), field("group.box")], &[6], &[7], true);
        assert_eq!(checked(&objects).findings, []);
        let objects = form(vec![group, field("box")], &[6], &[7], true);
        assert_eq!(
            found(&checked(&objects)),
            [(
                Some(7),
                "ActionHide",
                "T",
                Rule::Special,
                "(box) (fn:Eval(fn:IsFullyQualifiedFieldName(@T)))"
            )]
        );
    }

    #[test]
    fn the_embedded_models_additions_list_a_fields_dr_and_a_forms_encodings() {
        // A text field with its own /DR, as PDF 1.4 defined, obsolete from
        // 1.5; and the form's /DR with an /Encoding resource of named
        // encodings, as Acrobat writes one.
        let field = widget(dict! {
            "FT" => Object::name("Tx"),
            "T" => text("name"),
            "DR" => dict! { "Font" => dict! { "Helv" => r(7) } },
        });
        let objects = form(vec![field], &[6], &[6], true);
        let mut objects = changed(objects, 1, |catalog| {
            let mut form = catalog.get(b"AcroForm").unwrap().as_dict().unwrap().clone();
            let encodings = dict! { "PDFDocEncoding" => dict! {
                "Type" => Object::name("Encoding"),
                "Differences" => vec![Object::from(24), Object::name("breve")],
            } };
            form.set(
                "DR",
                dict! { "Font" => dict! { "Helv" => r(7) }, "Encoding" => encodings },
            );
            catalog.set("AcroForm", form);
        });
        objects.push((
            7,
            dict! { "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"), "BaseFont" => Object::name("Helvetica") }.into(),
        ));
        let at_version = |version: &str| {
            let bytes = written(version, &objects, Xref::Table);
            checked_as(&bytes, &Hold::All(Made::Built))
        };
        let report = at_version("1.4");
        assert_eq!(report.unlisted, BTreeMap::new(), "{report}");
        assert_eq!(report.checked.get("EncodingMap"), Some(&1), "{report}");
        // The resources' /Encoding itself is deprecated from 1.2, as the
        // model has it; and a field's /DR from 1.5.
        let at = |table: &str, key: &str| (table.to_string(), key.to_string());
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(
            report.deprecated,
            BTreeMap::from([(at("Resource", "Encoding"), 1)]),
            "{report}"
        );
        let report = at_version("1.6");
        assert_eq!(
            report.deprecated.get(&at("FieldTx", "DR")),
            Some(&1),
            "{report}"
        );
    }

    #[test]
    fn a_key_another_table_reaching_its_object_lists_isnt_unlisted() {
        // One dictionary is a page's resources, reached first, and a
        // square's border style, which lists its /W.
        let square = changed(clean(), 4, |annot| {
            annot.set("Subtype", Object::name("Square"))
        });
        let shared = changed(square, 3, |page| page.set("Resources", r(6)));
        let mut shared = changed(shared, 4, |annot| annot.set("BS", r(6)));
        shared.push((6, dict! { "W" => 1 }.into()));
        let report = checked(&shared);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.unlisted, BTreeMap::new(), "{report}");
        assert_eq!(report.two_contexts, 1, "{report}");
        assert_eq!(report.checked.get("BorderStyle"), None, "{report}");

        let report = checked_one_table(&shared);
        assert_eq!(
            found(&report),
            [(Some(6), "Resource", "W", Rule::Unlisted, "1")],
            "{report}"
        );
        assert_eq!(
            report.unlisted,
            BTreeMap::from([(unlisted("Resource", "W", Class::Other), 1)]),
            "{report}"
        );
    }

    #[test]
    fn only_held_objects_are_found_in_but_all_are_walked() {
        let no_box = changed(clean(), 3, |page| {
            page.remove(b"MediaBox");
        });
        let bytes = written("1.7", &no_box, Xref::Table);
        let all = checked_as(&bytes, &Hold::All(Made::Built));
        assert_eq!(all.findings.len(), 1, "{all}");

        let annotation = BTreeMap::from([
            (ObjectRef::new(4, 0), Made::Merged),
            (ObjectRef::new(5, 0), Made::Built),
        ]);
        let report = checked_as(&bytes, &Hold::Only(annotation));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(
            report.checked,
            tables(&[
                ("FileTrailer", 1),
                ("AnnotText", 1),
                ("Appearance", 1),
                ("XObjectFormType1", 1),
                ("Resource", 1),
                ("ArrayOfNamesForProcSet", 1),
            ]),
            "the page isn't held, and its annotation is still an annotation"
        );

        let bogus = changed(no_box, 4, |annot| annot.set("Rect", Object::name("Bogus")));
        let bytes = written("1.7", &bogus, Xref::Table);
        let report = checked_as(
            &bytes,
            &Hold::Only(BTreeMap::from([(ObjectRef::new(4, 0), Made::Merged)])),
        );
        let held: Vec<_> = (report.findings.iter())
            .map(|f| (f.object, f.made, f.rule))
            .collect();
        assert_eq!(
            held,
            [(Some(ObjectRef::new(4, 0)), Made::Merged, Rule::Type)],
            "{report}"
        );
    }

    #[test]
    fn a_held_object_nothing_reaches_is_found() {
        let mut objects = changed(clean(), 1, |catalog| catalog.set("XXGenerators", r(7)));
        objects.extend([
            (
                6,
                dict! { "Type" => Object::name("Annot"), "Subtype" => Object::name("Text"), "Popup" => r(8) }.into(),
            ),
            (7, dict! { "Mine" => 1 }.into()),
            (8, dict! { "Subtype" => Object::name("Popup") }.into()),
        ]);
        let report = checked(&objects);
        let unreached = |n: u32, key: &str| (n, "-", "-", Rule::Unreached, key.to_string());
        let seen: Vec<_> = (report.findings.iter())
            .map(|f| {
                let n = f.object.unwrap().number;
                (n, f.path.as_str(), f.table.as_str(), f.rule, f.key.clone())
            })
            .collect();
        assert_eq!(
            seen,
            [unreached(6, "-"), unreached(8, "Popup")],
            "an object under a key the model doesn't list isn't one: {report}"
        );
        assert_eq!(
            report.unlisted,
            BTreeMap::from([(unlisted("Catalog", "XXGenerators", Class::Third), 1)])
        );

        // A reference to no object is found where it's written.
        let dangling = changed(clean(), 3, |page| page.set("Annots", vec![r(4), r(9)]));
        assert_eq!(
            placeless(&checked(&dangling)),
            [finding(
                3,
                "Root/Pages/Kids[0]/Annots",
                ("ArrayOfAnnots", "1"),
                Rule::Unresolved,
                "9 0 R"
            )]
        );
    }

    #[test]
    fn name_and_number_trees_are_walked_and_a_malformed_node_is_found() {
        let dest = || Object::from(vec![r(3), Object::name("Fit")]);
        let leaf = dict! {
            "Names" => vec![text("a"), dest(), text("b"), dest()],
            "Limits" => vec![text("a"), text("b")],
        };
        let labels =
            dict! { "Nums" => vec![Object::from(0), dict! { "S" => Object::name("D") }.into()] };
        let mut objects = changed(clean(), 1, |catalog| {
            catalog.set("Names", dict! { "Dests" => dict! { "Kids" => vec![r(6)] } });
            catalog.set("PageLabels", labels);
        });
        objects.push((6, leaf.into()));
        let report = checked(&objects);
        assert_eq!(report.findings, [], "{report}");
        for (table, n) in [
            ("name-tree", 2),
            ("number-tree", 1),
            ("Dest0Array", 2),
            ("PageLabel", 1),
        ] {
            assert_eq!(report.checked.get(table), Some(&n), "{table}: {report}");
        }

        let broken = changed(objects, 6, |leaf| {
            leaf.remove(b"Limits");
            leaf.set("Names", vec![text("a"), dest(), Object::from(3)]);
        });
        let report = checked(&broken);
        assert_eq!(
            found(&report),
            [
                (
                    Some(6),
                    "Name",
                    "Dests",
                    Rule::Tree,
                    "a node under the root without /Limits"
                ),
                (
                    Some(6),
                    "Name",
                    "Dests",
                    Rule::Tree,
                    "its last key, [2], has no value"
                ),
            ],
            "{report}"
        );
    }

    /// A tree's node is in the object it's written in, and held as that
    /// is: a kid written in place in another node, 6 0 R, is found in 6 0 R,
    /// and so is a value written in place in it, where they were the
    /// catalog's, which the root is written in, as the tree's read again
    /// finds the kid written in place there; a hold of 6 0 R alone holds
    /// them, and one of the catalog alone doesn't.
    #[test]
    fn a_kid_written_in_place_is_found_in_the_object_its_written_in() {
        // A destination whose left is a string, where it's a number or null.
        let dest = vec![r(3), Object::name("XYZ"), text("x"), 0.into(), 0.into()];
        let kid = dict! { "Names" => vec![text("a"), dest.into()] };
        let node = dict! {
            "Kids" => vec![Object::from(kid)],
            "Limits" => vec![text("a"), text("a")],
        };
        let mut objects = changed(clean(), 1, |catalog| {
            catalog.set("Names", dict! { "Dests" => dict! { "Kids" => vec![r(6)] } });
        });
        objects.push((6, node.into()));
        let bytes = written("1.7", &objects, Xref::Table);
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let limits = "a node under the root without /Limits";
        let in_six: Vec<_> = (found(&report).into_iter())
            .map(|(object, table, key, rule, _)| (object, table, key, rule))
            .collect();
        assert_eq!(
            in_six,
            [
                (Some(6), "Name", "Dests", Rule::Tree),
                (Some(6), "DestXYZArray", "2", Rule::Type),
                (Some(6), "Name", "Dests", Rule::Tree),
            ],
            "{report}"
        );
        assert_eq!(found(&report)[0].4, limits);
        let direct = "a kid is written in place, not as a reference";
        assert_eq!(found(&report)[2].4, direct);
        let only = |n| Hold::Only([(ObjectRef::new(n, 0), Made::Built)].into());
        let report = checked_as(&bytes, &only(6));
        let held: Vec<_> = (found(&report).into_iter())
            .map(|(object, _, _, rule, _)| (object, rule))
            .collect();
        let six = [
            (Some(6), Rule::Tree),
            (Some(6), Rule::Type),
            (Some(6), Rule::Tree),
        ];
        assert_eq!(held, six);
        let report = checked_as(&bytes, &only(1));
        assert_eq!(found(&report), [], "{report}");
    }

    /// A finding's `Debug`, and a report's, is bounded, whatever the file
    /// gives: a key of 2,000 bytes prints by its first 64 and its length,
    /// its end nowhere; a path and a value print as they are, cut where
    /// they were made, as the text report shows them, the text an
    /// encrypted file's reader decrypted too, and a name tree's key of
    /// 3,000 bytes by its first 80 in the value that says what's wrong
    /// under it, a value of no table or a reference to no object; and a
    /// report's paths, every held value's, print by their count. A
    /// password's `Debug`, and that of the options that hold one, gives no
    /// byte of it.
    #[test]
    fn a_findings_and_a_reports_debug_are_bounded() {
        use pdf_crypt::writer::{Kind, Settings};
        /// No finding's `Debug` comes to this, nor a report's to this more
        /// than its findings'.
        const BOUND: usize = 4096;
        const KEY_END: &str = "KeyEnd";
        const ENTRY_END: &str = "EntryEnd";
        let long = format!("{}{KEY_END}", "K".repeat(2000 - KEY_END.len()));
        let (key, value) = ("SecretKeyText", "SecretValueText");
        // A destination whose left is a string, where it's a number or null.
        let dest = vec![r(3), Object::name("XYZ"), text(value), 0.into(), 0.into()];
        // Two entries of the tree under keys of 3,000 bytes: a value of no
        // table, and a reference to no object.
        let entry = |first: &str| format!("{first}{}{ENTRY_END}", "T".repeat(3000));
        let (stray, dangling) = (entry("a"), entry("b"));
        let leaf = dict! {
            "Names" => vec![
                text(key),
                dest.into(),
                text(&stray),
                5.into(),
                text(&dangling),
                r(99),
            ],
            "Limits" => vec![text(key), text(key)],
        };
        let mut objects = changed(clean(), 1, |catalog| {
            catalog.set("Names", dict! { "Dests" => dict! { "Kids" => vec![r(6)] } });
            catalog.set(long.as_str(), true);
        });
        objects.push((6, leaf.into()));
        let settings = Settings {
            kind: Kind::Aes256,
            user: b"",
            owner: b"owner",
            p: -4,
            id: ID,
            encrypt_metadata: true,
        };
        let file = fixture::encrypted(&settings, &objects, dict! { "Root" => r(1) });
        for text in [key, value] {
            let written = file.windows(text.len()).any(|w| w == text.as_bytes());
            assert!(!written, "{text} is written in the clear");
        }
        let options = Options {
            paths: true,
            ..Options::default()
        };
        let report = open::check(&file, &Hold::All(Made::Built), &options).unwrap();
        // The key, whole in the finding, by its first 64 bytes and its
        // length.
        let unlisted = (report.findings.iter())
            .find(|f| f.rule == Rule::Unlisted)
            .unwrap_or_else(|| panic!("the key isn't found: {report}"));
        assert_eq!(unlisted.key, long, "{unlisted}");
        let debug = format!("{unlisted:?}");
        let cut = format!("key: {:?}...(2000 bytes),", "K".repeat(64));
        assert!(debug.contains(&cut), "{debug}");
        // A character the cut would split is left out before it.
        let mut split = unlisted.clone();
        split.key = format!("{}é{}", "K".repeat(63), "K".repeat(100));
        let cut = format!("key: {:?}...(165 bytes),", "K".repeat(63));
        assert!(format!("{split:?}").contains(&cut), "{split:?}");
        // A key within the bound, and the rest of a finding, as a derive
        // prints them: the path and the value the text report shows, the
        // decrypted string too.
        let quoting = (report.findings.iter())
            .find(|f| f.value.contains(value))
            .unwrap_or_else(|| panic!("no finding quotes the value: {report}"));
        assert!(quoting.path.contains(&format!("{{{key}}}")), "{report}");
        let Finding {
            path,
            table,
            key: found,
            rule,
            code,
            value: quoted,
            at,
            object,
            made,
            revision,
        } = quoting;
        assert_eq!(
            format!("{quoting:?}"),
            format!(
                "Finding {{ object: {object:?}, made: {made:?}, path: {path:?}, \
                 table: {table:?}, key: {found:?}, rule: {rule:?}, code: {code:?}, \
                 value: {quoted:?}, at: {at:?}, revision: {revision:?} }}"
            )
        );
        // What's wrong under a long key of the tree says the key by its
        // first 80 bytes, as the path would.
        let cut = |first: &str| format!("{first}{}…", "T".repeat(79));
        let values: Vec<(Rule, &str)> = (report.findings.iter())
            .filter(|f| f.value.contains("TTTT"))
            .map(|f| (f.rule, f.value.as_str()))
            .collect();
        let stray = format!("its {} is 5, of no table", cut("a"));
        let dangling = format!("its {} is 99 0 R, no object", cut("b"));
        assert_eq!(
            values,
            [
                (Rule::Tree, stray.as_str()),
                (Rule::Unresolved, dangling.as_str())
            ],
            "{report}"
        );
        // Each finding's within the bound, and the report's within its
        // findings' and the bound more: its paths by their count.
        let mut findings = 0;
        for finding in &report.findings {
            let debug = format!("{finding:?}");
            assert!(debug.len() < BOUND, "{} bytes: {debug}", debug.len());
            assert!(!debug.contains(KEY_END), "{debug}");
            assert!(!debug.contains(ENTRY_END), "{debug}");
            findings += debug.len();
        }
        assert!(report.paths.iter().any(|p| p.contains(key)), "{report}");
        let debug = format!("{report:?}");
        assert!(
            debug.len() < findings + BOUND,
            "{} bytes: {debug}",
            debug.len()
        );
        assert!(!debug.contains(KEY_END), "{debug}");
        // The key among the keys the model doesn't list, bounded too.
        let counted = (report.unlisted.keys())
            .find(|unlisted| unlisted.key == long)
            .unwrap_or_else(|| panic!("the key isn't counted: {report}"));
        assert_eq!(
            format!("{counted:?}"),
            format!(
                "Unlisted {{ table: \"Catalog\", key: {:?}...(2000 bytes), class: Other }}",
                "K".repeat(64)
            )
        );
        let n = report.paths.len();
        assert!(n > 4 && debug.contains(&format!("paths: {n} paths")));
        assert!(
            debug.starts_with("Report { version: Version { major: 1, minor: 7 }, before: None, ")
        );
        // A password, and the options and the report of a file it opens.
        let password = "OwnerPasswordText";
        let settings = Settings {
            user: b"UserPasswordText",
            owner: password.as_bytes(),
            ..settings
        };
        let file = fixture::encrypted(&settings, &objects, dict! { "Root" => r(1) });
        let given = Password::new(password.to_string());
        assert_eq!(format!("{given:?}"), "Password(..)");
        let options = Options {
            passwords: vec![given],
            ..Options::default()
        };
        let debug = format!("{options:?}");
        assert!(debug.contains("passwords: [Password(..)]"), "{debug}");
        assert!(debug.len() < BOUND, "{} bytes: {debug}", debug.len());
        let locked = open::check(&file, &Hold::All(Made::Built), &Options::default());
        assert!(matches!(locked, Err(OpenError::Locked { given: false })));
        let report = open::check(&file, &Hold::All(Made::Built), &options).unwrap();
        let mut snippets = Snippets::new(&file, &options);
        let lines: Vec<_> = (report.findings.iter()).map(|f| snippets.line(f)).collect();
        for shown in [
            debug,
            format!("{report:?}"),
            format!("{snippets:?}"),
            format!("{lines:?}"),
        ] {
            assert!(!shown.contains("Password") || shown.contains("Password(..)"));
            assert!(!shown.contains(password), "{shown}");
        }
        assert!(format!("{snippets:?}").len() < 128, "{snippets:?}");
    }

    /// A finding's line, and each of a report's, is one line, written
    /// escaped: a control or format character, a line or a paragraph
    /// separator the file gives it as `\u{..}`, its `\` and `"` as they
    /// are; a key or a value of more than 80 characters cut to 79 and `…`,
    /// after which it's escaped. The finding's fields keep what the file
    /// gave, as the JSON gives them.
    #[test]
    fn a_findings_line_and_a_reports_are_escaped_their_keys_and_values_cut() {
        let given = "A\u{1b}[31m\r\n\u{202e}\u{2028}\"\\";
        let shown = "A\\u{1b}[31m\\u{d}\\u{a}\\u{202e}\\u{2028}\"\\";
        let long = format!("{}é", "k".repeat(80));
        let mut finding = finding(
            1,
            &format!("Root/{given}"),
            ("Catalog", given),
            Rule::Duplicate,
            "1",
        );
        finding.value = format!("({given})");
        let line = finding.to_string();
        assert_eq!(
            line,
            format!("duplicate: Catalog/{shown} at Root/{shown}, in 1 0 R (built): ({shown})")
        );
        finding.key = long.clone();
        finding.value = format!("{}\u{1b}", "v".repeat(79));
        let line = finding.to_string();
        let cut = format!("{}…", "k".repeat(79));
        assert!(
            line.starts_with(&format!("duplicate: Catalog/{cut} at ")),
            "{line}"
        );
        assert!(
            line.ends_with(&format!("): {}\\u{{1b}}", "v".repeat(79))),
            "{line}"
        );
        assert_eq!(finding.key, long);

        let mut report = Report::default();
        let unlisted = |key: &str| Unlisted {
            table: "Catalog".to_string(),
            key: key.to_string(),
            class: Class::Other,
        };
        report.unlisted.insert(unlisted(given), 1);
        report.unlisted.insert(unlisted(&long), 1);
        report.findings.push(finding);
        let text = report.to_string();
        assert!(!text.contains(|c| c != '\n' && escapes(c)), "{text:?}");
        assert!(
            text.contains(&format!("\n  unlisted: Catalog/{shown} (other): 1\n")),
            "{text}"
        );
        assert!(
            text.contains(&format!("\n  unlisted: Catalog/{cut} (other): 1\n")),
            "{text}"
        );
        assert_eq!(
            text.lines().filter(|l| l.starts_with("- ")).count(),
            1,
            "{text}"
        );
    }

    /// A value shows a name, a dictionary's key and a string of more than
    /// 80 bytes by their first 80, cut where a character starts, a string's
    /// on a whole code unit of its encoding, and `…` after them, so it
    /// never shows half a character as U+FFFD, which the file doesn't have;
    /// one of 80 bytes whole.
    #[test]
    fn a_values_long_names_keys_and_strings_are_cut_at_a_character() {
        // 78 bytes, then a character of three over the 80th.
        let long = format!("{}€b", "é".repeat(39));
        let shown = format!("{}…", "é".repeat(39));
        assert_eq!(render(&Object::name(long.as_str())), format!("/{shown}"));
        let mut dict = Dict::new();
        dict.set(long.as_str(), 1);
        assert_eq!(render(&dict.into()), format!("<< /{shown} 1 >>"));
        // UTF-16BE, its mark and 38 units, then a pair the cut would split.
        let mut utf16 = vec![0xFE, 0xFF];
        let text = format!("{}😀b", "é".repeat(38));
        utf16.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(
            render(&Object::bytes(utf16)),
            format!("({}…)", "é".repeat(38))
        );
        let whole = "é".repeat(40);
        assert_eq!(render(&Object::name(whole.as_str())), format!("/{whole}"));
    }

    /// A path's key step, and a tree's entry, of more than 80 bytes is cut
    /// where the path is made, before a character the cut would split, and
    /// marked `…`, as a name in a value is; one of 80 is whole.
    #[test]
    fn a_paths_long_key_or_entry_is_cut_at_a_character() {
        let a = |n: usize| "a".repeat(n);
        let object = Object::from(1);
        fn step<'a>(
            up: Option<Rc<Trail<'a>>>,
            step: Step<'a>,
            object: &'a Object,
        ) -> Rc<Trail<'a>> {
            Rc::new(Trail { up, step, object })
        }
        let key = format!("{}€b", a(78));
        let whole = a(80);
        let trailer = step(None, Step::Trailer, &object);
        let root = step(Some(trailer), Step::Key(b"Root"), &object);
        let long = step(Some(root.clone()), Step::Key(key.as_bytes()), &object);
        let entry = step(Some(long), Step::Entry(format!("{}éz", a(79))), &object);
        assert_eq!(entry.path(), format!("Root/{}…{{{}…}}", a(78), a(79)));
        let kept = step(Some(root), Step::Key(whole.as_bytes()), &object);
        let entry = step(Some(kept), Step::Entry(whole.clone()), &object);
        assert_eq!(entry.path(), format!("Root/{whole}{{{whole}}}"));
    }

    #[test]
    fn every_walk_ends_on_cycles_and_deep_nesting() {
        // A /Parent cycle, up which the inheritable MediaBox is looked for.
        let cycle = changed(clean(), 3, |page| {
            page.remove(b"MediaBox");
        });
        let cycle = changed(cycle, 2, |pages| pages.set("Parent", r(3)));
        let report = checked(&cycle);
        let missing: Vec<_> = (found(&report).into_iter())
            .filter(|f| f.3 == Rule::Missing)
            .map(|f| (f.1, f.2))
            .collect();
        assert_eq!(missing, [("PageObject", "MediaBox")], "{report}");

        // An array that holds itself, and one nested past the cap, as a page
        // piece's private data.
        let mut deep = Object::from(Vec::new());
        for _ in 0..NESTING + 6 {
            deep = vec![deep].into();
        }
        let piece = dict! { "Writer" => dict! {
            "LastModified" => text("D:20261024"),
            "Private" => r(6),
        } };
        let mut objects = changed(clean(), 3, |page| {
            page.set("LastModified", text("D:20261024"));
            page.set("PieceInfo", piece);
        });
        objects.push((6, Object::from(vec![r(6), deep]).into()));
        let report = checked(&objects);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.truncated, 1, "{report}");
        assert_eq!(
            report.checked.get("_UniversalArray"),
            Some(&(NESTING + 1)),
            "{report}"
        );
    }

    /// An outline of 50,000 items, each reached from the one before by its
    /// `/Next`: the walk's way to the last is 50,000 steps long, and it's
    /// dropped without recursion, on a thread with an eighth of a test
    /// thread's stack, which a recursive drop of that many steps overflows.
    #[test]
    fn a_way_as_long_as_the_file_makes_it_drops_on_a_small_stack() {
        const ITEMS: u32 = 50_000;
        const STACK: usize = 256 << 10;
        let first = 7;
        let last = first + ITEMS - 1;
        let mut objects = changed(clean(), 1, |catalog| catalog.set("Outlines", r(6)));
        objects.push((
            6,
            dict! {
                "Type" => Object::name("Outlines"), "First" => r(first), "Last" => r(last),
                "Count" => i64::from(ITEMS),
            }
            .into(),
        ));
        for n in first..=last {
            let mut item = dict! { "Title" => text("An item"), "Parent" => r(6) };
            if n > first {
                item.set("Prev", r(n - 1));
            }
            if n < last {
                item.set("Next", r(n + 1));
            }
            objects.push((n, item.into()));
        }
        let bytes = written("1.7", &objects, Xref::Table);
        let report = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || checked_as(&bytes, &Hold::All(Made::Built)))
            .unwrap()
            .join()
            .expect("the walk ends");
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(
            report.checked.get("OutlineItem"),
            Some(&(ITEMS as usize)),
            "{report}"
        );
    }

    /// Whether `text` is a date as TestGrammar's `is_valid_pdf_date_string`
    /// reads one (`TestGrammar/src/Utils.cpp`, Copyright 2020-2022 PDF
    /// Association, Inc., Apache-2.0), ported: `D:` and a year, then as many
    /// of month, day, hour, minute and second as follow, two digits each and
    /// in range; then an offset's `Z`, `+` or `-`, its hours, an apostrophe
    /// and its minutes, each if there. Its expression is anchored only at the
    /// start, so anything after is let be.
    fn test_grammar_is_date(text: &str) -> bool {
        let Some(rest) = text.strip_prefix("D:") else {
            return false;
        };
        let b = rest.as_bytes();
        let two = |at: usize| {
            (b.get(at..at + 2))
                .filter(|d| d.iter().all(u8::is_ascii_digit))
                .map(|d| u32::from(d[0] - b'0') * 10 + u32::from(d[1] - b'0'))
        };
        if !b
            .get(..4)
            .is_some_and(|year| year.iter().all(u8::is_ascii_digit))
        {
            return false;
        }
        let mut at = 4;
        for range in [1..=12, 1..=31, 0..=23, 0..=59, 0..=59] {
            let Some(n) = two(at) else {
                break;
            };
            if !range.contains(&n) {
                return false;
            }
            at += 2;
        }
        if b.get(at).is_some_and(|c| b"Z+-".contains(c)) {
            at += 1;
        }
        if let Some(hours) = two(at) {
            if hours > 23 {
                return false;
            }
            at += 2;
        }
        if b.get(at) == Some(&b'\'') {
            at += 1;
        }
        two(at).is_none_or(|minutes| minutes <= 59)
    }

    #[test]
    fn a_date_reads_as_test_grammar_reads_one() {
        for (date, valid) in [
            ("D:2026", true),
            ("D:20261024", true),
            ("D:20261024153000Z", true),
            ("D:20261024153000+05'30'", true),
            ("D:20261024153000-08'00", true),
            ("D:2026102415", true),
            ("D:202610241530007", true),
            ("D:20261324", false),
            ("D:20261000", false),
            ("D:20261024246000", false),
            ("D:20261024153000+24'00'", false),
            ("D:20261024153000+05'60'", false),
            ("D:2026102415300099", false),
            ("D:26", false),
            ("20261024", false),
        ] {
            assert_eq!(is_date(date), valid, "{date}");
            assert_eq!(test_grammar_is_date(date), valid, "{date}");
        }
    }

    /// A million strings of a date's pieces, most of them dates' starts: the
    /// range's edges, each sign, apostrophes, lone digits, what might follow.
    #[test]
    fn a_date_reads_as_test_grammar_reads_one_on_a_million_strings() {
        const PIECES: &[&str] = &[
            "00", "01", "09", "10", "12", "13", "23", "24", "28", "29", "30", "31", "32", "59",
            "60", "99", "0", "1", "5", "9", "Z", "+", "-", "\'", "\'\'", " ", "x", "é", ":", "D:",
        ];
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        };
        let (mut dates, mut others) = (0, 0);
        let mut text = String::new();
        for _ in 0..1_000_000 {
            text.clear();
            let start = next() % 16;
            text.push_str(match start {
                0 => "",
                1 => "D:",
                2 => "D:202",
                _ => "D:2026",
            });
            // Fields good for most of a date's length, so that what comes
            // after them is reached as often as what stops them.
            if start >= 8 {
                let good = ["10", "24", "15", "30", "00"];
                text.extend(good.iter().copied().take(next() % 6));
            }
            for _ in 0..next() % 8 {
                text.push_str(PIECES[next() % PIECES.len()]);
            }
            let is = test_grammar_is_date(&text);
            assert_eq!(is_date(&text), is, "{text}");
            if is {
                dates += 1;
            } else {
                others += 1;
            }
        }
        assert!(dates > 100_000 && others > 100_000, "{dates}, {others}");
    }

    #[test]
    fn a_structure_trees_arrays_are_read_as_test_grammar_reads_them() {
        let structure = |attributes: Vec<Object>| {
            let mut objects = changed(clean(), 1, |catalog| catalog.set("StructTreeRoot", r(6)));
            let reference = dict! { "Type" => Object::name("OBJR"), "Obj" => r(4) };
            objects.extend([
                (
                    6,
                    dict! { "Type" => Object::name("StructTreeRoot"), "K" => r(7) }.into(),
                ),
                (
                    7,
                    dict! {
                        "Type" => Object::name("StructElem"),
                        "S" => Object::name("Form"),
                        "P" => r(6),
                        "Pg" => r(3),
                        "A" => attributes,
                        "K" => vec![Object::from(reference)],
                    }
                    .into(),
                ),
            ]);
            objects
        };
        // An attribute object's revision number may be left out: an element
        // that isn't one is the next attribute object.
        let table = || Object::from(dict! { "O" => Object::name("Table") });
        for attributes in [
            vec![table(), table()],
            vec![table(), Object::from(3), table()],
        ] {
            let report = checked(&structure(attributes));
            assert_eq!(report.findings, [], "{report}");
        }

        // An object reference in a /K array needs its own /Pg only when
        // its structure element has none: `parent::Pg` goes past the array
        // to the element.
        let report = checked(&structure(vec![table()]));
        assert!(
            !(report.unchecked.keys()).any(|u| u.key == "Pg"),
            "{report}"
        );
        let report = checked(&changed(structure(vec![table()]), 7, |element| {
            element.remove(b"Pg");
        }));
        assert_eq!(
            found(&report),
            [(Some(7), "ObjectReference", "Pg", Rule::Missing, "absent")],
            "{report}"
        );
    }

    /// A page the structure tree puts marked content on, and an image it
    /// points at, are content items, and need their entries in the
    /// parent tree.
    #[test]
    fn content_items_need_their_parent_tree_entries() {
        let tagged = |entries: bool| {
            let mut image = dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Image"),
                "Width" => 1,
                "Height" => 1,
                "ColorSpace" => Object::name("DeviceGray"),
                "BitsPerComponent" => 8,
            };
            let objects = changed(clean(), 1, |catalog| catalog.set("StructTreeRoot", r(6)));
            let mut objects = changed(objects, 3, |page| {
                page.set("Resources", dict! { "XObject" => dict! { "Im" => r(8) } });
                if entries {
                    page.set("StructParents", 0);
                }
            });
            if entries {
                image.set("StructParent", 1);
            }
            let reference = dict! { "Type" => Object::name("OBJR"), "Obj" => r(8) };
            objects.extend([
                (
                    6,
                    dict! { "Type" => Object::name("StructTreeRoot"), "K" => r(7) }.into(),
                ),
                (
                    7,
                    dict! {
                        "Type" => Object::name("StructElem"),
                        "S" => Object::name("Figure"),
                        "P" => r(6),
                        "Pg" => r(3),
                        "K" => vec![Object::from(0), Object::from(reference)],
                    }
                    .into(),
                ),
                (8, Body::stream(image, &[0])),
            ]);
            let report = checked(&objects);
            (found(&report).into_iter())
                .filter(|f| matches!(f.2, "StructParents" | "StructParent"))
                .map(|f| (f.0, f.1.to_string(), f.3))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            tagged(false),
            [
                (Some(3), "PageObject".to_string(), Rule::Missing),
                (Some(8), "XObjectImage".to_string(), Rule::Missing)
            ]
        );
        assert_eq!(tagged(true), []);
    }

    /// A page written directly in the page tree has no number of its own:
    /// a content item on the node it's in isn't on it.
    #[test]
    fn a_page_written_directly_isnt_the_page_tree_node_its_in() {
        let mut objects = clean();
        let at = objects.iter().position(|(n, _)| *n == 3).unwrap();
        let Body::Object(page) = objects.remove(at).1 else {
            panic!("page 3 is a dictionary");
        };
        let objects = changed(objects, 2, |pages| pages.set("Kids", vec![page]));
        let mut objects = changed(objects, 1, |catalog| catalog.set("StructTreeRoot", r(6)));
        let element = dict! { "Type" => Object::name("StructElem"), "S" => Object::name("P"), "P" => r(6), "Pg" => r(2), "K" => 0 };
        objects.extend([
            (
                6,
                dict! { "Type" => Object::name("StructTreeRoot"), "K" => r(7) }.into(),
            ),
            (7, element.into()),
        ]);
        let report = checked(&objects);
        assert_eq!(report.checked.get("PageObject"), Some(&1), "{report}");
        assert!(
            !(found(&report).iter()).any(|f| f.2 == "StructParents"),
            "{report}"
        );
        assert!(
            !(report.unchecked.keys()).any(|u| u.key == "StructParents"),
            "{report}"
        );
    }

    /// Two objects an object stream's header starts at one offset, page 3
    /// in the page tree and 4, which a structure element's `/Pg` names:
    /// read from the same bytes, they have one span, and their numbers
    /// tell them apart, so only 4 needs a `/StructParents`. The reader says
    /// 4 starts inside 3's bytes, a finding held as 4 is.
    #[test]
    fn objects_an_object_stream_starts_at_one_offset_are_told_apart_by_their_numbers() {
        let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";
        let data = [b"3 0 4 0 ".as_slice(), page].concat();
        let head = format!(
            "<< /Type /ObjStm /N 2 /First 8 /Length {} >>\nstream\n",
            data.len()
        );
        let objects: [(u32, Vec<u8>); 5] = [
            (
                1,
                b"<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 5 0 R >>".to_vec(),
            ),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (5, b"<< /Type /StructTreeRoot /K 6 0 R >>".to_vec()),
            (
                6,
                b"<< /Type /StructElem /S /P /P 5 0 R /Pg 4 0 R /K 0 >>".to_vec(),
            ),
            (10, [head.as_bytes(), &data, b"\nendstream"].concat()),
        ];
        let mut file = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        // Each object's cross-reference entry: its type, and two fields.
        let mut rows = [(0u8, 0usize, 0u16); 12];
        rows[0] = (0, 0, 65535);
        for (n, body) in &objects {
            rows[*n as usize] = (1, file.len(), 0);
            file.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
            file.extend_from_slice(body);
            file.extend_from_slice(b"\nendobj\n");
        }
        (rows[3], rows[4]) = ((2, 10, 0), (2, 10, 1));
        let xref = file.len();
        rows[11] = (1, xref, 0);
        let rows: Vec<u8> = (rows.iter())
            .flat_map(|&(kind, field, index)| {
                let field = u32::try_from(field).unwrap().to_be_bytes();
                [&[kind][..], &field, &index.to_be_bytes()].concat()
            })
            .collect();
        let dict = format!(
            "11 0 obj\n<< /Type /XRef /Size 12 /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            rows.len()
        );
        file.extend_from_slice(dict.as_bytes());
        file.extend_from_slice(&rows);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        assert_eq!(
            doc.get(ObjectId::new(3, 0)).unwrap().at(),
            doc.get(ObjectId::new(4, 0)).unwrap().at()
        );
        let report = check(&doc, &Hold::All(Made::Built), &Options::default());
        assert_eq!(report.checked.get("PageObject"), Some(&2), "{report}");
        let parents: Vec<_> = (found(&report).into_iter())
            .filter(|f| f.2 == "StructParents")
            .map(|f| (f.0, f.1, f.3))
            .collect();
        assert_eq!(
            parents,
            [(Some(4), "PageObject", Rule::Missing)],
            "{report}"
        );
        let inside = "it starts at byte 8 of object stream 10 0 R's data, \
                      inside 3 0 R, which runs from byte 8 to 80";
        let at = doc.get(ObjectId::new(4, 0)).unwrap().at();
        let said = |hold: &Hold| {
            let report = check(&doc, hold, &Options::default());
            (report.findings.into_iter())
                .filter(|f| f.rule == Rule::Reader)
                .inspect(|f| assert_eq!(f.code.as_str(), "reader/inside"))
                .map(|f| (f.object, f.made, f.value, f.at))
                .collect::<Vec<_>>()
        };
        let only = |id, made| Hold::Only(BTreeMap::from([(id, made)]));
        let holds = [
            (Hold::All(Made::Built), Made::Built),
            (only(ObjectRef::new(4, 0), Made::Built), Made::Built),
            (only(ObjectRef::new(4, 0), Made::Merged), Made::Merged),
        ];
        for (hold, made) in holds {
            let value = inside.to_string();
            assert_eq!(
                said(&hold),
                [(Some(ObjectRef::new(4, 0)), made, value, at.own())]
            );
        }
        assert_eq!(said(&only(ObjectRef::new(3, 0), Made::Built)), []);
    }

    /// An object stream [`with_object_streams`] writes: its number, the
    /// entries of its dictionary it's given, and its members, each its
    /// number and as written.
    type ObjStm<'a> = (u32, &'a str, &'a [(u32, &'a str)]);

    /// A file at 1.7 of `objects`, each written at its number as given,
    /// and of object streams, each its number, the entries of its
    /// dictionary but `/N`, `/First` and `/Length` (its `/Type` among
    /// them), and its members, each its number and as written; with a
    /// cross-reference stream listing every one, its trailer's `/Root` 1.
    fn with_object_streams(objects: &[(u32, &str)], streams: &[ObjStm]) -> Vec<u8> {
        let mut file = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        // Each object's cross-reference entry: its type, and two fields.
        let mut entries = BTreeMap::new();
        for &(n, body) in objects {
            entries.insert(n, (1u8, file.len(), 0u16));
            file.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        for &(n, dict, members) in streams {
            let (mut header, mut data) = (String::new(), String::new());
            for (i, &(m, body)) in members.iter().enumerate() {
                header.push_str(&format!("{m} {} ", data.len()));
                data.push_str(body);
                data.push('\n');
                entries.insert(m, (2, n as usize, i as u16));
            }
            let (count, first) = (members.len(), header.len());
            let length = first + data.len();
            entries.insert(n, (1, file.len(), 0));
            let head =
                format!("{n} 0 obj\n<< {dict} /N {count} /First {first} /Length {length} >>");
            let body = format!("{head}\nstream\n{header}{data}\nendstream\nendobj\n");
            file.extend_from_slice(body.as_bytes());
        }
        let own = entries.keys().max().map_or(1, |n| n + 1);
        let xref = file.len();
        entries.insert(own, (1, xref, 0));
        let rows: Vec<u8> = (0..=own)
            .flat_map(|n| {
                let (kind, field, index) = match (n, entries.get(&n)) {
                    (0, _) => (0, 0, 65535),
                    (_, Some(&entry)) => entry,
                    (_, None) => (0, 0, 0),
                };
                let field = u32::try_from(field).unwrap().to_be_bytes();
                [&[kind][..], &field, &index.to_be_bytes()].concat()
            })
            .collect();
        let dict = format!(
            "{own} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            own + 1,
            rows.len()
        );
        file.extend_from_slice(dict.as_bytes());
        file.extend_from_slice(&rows);
        file.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        file
    }

    /// A finding's object, path, table, key, rule and value.
    pub(super) type Walked<'a> = (Option<u32>, &'a str, &'a str, &'a str, Rule, &'a str);

    /// Each finding's object, path, table, key, rule and value.
    pub(super) fn walked(report: &Report) -> Vec<Walked<'_>> {
        (report.findings.iter())
            .map(|f| {
                let object = f.object.map(|id| id.number);
                let (path, table, key) = (f.path.as_str(), f.table.as_str(), f.key.as_str());
                (object, path, table, key, f.rule, f.value.as_str())
            })
            .collect()
    }

    /// An object stream is checked as `ObjectStream`, from its number,
    /// though nothing in the model links to one but another's `/Extends`:
    /// one that extends the catalog, with a key the model doesn't list,
    /// holding a page whose `/Rotate` is a string. Its `/Extends` is of a
    /// type its row doesn't allow; its key is counted unlisted, a finding
    /// where it's built; and the page is found in as before.
    #[test]
    fn an_object_stream_is_checked_from_its_number() {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> \
                    /Rotate (abc) >>";
        let file = with_object_streams(
            &[
                (1, "<< /Type /Catalog /Pages 2 0 R >>"),
                (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            ],
            &[(10, "/Type /ObjStm /Extends 1 0 R /Bogus 1", &[(3, page)])],
        );
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        let extends = "<< /Pages 2 0 R /Type /Catalog >>";
        assert_eq!(
            walked(&report),
            [
                (
                    Some(3),
                    "Root/Pages/Kids[0]",
                    "PageObject",
                    "Rotate",
                    Rule::Type,
                    "(abc)"
                ),
                (
                    Some(10),
                    "10 0 R",
                    "ObjectStream",
                    "Extends",
                    Rule::Type,
                    extends
                ),
            ],
            "{report}"
        );
        let extends_at = report.findings[1].at.unwrap();
        assert_eq!(
            &file[extends_at.start()..extends_at.end()],
            b"/Extends 1 0 R"
        );
        assert_eq!(report.checked.get("ObjectStream"), Some(&1), "{report}");
        let bogus = unlisted("ObjectStream", "Bogus", Class::Other);
        assert_eq!(report.unlisted, BTreeMap::from([(bogus, 1)]), "{report}");

        let built = check(&doc, &Hold::All(Made::Built), &Options::default());
        let unlisted: Vec<_> = (walked(&built).into_iter())
            .filter(|f| f.4 == Rule::Unlisted)
            .collect();
        assert_eq!(
            unlisted,
            [(
                Some(10),
                "10 0 R",
                "ObjectStream",
                "Bogus",
                Rule::Unlisted,
                "1"
            )],
            "{built}"
        );

        // Clean, it's checked and counted all the same, with no finding.
        let page = page.replace("/Rotate (abc)", "/Rotate 90");
        let file = with_object_streams(
            &[
                (1, "<< /Type /Catalog /Pages 2 0 R >>"),
                (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            ],
            &[(10, "/Type /ObjStm", &[(3, &page)])],
        );
        let report = checked_as(&file, &Hold::All(Made::Built));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.unlisted, BTreeMap::new(), "{report}");
        assert_eq!(report.checked.get("ObjectStream"), Some(&1), "{report}");
    }

    /// A document at `version` with a catalog (1) and an empty page tree
    /// (2), what's tested added to it.
    fn bare(version: Version) -> Document {
        let trailer = dict! { "Root" => Object::reference(1), "Size" => 7 };
        let mut doc = Document::new(version, trailer);
        doc.insert(
            1,
            dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
        );
        doc.insert(
            2,
            dict! { "Type" => Object::name("Pages"), "Kids" => Vec::<Object>::new(), "Count" => 0 },
        );
        doc
    }

    /// What `report` found: each finding's object, table, key and rule,
    /// sorted.
    fn faults(report: &Report) -> Vec<(Option<ObjectRef>, &str, &str, Rule)> {
        let mut found: Vec<_> = (report.findings.iter())
            .map(|f| (f.object, f.table.as_str(), f.key.as_str(), f.rule))
            .collect();
        found.sort();
        found
    }

    /// Object streams with a fault of each kind the table makes: a key it
    /// doesn't list, a required one missing, one of a type it doesn't
    /// allow, a value it doesn't allow or that fails its SpecialCase, one
    /// direct that must be indirect, a reference to nothing, a key written
    /// twice; and what they link to: a filter in an array that isn't one,
    /// directly and through a reference, and decode parameters, a
    /// dictionary and an array's, held to the first table of a filter's
    /// their keys fit as well as any (a tie, counted), as any stream's are.
    /// Each is found, in the object it's in, held as built, and counted,
    /// and the array referenced isn't unreached; held as merged, each is
    /// checked as well.
    #[test]
    fn an_object_streams_faults_are_found() {
        let mut doc = bare(Version::new(1, 7));
        let extended =
            dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0, "Length" => 0 };
        let container = dict! {
            "Type" => Object::name("ObjStm"),
            "First" => -1,
            "Length" => 10,
            "Filter" => vec![Object::name("Bogus")],
            "Extends" => Object::stream(extended),
            "Stray" => 1,
        };
        doc.insert(3, Object::stream(container));
        let container = dict! {
            "Type" => Object::name("ObjStm"),
            "N" => Object::name("x"),
            "First" => 0,
            "First" => 0,
            "DL" => -1,
            "Length" => Object::reference(99),
            "Filter" => Object::name("FlateDecode"),
            "DecodeParms" => dict! { "Predictor" => 3 },
        };
        doc.insert(4, Object::stream(container));
        let container = dict! {
            "Type" => Object::name("ObjStm"),
            "N" => 0,
            "First" => 0,
            "Length" => 0,
            "Filter" => Object::reference(6),
            "DecodeParms" => vec![dict! { "Predictor" => 3 }.into(), Object::null()],
        };
        doc.insert(5, Object::stream(container));
        doc.insert(6, vec![Object::name("FlateDecode"), Object::name("Bogus")]);
        let hold = Hold::Only(
            (3..=6)
                .map(|n| (ObjectRef::new(n, 0), Made::Built))
                .collect(),
        );
        let report = check(&doc, &hold, &Options::default());
        let at = |n| Some(ObjectRef::new(n, 0));
        assert_eq!(
            faults(&report),
            [
                (at(3), "ArrayOfCompressionFilterNames", "0", Rule::Value),
                (at(3), "ObjectStream", "Extends", Rule::Indirect),
                (at(3), "ObjectStream", "First", Rule::Value),
                (at(3), "ObjectStream", "N", Rule::Missing),
                (at(3), "ObjectStream", "Stray", Rule::Unlisted),
                (at(4), "FilterLZWDecode", "Predictor", Rule::Value),
                (at(4), "ObjectStream", "DL", Rule::Value),
                (at(4), "ObjectStream", "DL", Rule::Special),
                (at(4), "ObjectStream", "First", Rule::Duplicate),
                (at(4), "ObjectStream", "Length", Rule::Unresolved),
                (at(4), "ObjectStream", "N", Rule::Type),
                (at(5), "FilterLZWDecode", "Predictor", Rule::Value),
                (at(6), "ArrayOfCompressionFilterNames", "1", Rule::Value),
            ],
            "{report}"
        );
        // The three, and the one that the first extends.
        assert_eq!(report.checked.get("ObjectStream"), Some(&4), "{report}");
        let filters = report.checked.get("FilterLZWDecode");
        assert_eq!((filters, report.ties), (Some(&2), 2), "{report}");
        let merged = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(merged.checked.get("ObjectStream"), Some(&4), "{merged}");
    }

    /// An object stream in a file of a version before object streams came
    /// in (1.5): each of its keys is too new.
    #[test]
    fn an_object_stream_before_1_5_is_too_new() {
        let mut doc = bare(Version::new(1, 4));
        let container =
            dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0, "Length" => 0 };
        doc.insert(3, Object::stream(container));
        let report = check(
            &doc,
            &Hold::Only([(ObjectRef::new(3, 0), Made::Built)].into()),
            &Options::default(),
        );
        let at = Some(ObjectRef::new(3, 0));
        assert_eq!(
            faults(&report),
            [
                (at, "ObjectStream", "First", Rule::TooNew),
                (at, "ObjectStream", "Length", Rule::TooNew),
                (at, "ObjectStream", "N", Rule::TooNew),
                (at, "ObjectStream", "Type", Rule::TooNew),
            ],
            "{report}"
        );
    }

    /// The object streams of a file a writer packs, each checked as
    /// `ObjectStream`, clean.
    #[test]
    fn the_object_streams_a_writer_packs_check_clean() {
        use pdf_structure::write;
        let objects: Vec<(u32, Object)> = (clean().into_iter())
            .map(|(n, body)| match body {
                Body::Object(object) => (n, object),
                Body::Stream(dict, data) => (n, crate::object::Stream::new(dict, data).into()),
            })
            .collect();
        let mut options = write::Options::DEFAULT;
        options.kind = crate::source::XrefKind::Stream;
        options.pack = Some(write::Pack::DEFAULT);
        let bodies =
            (objects.iter()).map(|(n, object)| (ObjectId::new(*n, 0), write::Body::from(object)));
        let mut file = Vec::new();
        let trailer = dict! { "Root" => r(1) };
        write::full(&mut file, bodies, &trailer, None, None, &options).unwrap();
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        let containers = doc.objects().filter(|&(_, o)| object_stream(o)).count();
        assert_eq!(containers, 1);
        assert!(
            doc.get(ObjectId::new(4, 0))
                .unwrap()
                .at()
                .unwrap()
                .stream()
                .is_some()
        );
        let report = checked_as(&file, &Hold::All(Made::Built));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("ObjectStream"), Some(&1), "{report}");
    }

    /// An object stream without its `/N`, its `/First` a name, is found
    /// for each.
    #[test]
    fn an_object_streams_required_keys_and_their_types_are_checked() {
        let mut doc = bare(Version::new(1, 7));
        let container =
            dict! { "Type" => Object::name("ObjStm"), "First" => Object::name("x"), "Length" => 0 };
        doc.insert(10, Object::stream(container));
        let report = check(&doc, &Hold::All(Made::Built), &Options::default());
        assert_eq!(
            walked(&report),
            [
                (
                    Some(10),
                    "10 0 R",
                    "ObjectStream",
                    "First",
                    Rule::Type,
                    "/x"
                ),
                (
                    Some(10),
                    "10 0 R",
                    "ObjectStream",
                    "N",
                    Rule::Missing,
                    "absent"
                ),
                NO_PAGES,
            ],
            "{report}"
        );
    }

    /// An object stream's `/Extends` goes on to the one it names, which is
    /// checked from its own number, whether it's numbered after the one
    /// naming it or before; every path recorded is each one's own. A cycle
    /// of them is a SpecialCase false in each.
    #[test]
    fn an_object_streams_extends_meets_the_one_it_names_from_its_own_number() {
        let mut doc = bare(Version::new(1, 7));
        let container = |extends: Option<u32>| {
            let mut dict =
                dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0, "Length" => 0 };
            if let Some(n) = extends {
                dict.set("Extends", r(n));
            }
            Object::stream(dict)
        };
        // 10 extends 12, numbered after it, and 13 extends 11, before it.
        doc.insert(10, container(Some(12)));
        doc.insert(11, container(None));
        doc.insert(12, container(None));
        doc.insert(13, container(Some(11)));
        let options = Options {
            paths: true,
            ..Options::default()
        };
        let report = check(&doc, &Hold::All(Made::Built), &options);
        assert_eq!(walked(&report), [NO_PAGES], "{report}");
        assert_eq!(report.checked.get("ObjectStream"), Some(&4), "{report}");
        let paths: Vec<_> = (report.paths.iter())
            .filter(|path| path.contains(" R"))
            .collect();
        assert_eq!(paths, ["10 0 R", "11 0 R", "12 0 R", "13 0 R"]);

        // 20 and 21 extend each other.
        doc.insert(20, container(Some(21)));
        doc.insert(21, container(Some(20)));
        let report = check(&doc, &Hold::All(Made::Built), &options);
        let specials: Vec<_> = (walked(&report).into_iter())
            .map(|(n, path, _, key, rule, _)| (n, path, key, rule))
            .collect();
        assert_eq!(
            specials,
            [
                (Some(20), "20 0 R", "Extends", Rule::Special),
                (Some(21), "21 0 R", "Extends", Rule::Special),
                (Some(2), "Root/Pages", "Kids", Rule::PageTree),
            ],
            "{report}"
        );
        assert_eq!(report.checked.get("ObjectStream"), Some(&6), "{report}");
    }

    /// What an object stream refers to is reached through it, as through
    /// any object walked: its `/Length`, by reference, which nothing else
    /// refers to, isn't unreached.
    #[test]
    fn what_an_object_stream_refers_to_is_reached_through_it() {
        let mut doc = bare(Version::new(1, 7));
        let container =
            dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0, "Length" => r(5) };
        doc.insert(10, Object::stream(container));
        doc.insert(5, 0);
        let report = check(&doc, &Hold::All(Made::Built), &Options::default());
        assert_eq!(walked(&report), [NO_PAGES], "{report}");
        assert_eq!(report.checked.get("ObjectStream"), Some(&1), "{report}");
    }

    /// A value through a chain of references, as ISO 32000-2 reads one
    /// (7.3.10): followed through as many as [`HOPS`], each object on the
    /// way, only a reference, reached with the value it comes to; past
    /// them, not followed, and what it comes to counted as not checked, not
    /// found unresolved, the objects on the way reached as far as it went
    /// and what it goes on to not found unreached. A loop of references
    /// names no object: unresolved, at the reference met again, its objects
    /// reached, however long it is; and so a chain to an object the file
    /// hasn't.
    #[test]
    fn a_chain_of_references_is_followed_and_what_it_passes_through_is_reached() {
        // The annotation's /Contents through a chain of `n` references,
        // objects 20 on, the last of them to its text.
        let chained = |n: u32| {
            let mut objects = changed(clean(), 4, |annot| annot.set("Contents", r(20)));
            for k in 0..n - 1 {
                objects.push((20 + k, r(21 + k).into()));
            }
            objects.push((19 + n, text("A note").into()));
            checked(&objects)
        };
        let most = u32::try_from(HOPS).unwrap();
        for n in [2, 3, most] {
            let report = chained(n);
            assert_eq!(found(&report), [], "{n}: {report}");
            assert_eq!(report.unchecked, BTreeMap::new(), "{n}: {report}");
        }
        // One more, and more again: the text past them isn't unreached, nor
        // what the rest of the chain goes through.
        let report = chained(most + 1);
        assert_eq!(found(&report), [], "{report}");
        assert_eq!(found(&chained(2 * most + 5)), [], "{report}");
        let unchecked = |column: &'static str| Unchecked {
            column,
            why: CHAIN.to_string(),
            table: "AnnotText".to_string(),
            key: "Contents".to_string(),
        };
        let counted = BTreeMap::from([(unchecked("Type"), 1)]);
        let report_unchecked: BTreeMap<_, _> = (report.unchecked.iter())
            .filter(|(u, _)| u.why == CHAIN)
            .map(|(u, &n)| (u.clone(), n))
            .collect();
        assert_eq!(report_unchecked, counted, "{report}");
        // A loop: 20 to 21 and back.
        let mut objects = changed(clean(), 4, |annot| annot.set("Contents", r(20)));
        objects.push((20, r(21).into()));
        objects.push((21, r(20).into()));
        let report = checked(&objects);
        assert_eq!(
            found(&report),
            [(Some(4), "AnnotText", "Contents", Rule::Unresolved, "20 0 R")],
            "{report}"
        );
        // A loop longer than the references followed is a loop too, however
        // far past them it's met again: unresolved there, nothing of it
        // unreached, nothing counted past the cap. Objects 20 to 20 + n - 1,
        // the last back to `into`.
        let ring = |n: u32, into: u32| {
            let mut objects = changed(clean(), 4, |annot| annot.set("Contents", r(20)));
            for k in 0..n {
                let next = if k + 1 < n { 20 + k + 1 } else { 20 + into };
                objects.push((20 + k, r(next).into()));
            }
            checked(&objects)
        };
        for (n, into) in [(most + 1, 0), (40, 0), (40, 5), (200, 150)] {
            let report = ring(n, into);
            let met = format!("{} 0 R", 20 + into);
            assert_eq!(
                found(&report),
                [(
                    Some(4),
                    "AnnotText",
                    "Contents",
                    Rule::Unresolved,
                    met.as_str()
                )],
                "{n} into {into}: {report}"
            );
            assert!(
                (report.unchecked.keys()).all(|u| u.why != CHAIN),
                "{n} into {into}: {report}"
            );
        }
        // A chain to 99, which the file hasn't.
        let mut objects = changed(clean(), 4, |annot| annot.set("Contents", r(20)));
        objects.push((20, r(21).into()));
        objects.push((21, r(99).into()));
        let report = checked(&objects);
        assert_eq!(
            found(&report),
            [(Some(4), "AnnotText", "Contents", Rule::Unresolved, "99 0 R")],
            "{report}"
        );
    }

    /// A stream whose `/Type` is the string `(ObjStm)` is no object stream,
    /// to the reader or to the check: its objects don't read, a reference
    /// to one is unresolved, and it's unreached.
    #[test]
    fn a_stream_whose_type_is_a_string_is_no_object_stream() {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";
        let file = with_object_streams(
            &[(1, "<< /Type /Catalog /Pages 2 0 R >>")],
            &[(
                10,
                "/Type (ObjStm)",
                &[(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"), (3, page)],
            )],
        );
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        let why = pdf_objects::chain(&doc.get(ObjectId::new(2, 0)).unwrap_err()).to_string();
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(report.checked.get("ObjectStream"), None, "{report}");
        let unread = "stream << /First 9 /N 2 /Type (ObjStm) >>";
        assert_eq!(
            walked(&report),
            [
                (
                    Some(1),
                    "Root",
                    "Catalog",
                    "Pages",
                    Rule::Unresolved,
                    "2 0 R"
                ),
                (Some(2), "-", "-", "-", Rule::Unresolved, why.as_str()),
                (Some(3), "-", "-", "-", Rule::Unresolved, why.as_str()),
                (Some(10), "-", "-", "-", Rule::Unreached, unread),
            ],
            "{report}"
        );
    }

    /// An object in an object stream through a filter the reader doesn't
    /// take is unresolved, said in the reader's words with why its object
    /// stream doesn't decode, the reason it holds as its source.
    #[test]
    fn an_object_in_an_object_stream_the_reader_doesnt_decode_says_why() {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";
        let file = with_object_streams(
            &[(1, "<< /Type /Catalog /Pages 2 0 R >>")],
            &[(
                10,
                "/Type /ObjStm /Filter /XXXXXDecode",
                &[(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"), (3, page)],
            )],
        );
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        let why = "its object stream 10 0 R doesn't decode: its filter /XXXXXDecode isn't one the reader decodes";
        let unresolved: Vec<_> = (walked(&report).into_iter())
            .filter(|w| w.4 == Rule::Unresolved && w.1 == "-")
            .collect();
        assert_eq!(
            unresolved,
            [
                (Some(2), "-", "-", "-", Rule::Unresolved, why),
                (Some(3), "-", "-", "-", Rule::Unresolved, why),
            ],
            "{report}"
        );
    }

    /// An object stream is held as any object, by its number: under a hold
    /// of other objects it's walked, and not found in; a hold file naming
    /// it holds it, as it says it was made.
    #[test]
    fn an_object_stream_is_held_by_its_number() {
        let mut doc = bare(Version::new(1, 7));
        let container =
            dict! { "Type" => Object::name("ObjStm"), "N" => -1, "First" => 0, "Length" => 0 };
        doc.insert(10, Object::stream(container));
        let other = Hold::parse("1 0 built\n").unwrap();
        let report = check(&doc, &other, &Options::default());
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("ObjectStream"), None, "{report}");
        for (named, made) in [
            ("10 0 built\n", Made::Built),
            ("10 0 merged\n", Made::Merged),
        ] {
            let report = check(&doc, &Hold::parse(named).unwrap(), &Options::default());
            let held: Vec<_> = (report.findings.iter())
                .map(|f| (f.object, f.made, f.key.as_str(), f.rule))
                .collect();
            assert_eq!(
                held,
                [(Some(ObjectRef::new(10, 0)), made, "N", Rule::Value)],
                "{report}"
            );
        }
    }

    /// An object stream the walk from the trailer reached first as another
    /// table, as a page's contents, stays that: reached again as
    /// `ObjectStream`, it's counted in two contexts, not checked twice, and
    /// its keys that table lists aren't unlisted.
    #[test]
    fn an_object_stream_reached_as_another_table_stays_it() {
        let mut doc = bare(Version::new(1, 7));
        doc.insert(
            2,
            dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
        );
        let page = dict! {
            "Type" => Object::name("Page"),
            "Parent" => r(2),
            "MediaBox" => numbers(&[0, 0, 612, 792]),
            "Resources" => dict! {},
            "Contents" => r(10),
        };
        doc.insert(3, page);
        let container =
            dict! { "Type" => Object::name("ObjStm"), "N" => 0, "First" => 0, "Length" => 0 };
        doc.insert(10, Object::stream(container));
        let report = check(&doc, &Hold::All(Made::Built), &Options::default());
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.unlisted, BTreeMap::new(), "{report}");
        assert_eq!(report.checked.get("Stream"), Some(&1), "{report}");
        assert_eq!(report.checked.get("ObjectStream"), None, "{report}");
        assert_eq!(report.two_contexts, 1, "{report}");
    }

    /// A file written by hand a section at a time, for its revisions: each
    /// object at its number as given, or in an object stream, and each
    /// section a table or a cross-reference stream listing the numbers
    /// given, those written and not freed in use, the rest free.
    pub(super) struct Sections {
        pub(super) out: Vec<u8>,
        /// Where each object written and not freed starts.
        at: BTreeMap<u32, usize>,
        /// Each object written in an object stream and not freed: the
        /// stream's number, and its index there.
        packed: BTreeMap<u32, (u32, u16)>,
    }

    impl Sections {
        pub(super) fn new(version: &str) -> Sections {
            Sections {
                out: format!("%PDF-{version}\n").into_bytes(),
                at: BTreeMap::new(),
                packed: BTreeMap::new(),
            }
        }

        /// Object `n`, `body` as written.
        pub(super) fn object(&mut self, n: u32, body: &str) -> &mut Sections {
            self.packed.remove(&n);
            self.at.insert(n, self.out.len());
            let object = format!("{n} 0 obj\n{body}\nendobj\n");
            self.out.extend_from_slice(object.as_bytes());
            self
        }

        /// Object stream `n`, unfiltered, its dictionary `entries` with its
        /// `/Type`, `/N`, `/First` and `/Length`, of `members`, each its
        /// number and as written, a line each, which only a
        /// cross-reference stream lists.
        pub(super) fn object_stream(
            &mut self,
            n: u32,
            entries: &str,
            members: &[(u32, &str)],
        ) -> &mut Sections {
            self.packing(n, entries, members, false)
        }

        /// [`Sections::object_stream`] with no more entries, its data
        /// written in hex through `/ASCIIHexDecode`, which a reader decodes,
        /// and so counts against its budget.
        pub(super) fn hex_object_stream(
            &mut self,
            n: u32,
            members: &[(u32, &str)],
        ) -> &mut Sections {
            self.packing(n, "", members, true)
        }

        /// [`Sections::object_stream`], its data in hex where `hex` says.
        fn packing(
            &mut self,
            n: u32,
            entries: &str,
            members: &[(u32, &str)],
            hex: bool,
        ) -> &mut Sections {
            let (mut header, mut data) = (String::new(), String::new());
            for &(m, body) in members {
                header.push_str(&format!("{m} {} ", data.len()));
                data.push_str(body);
                data.push('\n');
            }
            let (count, first) = (members.len(), header.len());
            let plain = format!("{header}{data}");
            let (data, filter) = match hex {
                false => (plain, ""),
                true => {
                    let hex: String = plain.bytes().map(|b| format!("{b:02x}")).collect();
                    (hex + ">", " /Filter /ASCIIHexDecode")
                }
            };
            let length = data.len();
            let body = format!(
                "<< /Type /ObjStm /N {count} /First {first} /Length {length}{filter}{entries} >>\n\
                 stream\n{data}\nendstream"
            );
            self.object(n, &body);
            for (i, &(m, _)) in members.iter().enumerate() {
                self.at.remove(&m);
                self.packed.insert(m, (n, u16::try_from(i).unwrap()));
            }
            self
        }

        /// Object `n` freed, as the next section lists it.
        pub(super) fn free(&mut self, n: u32) -> &mut Sections {
            self.at.remove(&n);
            self.packed.remove(&n);
            self
        }

        /// A table of `numbers`, each a subsection of its own, and its
        /// trailer, `trailer`'s entries; where it starts.
        pub(super) fn table(&mut self, numbers: &[u32], trailer: &str) -> usize {
            let xref = self.out.len();
            let mut table = String::from("xref\n");
            for &n in numbers {
                assert!(!self.packed.contains_key(&n), "a table lists {n}");
                let row = match self.at.get(&n) {
                    Some(at) if n > 0 => format!("{at:010} 00000 n \n"),
                    _ => format!("0000000000 {:05} f \n", if n == 0 { 65535 } else { 1 }),
                };
                table.push_str(&format!("{n} 1\n{row}"));
            }
            table.push_str(&format!("trailer\n<< {trailer} >>\n"));
            self.out.extend_from_slice(table.as_bytes());
            xref
        }

        /// Cross-reference stream `n`, listing `numbers` and itself, its
        /// rows unfiltered, with `trailer`'s entries, `/Length` among them
        /// when they have one; where it starts.
        pub(super) fn stream(&mut self, n: u32, numbers: &[u32], trailer: &str) -> usize {
            let xref = self.out.len();
            self.at.insert(n, xref);
            let mut listed = numbers.to_vec();
            listed.push(n);
            listed.sort_unstable();
            listed.dedup();
            let (mut rows, mut index) = (Vec::new(), String::new());
            for &m in &listed {
                let (kind, field, generation) = match (self.at.get(&m), self.packed.get(&m)) {
                    (Some(&at), _) if m > 0 => (1u8, at, 0u16),
                    (_, Some(&(stream, index))) if m > 0 => (2, stream as usize, index),
                    _ => (0, 0, if m == 0 { 65535 } else { 1 }),
                };
                rows.push(kind);
                rows.extend_from_slice(&u32::try_from(field).unwrap().to_be_bytes());
                rows.extend_from_slice(&generation.to_be_bytes());
                index.push_str(&format!("{m} 1 "));
            }
            let numbers = self.at.keys().chain(self.packed.keys());
            let size = numbers.max().map_or(1, |n| n + 1);
            let length = match trailer.contains("/Length") {
                true => String::new(),
                false => format!(" /Length {}", rows.len()),
            };
            let head = format!(
                "{n} 0 obj\n<< /Type /XRef /Size {size} /W [1 4 2] /Index [{index}] {trailer}{length} >>\nstream\n"
            );
            self.out.extend_from_slice(head.as_bytes());
            self.out.extend_from_slice(&rows);
            self.out.extend_from_slice(b"\nendstream\nendobj\n");
            xref
        }

        /// `startxref`, giving `at`, and `%%EOF`.
        pub(super) fn end(&mut self, at: usize) -> &mut Sections {
            let end = format!("startxref\n{at}\n%%EOF\n");
            self.out.extend_from_slice(end.as_bytes());
            self
        }
    }

    /// A catalog, object 1, of an empty page tree, object 2.
    pub(super) const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R >>";
    pub(super) const PAGES: &str = "<< /Type /Pages /Kids [] /Count 0 >>";

    /// What an empty page tree, object 2 of [`bare`]'s documents and of
    /// [`PAGES`]' files, is found as ([`walked`]): a tree of no pages (ISO
    /// 32000-2, 7.7.3.2, erratum 271), which a test that holds every
    /// finding of one expects.
    pub(super) const NO_PAGES: Walked = (
        Some(2),
        "Root/Pages",
        "PageTreeNodeRoot",
        "Kids",
        Rule::PageTree,
        "the page tree has no pages",
    );

    /// The checks not made, each its column, why, table and key, and how
    /// many.
    pub(super) fn not_made(report: &Report) -> Vec<(&str, &str, &str, &str, usize)> {
        (report.unchecked.iter())
            .map(|(u, &n)| {
                (
                    u.column,
                    u.why.as_str(),
                    u.table.as_str(),
                    u.key.as_str(),
                    n,
                )
            })
            .collect()
    }

    /// An earlier revision's trailer is checked as the newest is, from
    /// `trailer K`, K its revision counted from the first, its findings in
    /// no object: one that lacks `/Size`, held as merged with every object
    /// however they're held, and with some objects held not at all; and
    /// one whose `/Prev` is past the file's end, and so past where its
    /// revision ends, which its predicates read as the file's length
    /// (`fn:FileSize`).
    #[test]
    fn an_earlier_revisions_trailer_is_checked_from_its_revision() {
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        let first = file.table(&[0, 1, 2], "/Root 1 0 R");
        file.end(first).object(2, PAGES);
        let second = file.table(&[2], &format!("/Size 3 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert_eq!(doc.revisions().len(), 2);
        let missing = (
            None,
            "trailer 1",
            "FileTrailer",
            "Size",
            Rule::Missing,
            "absent",
        );
        for hold in [Hold::All(Made::Merged), Hold::All(Made::Built)] {
            let options = Options {
                paths: true,
                ..Options::default()
            };
            let report = check(&doc, &hold, &options);
            assert_eq!(walked(&report), [missing, NO_PAGES], "{report}");
            let found = &report.findings[0];
            assert_eq!((found.made, found.revision), (Made::Merged, Some(1)));
            let at = found.at.unwrap();
            assert_eq!(&file.out[at.start()..at.end()], b"<< /Root 1 0 R >>");
            assert_eq!(report.checked.get("FileTrailer"), Some(&2), "{report}");
            assert!(report.paths.contains("trailer 1"), "{:?}", report.paths);
            assert!(found.to_string().contains("at trailer 1, in trailer 1 ("));
        }
        let some = Hold::Only(BTreeMap::from([(ObjectRef::new(2, 0), Made::Merged)]));
        let report = check(&doc, &some, &Options::default());
        assert_eq!(walked(&report), [NO_PAGES], "{report}");
        assert_eq!(report.checked.get("FileTrailer"), Some(&1), "{report}");

        // Its /Prev past the file's end, which the reader can't follow.
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        let first = file.table(&[0, 1, 2], "/Size 3 /Root 1 0 R /Prev 99999");
        file.end(first).object(2, PAGES);
        let second = file.table(&[2], &format!("/Size 3 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let report = checked_as(&file.out, &Hold::All(Made::Merged));
        let found: Vec<_> = (walked(&report).into_iter())
            .filter(|f| f.4 != Rule::Reader)
            .collect();
        let prev = "99999 (not one of fn:Eval((@Prev>=0) && (@Prev<=fn:FileSize())))";
        assert_eq!(
            found,
            [
                (None, "trailer 1", "FileTrailer", "Prev", Rule::Value, prev),
                NO_PAGES
            ],
            "{report}"
        );
    }

    /// An earlier revision's trailer that can't be checked is counted as
    /// not checked, never passed over: one before a revision whose numbers
    /// aren't known, as a reader of its own may give, since what that
    /// revision wrote over of its own can't be told, the revision itself
    /// checked; and, every object held, a file's whose revisions the reader
    /// didn't keep, as they list more numbers in all than it reads entries.
    /// Not held, neither is counted.
    #[test]
    fn earlier_trailers_that_cant_be_checked_are_counted() {
        // Five revisions, the first two's trailers without /Size, each
        // after the first listing object 2 alone.
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        let mut at = file.table(&[0, 1, 2], "/Root 1 0 R");
        for size in ["", "/Size 3 ", "/Size 3 ", "/Size 3 "] {
            file.end(at).object(2, PAGES);
            at = file.table(&[2], &format!("{size}/Root 1 0 R /Prev {at}"));
        }
        file.end(at);
        let missing = |report: &Report| {
            let found = walked(report).into_iter();
            let missing = found.filter(|&(.., rule, _)| rule == Rule::Missing);
            missing
                .map(|(_, path, ..)| path.to_string())
                .collect::<Vec<_>>()
        };
        let trailers = |report: &Report| {
            let unchecked = report.unchecked.iter();
            let trailers = unchecked.filter(|(u, _)| u.column == "-");
            trailers.map(|(u, &n)| (u.clone(), n)).collect::<Vec<_>>()
        };
        let all = Hold::All(Made::Merged);
        let some = Hold::Only(BTreeMap::from([(ObjectRef::new(2, 0), Made::Merged)]));
        let mut doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert_eq!(doc.revisions().len(), 5);
        let report = check(&doc, &all, &Options::default());
        assert_eq!(missing(&report), ["trailer 2", "trailer 1"], "{report}");
        assert_eq!(trailers(&report), [], "{report}");

        // The third's numbers not known: the first two not checked.
        let mut revisions = doc.revisions().to_vec();
        revisions[2].numbers = None;
        doc.set_revisions(revisions);
        let report = check(&doc, &all, &Options::default());
        assert_eq!(missing(&report), Vec::<String>::new(), "{report}");
        let untold = not_checked("FileTrailer", UNTOLD);
        assert_eq!(trailers(&report), [(untold, 2)], "{report}");
        assert_eq!(report.checked.get("FileTrailer"), Some(&3), "{report}");
        assert_eq!(trailers(&check(&doc, &some, &Options::default())), []);

        // None kept, as the reader keeps none where the later revisions
        // list more numbers in all than it reads entries: its sections
        // read all the same.
        let mut doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        doc.set_revisions(Vec::new());
        assert!(doc.revisions().is_empty() && doc.faults().is_empty());
        let report = check(&doc, &all, &Options::default());
        assert_eq!(missing(&report), Vec::<String>::new(), "{report}");
        assert_eq!(trailers(&report), [(not_checked("-", UNKEPT), 1)]);
        assert_eq!(trailers(&check(&doc, &some, &Options::default())), []);
    }

    /// An earlier revision's cross-reference stream is checked as
    /// `XRefStream` from its number, its findings' object it, held as
    /// merged with every object or by a hold that names it, and with what's
    /// direct in it; under a hold that doesn't, not at all.
    #[test]
    fn an_earlier_cross_reference_stream_is_checked_from_its_number() {
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        let first = file.stream(3, &[0, 1, 2], "/Root 1 0 R /ID (abc)");
        file.end(first).object(2, PAGES);
        let second = file.table(&[2], &format!("/Size 4 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        let only = |n| Hold::Only(BTreeMap::from([(ObjectRef::new(n, 0), Made::Built)]));
        let id = (Some(3), "3 0 R", "XRefStream", "ID", Rule::Type, "(abc)");
        for (hold, found) in [
            (Hold::All(Made::Built), &[id, NO_PAGES][..]),
            (only(3), &[id]),
        ] {
            let report = check(&doc, &hold, &Options::default());
            assert_eq!(walked(&report), found, "{report}");
            let found = &report.findings[0];
            assert_eq!((found.made, found.revision), (Made::Merged, Some(1)));
            for table in [
                "XRefStream",
                "ArrayOfXRefWIntegers",
                "ArrayOfXRefIndexIntegers",
                "FileTrailer",
            ] {
                assert_eq!(report.checked.get(table), Some(&1), "{table}: {report}");
            }
        }
        let report = check(&doc, &only(1), &Options::default());
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("XRefStream"), None, "{report}");
    }

    /// A reference in an earlier revision's trailer to an object a later
    /// revision wrote over or freed isn't followed by [`check`], which has
    /// no reading of the file to read what that revision had there: its
    /// type, and what follows from it, is counted as not made, never a
    /// finding, and what needs no object is checked, as that it be direct.
    /// One to an object no revision lists doesn't resolve, as it didn't
    /// then.
    #[test]
    fn a_reference_in_an_earlier_trailer_to_an_object_written_over_since_isnt_followed() {
        let mut file = Sections::new("1.7");
        (file.object(1, CATALOG).object(2, PAGES))
            .object(4, "3")
            .object(5, "<< /Title (Old) >>");
        let first = file.table(&[0, 1, 2, 4, 5], "/Size 4 0 R /Root 1 0 R /Info 5 0 R");
        // The catalog and the size written over, the information
        // dictionary freed.
        file.end(first).object(1, CATALOG).object(4, "6").free(5);
        let second = file.table(&[1, 4, 5], &format!("/Size 6 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let report = checked_as(&file.out, &Hold::All(Made::Merged));
        assert_eq!(
            walked(&report),
            [
                (
                    None,
                    "trailer 1",
                    "FileTrailer",
                    "Size",
                    Rule::Direct,
                    "4 0 R"
                ),
                NO_PAGES,
                (Some(4), "-", "-", "-", Rule::Unreached, "6"),
            ],
            "{report}"
        );
        assert_eq!(
            not_made(&report),
            [
                ("Type", WRITTEN_OVER, "FileTrailer", "Info", 1),
                ("Type", WRITTEN_OVER, "FileTrailer", "Root", 1),
                ("Type", WRITTEN_OVER, "FileTrailer", "Size", 1),
            ],
            "{report}"
        );
        assert_eq!(report.checked.get("FileTrailer"), Some(&2), "{report}");

        // To an object no revision lists: unresolved, as it was then.
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        let first = file.table(&[0, 1, 2], "/Size 3 /Root 1 0 R /Info 9 0 R");
        file.end(first).object(2, PAGES);
        let second = file.table(&[2], &format!("/Size 3 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let report = checked_as(&file.out, &Hold::All(Made::Merged));
        let info = (
            None,
            "trailer 1",
            "FileTrailer",
            "Info",
            Rule::Unresolved,
            "9 0 R",
        );
        assert_eq!(walked(&report), [info, NO_PAGES], "{report}");
        assert_eq!(not_made(&report), [], "{report}");
    }

    /// An earlier revision's trailer's predicates are evaluated in that
    /// trailer, over the objects that revision had: `/Info`'s SpecialCase,
    /// that the information dictionary have `/ModDate` where the catalog
    /// has `/PieceInfo`, reads its catalog and information dictionary, the
    /// update's not; and where a later revision wrote over the catalog, it
    /// can't be told by [`check`], counted as not made.
    #[test]
    fn an_earlier_trailers_predicates_read_the_objects_its_revision_had() {
        let catalog =
            "<< /Type /Catalog /Pages 2 0 R /PieceInfo << >> /LastModified (D:20240101) >>";
        let written = |catalog_again: bool| {
            let mut file = Sections::new("1.7");
            (file.object(1, catalog).object(2, PAGES)).object(5, "<< /Title (Old) >>");
            let first = file.table(&[0, 1, 2, 5], "/Size 6 /Root 1 0 R /Info 5 0 R");
            (file.end(first)).object(6, "<< /Title (New) /ModDate (D:20240102) >>");
            let mut numbers = vec![6];
            if catalog_again {
                file.object(1, catalog);
                numbers.insert(0, 1);
            }
            let trailer = format!("/Size 7 /Root 1 0 R /Info 6 0 R /Prev {first}");
            let second = file.table(&numbers, &trailer);
            file.end(second);
            file.out
        };
        let old = "<< /Title (Old) >>";
        let unreached = (Some(5), "-", "-", "-", Rule::Unreached, old);
        let report = checked_as(&written(false), &Hold::All(Made::Merged));
        let special = format!(
            "{old} (fn:Eval(fn:SinceVersion(1.4,fn:IsPresent(trailer::Catalog::PieceInfo,fn:IsPresent(trailer::Info::ModDate)))))"
        );
        assert_eq!(
            walked(&report),
            [
                (
                    None,
                    "trailer 1",
                    "FileTrailer",
                    "Info",
                    Rule::Special,
                    special.as_str()
                ),
                NO_PAGES,
                unreached,
            ],
            "{report}"
        );
        assert_eq!(not_made(&report), [], "{report}");

        let report = checked_as(&written(true), &Hold::All(Made::Merged));
        assert_eq!(walked(&report), [NO_PAGES, unreached], "{report}");
        assert_eq!(
            not_made(&report),
            [
                ("SpecialCase", WRITTEN_OVER, "FileTrailer", "Info", 1),
                ("Type", WRITTEN_OVER, "FileTrailer", "Root", 1),
            ],
            "{report}"
        );
    }

    /// A linearized file's first-page section and its main one, which the
    /// first's `/Prev` gives, later in the file, are one revision, whose
    /// trailer is the first's (Annex F): the main one's, which may hold
    /// `/Size` alone, isn't checked. Updated, the first-page trailer is
    /// `trailer 1`'s, and the main one still isn't.
    #[test]
    fn a_linearized_files_main_trailer_isnt_checked() {
        let mut out = b"%PDF-1.7\n".to_vec();
        let one = out.len();
        out.extend_from_slice(format!("1 0 obj\n{CATALOG}\nendobj\n").as_bytes());
        let two = out.len();
        out.extend_from_slice(format!("2 0 obj\n{PAGES}\nendobj\n").as_bytes());
        let first = out.len();
        let main = first + 160;
        let section = format!(
            "xref\n0 3\n0000000000 65535 f \n{one:010} 00000 n \n{two:010} 00000 n \ntrailer\n<< /Size 3 /Root 1 0 R /Prev {main} >>\n"
        );
        out.extend_from_slice(section.as_bytes());
        assert!(out.len() < main);
        out.resize(main, b' ');
        out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \ntrailer\n<< /Size 3 >>\n");
        let mut file = Sections {
            out,
            at: BTreeMap::new(),
            packed: BTreeMap::new(),
        };
        file.end(first);
        let report = checked_as(&file.out, &Hold::All(Made::Merged));
        assert_eq!(walked(&report), [NO_PAGES], "{report}");
        assert_eq!(report.checked.get("FileTrailer"), Some(&1), "{report}");

        file.object(2, PAGES);
        let update = file.table(&[2], &format!("/Size 3 /Root 1 0 R /Prev {first}"));
        file.end(update);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert_eq!(doc.revisions().len(), 2);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(walked(&report), [NO_PAGES], "{report}");
        assert_eq!(report.checked.get("FileTrailer"), Some(&2), "{report}");
    }

    /// A hybrid revision's trailer is its table's, checked; the
    /// cross-reference stream its `/XRefStm` gives isn't a trailer, nor
    /// checked as one, and is one of the file's own structures, which
    /// nothing reaches and isn't unreached.
    #[test]
    fn a_hybrid_revisions_trailer_is_its_tables() {
        let mut file = Sections::new("1.5");
        file.object(1, CATALOG).object(2, PAGES);
        let stm = file.stream(4, &[2], "");
        let trailer = format!("/Size 5 /Root 1 0 R /XRefStm {stm}");
        let first = file.table(&[0, 1], &trailer);
        file.end(first).object(2, PAGES);
        let second = file.table(&[2], &format!("/Size 5 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        assert_eq!(doc.revisions().len(), 2);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(walked(&report), [NO_PAGES], "{report}");
        assert_eq!(report.checked.get("FileTrailer"), Some(&2), "{report}");
        assert_eq!(report.checked.get("XRefStream"), None, "{report}");
    }

    /// What only an earlier revision's trailer refers to stays as it was,
    /// unreached, its table and key `-`, as an earlier trailer names no
    /// referrer and marks nothing: an information dictionary an update
    /// wrote anew at another number, the old one; what an earlier
    /// trailer's key the model doesn't list refers to; an earlier
    /// cross-reference stream's `/Length` written indirect.
    #[test]
    fn what_only_an_earlier_trailer_refers_to_stays_unreached() {
        let mut file = Sections::new("1.7");
        (file.object(1, CATALOG).object(2, PAGES))
            .object(5, "<< /Title (Old) >>")
            .object(7, "<< /Mine 1 >>")
            // What the stream's rows take: 0 to 3, 5, 7 and 8, seven bytes
            // each.
            .object(8, "49");
        let first = file.stream(
            3,
            &[0, 1, 2, 5, 7, 8],
            "/Root 1 0 R /Info 5 0 R /Bogus 7 0 R /Length 8 0 R",
        );
        (file.end(first)).object(6, "<< /Title (New) >>");
        let trailer = format!("/Size 9 /Root 1 0 R /Info 6 0 R /Prev {first}");
        let second = file.table(&[6], &trailer);
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert_eq!(doc.revisions().len(), 2);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        // The reader can't follow the stream's own /Length before its rows
        // are read, and says so.
        let found: Vec<_> = (walked(&report).into_iter())
            .filter(|f| f.4 != Rule::Reader)
            .collect();
        assert_eq!(
            found,
            [
                NO_PAGES,
                (
                    Some(5),
                    "-",
                    "-",
                    "-",
                    Rule::Unreached,
                    "<< /Title (Old) >>"
                ),
                (Some(7), "-", "-", "-", Rule::Unreached, "<< /Mine 1 >>"),
                (Some(8), "-", "-", "-", Rule::Unreached, "49"),
            ],
            "{report}"
        );
        assert_eq!(report.checked.get("XRefStream"), Some(&1), "{report}");
        let bogus = unlisted("XRefStream", "Bogus", Class::Other);
        assert_eq!(report.unlisted.get(&bogus), Some(&1), "{report}");
    }

    /// An earlier revision's cross-reference stream is reached where the
    /// file's object at its number is that stream, as read where its
    /// section is; a newer object at the number, written over it, stays as
    /// it was. Told by a stream the walk would find unreached, one whose
    /// `/Type` isn't `/XRef`, which a reader of its own may give.
    #[test]
    fn an_earlier_stream_is_reached_where_the_files_object_at_its_number_is_it() {
        let stream = |at: usize| {
            let dict = dict! { "Size" => 8, "Root" => r(1), "Length" => 0 };
            Object::stream(dict).with_span(Span::new(None, at, at + 100))
        };
        let mut earlier = Trailer::new(stream(100));
        earlier.stream = Some(ObjectId::new(7, 0));
        let revisions = |doc: &Document| {
            vec![
                Revision::new(100, earlier.clone(), None),
                Revision::new(300, doc.trailer().clone(), Some(Box::new([2]))),
            ]
        };
        let mut doc = bare(Version::new(1, 7));
        doc.insert(7, stream(100));
        doc.set_revisions(revisions(&doc));
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        let found: Vec<_> = (walked(&report).into_iter())
            .map(|(object, path, table, key, rule, _)| (object, path, table, key, rule))
            .collect();
        let (object, path, table, key, rule, _) = NO_PAGES;
        assert_eq!(
            found,
            [
                (Some(7), "7 0 R", "XRefStream", "Type", Rule::Missing),
                (Some(7), "7 0 R", "XRefStream", "W", Rule::Missing),
                (object, path, table, key, rule),
            ],
            "{report}"
        );

        // Object 7 written over since, elsewhere: it's unreached.
        let mut doc = bare(Version::new(1, 7));
        doc.insert(7, stream(400));
        doc.set_revisions(revisions(&doc));
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        let unreached: Vec<_> = (report.findings.iter())
            .filter(|f| f.rule == Rule::Unreached)
            .map(|f| f.object)
            .collect();
        assert_eq!(unreached, [Some(ObjectRef::new(7, 0))], "{report}");
    }

    /// `since` carries a finding in an earlier revision's trailer from a
    /// like one in any trailer before, as an update leaves the revisions
    /// before it as they were; and one in the newest trailer from the
    /// newest before alone, so that a fault an update brings back, which
    /// the revision before had mended, is the update's, though an older
    /// revision had it. An earlier cross-reference stream's is carried from
    /// a baseline whose newest trailer that stream was. `by_path` reads
    /// paths alone, an earlier trailer's among them; and `beyond` carries a
    /// key too new in any trailer from any trailer of a source's.
    #[test]
    fn since_carries_an_earlier_trailers_finding_from_any_trailer_before() {
        let id = |object: Option<u32>, path: &str, revision: Option<usize>| Finding {
            object: object.map(|n| ObjectRef::new(n, 0)),
            made: Made::Merged,
            path: path.to_string(),
            table: "FileTrailer".to_string(),
            key: "ID".to_string(),
            rule: Rule::Type,
            code: Code::of(Rule::Type),
            value: "(abc)".to_string(),
            at: None,
            revision,
        };
        let stream = |revision| Finding {
            table: "XRefStream".to_string(),
            ..id(Some(7), "7 0 R", revision)
        };
        let newest = id(None, "trailer", None);
        let first = id(None, "trailer 1", Some(1));
        let earlier_stream = stream(Some(2));
        let updated = Report {
            findings: vec![newest.clone(), first.clone(), earlier_stream.clone()],
            ..Report::default()
        };
        // The revision before: the first's trailer had the fault, and its
        // newest, cross-reference stream 7, had mended it.
        let before = Report {
            findings: vec![id(None, "trailer 1", Some(1)), stream(None)],
            trailer: Some(ObjectRef::new(7, 0)),
            ..Report::default()
        };
        assert_eq!(updated.since(&before), [&newest]);
        // A revision before whose newest trailer had it carries the
        // newest's and the first's; it has no stream's like the update's.
        let before = Report {
            findings: vec![id(None, "trailer", None)],
            ..Report::default()
        };
        assert_eq!(updated.since(&before), [&earlier_stream]);

        let baseline = Report {
            findings: vec![id(None, "trailer 1", Some(1))],
            paths: ["trailer", "trailer 1"].map(String::from).into(),
            ..Report::default()
        };
        let rewrite = Report {
            findings: vec![newest.clone(), first.clone()],
            ..Report::default()
        };
        assert_eq!(rewrite.by_path(&baseline), [&newest]);

        let too_new = |revision| Finding {
            rule: Rule::TooNew,
            key: "XRefStm".to_string(),
            value: "9 (since 1.5)".to_string(),
            ..id(None, "trailer 1", revision)
        };
        let written = Report {
            findings: vec![too_new(Some(1))],
            ..Report::default()
        };
        let source = Report {
            findings: vec![Finding {
                key: "Index".to_string(),
                ..too_new(None)
            }],
            ..Report::default()
        };
        assert_eq!(written.beyond(&[&source]), Vec::<&Finding>::new());
    }

    /// The tables an earlier revision's trailer reaches through what's
    /// direct in it ask nothing the predicates keep once read for a file
    /// (a name tree's keys, the structure tree's content items, the form's
    /// fields' names), nor what a file's `FileCx` is given of its newest
    /// revision alone (its pages, and which fonts have Latin characters):
    /// its predicates are evaluated over the objects its revision had, some
    /// not read, and a part kept from a reading that met one would answer a
    /// later evaluation as if it hadn't, as the newest revision's pages and
    /// fonts would. Nor is any of them a tree. A value that must be
    /// indirect, or is a stream, is, and isn't gone on to.
    #[test]
    fn an_earlier_trailers_direct_values_reach_nothing_the_predicates_keep() {
        let kept = [
            "fn:InNameTree",
            "fn:ImageIsStructContentItem",
            "fn:PageContainsStructContentItems",
            "fn:IsFullyQualifiedFieldName",
            "fn:NumberOfPages",
            "fn:PageProperty",
            "fn:FontHasLatinChars",
        ];
        let mut seen = BTreeSet::new();
        let mut tables = vec!["FileTrailer", "XRefStream"];
        while let Some(name) = tables.pop() {
            if !seen.insert(name) {
                continue;
            }
            let table = Model::embedded().grammar().table(name).unwrap();
            for row in &table.rows {
                let values = row.possible_values.iter().flatten().map(|v| &v.item);
                let cells = [&row.since_version, &row.required, &row.default_value]
                    .into_iter()
                    .chain(&row.indirect_reference)
                    .chain(&row.special_case)
                    .chain(values);
                for cell in cells {
                    for f in kept {
                        assert!(!cell.contains(f), "{name}/{}: {cell}", row.key);
                    }
                }
                for (i, ty) in row.r#type.iter().enumerate() {
                    let tree = matches!(ty.item, ArlType::NameTree | ArlType::NumberTree);
                    assert!(!tree, "{name}/{}", row.key);
                    if row.indirect_reference[i] == "TRUE" || ty.item == ArlType::Stream {
                        continue;
                    }
                    tables.extend(row.link[i].iter().map(|l| l.item.as_str()));
                }
            }
        }
        for reached in [
            "EncryptionStandard",
            "CryptFilter",
            "DocInfo",
            "FileSpecification",
        ] {
            assert!(seen.contains(reached), "{reached}: {seen:?}");
        }
        assert!(!seen.contains("Catalog"), "{seen:?}");
    }

    /// Each [`Rule::Packed`] finding's object, path and value, its table
    /// and key, `ObjectStream` and `-`, asserted.
    fn packed_found(report: &Report) -> Vec<(Option<u32>, &str, &str)> {
        (report.findings.iter())
            .filter(|f| f.rule == Rule::Packed)
            .map(|f| {
                assert_eq!((f.table.as_str(), f.key.as_str()), ("ObjectStream", "-"));
                assert_eq!(f.revision, None);
                (
                    f.object.map(|id| id.number),
                    f.path.as_str(),
                    f.value.as_str(),
                )
            })
            .collect()
    }

    /// The object streams `doc` holds whose objects' strings are in the
    /// clear, by number.
    fn in_the_clear(doc: &Document) -> BTreeSet<ObjectId> {
        (doc.ids().into_iter())
            .filter(|&id| doc.in_the_clear(id))
            .collect()
    }

    /// The bytes `doc`'s object stream's data holds where `finding` is.
    fn in_data<'d>(doc: &'d Document, finding: &Finding) -> &'d str {
        let at = (finding.at).unwrap_or_else(|| panic!("{finding} says nowhere"));
        let stream = at.stream().expect("in an object stream's data");
        let data = doc.held(stream.id()).expect("held");
        std::str::from_utf8(&data[at.start()..at.end()]).unwrap()
    }

    /// The [`Rule::Packed`] findings of `doc`, every object held as `made`.
    fn packed_of(doc: &Document, made: Made) -> Vec<Finding> {
        let report = check(doc, &Hold::All(made), &Options::default());
        (report.findings.into_iter())
            .filter(|f| f.rule == Rule::Packed)
            .collect()
    }

    /// A page of [`PAGES`]'s tree as a kid of it.
    const PAGE: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";

    /// A stream in an object stream, its dictionary followed by the keyword
    /// `stream` in the object stream's data, past a comment too, is found
    /// in the object stream, from its number, made as it is, at the
    /// dictionary's bytes there; a dictionary that `stream` doesn't follow
    /// isn't.
    #[test]
    fn a_stream_in_an_object_stream_is_found() {
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        file.object_stream(
            10,
            "",
            &[
                (3, "<< /Length 5 >>\nstream\nhello\nendstream"),
                (4, "<< /Length 5 >> % a comment\nstream\nhello\nendstream"),
                (5, "<< /Length 5 >>"),
            ],
        );
        let at = file.stream(11, &[0, 1, 2, 3, 4, 5, 10], "/Root 1 0 R");
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(doc.faults().is_empty(), "{:?}", doc.faults());
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(
            packed_found(&report),
            [
                (Some(10), "10 0 R", "3 0 R, a stream"),
                (Some(10), "10 0 R", "4 0 R, a stream"),
            ],
            "{report}"
        );
        for made in [Made::Merged, Made::Built] {
            let found = packed_of(&doc, made);
            assert_eq!(found.len(), 2);
            for finding in &found {
                assert_eq!(finding.made, made);
                // Its code the kind's of what's kept out, as the list
                // names it.
                assert_eq!(finding.code.as_str(), "packed/stream");
                assert_eq!(in_data(&doc, finding), "<< /Length 5 >>");
                assert!(
                    finding
                        .to_string()
                        .starts_with("packed: ObjectStream/- at 10 0 R, in 10 0 R (")
                );
            }
        }
    }

    /// The file's encryption dictionary in an object stream is found:
    /// an earlier revision's, which its trailer names and no later one
    /// lists, at its bytes in the object stream's data; not a dictionary of
    /// its shape no trailer names, nor what's at a number an earlier
    /// trailer names that a later revision wrote over. The newest's makes
    /// the file one the reader can't open, which it says, its object
    /// streams unread: found too, nowhere, beside the reader's finding.
    #[test]
    fn the_encryption_dictionary_in_an_object_stream_is_found() {
        let encrypt = "<< /Filter /Standard /V 1 /R 2 /O <00> /U <00> /P -4 >>";
        let id = "/ID [(abc) (abc)]";
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        file.object_stream(10, "", &[(7, encrypt), (8, encrypt)]);
        let numbers = [0, 1, 2, 7, 8, 10];
        let first = file.stream(11, &numbers, &format!("/Root 1 0 R /Encrypt 7 0 R {id}"));
        file.end(first).object(2, PAGES);
        let second = file.stream(12, &[2], &format!("/Root 1 0 R /Prev {first}"));
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert_eq!(*doc.encryption(), crate::source::Encryption::None);
        assert_eq!(doc.revisions().len(), 2);
        let found = packed_of(&doc, Made::Merged);
        let value = "7 0 R, the file's encryption dictionary";
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(
            packed_found(&report),
            [(Some(10), "10 0 R", value)],
            "{report}"
        );
        assert_eq!(in_data(&doc, &found[0]), encrypt);

        // A later revision writes 7 over, in an object stream of its own:
        // what's there now isn't what the first trailer named.
        file.object_stream(13, "", &[(7, "<< /Type /Mine >>")]);
        let third = file.stream(14, &[7, 13], &format!("/Root 1 0 R /Prev {second}"));
        file.end(third);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert_eq!(doc.revisions().len(), 3);
        assert_eq!(packed_of(&doc, Made::Merged), []);

        // The newest trailer's.
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        file.object_stream(10, "", &[(3, PAGE), (7, encrypt)]);
        let at = file.stream(
            11,
            &[0, 1, 2, 3, 7, 10],
            &format!("/Root 1 0 R /Encrypt 7 0 R {id}"),
        );
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(matches!(
            doc.encryption(),
            crate::source::Encryption::Unsupported(_)
        ));
        assert!(doc.get(ObjectId::new(7, 0)).is_err());
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(
            packed_found(&report),
            [(Some(10), "10 0 R", value)],
            "{report}"
        );
        let found = (report.findings.iter()).find(|f| f.rule == Rule::Packed);
        assert_eq!(found.and_then(|f| f.at), None);
        let said = (report.findings.iter())
            .any(|f| f.rule == Rule::Reader && f.object.is_none() && f.value.contains("/Encrypt"));
        assert!(said, "{report}");
    }

    /// What an object stream's `/Length` refers to, in an object stream,
    /// is found in the one holding it, which names the object stream whose
    /// `/Length` it is: in another, and in the object stream itself.
    #[test]
    fn an_object_streams_length_in_an_object_stream_is_found() {
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        file.object_stream(11, "", &[(12, "15")]);
        let data = "4 0 << /A 1 >>\n";
        let ten =
            format!("<< /Type /ObjStm /N 1 /First 4 /Length 12 0 R >>\nstream\n{data}\nendstream");
        file.object(10, &ten);
        file.packed.insert(4, (10, 0));
        let data = "15 0 99\n";
        let fourteen =
            format!("<< /Type /ObjStm /N 1 /First 5 /Length 15 0 R >>\nstream\n{data}\nendstream");
        file.object(14, &fourteen);
        file.packed.insert(15, (14, 0));
        let numbers = [0, 1, 2, 4, 10, 11, 12, 14, 15];
        let at = file.stream(13, &numbers, "/Root 1 0 R");
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(doc.get(ObjectId::new(4, 0)).is_ok() && doc.get(ObjectId::new(15, 0)).is_ok());
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(
            packed_found(&report),
            [
                (Some(11), "11 0 R", "12 0 R, object stream 10 0 R's /Length"),
                (Some(14), "14 0 R", "15 0 R, object stream 14 0 R's /Length"),
            ],
            "{report}"
        );
        let found = packed_of(&doc, Made::Merged);
        assert_eq!(in_data(&doc, &found[0]), "15");
        assert_eq!(in_data(&doc, &found[1]), "99");
        // In the checker's own words, which name the object stream: the
        // rule's code alone.
        assert!(found.iter().all(|f| f.code.as_str() == "packed"));
    }

    /// A linearization dictionary in an object stream is found, in a file
    /// that isn't linearized: one there can't make it so.
    #[test]
    fn a_linearization_dictionary_in_an_object_stream_is_found() {
        let linearization = "<< /Linearized 1 /L 1000 /H [0 0] /O 3 /E 0 /N 1 /T 0 >>";
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        file.object_stream(10, "", &[(5, linearization)]);
        let at = file.stream(11, &[0, 1, 2, 5, 10], "/Root 1 0 R");
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(!doc.facts().linearized);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(
            packed_found(&report),
            [(Some(10), "10 0 R", "5 0 R, a linearization dictionary")],
            "{report}"
        );
        let found = packed_of(&doc, Made::Merged);
        assert_eq!(in_data(&doc, &found[0]), linearization);
    }

    /// In a file whose linearization holds, its catalog and a page in an
    /// object stream are found; the same file updated, its linearization no
    /// longer holding, they aren't, as an update may put them there.
    #[test]
    fn a_linearized_files_catalog_and_pages_in_an_object_stream_are_found() {
        let pages = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
        let mut file = Sections::new("1.7");
        let blank = " ".repeat(10);
        file.object(20, &format!("<< /Linearized 1 /L {blank} >>"));
        file.object(2, pages);
        file.object_stream(10, "", &[(1, CATALOG), (3, PAGE)]);
        let first = file.stream(11, &[0, 1, 2, 3, 10, 20], "/Root 1 0 R");
        file.end(first);
        let length = file.out.len().to_string();
        let at = find(&file.out, b"/L ") + 3;
        file.out[at..at + length.len()].copy_from_slice(length.as_bytes());
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(doc.facts().linearized);
        let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
        assert_eq!(
            packed_found(&report),
            [
                (Some(10), "10 0 R", "1 0 R, a linearized file's catalog"),
                (Some(10), "10 0 R", "3 0 R, a linearized file's page"),
            ],
            "{report}"
        );
        let found = packed_of(&doc, Made::Merged);
        assert_eq!(in_data(&doc, &found[0]), CATALOG);
        assert_eq!(in_data(&doc, &found[1]), PAGE);

        file.object(2, pages);
        let second = file.table(&[2], &format!("/Size 21 /Root 1 0 R /Prev {first}"));
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        assert!(!doc.facts().linearized);
        assert_eq!(packed_of(&doc, Made::Merged), []);
    }

    /// A linearization dictionary each of whose keys is of the type and
    /// value Table F.1 has it (ISO 32000-2, F.3.3), as the model has them:
    /// whether they hold of the file is no matter to the walk.
    const LINEARIZATION: &str = "<< /Linearized 1 /L 1000 /H [500 100] /O 3 /E 400 /N 1 /T 900 >>";

    /// A page tree of one page, [`PAGE`], object 3.
    const ONE_PAGE: &str = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";

    /// A file whose first object is `first`, object 4, then a catalog, a
    /// page tree of one page and the page, and `more`, each its number and
    /// as written, with a table.
    fn first_written(first: &str, more: &[(u32, &str)]) -> Vec<u8> {
        let mut file = Sections::new("1.7");
        file.object(4, first);
        file.object(1, CATALOG).object(2, ONE_PAGE).object(3, PAGE);
        let mut numbers = vec![0, 1, 2, 3, 4];
        for &(n, body) in more {
            file.object(n, body);
            numbers.push(n);
        }
        let size = numbers.iter().max().unwrap() + 1;
        let at = file.table(&numbers, &format!("/Size {size} /Root 1 0 R"));
        file.end(at);
        file.out
    }

    /// A file's linearization dictionary, its first object, is checked from
    /// its number as `LinearizationParameterDict`, though nothing refers to
    /// it, in a check of its document and of it beside its reading alike:
    /// one with Table F.1's keys, each of a type and value the model has, has
    /// no finding, and is counted, and so is its `/H`, an array of two
    /// integers, or of four. It needn't hold: its `/L` here isn't the file's
    /// length, which beside its reading is the one finding, of the
    /// linearization, which isn't taken. The file without it has two
    /// objects fewer, and its seven keys and two elements.
    #[test]
    fn a_linearization_dictionary_is_checked_from_its_number() {
        let (table, two, four) = (
            "LinearizationParameterDict",
            "ArrayOf_2Integers",
            "ArrayOf_4Integers",
        );
        let file = first_written(LINEARIZATION, &[]);
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        assert!(!doc.facts().linearized);
        let read = WithReading::new(&file[..], &bytes::Options::DEFAULT).unwrap();
        let options = Options {
            paths: true,
            ..Options::default()
        };
        let alone = check(&doc, &Hold::All(Made::Built), &options);
        let beside = check_with_reading(&read, &Hold::All(Made::Built), &options);
        let told: Vec<_> = (beside.findings.iter())
            .map(|f| (f.rule, f.key.as_str()))
            .collect();
        assert_eq!(told, [(Rule::Linearization, "L")], "{beside}");
        assert_eq!(beside.linearized, Some(Linearized::NotTaken));
        for report in [&alone, &beside] {
            let walked = report
                .findings
                .iter()
                .filter(|f| f.rule != Rule::Linearization);
            assert_eq!(walked.count(), 0, "{report}");
            assert_eq!(report.unlisted, BTreeMap::new(), "{report}");
            assert_eq!(report.unchecked, BTreeMap::new(), "{report}");
            assert_eq!(report.checked.get(table), Some(&1), "{report}");
            assert_eq!(report.checked.get(two), Some(&1), "{report}");
            let from: Vec<_> = (report.paths.iter())
                .filter(|p| p.starts_with("4 0 R"))
                .collect();
            assert_eq!(from, ["4 0 R", "4 0 R/H"], "{:?}", report.paths);
        }
        assert_eq!(alone.checked, beside.checked);
        assert_eq!(alone.keys, beside.keys);

        let mut without = Sections::new("1.7");
        without
            .object(1, CATALOG)
            .object(2, ONE_PAGE)
            .object(3, PAGE);
        let at = without.table(&[0, 1, 2, 3], "/Size 4 /Root 1 0 R");
        without.end(at);
        let without = checked_as(&without.out, &Hold::All(Made::Built));
        assert_eq!(without.findings, [], "{without}");
        assert_eq!(alone.objects(), without.objects() + 2, "{alone}{without}");
        assert_eq!(alone.keys, without.keys + 9, "{alone}{without}");

        let four_of = LINEARIZATION.replace("[500 100]", "[500 100 600 50]");
        let report = checked_as(&first_written(&four_of, &[]), &Hold::All(Made::Built));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get(table), Some(&1), "{report}");
        assert_eq!(report.checked.get(four), Some(&1), "{report}");
        assert_eq!(report.checked.get(two), None, "{report}");
        assert_eq!(report.keys, without.keys + 11, "{report}");
    }

    /// A linearized file's hint stream, which its linearization dictionary
    /// names by where it's written (`/H`), and what it refers to, its
    /// `/Length`, aren't unreached, in a check of its document and beside
    /// its reading alike, though nothing refers to the stream, and with
    /// bytes before its header, which `/H` counts from; an object `/H`
    /// names that's no stream is, as is any other object nothing refers
    /// to, and what a stream nothing names refers to.
    #[test]
    fn a_hint_stream_and_what_it_refers_to_are_never_unreached() {
        let hint = "<< /S 36 /Length 9 0 R >>\nstream\n0123456789\nendstream";
        let first = LINEARIZATION.replace("[500 100]", "[00000 100]");
        let more = [(5, hint), (9, "10"), (8, "<< /Orphan 1 >>")];
        // `/H` at object `n`'s `n g obj`, as many digits as before.
        let named = |n: u32| {
            let mut file = first_written(&first, &more);
            let at = find(&file, format!("\n{n} 0 obj").as_bytes()) + 1;
            let h = find(&file, b"[00000 100]") + 1;
            file[h..h + 5].copy_from_slice(format!("{at:05}").as_bytes());
            file
        };
        let unreached = |file: &[u8]| -> Vec<Vec<ObjectRef>> {
            let read = WithReading::new(file, &bytes::Options::DEFAULT).unwrap();
            let hold = Hold::All(Made::Built);
            let reports = [
                check(read.document(), &hold, &Options::default()),
                check_with_reading(&read, &hold, &Options::default()),
            ];
            (reports.iter())
                .map(|report| {
                    let found = report.findings.iter().filter(|f| f.rule == Rule::Unreached);
                    found.filter_map(|f| f.object).collect()
                })
                .collect()
        };
        assert_eq!(
            unreached(&named(5)),
            [vec![ObjectRef::new(8, 0)], vec![ObjectRef::new(8, 0)]]
        );
        let all = vec![
            ObjectRef::new(5, 0),
            ObjectRef::new(8, 0),
            ObjectRef::new(9, 0),
        ];
        assert_eq!(unreached(&named(8)), [all.clone(), all]);
        // Bytes before the header, which `/H` counts from: the same.
        let prefixed = [&b"junk\n"[..], &named(5)].concat();
        assert_eq!(
            unreached(&prefixed),
            [vec![ObjectRef::new(8, 0)], vec![ObjectRef::new(8, 0)]]
        );
    }

    /// A file's linearization dictionary is held to Table F.1 as the model
    /// has it, its findings in it, from its number: an `/L` that's a
    /// string is of the wrong type, and the `/E` the model holds to it
    /// can't be told; an `/E` of 0, a value the model doesn't allow; an
    /// `/H` that's a reference, where its value must be direct, though the
    /// array it refers to is checked; a key Table F.1 doesn't list, unlisted
    /// as `--unlisted` says; and an `/H` of three integers, which the walk
    /// takes for four, missing the last.
    #[test]
    fn a_linearization_dictionary_is_held_to_its_table() {
        let (table, two, four) = (
            "LinearizationParameterDict",
            "ArrayOf_2Integers",
            "ArrayOf_4Integers",
        );
        let merged = Hold::All(Made::Merged);
        let string = LINEARIZATION.replace("/L 1000", "/L (x)");
        let file = first_written(&string, &[]);
        let report = checked_as(&file, &merged);
        let found = [(Some(4), "4 0 R", table, "L", Rule::Type, "(x)")];
        assert_eq!(walked(&report), found, "{report}");
        let at = report.findings[0].at.unwrap();
        assert_eq!(&file[at.start()..at.end()], b"/L (x)");
        let unmade = [("PossibleValues", "@E<=@L", table, "E", 1)];
        assert_eq!(not_made(&report), unmade, "{report}");

        let zero = LINEARIZATION.replace("/E 400", "/E 0");
        let file = first_written(&zero, &[]);
        let report = checked_as(&file, &merged);
        let value = "0 (not one of fn:Eval((@E>0) && (@E<=@L)))";
        let found = [(Some(4), "4 0 R", table, "E", Rule::Value, value)];
        assert_eq!(walked(&report), found, "{report}");
        let at = report.findings[0].at.unwrap();
        assert_eq!(&file[at.start()..at.end()], b"/E 0");

        let reference = LINEARIZATION.replace("[500 100]", "5 0 R");
        let file = first_written(&reference, &[(5, "[500 100]")]);
        let report = checked_as(&file, &merged);
        let found = [(Some(4), "4 0 R", table, "H", Rule::Direct, "5 0 R")];
        assert_eq!(walked(&report), found, "{report}");
        let at = report.findings[0].at.unwrap();
        assert_eq!(&file[at.start()..at.end()], b"/H 5 0 R");
        assert_eq!(report.checked.get(two), Some(&1), "{report}");

        let unlisted_key = LINEARIZATION.replace(" >>", " /Foo 1 >>");
        let doc = bytes::document(&first_written(&unlisted_key, &[]), &bytes::Options::DEFAULT);
        let foo = unlisted(table, "Foo", Class::Other);
        let report = check(&doc, &merged, &Options::default());
        assert_eq!(report.findings, [], "{report}");
        let counted = BTreeMap::from([(foo, 1)]);
        assert_eq!(report.unlisted, counted, "{report}");
        let found = [(Some(4), "4 0 R", table, "Foo", Rule::Unlisted, "1")];
        let built = check(&doc, &Hold::All(Made::Built), &Options::default());
        assert_eq!(walked(&built), found, "{built}");
        let all = Options {
            unlisted: UnlistedIn::All,
            ..Options::default()
        };
        let report = check(&doc, &merged, &all);
        assert_eq!(walked(&report), found, "{report}");
        let never = Options {
            unlisted: UnlistedIn::Never,
            ..Options::default()
        };
        let report = check(&doc, &Hold::All(Made::Built), &never);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.unlisted, counted, "{report}");

        let three = LINEARIZATION.replace("[500 100]", "[1 2 3]");
        let file = first_written(&three, &[]);
        let report = checked_as(&file, &merged);
        let found = [(Some(4), "4 0 R/H", four, "3", Rule::Missing, "absent")];
        assert_eq!(walked(&report), found, "{report}");
        let at = report.findings[0].at.unwrap();
        assert_eq!(&file[at.start()..at.end()], b"[1 2 3]");
        assert_eq!(report.checked.get(four), Some(&1), "{report}");
    }

    /// Only a file's first object, where it's a dictionary with
    /// `/Linearized`, is its linearization dictionary (ISO 32000-2, F.3.3),
    /// and only that is checked as one: a dictionary with `/Linearized`
    /// later in the file isn't checked, nor unreached, as before, though
    /// its `/E` is 0; nor is one in an object stream, which is no object of
    /// the file's bytes, though it's the first object's, and which is told
    /// as an object stream mustn't hold it, as before; and a first object
    /// without `/Linearized` that nothing refers to is unreached, as before.
    #[test]
    fn only_the_files_first_object_is_its_linearization_dictionary() {
        let table = "LinearizationParameterDict";
        let zero = LINEARIZATION.replace("/E 400", "/E 0");
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, ONE_PAGE).object(3, PAGE);
        file.object(4, &zero);
        let at = file.table(&[0, 1, 2, 3, 4], "/Size 5 /Root 1 0 R");
        file.end(at);
        let report = checked_as(&file.out, &Hold::All(Made::Built));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get(table), None, "{report}");
        assert_eq!(report.two_contexts, 0, "{report}");

        let mut file = Sections::new("1.7");
        file.object_stream(10, "", &[(4, &zero)]);
        file.object(1, CATALOG).object(2, ONE_PAGE).object(3, PAGE);
        let at = file.stream(11, &[0, 1, 2, 3, 4, 10], "/Root 1 0 R");
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        let report = check(&doc, &Hold::All(Made::Built), &Options::default());
        assert_eq!(
            walked(&report),
            [(
                Some(10),
                "10 0 R",
                "ObjectStream",
                "-",
                Rule::Packed,
                "4 0 R, a linearization dictionary"
            )],
            "{report}"
        );
        assert_eq!(report.checked.get(table), None, "{report}");
        assert_eq!(report.checked.get("ObjectStream"), Some(&1), "{report}");

        let file = first_written("<< /Foo 1 >>", &[]);
        let report = checked_as(&file, &Hold::All(Made::Built));
        let found = [(Some(4), "-", "-", "-", Rule::Unreached, "<< /Foo 1 >>")];
        assert_eq!(walked(&report), found, "{report}");
        assert_eq!(report.checked.get(table), None, "{report}");
    }

    /// A file's linearization dictionary is held as any object is, by its
    /// number: found in, and counted, where its number is held, and not
    /// where it isn't, nor unreached. One the walk reached first as
    /// another table, as the trailer's `/Info`, stays that, reached again
    /// as this.
    #[test]
    fn a_linearization_dictionary_is_held_by_its_number() {
        let zero = LINEARIZATION.replace("/E 400", "/E 0");
        let doc = bytes::document(&first_written(&zero, &[]), &bytes::Options::DEFAULT);
        let table = "LinearizationParameterDict";
        let held = Hold::Only(BTreeMap::from([(ObjectRef::new(4, 0), Made::Built)]));
        let report = check(&doc, &held, &Options::default());
        let value = "0 (not one of fn:Eval((@E>0) && (@E<=@L)))";
        let found = [(Some(4), "4 0 R", table, "E", Rule::Value, value)];
        assert_eq!(walked(&report), found, "{report}");
        assert_eq!(report.checked.get(table), Some(&1), "{report}");
        let not = Hold::Only(BTreeMap::from([(ObjectRef::new(1, 0), Made::Built)]));
        let report = check(&doc, &not, &Options::default());
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get(table), None, "{report}");

        let mut file = Sections::new("1.7");
        file.object(4, &zero);
        file.object(1, CATALOG).object(2, ONE_PAGE).object(3, PAGE);
        let at = file.table(&[0, 1, 2, 3, 4], "/Size 5 /Root 1 0 R /Info 4 0 R");
        file.end(at);
        let report = checked_as(&file.out, &Hold::All(Made::Built));
        assert_eq!(report.checked.get(table), None, "{report}");
        assert_eq!(report.checked.get("DocInfo"), Some(&1), "{report}");
        assert_eq!(report.two_contexts, 1, "{report}");
    }

    /// An encryption dictionary for [`ID`], of `kind`, its user password
    /// empty, its streams and strings encrypted as `stm_f` and `str_f` say.
    fn encryption(kind: pdf_crypt::writer::Kind, stm_f: &str, str_f: &str) -> String {
        let settings = pdf_crypt::writer::Settings {
            kind,
            user: b"",
            owner: b"owner",
            p: -4,
            id: ID,
            encrypt_metadata: true,
        };
        let values = pdf_crypt::writer::dictionary(&settings);
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut entries = format!("/Filter /Standard /V {} /R {} /P -4", values.v, values.r);
        if let Some(length) = values.length {
            entries.push_str(&format!(" /Length {length}"));
        }
        let strings = [
            ("O", &values.o),
            ("U", &values.u),
            ("OE", &values.oe),
            ("UE", &values.ue),
            ("Perms", &values.perms),
        ];
        for (name, value) in strings {
            if let Some(value) = value {
                entries.push_str(&format!(" /{name} <{}>", hex(value)));
            }
        }
        let filter = values.crypt_filters.first().expect("an AES file's");
        let method = String::from_utf8_lossy(filter.method.as_deref().unwrap_or_default());
        format!("<< {entries} /CF << /StdCF << /CFM /{method} >> >> /StmF {stm_f} /StrF {str_f} >>")
    }

    /// The file ID [`encryption`]'s dictionaries are for.
    const ID: &[u8] = b"0123456789abcdef";

    /// In a file that encrypts its strings, an object stream whose data
    /// isn't encrypted (`/StmF /Identity`) leaves its objects' strings in
    /// the clear: found once, in the object stream, at the first string,
    /// counted; under AES-128 and AES-256. Not where it holds no string,
    /// nor where the file's strings aren't encrypted either.
    #[test]
    fn strings_an_object_stream_leaves_in_the_clear_are_found() {
        use pdf_crypt::writer::Kind;
        let file = |encrypt: &str, members: &[(u32, &str)]| {
            let mut file = Sections::new("1.7");
            file.object(7, encrypt);
            file.object_stream(10, "", members);
            let hex: String = ID.iter().map(|b| format!("{b:02x}")).collect();
            let trailer = format!("/Root 1 0 R /Encrypt 7 0 R /ID [<{hex}> <{hex}>]");
            let mut numbers = vec![0, 7, 10];
            numbers.extend(members.iter().map(|&(n, _)| n));
            let at = file.stream(11, &numbers, &trailer);
            file.end(at);
            bytes::document(&file.out, &bytes::Options::DEFAULT)
        };
        let catalog = "<< /Type /Catalog /Pages 2 0 R /Lang (en-US) >>";
        let info = "<< /Title (A test) /Producer (Its own) >>";
        let three = [(1, catalog), (2, PAGES), (6, info)];
        let one = [(1, catalog), (2, PAGES)];
        let none = [(1, CATALOG), (2, PAGES)];
        let said = "strings in the clear: its data isn't encrypted, where the file's strings are";
        for kind in [Kind::Aes128, Kind::Aes256] {
            let clear = encryption(kind, "/Identity", "/StdCF");
            let doc = file(&clear, &three);
            assert!(
                matches!(doc.encryption(), crate::source::Encryption::Opened { .. }),
                "{kind:?}"
            );
            assert_eq!(
                in_the_clear(&doc),
                BTreeSet::from([ObjectId::new(10, 0)]),
                "{kind:?}"
            );
            let report = check(&doc, &Hold::All(Made::Merged), &Options::default());
            let value = format!("3 {said}");
            assert_eq!(
                packed_found(&report),
                [(Some(10), "10 0 R", value.as_str())],
                "{kind:?}: {report}"
            );
            let found = packed_of(&doc, Made::Merged);
            assert_eq!(in_data(&doc, &found[0]), "(en-US)");
            assert_eq!(found[0].code.as_str(), "packed");

            let doc = file(&clear, &one);
            let value = format!("1 {}", said.replacen("strings", "string", 1));
            let found = packed_of(&doc, Made::Merged);
            assert_eq!(
                found.iter().map(|f| f.value.as_str()).collect::<Vec<_>>(),
                [value.as_str()],
                "{kind:?}"
            );
            assert_eq!(packed_of(&file(&clear, &none), Made::Merged), []);

            let identity = encryption(kind, "/Identity", "/Identity");
            let doc = file(&identity, &three);
            assert_eq!(in_the_clear(&doc), BTreeSet::new(), "{kind:?}");
            assert_eq!(packed_of(&doc, Made::Merged), []);
        }
    }

    /// What an object stream holds that it mustn't is found only where the
    /// object stream is held, made as it's held: a hold file naming it
    /// holds it; one naming the object in it, or another, doesn't.
    #[test]
    fn what_an_object_stream_holds_is_found_where_its_held() {
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG).object(2, PAGES);
        file.object_stream(10, "", &[(3, "<< /Length 5 >>\nstream\nhello\nendstream")]);
        let at = file.stream(11, &[0, 1, 2, 3, 10], "/Root 1 0 R");
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        for (named, made) in [
            ("10 0 built\n", Made::Built),
            ("10 0 merged\n", Made::Merged),
        ] {
            let report = check(&doc, &Hold::parse(named).unwrap(), &Options::default());
            let held: Vec<_> = (report.findings.iter())
                .map(|f| (f.object, f.made, f.rule, f.value.as_str()))
                .collect();
            assert_eq!(
                held,
                [(
                    Some(ObjectRef::new(10, 0)),
                    made,
                    Rule::Packed,
                    "3 0 R, a stream"
                )],
                "{report}"
            );
        }
        for other in ["3 0 merged\n", "1 0 built\n"] {
            let report = check(&doc, &Hold::parse(other).unwrap(), &Options::default());
            assert_eq!(packed_found(&report), [], "{other}: {report}");
        }
    }

    /// Each rule is the one its name names, as an allowance names it, and
    /// the newest, content's, the common structures', color spaces',
    /// fonts', a linearization's and an update's after it, are last.
    #[test]
    fn each_rule_is_named_by_its_name() {
        for &rule in Rule::ALL {
            assert_eq!(Rule::named(rule.name()), Some(rule));
            assert_eq!(rule.to_string(), rule.name());
        }
        assert_eq!(Rule::named("packed"), Some(Rule::Packed));
        // Content's rules, then the common structures', then color spaces',
        // fonts', a linearization's and an update's after it, the newest
        // last.
        let newest = [
            Rule::Balance,
            Rule::Marked,
            Rule::Operator,
            Rule::Operands,
            Rule::Resource,
            Rule::Unused,
            Rule::Content,
            Rule::PageTree,
            Rule::Viewer,
            Rule::Xmp,
            Rule::ColorSpace,
            Rule::Font,
            Rule::Linearization,
            Rule::Updated,
        ];
        assert!(Rule::ALL.ends_with(&newest));
        let names: Vec<_> = newest.iter().map(|r| r.name()).collect();
        assert_eq!(
            names,
            [
                "balance",
                "marked",
                "operator",
                "operands",
                "resource",
                "unused",
                "content",
                "page-tree",
                "viewer",
                "xmp",
                "color-space",
                "font",
                "linearization",
                "updated"
            ]
        );
        assert_eq!(Rule::named("Packed"), None);
    }

    /// A reader that doesn't say where its objects were written: the
    /// structure tree's content items, and the pages and images checked,
    /// are known by their numbers.
    #[test]
    fn content_items_are_known_by_their_numbers_where_nothing_is_placed() {
        let objects = changed(clean(), 1, |catalog| catalog.set("StructTreeRoot", r(6)));
        let mut objects = changed(objects, 3, |page| {
            page.set("Resources", dict! { "XObject" => dict! { "Im" => r(8) } });
        });
        let image = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 1,
            "Height" => 1,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 8,
        };
        let reference = dict! { "Type" => Object::name("OBJR"), "Obj" => r(8) };
        objects.extend([
            (
                6,
                dict! { "Type" => Object::name("StructTreeRoot"), "K" => r(7) }.into(),
            ),
            (
                7,
                dict! {
                    "Type" => Object::name("StructElem"),
                    "S" => Object::name("Figure"),
                    "P" => r(6),
                    "Pg" => r(3),
                    "K" => vec![Object::from(0), Object::from(reference)],
                }
                .into(),
            ),
            (8, Body::stream(image, &[0])),
        ]);
        let mut doc = bytes::document(
            &written("1.7", &objects, Xref::Table),
            &bytes::Options::DEFAULT,
        );
        let content = |doc: &Document| {
            let report = check(doc, &Hold::All(Made::Built), &Options::default());
            let found = (found(&report).into_iter())
                .filter(|f| matches!(f.2, "StructParents" | "StructParent"))
                .map(|f| (f.0, f.1.to_string(), f.3))
                .collect::<Vec<_>>();
            let unchecked = (report.unchecked.keys())
                .filter(|u| u.column == "Required")
                .count();
            (found, unchecked)
        };
        let placed = content(&doc);
        for id in doc.ids() {
            if let Some(object) = doc.get_mut(id) {
                object.clear_span();
            }
        }
        assert_eq!(content(&doc), placed);
        assert_eq!(
            placed.0,
            [
                (Some(3), "PageObject".to_string(), Rule::Missing),
                (Some(8), "XObjectImage".to_string(), Rule::Missing)
            ]
        );
    }

    /// A SpecialCase's or PossibleValues' `@Key` the object lacks takes the
    /// key's DefaultValue; Required's doesn't, and what it asks of a key
    /// that's absent stays unknown.
    #[test]
    fn special_cases_and_possible_values_take_an_absent_keys_default() {
        let image = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 1,
            "Height" => 1,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 8,
        };
        let objects = changed(clean(), 5, |form| {
            form.set("Resources", dict! { "XObject" => dict! { "Im1" => r(6) } });
        });
        let objects = changed(objects, 1, |catalog| {
            catalog.set("Collection", dict! { "Type" => Object::name("Collection") });
            catalog.set(
                "OCProperties",
                dict! { "OCGs" => vec![r(7)], "D" => dict! {} },
            );
        });
        let mut objects = objects;
        objects.push((6, Body::stream(image, b"\x00")));
        let zoom = dict! { "Zoom" => dict! { "min" => 1.0 } };
        let group = dict! { "Type" => Object::name("OCG"), "Name" => text("L"), "Usage" => zoom };
        objects.push((7, group.into()));
        let report = checked_as(
            &written("2.0", &objects, Xref::Table),
            &Hold::All(Made::Built),
        );
        let unchecked = |column, why: &str, table: &str, key: &str| Unchecked {
            column,
            why: why.to_string(),
            table: table.to_string(),
            key: key.to_string(),
        };
        // The image's /ImageMask is false, so it may have a /ColorSpace.
        let mask = unchecked("SpecialCase", "@ImageMask", "XObjectImage", "ColorSpace");
        assert_eq!(report.unchecked.get(&mask), None, "{report}");
        assert!(
            !(report.findings.iter()).any(|f| f.table == "XObjectImage"),
            "{report}"
        );
        // Whether /Navigator is required, when /View is C: the default D
        // doesn't say.
        let navigator = unchecked("Required", "@View", "Collection", "Navigator");
        assert_eq!(report.unchecked.get(&navigator), Some(&1), "{report}");
        // Whether /min is at most /max: the default 999999.9 says.
        let min = unchecked("PossibleValues", "@max", "OptContentZoom", "min");
        assert_eq!(report.unchecked.get(&min), None, "{report}");
        let zoomed = |report: &Report| {
            (report.findings.iter())
                .filter(|f| f.table == "OptContentZoom")
                .map(|f| (f.key.clone(), f.rule))
                .collect::<Vec<_>>()
        };
        assert_eq!(zoomed(&report), []);
        let past = changed(objects.clone(), 7, |group| {
            group.set("Usage", dict! { "Zoom" => dict! { "min" => 1_000_000.0 } });
        });
        let report = checked_as(&written("2.0", &past, Xref::Table), &Hold::All(Made::Built));
        assert_eq!(
            zoomed(&report),
            [("min".to_string(), Rule::Value)],
            "{report}"
        );
    }

    /// What the reader knows of the file reaches the predicates: its
    /// length, and which strings were written as hex strings.
    #[test]
    fn the_file_size_and_hex_strings_reach_the_predicates() {
        // A /Prev past the file's end.
        let past = dict! { "Prev" => 999_999 };
        let report = checked_as(
            &written_with("1.7", &clean(), Xref::Table, past),
            &Hold::All(Made::Built),
        );
        assert!(
            (report.findings.iter()).any(|f| (f.table.as_str(), f.key.as_str(), f.rule)
                == ("FileTrailer", "Prev", Rule::Value)),
            "{report}"
        );
        // A signature's /Contents, which must be a hex string.
        let signed = |hex: bool| {
            let signature = dict! {
                "Type" => Object::name("Sig"),
                "Filter" => Object::name("Adobe.PPKLite"),
                "ByteRange" => numbers(&[0, 1, 2, 3]),
                "Contents" => text("xxxx"),
            };
            let objects = changed(clean(), 1, |catalog| {
                catalog.set("Perms", dict! { "DocMDP" => r(6) });
            });
            let mut objects = objects;
            objects.push((6, signature.into()));
            let mut bytes = written("1.7", &objects, Xref::Table);
            if hex {
                // As long, so that every offset stays as it was.
                let at = (bytes.windows(6)).position(|w| w == b"(xxxx)").unwrap();
                bytes[at..at + 6].copy_from_slice(b"<abcd>");
            }
            let report = checked_as(&bytes, &Hold::All(Made::Built));
            (report.findings.iter()).any(|f| {
                (f.table.as_str(), f.key.as_str(), f.rule)
                    == ("Signature", "Contents", Rule::Special)
            })
        };
        assert!(signed(false), "a literal string");
        assert!(!signed(true), "a hex string");
    }

    /// `value` as PDF syntax.
    fn syntax(value: &Object) -> Vec<u8> {
        let mut out = Vec::new();
        fixture::value(&mut out, value);
        out
    }

    /// `clean()`'s appearance stream written with `/Length 6 0 R`, object 6
    /// `length`, and `more` beside, at 1.7 with a table.
    fn length_referenced(length: Object, more: &[(u32, Object)]) -> Vec<u8> {
        let raw = b"<< /Type /XObject /Subtype /Form /BBox [0 0 20 20] \
            /Resources << >> /Length 6 0 R >>\nstream\n0 0 m 20 20 l S\nendstream"
            .to_vec();
        let mut bodies: Vec<(u32, Vec<u8>)> = (clean().into_iter())
            .filter_map(|(n, body)| match body {
                Body::Object(o) => Some((n, syntax(&o))),
                Body::Stream(..) => None,
            })
            .collect();
        bodies.push((5, raw));
        bodies.push((6, syntax(&length)));
        bodies.extend(more.iter().map(|(n, o)| (*n, syntax(o))));
        bodies.sort_by_key(|(n, _)| *n);
        let size = bodies.last().map_or(1, |(n, _)| n + 1);
        let bodies: Vec<(u32, &[u8])> = bodies.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        fixture::assembled("1.7", &bodies, &format!("<< /Size {size} /Root 1 0 R >>"))
    }

    /// An object that entries refer to and that's never reached, a null
    /// that the key's row doesn't take, is found unreached under the first
    /// entry that refers to it: its table and key.
    #[test]
    fn an_object_two_entries_refer_to_and_nothing_reaches_is_the_firsts() {
        let mut objects = changed(clean(), 1, |catalog| {
            catalog.set("Lang", r(6));
            catalog.set("PageMode", r(6));
        });
        objects.push((6, Object::from(Value::Null).into()));
        let report = checked(&objects);
        let found: Vec<_> = (report.findings.iter())
            .filter(|f| f.rule == Rule::Unreached)
            .map(|f| (f.object, f.table.as_str(), f.key.as_str()))
            .collect();
        assert_eq!(
            found,
            [(Some(ObjectRef::new(6, 0)), "Catalog", "Lang")],
            "{report}"
        );
    }

    #[test]
    fn a_streams_referenced_length_is_reached() {
        let bytes = length_referenced(Object::from(15), &[]);
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.checked.get("XObjectFormType1"), Some(&1), "{report}");

        // A length that isn't an integer isn't one, whether or not another
        // integer is left unreached.
        let unreached = |report: &Report| {
            (report.findings.iter())
                .filter(|f| f.rule == Rule::Unreached)
                .map(|f| f.object.unwrap().number)
                .collect::<Vec<_>>()
        };
        let real = length_referenced(Object::from(15.0), &[]);
        let report = checked_as(&real, &Hold::All(Made::Built));
        assert_eq!(unreached(&report), [6], "{report}");
        let and_an_integer = length_referenced(Object::from(15.0), &[(7, Object::from(3))]);
        let report = checked_as(&and_an_integer, &Hold::All(Made::Built));
        assert_eq!(unreached(&report), [6, 7], "{report}");
    }

    #[test]
    fn a_file_is_checked_under_the_extensions_it_declares() {
        // A page's /Tabs /A, which PDF 1.7 has only under Adobe's
        // extension level 3; and the catalog's /AF, only under PDF/A-3.
        let tabbed = changed(clean(), 3, |page| page.set("Tabs", Object::name("A")));
        let both = changed(tabbed.clone(), 1, |catalog| {
            let file = dict! {
                "Type" => Object::name("Filespec"),
                "F" => text("data.csv"),
                "UF" => text("data.csv"),
                "AFRelationship" => Object::name("Data"),
                "EF" => dict! { "F" => r(7) },
            };
            catalog.set("AF", vec![Object::from(file)]);
        });
        let mut both = both;
        let embedded = dict! {
            "Type" => Object::name("EmbeddedFile"),
            "Subtype" => Object::name("text#2Fcsv"),
            "Params" => dict! { "ModDate" => text("D:20261025120000Z") },
        };
        both.push((7, Body::stream(embedded, b"a,b")));
        let findings = |objects: &[(u32, Body)], options: &Options| {
            let report = check(
                &bytes::document(
                    &written("1.7", objects, Xref::Table),
                    &bytes::Options::DEFAULT,
                ),
                &Hold::All(Made::Built),
                options,
            );
            let found: Vec<(String, Rule)> = (report.findings.iter())
                .map(|f| (format!("{}/{}", f.table, f.key), f.rule))
                .collect();
            (found, report.extensions)
        };
        let none = Options::default();
        // Undeclared, every key of the associated file is later than 1.7,
        // and /Tabs /A isn't a value 1.7 has.
        let (found, under) = findings(&both, &none);
        assert_eq!(under, BTreeSet::new());
        let tabs = ("PageObject/Tabs".to_string(), Rule::Value);
        assert!(found.contains(&tabs), "{found:?}");
        let af = ("Catalog/AF".to_string(), Rule::TooNew);
        assert!(found.contains(&af), "{found:?}");
        assert!(
            (found.iter()).all(|f| f.1 == Rule::TooNew || *f == tabs),
            "{found:?}"
        );
        // Declared: Adobe's in the catalog's extensions dictionary, PDF/A-3
        // in its XMP metadata.
        let declared = changed(both, 1, |catalog| {
            let adbe = dict! { "BaseVersion" => Object::name("1.7"), "ExtensionLevel" => 3 };
            catalog.set("Extensions", dict! { "ADBE" => adbe });
            catalog.set("Metadata", r(6));
        });
        let mut declared = declared;
        let xmp = br#"<x:xmpmeta><rdf:Description xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="3"/></x:xmpmeta>"#;
        let metadata =
            dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") };
        declared.push((6, Body::stream(metadata, xmp)));
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        assert_eq!(
            findings(&declared, &none),
            (vec![], names(&["ADBE_Extn3", "ISO_19005_3"]))
        );
        // Or named, besides.
        let named = Options {
            extensions: names(&["ADBE_Extn3"]),
            ..Options::default()
        };
        assert_eq!(findings(&tabbed, &named), (vec![], names(&["ADBE_Extn3"])));
    }

    /// A row's SinceVersion is read under each file's own extensions: two
    /// files checked in turn, one declaring PDF/A-3 in its XMP metadata and
    /// one not, each find the catalog's `/AF` (since 1.7 under PDF/A-3,
    /// else 2.0) as its own declaration has it, whichever is checked first.
    #[test]
    fn files_checked_in_turn_each_read_a_rows_since_under_their_extensions() {
        let undeclared = changed(clean(), 1, |catalog| {
            catalog.set("AF", Vec::<Object>::new())
        });
        let mut declared = changed(undeclared.clone(), 1, |catalog| {
            catalog.set("Metadata", r(6))
        });
        let xmp = br#"<x:xmpmeta><rdf:Description xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="3"/></x:xmpmeta>"#;
        let metadata =
            dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") };
        declared.push((6, Body::stream(metadata, xmp)));
        let too_new = |objects: &[(u32, Body)]| {
            let report = checked(objects);
            (report.findings.iter()).any(|f| {
                (f.table.as_str(), f.key.as_str(), f.rule) == ("Catalog", "AF", Rule::TooNew)
            })
        };
        for _ in 0..2 {
            assert!(!too_new(&declared), "declared");
            assert!(too_new(&undeclared), "undeclared");
        }
        assert!(!too_new(&declared), "declared again");
    }

    #[test]
    fn a_key_later_than_the_files_version_is_found() {
        let opacity = changed(clean(), 4, |annot| annot.set("CA", 0.5));
        let old = written("1.3", &opacity, Xref::Table);
        let report = checked_as(&old, &Hold::All(Made::Built));
        assert_eq!(
            placeless(&report),
            [finding(
                4,
                "Root/Pages/Kids[0]/Annots[0]",
                ("AnnotText", "CA"),
                Rule::TooNew,
                "0.5 (since 1.4)"
            )]
        );

        let report = checked_as(
            &written("1.4", &opacity, Xref::Table),
            &Hold::All(Made::Built),
        );
        assert_eq!(report.findings, [], "{report}");
        // The catalog's /Version, when later, is the file's.
        let later = changed(opacity, 1, |catalog| {
            catalog.set("Version", Object::name("1.4"))
        });
        let report = checked_as(
            &written("1.3", &later, Xref::Table),
            &Hold::All(Made::Built),
        );
        assert_eq!(report.findings, [], "{report}");
    }

    #[test]
    fn a_value_its_row_doesnt_list_is_found() {
        let bogus = changed(clean(), 4, |annot| {
            annot.set("Name", Object::name("Bogus"));
            annot.set("CA", 1.5);
        });
        let report = checked(&bogus);
        assert_eq!(
            found(&report),
            [
                (
                    Some(4),
                    "AnnotText",
                    "Name",
                    Rule::Value,
                    "/Bogus (not one of Comment, Key, Note, Help, NewParagraph, Paragraph, Insert)"
                ),
                (
                    Some(4),
                    "AnnotText",
                    "CA",
                    Rule::Value,
                    "1.5 (not one of fn:Eval((@CA>=0.0) && (@CA<=1.0)))"
                ),
            ],
            "{report}"
        );

        // A stamp's name may be any, its row's `*` says.
        let stamp = changed(clean(), 4, |annot| {
            annot.set("Subtype", Object::name("Stamp"));
            annot.set("Name", Object::name("WriterReviewed"));
        });
        let report = checked(&stamp);
        assert_eq!(report.findings, [], "{report}");

        // A page's tab order /A is an extension's at 1.7 and PDF's from 2.0.
        let tabs = changed(clean(), 3, |page| page.set("Tabs", Object::name("A")));
        let report = checked(&tabs);
        assert_eq!(
            found(&report),
            [(
                Some(3),
                "PageObject",
                "Tabs",
                Rule::Value,
                "/A (not one of R, C, S)"
            )],
            "{report}"
        );
        let id = dict! { "ID" => vec![text("0123456789abcdef"), text("0123456789abcdef")] };
        let bytes = written_with("2.0", &tabs, Xref::Table, id);
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let values: Vec<_> = (found(&report).into_iter())
            .filter(|f| f.3 == Rule::Value)
            .collect();
        assert_eq!(values, [], "{report}");

        // An image's mask's /Decode is one of two arrays.
        for (decode, values) in [
            (numbers(&[1, 0]), vec![]),
            (
                numbers(&[0, 2]),
                vec![(
                    Some(7),
                    "XObjectImageMask",
                    "Decode",
                    Rule::Value,
                    "[0 2] (not one of [0 1], [1 0])",
                )],
            ),
        ] {
            let image = dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Image"),
                "Width" => 1,
                "Height" => 1,
                "ColorSpace" => Object::name("DeviceGray"),
                "BitsPerComponent" => 8,
                "Mask" => r(7),
            };
            let mask = dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Image"),
                "Width" => 1,
                "Height" => 1,
                "ImageMask" => true,
                "Decode" => decode,
            };
            let mut objects = changed(clean(), 3, |page| {
                page.set("Resources", dict! { "XObject" => dict! { "Im0" => r(6) } })
            });
            objects.push((6, Body::stream(image, &[0])));
            objects.push((7, Body::stream(mask, &[0])));
            let report = checked(&objects);
            assert_eq!(found(&report), values, "{report}");
            assert_eq!(report.checked.get("XObjectImageMask"), Some(&1), "{report}");
        }

        // An image's bits per component: one value, by fn:RequiredValue,
        // when its filter and /ImageMask ask (a DCT image's 8), else one
        // of those listed. Without a /Filter, whether one asks can't be
        // told, and nor can a value no condition is sure to allow.
        let bits = |filter: Option<&str>, bits: i64| {
            let mut image = dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Image"),
                "Width" => 1,
                "Height" => 1,
                "ColorSpace" => Object::name("DeviceGray"),
                "BitsPerComponent" => bits,
                "ImageMask" => false,
            };
            if let Some(filter) = filter {
                image.set("Filter", Object::name(filter));
            } else {
                image.remove(b"ImageMask");
            }
            let mut objects = changed(clean(), 3, |page| {
                page.set("Resources", dict! { "XObject" => dict! { "Im0" => r(6) } })
            });
            objects.push((6, Body::stream(image, &[0])));
            checked(&objects)
        };
        let report = bits(None, 3);
        assert_eq!(report.findings, [], "{report}");
        let unchecked = Unchecked {
            column: "PossibleValues",
            why: "@Filter".to_string(),
            table: "XObjectImage".to_string(),
            key: "BitsPerComponent".to_string(),
        };
        assert_eq!(report.unchecked.get(&unchecked), Some(&1), "{report}");
        assert_eq!(bits(Some("DCTDecode"), 8).findings, []);
        let required = "fn:RequiredValue((@Filter==RunLengthDecode) || (@Filter==DCTDecode),8)";
        assert_eq!(
            found(&bits(Some("DCTDecode"), 4)),
            [(
                Some(6),
                "XObjectImage",
                "BitsPerComponent",
                Rule::Value,
                &*format!("4 (not 8, as {required} requires)")
            )],
            "a value listed besides isn't enough"
        );
        assert_eq!(bits(Some("FlateDecode"), 4).findings, []);
        let report = bits(Some("FlateDecode"), 3);
        assert_eq!(
            found(&report).iter().map(|f| f.3).collect::<Vec<_>>(),
            [Rule::Value],
            "{report}"
        );

        // The document information dictionary's /Trapped.
        let mut objects = clean();
        objects.push((6, dict! { "Trapped" => Object::name("Maybe") }.into()));
        let bytes = written_with("1.7", &objects, Xref::Table, dict! { "Info" => r(6) });
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        assert_eq!(
            found(&report),
            [(
                Some(6),
                "DocInfo",
                "Trapped",
                Rule::Value,
                "/Maybe (not one of True, False, Unknown)"
            )],
            "{report}"
        );
    }

    #[test]
    fn a_deprecated_key_type_or_value_is_counted_and_found_when_asked() {
        let with = |bytes: &[u8], deprecations: bool| {
            let options = Options {
                deprecations,
                ..Options::default()
            };
            check(
                &bytes::document(bytes, &bytes::Options::DEFAULT),
                &Hold::All(Made::Built),
                &options,
            )
        };
        let blend = |bm: Object| {
            changed(clean(), 5, |form| {
                form.set(
                    "Resources",
                    dict! { "ExtGState" => dict! { "G0" => dict! { "BM" => bm } } },
                )
            })
        };
        // PDF 2.0 asks every file for an /ID.
        let id = || dict! { "ID" => vec![text("0123456789abcdef"), text("0123456789abcdef")] };
        let mut objects = blend(Object::name("Compatible"));
        objects.push((6, dict! { "Title" => text("Mine") }.into()));
        let mut trailer = id();
        trailer.set("Info", r(6));
        let bytes = written_with("2.0", &objects, Xref::Table, trailer);
        let report = with(&bytes, false);
        assert_eq!(report.findings, [], "counted only: {report}");
        let at = |table: &str, key: &str| (table.to_string(), key.to_string());
        assert_eq!(
            report.deprecated,
            BTreeMap::from([
                (at("DocInfo", "Title"), 1),
                (at("GraphicsStateParameter", "BM"), 1)
            ]),
            "{report}"
        );
        let report = with(&bytes, true);
        assert_eq!(
            found(&report),
            [
                (
                    Some(6),
                    "DocInfo",
                    "Title",
                    Rule::Deprecated,
                    "(Mine) (deprecated in 2.0)"
                ),
                (
                    Some(5),
                    "GraphicsStateParameter",
                    "BM",
                    Rule::Deprecated,
                    "/Compatible (deprecated in 1.4)"
                ),
            ],
            "{report}"
        );

        // A blend mode as an array is deprecated from 2.0, as a type, and so
        // is each element of one, as a row.
        let array = blend(vec![Object::name("Normal")].into());
        let bytes = written_with("2.0", &array, Xref::Table, id());
        let report = with(&bytes, true);
        assert_eq!(
            found(&report),
            [
                (
                    Some(5),
                    "GraphicsStateParameter",
                    "BM",
                    Rule::Deprecated,
                    "[/Normal] (array deprecated in 2.0)"
                ),
                (
                    Some(5),
                    "ArrayOfBlendModes",
                    "0",
                    Rule::Deprecated,
                    "/Normal (deprecated in 2.0)"
                ),
            ],
            "{report}"
        );
        let report = with(&written("1.7", &array, Xref::Table), true);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.deprecated, BTreeMap::new(), "{report}");
    }

    #[test]
    fn a_value_direct_where_it_must_be_indirect_or_the_reverse_is_found() {
        // An annotation's popup is an indirect reference.
        let popup = dict! {
            "Type" => Object::name("Annot"),
            "Subtype" => Object::name("Popup"),
            "Rect" => numbers(&[0, 0, 10, 10]),
        };
        let direct = changed(clean(), 4, |annot| annot.set("Popup", popup));
        let report = checked(&direct);
        assert_eq!(
            found(&report),
            [(
                Some(4),
                "AnnotText",
                "Popup",
                Rule::Indirect,
                "<< /Rect [0 0 10 10] /Subtype /Popup /Type /Annot >>"
            )],
            "{report}"
        );

        // An encrypted file's /ID is direct, in a table's trailer and in a
        // cross-reference stream; and from PDF 2.0, a cross-reference
        // stream's /Encrypt is too (pdf-issues #246). Whether the file's
        // encrypted is its trailer's /Encrypt: nothing here is decrypted.
        let encrypt = dict! {
            "Filter" => Object::name("Standard"), "V" => 5, "R" => 6, "Length" => 256, "P" => -4,
            "O" => text("o"), "U" => text("u"), "OE" => text("oe"), "UE" => text("ue"),
            "Perms" => text("perms"), "StrF" => Object::name("StdCF"), "StmF" => Object::name("StdCF"),
            "CF" => dict! { "StdCF" => dict! { "CFM" => Object::name("AESV3"), "Length" => 32 } },
        };
        let id = || Object::from(vec![text("0123456789abcdef"), text("0123456789abcdef")]);
        for kind in [Xref::Table, Xref::Stream] {
            for referenced in [false, true] {
                let mut objects = clean();
                objects.push((6, encrypt.clone().into()));
                let mut trailer = dict! { "Encrypt" => r(6) };
                if referenced {
                    objects.push((7, id().into()));
                    trailer.set("ID", r(7));
                } else {
                    trailer.set("ID", id());
                }
                let bytes = written_with("2.0", &objects, kind, trailer);
                let report = checked_as(&bytes, &Hold::All(Made::Built));
                let mut direct: Vec<_> = (found(&report).into_iter())
                    .filter(|f| f.3 == Rule::Direct)
                    .map(|f| (f.1, f.2, numberless(f.4)))
                    .collect();
                direct.sort();
                let r = || "R".to_string();
                let expected = match (referenced, kind) {
                    (false, Xref::Table) => vec![],
                    (true, Xref::Table) => vec![("FileTrailer", "ID", r())],
                    (false, Xref::Stream) => vec![("XRefStream", "Encrypt", r())],
                    (true, Xref::Stream) => {
                        vec![("XRefStream", "Encrypt", r()), ("XRefStream", "ID", r())]
                    }
                };
                assert_eq!(direct, expected, "{kind:?}: {report}");
                let unread = (report.unchecked.keys()).any(|u| u.column == "IndirectReference");
                assert!(!unread, "{report}");
            }
        }
    }

    #[test]
    fn a_key_the_model_doesnt_list_is_counted_by_its_kind_of_name() {
        let keys = changed(clean(), 4, |annot| {
            annot.set("WriterAnnot", 1);
            annot.set("ABCD_x", 1);
            annot.set("XXMine", 1);
        });
        // A writer's own key, exempt.
        let options = Options {
            exempt: vec![Exempt {
                name: b"WriterAnnot".to_vec(),
                prefix: false,
            }],
            ..Options::default()
        };
        let checked_with = |bytes: &[u8], made: Made| {
            check(
                &bytes::document(bytes, &bytes::Options::DEFAULT),
                &Hold::All(made),
                &options,
            )
        };
        // The trailer's /DocChecksum is OpenOffice's extension's key.
        let trailer = dict! { "DocChecksum" => Object::name("Sum") };
        let bytes = written_with("1.7", &keys, Xref::Table, trailer);
        let report = checked_with(&bytes, Made::Built);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(
            report.unlisted,
            BTreeMap::from([
                (unlisted("AnnotText", "ABCD_x", Class::Second), 1),
                (unlisted("AnnotText", "WriterAnnot", Class::Other), 1),
                (unlisted("AnnotText", "XXMine", Class::Third), 1),
                (
                    unlisted(
                        "FileTrailer",
                        "DocChecksum",
                        Class::Extension("OpenOffice".to_string())
                    ),
                    1
                ),
            ]),
            "{report}"
        );

        // Any other key the model doesn't list in an object built whole is
        // a finding: misspelled, or a key no longer exempt. Merged over a
        // source's, it may be the source's, and is counted only. A page's
        // content, the plain stream table, is said to be a stream of its
        // own: a key it doesn't list is one too.
        let mut misspelled = changed(keys, 4, |annot| {
            annot.set("Contnets", text("A note"));
            annot.set("WriterPart", 1);
        });
        misspelled = changed(misspelled, 3, |page| page.set("Contents", r(6)));
        misspelled.push((
            6,
            Body::stream(dict! { "Subtype" => Object::name("Form") }, b"q Q"),
        ));
        let bytes = written("1.7", &misspelled, Xref::Table);
        let report = checked_with(&bytes, Made::Built);
        assert_eq!(
            found(&report),
            [
                (Some(6), "Stream", "Subtype", Rule::Unlisted, "/Form"),
                (Some(4), "AnnotText", "Contnets", Rule::Unlisted, "(A note)"),
                (Some(4), "AnnotText", "WriterPart", Rule::Unlisted, "1"),
            ],
            "{report}"
        );
        let report = checked_with(&bytes, Made::Merged);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.unlisted.len(), 6, "{report}");

        // Unless asked to find them in every held object, merged too, or in
        // none; counted all the same.
        let unlisted_in = |unlisted: UnlistedIn, made: Made| {
            let options = Options {
                unlisted,
                ..options.clone()
            };
            check(
                &bytes::document(&bytes, &bytes::Options::DEFAULT),
                &Hold::All(made),
                &options,
            )
        };
        let report = unlisted_in(UnlistedIn::All, Made::Merged);
        let made: Vec<(&str, Made)> = (report.findings.iter())
            .map(|f| (f.key.as_str(), f.made))
            .collect();
        assert_eq!(
            made,
            [
                ("Subtype", Made::Merged),
                ("Contnets", Made::Merged),
                ("WriterPart", Made::Merged),
            ],
            "{report}"
        );
        let report = unlisted_in(UnlistedIn::Never, Made::Built);
        assert_eq!(report.findings, [], "{report}");
        assert_eq!(report.unlisted.len(), 6, "{report}");
    }

    #[test]
    fn a_special_case_false_is_found_and_one_that_cant_be_told_is_counted() {
        // A page's private data without the page's /LastModified.
        let piece = dict! { "Writer" => dict! {
            "LastModified" => text("D:20261024"),
            "Private" => 1,
        } };
        let objects = changed(clean(), 3, |page| page.set("PieceInfo", piece));
        // An annotation's reply type, which is only meaningful in a reply
        // (fn:IsMeaningful(fn:IsPresent(IRT))): this one is one.
        let objects = changed(objects, 4, |annot| {
            annot.set("RT", Object::name("R"));
            annot.set("IRT", r(4));
        });
        let report = checked(&objects);
        assert_eq!(
            found(&report),
            [
                (
                    Some(3),
                    "PageObject",
                    "PieceInfo",
                    Rule::Special,
                    "<< /Writer << /LastModified (D:20261024) /Private 1 >> >> \
                     (fn:Eval(fn:IsPresent(LastModified)))"
                ),
                // Its Required says so too.
                (
                    Some(3),
                    "PageObject",
                    "LastModified",
                    Rule::Missing,
                    "absent"
                ),
            ],
            "{report}"
        );
        let rt = ("AnnotText".to_string(), "RT".to_string());
        assert!(
            !(report.unchecked.keys()).any(|u| u.key == "RT"),
            "{report}"
        );
        assert_eq!(report.ignored.get(&rt), None, "{report}");
        // Outside a reply, readers ignore it: no finding, and counted so.
        let objects = changed(objects, 4, |annot| {
            annot.remove(b"IRT");
        });
        let report = checked(&objects);
        assert_eq!(report.ignored.get(&rt), Some(&1), "{report}");
        assert!(!found(&report).iter().any(|f| f.2 == "RT"), "{report}");
    }

    #[test]
    fn what_the_walk_leaves_unread_the_model_never_asks() {
        for table in Model::embedded().grammar().tables() {
            for row in &table.rows {
                let at = format!("{}.tsv line {}", table.name, row.line);
                // Deprecation is read on keys, types and values: never on links.
                let deprecated = (row.link.iter().flatten())
                    .any(|l| l.wraps.iter().any(|w| w.func == WrapFn::Deprecated));
                assert!(!deprecated, "{at}: a deprecated link");
                // A tree's IndirectReference is its values', which the walk
                // doesn't read: none asks it but under an extension.
                for (ty, cell) in row.r#type.iter().zip(&row.indirect_reference) {
                    if matches!(ty.item, ArlType::NameTree | ArlType::NumberTree) && cell != "FALSE"
                    {
                        let since = predicate::since(&row.since_version, &BTreeSet::new());
                        assert!(matches!(since, Since::Extension(_)), "{at}: {cell}");
                    }
                }
            }
        }
    }

    #[test]
    fn beyond_leaves_out_what_a_source_has_in_merged_objects_only() {
        let at = |n: u32, made: Made, rule: Rule, value: &str| Finding {
            object: Some(ObjectRef::new(n, 0)),
            made,
            path: "Root/Pages/Kids[0]/Annots[0]".to_string(),
            table: "AnnotText".to_string(),
            key: "Popup".to_string(),
            rule,
            code: Code::of(rule),
            value: value.to_string(),
            at: None,
            revision: None,
        };
        let merged = at(4, Made::Merged, Rule::Type, "/Bogus");
        let built = at(5, Made::Built, Rule::Type, "/Bogus");
        let renumbered = at(4, Made::Merged, Rule::Type, "<< /Kids [3 0 R 14 0 R] >>");
        let other = at(4, Made::Merged, Rule::Type, "/Other");
        let missing = at(4, Made::Merged, Rule::Missing, "/Bogus");
        let written = Report {
            findings: vec![
                merged.clone(),
                built.clone(),
                renumbered.clone(),
                other.clone(),
                missing.clone(),
            ],
            ..Report::default()
        };
        let one = Report {
            findings: vec![at(9, Made::Merged, Rule::Type, "/Bogus")],
            ..Report::default()
        };
        let two = Report {
            findings: vec![at(9, Made::Built, Rule::Type, "<< /Kids [30 0 R 7 0 R] >>")],
            ..Report::default()
        };
        assert_eq!(
            written.beyond(&[]),
            [&merged, &built, &renumbered, &other, &missing]
        );
        assert_eq!(
            written.beyond(&[&one]),
            [&built, &renumbered, &other, &missing],
            "a built object's finding is never carried"
        );
        assert_eq!(
            written.beyond(&[&one, &two]),
            [&built, &other, &missing],
            "a reference's numbers aside"
        );

        // A reader's finding, its offsets aside.
        let reader = |n: u32, value: &str| Finding {
            rule: Rule::Reader,
            table: "-".to_string(),
            key: "-".to_string(),
            ..at(n, Made::Merged, Rule::Reader, value)
        };
        let written = Report {
            findings: vec![reader(4, "its /Length, 99, doesn't end at endstream")],
            ..Report::default()
        };
        let source = Report {
            findings: vec![reader(9, "its /Length, 7, doesn't end at endstream")],
            ..Report::default()
        };
        assert_eq!(written.beyond(&[&source]), Vec::<&Finding>::new());

        for (value, numberless_value) in [
            ("3 0 R", "R"),
            ("<< /Kids [3 0 R 14 0 R] >>", "<< /Kids [R R] >>"),
            (
                "its /Kids[0] is 12 0 R, no object",
                "its /Kids[0] is R, no object",
            ),
            ("[1 2 3]", "[1 2 3]"),
            ("/A1 0 R", "/A1 0 R"),
            ("1 0 Rx", "1 0 Rx"),
            ("(é 2 0 R)", "(é R)"),
        ] {
            assert_eq!(numberless(value), numberless_value, "{value}");
        }
    }

    /// A value is rendered the same however its keys were ordered or its
    /// stream encoded, as a rewrite may do either.
    #[test]
    fn a_value_is_the_same_after_its_keys_are_sorted_and_its_stream_encoded_anew() {
        let written = Object::stream(dict! {
            "Subtype" => Object::name("Form"),
            "Length" => 87,
            "BBox" => numbers(&[0, 0, 1, 1]),
            "Filter" => Object::name("FlateDecode"),
            "DecodeParms" => dict! { "Predictor" => 12 },
        });
        let rewritten = Object::stream(dict! {
            "BBox" => numbers(&[0, 0, 1, 1]),
            "Length" => 54,
            "Subtype" => Object::name("Form"),
        });
        assert_eq!(
            render(&written),
            "stream << /BBox [0 0 1 1] /Subtype /Form >>"
        );
        assert_eq!(render(&rewritten), render(&written));
        // A dictionary's /Length, which isn't an encoding, is kept.
        let dict = Object::from(dict! { "Length" => 3, "A" => 1 });
        assert_eq!(render(&dict), "<< /A 1 /Length 3 >>");
    }

    /// A rewrite's findings are carried from the same path in the baseline,
    /// or from anywhere in it where it reached nothing at that path.
    #[test]
    fn by_path_carries_a_finding_from_its_path_or_where_the_baseline_has_none_from_anywhere() {
        let missing = |n: u32, made: Made, path: &str| Finding {
            object: Some(ObjectRef::new(n, 0)),
            made,
            path: path.to_string(),
            table: "PageObject".to_string(),
            key: "MediaBox".to_string(),
            rule: Rule::Missing,
            code: Code::of(Rule::Missing),
            value: "absent".to_string(),
            at: None,
            revision: None,
        };
        let stayed = missing(10, Made::Merged, "Root/Pages/Kids[0]");
        let written = missing(11, Made::Merged, "Root/Pages/Kids[1]");
        let moved = missing(12, Made::Merged, "Root/Pages/Kids[2]");
        let built = missing(13, Made::Built, "Root/Pages/Kids[0]");
        let rewrite = Report {
            findings: vec![
                stayed.clone(),
                written.clone(),
                moved.clone(),
                built.clone(),
            ],
            ..Report::default()
        };
        let baseline = Report {
            findings: vec![missing(3, Made::Merged, "Root/Pages/Kids[0]")],
            paths: [
                "trailer",
                "Root",
                "Root/Pages",
                "Root/Pages/Kids[0]",
                "Root/Pages/Kids[1]",
            ]
            .map(String::from)
            .into(),
            ..Report::default()
        };
        assert_eq!(
            rewrite.by_path(&baseline),
            [&written, &built],
            "Kids[1] had none, though Kids[0] had one; the baseline has no Kids[2]"
        );
    }

    /// A rewrite renumbers objects, so a finding from an object stream's
    /// number is carried by a like one anywhere in the baseline: the
    /// baseline's fault in object stream 15, rewritten at 12, where the
    /// baseline has a clean one, and at 20, where it has none, is carried
    /// both ways.
    #[test]
    fn by_path_carries_a_finding_from_a_number_from_anywhere() {
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";
        let objects = [
            (1, "<< /Type /Catalog /Pages 2 0 R >>"),
            (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        ];
        let faulty = "/Type /ObjStm /Extends 1 0 R";
        let other = (4, "<< /A 1 >>");
        let options = Options {
            paths: true,
            ..Options::default()
        };
        let hold = Hold::All(Made::Merged);
        let checked = |file: Vec<u8>| {
            check(
                &bytes::document(&file, &bytes::Options::DEFAULT),
                &hold,
                &options,
            )
        };
        // The /Extends of type its row doesn't allow: its object and path.
        let typed = |report: &Report| {
            let found = walked(report).into_iter();
            let typed = found.filter(|&(.., rule, value)| {
                rule == Rule::Type && value == "<< /Pages 2 0 R /Type /Catalog >>"
            });
            typed
                .map(|(n, path, ..)| (n, path.to_string()))
                .collect::<Vec<_>>()
        };
        let clean = [(3, page)];
        let streams: [ObjStm; 2] = [(12, "/Type /ObjStm", &clean), (15, faulty, &[other])];
        let baseline = checked(with_object_streams(&objects, &streams));
        assert_eq!(typed(&baseline), [(Some(15), "15 0 R".to_string())]);
        assert!(baseline.paths.contains("12 0 R"));
        for n in [12, 20] {
            let rewrite = checked(with_object_streams(
                &objects,
                &[(n, faulty, &[(3, page), other])],
            ));
            assert_eq!(typed(&rewrite), [(Some(n), format!("{n} 0 R"))]);
            assert_eq!(rewrite.by_path(&baseline), Vec::<&Finding>::new(), "{n}");
        }
        assert!(from_number("12 0 R") && from_number("12 0 R/DecodeParms"));
        for path in [
            "trailer",
            "trailer 1/ID",
            "Root/Pages",
            "-",
            "…Kids[0]",
            "1 0 Rx",
        ] {
            assert!(!from_number(path), "{path}");
        }
    }

    #[test]
    fn paths_are_recorded_when_asked() {
        let bytes = written("1.7", &clean(), Xref::Table);
        let doc = bytes::document(&bytes, &bytes::Options::DEFAULT);
        let hold = Hold::All(Made::Merged);
        assert!(check(&doc, &hold, &Options::default()).paths.is_empty());
        let options = Options {
            paths: true,
            ..Options::default()
        };
        let paths = check(&doc, &hold, &options).paths;
        for path in [
            "trailer",
            "Root",
            "Root/Pages",
            "Root/Pages/Kids[0]",
            "Root/Pages/Kids[0]/Annots[0]",
            "Root/Pages/Kids[0]/Annots[0]/AP/N",
        ] {
            assert!(paths.contains(path), "{path}: {paths:?}");
        }
    }

    /// Two findings whose values differ only in which character a lower
    /// crate's quote escapes aren't alike, a reader's or content's, and a
    /// font's: the escape's digits say which, where an offset's say
    /// nothing. A `\` the file holds is quoted `\\`, and digits after it
    /// are the file's text, set aside as any other.
    #[test]
    fn a_quoted_characters_digits_tell_findings_apart() {
        let finding = |rule: Rule, value: &str| Finding {
            object: Some(ObjectRef::new(4, 0)),
            made: Made::Merged,
            path: "-".to_string(),
            table: "-".to_string(),
            key: "-".to_string(),
            rule,
            code: Code::of(rule),
            value: value.to_string(),
            at: None,
            revision: None,
        };
        for rule in [Rule::Reader, Rule::Content, Rule::Operator, Rule::Font] {
            let alike = |a: &str, b: &str| like(&finding(rule, a)) == like(&finding(rule, b));
            for (a, b) in [
                ("/a#z\\u{1} at byte 30", "/a#z\\u{2} at byte 30"),
                ("<61\\u{1b}62> at 3", "<61\\u{b}62> at 3"),
                ("(\\u{7f})", "(\\u{f})"),
                ("(\\u{2028})", "(\\u{2029})"),
            ] {
                assert!(!alike(a, b), "{rule:?}: {a} and {b}");
            }
            assert!(
                alike("/a#z\\u{1} at byte 30", "/a#z\\u{1} at byte 4"),
                "{rule:?}"
            );
            assert!(alike("(a\\\\u{1})", "(a\\\\u{2})"), "{rule:?}");
        }
    }

    /// An update's findings are carried from the object of the same number
    /// before it, or the trailer from the trailer, and from nowhere else.
    #[test]
    fn since_carries_a_finding_from_the_same_object_only() {
        let missing = |n: Option<u32>, made: Made| Finding {
            object: n.map(|n| ObjectRef::new(n, 0)),
            made,
            path: "Root/Pages/Kids[0]".to_string(),
            table: "PageObject".to_string(),
            key: "MediaBox".to_string(),
            rule: Rule::Missing,
            code: Code::of(Rule::Missing),
            value: "absent".to_string(),
            at: None,
            revision: None,
        };
        let page = missing(Some(4), Made::Merged);
        let built = missing(Some(5), Made::Built);
        let other = missing(Some(6), Made::Merged);
        let in_stream = Finding {
            table: "XRefStream".to_string(),
            key: "Info".to_string(),
            ..missing(Some(20), Made::Merged)
        };
        let updated = Report {
            findings: vec![
                page.clone(),
                built.clone(),
                other.clone(),
                in_stream.clone(),
            ],
            trailer: Some(ObjectRef::new(20, 0)),
            ..Report::default()
        };
        let before = Report {
            findings: vec![
                missing(Some(4), Made::Merged),
                missing(Some(5), Made::Merged),
                // The trailer before, a table's.
                Finding {
                    table: "XRefStream".to_string(),
                    key: "Info".to_string(),
                    ..missing(None, Made::Merged)
                },
            ],
            ..Report::default()
        };
        assert_eq!(
            updated.since(&before),
            [&built, &other],
            "4's is carried, and the trailer's; a built object's never; 6 had none"
        );
        assert_eq!(
            updated.since(&Report::default()),
            updated.findings.iter().collect::<Vec<_>>()
        );

        // An object nothing reaches is alike whichever reference to it is
        // named.
        let unreached = |key: &str| Finding {
            path: "-".to_string(),
            table: "-".to_string(),
            key: key.to_string(),
            rule: Rule::Unreached,
            code: Code::of(Rule::Unreached),
            value: "<< /Type /Encoding >>".to_string(),
            ..missing(Some(7), Made::Merged)
        };
        let updated = Report {
            findings: vec![unreached("Encoding")],
            ..Report::default()
        };
        let before = Report {
            findings: vec![unreached("PDFDocEncoding")],
            ..Report::default()
        };
        assert_eq!(updated.since(&before), Vec::<&Finding>::new());
    }

    /// The carried rule matches a merged object's finding against every
    /// object of the sources, not the one it was emitted over: a page
    /// written without its `/MediaBox` is carried when any page of a source
    /// lacks one.
    #[test]
    fn a_merged_objects_finding_is_carried_from_any_object_of_a_source() {
        let missing = |n: u32, made: Made| Finding {
            object: Some(ObjectRef::new(n, 0)),
            made,
            path: format!("Root/Pages/Kids[{n}]"),
            table: "PageObject".to_string(),
            key: "MediaBox".to_string(),
            rule: Rule::Missing,
            code: Code::of(Rule::Missing),
            value: "absent".to_string(),
            at: None,
            revision: None,
        };
        let written = Report {
            findings: vec![missing(3, Made::Merged), missing(4, Made::Built)],
            ..Report::default()
        };
        let another_page = Report {
            findings: vec![missing(9, Made::Merged)],
            ..Report::default()
        };
        assert_eq!(written.beyond(&[&another_page]), [&missing(4, Made::Built)]);
    }

    #[test]
    fn a_source_carries_a_key_too_new_whatever_its_value_and_a_trailers_form() {
        let at =
            |object: Option<u32>, made: Made, (table, key): (&str, &str), value: &str| Finding {
                object: object.map(|n| ObjectRef::new(n, 0)),
                made,
                path: "-".to_string(),
                table: table.to_string(),
                key: key.to_string(),
                rule: Rule::TooNew,
                code: Code::of(Rule::TooNew),
                value: value.to_string(),
                at: None,
                revision: None,
            };
        let info = at(
            Some(3),
            Made::Merged,
            ("PageObject", "PieceInfo"),
            "<< … 9 >>",
        );
        let built = at(
            Some(8),
            Made::Built,
            ("PageObject", "PieceInfo"),
            "<< … 9 >>",
        );
        let size = at(
            Some(20),
            Made::Merged,
            ("XRefStream", "Size"),
            "21 (since 1.5)",
        );
        let index = at(
            Some(20),
            Made::Merged,
            ("ArrayOfXRefIndexIntegers", "2"),
            "7",
        );
        let written = Report {
            findings: vec![info.clone(), built.clone(), size.clone(), index.clone()],
            trailer: Some(ObjectRef::new(20, 0)),
            ..Report::default()
        };
        let page = at(
            Some(3),
            Made::Merged,
            ("PageObject", "PieceInfo"),
            "<< … 4 >>",
        );
        let pages = Report {
            findings: vec![
                page.clone(),
                at(Some(3), Made::Merged, ("XRefStream", "W"), ""),
            ],
            trailer: Some(ObjectRef::new(12, 0)),
            ..Report::default()
        };
        assert_eq!(
            written.beyond(&[&pages]),
            [&built, &size, &index],
            "a page's key, whatever its value; and not the trailer's, from no trailer"
        );
        let stream = Report {
            findings: vec![page, at(Some(12), Made::Merged, ("XRefStream", "W"), "")],
            trailer: Some(ObjectRef::new(12, 0)),
            ..Report::default()
        };
        assert_eq!(
            written.beyond(&[&stream]),
            [&built],
            "the trailer's form, which the source's trailer is too"
        );
        let table = Report {
            findings: vec![at(None, Made::Merged, ("FileTrailer", "XRefStm"), "9")],
            ..Report::default()
        };
        assert_eq!(written.beyond(&[&table]), [&info, &built]);
    }

    /// The file's version is its catalog's `/Version` where that's later
    /// than its header's, the catalog and the `/Version` each read through
    /// a chain of references, as many as [`HOPS`]; one past them is no
    /// version.
    #[test]
    fn a_catalogs_version_is_read_through_its_chain_of_references() {
        let most = u32::try_from(HOPS).unwrap();
        let version = |n: u32| {
            // The /Version through a chain of `n` references, objects 20
            // on, the last of them the name.
            let mut objects = changed(clean(), 1, |catalog| catalog.set("Version", r(20)));
            for k in 0..n - 1 {
                objects.push((20 + k, r(21 + k).into()));
            }
            objects.push((19 + n, Object::name("2.0").into()));
            let bytes = written("1.4", &objects, Xref::Table);
            file_version_of(&bytes::document(&bytes, &bytes::Options::DEFAULT))
        };
        assert_eq!(version(1), Version::new(2, 0));
        assert_eq!(version(most), Version::new(2, 0));
        assert_eq!(version(most + 1), Version::new(1, 4));
        // The catalog through a chain: the trailer's /Root to 40, to 1.
        let mut objects = changed(clean(), 1, |c| c.set("Version", Object::name("2.0")));
        objects.push((40, r(1).into()));
        let mut trailer = Dict::new();
        trailer.set("Root", r(40));
        let bytes = fixture::file("1.4", &objects, trailer, Xref::Table);
        let doc = bytes::document(&bytes, &bytes::Options::DEFAULT);
        assert_eq!(file_version_of(&doc), Version::new(2, 0));
    }

    #[test]
    fn a_file_is_checked_at_the_version_asked() {
        // Before 1.3 a page's /PieceInfo is too new; from 1.3 it asks for
        // the page's /LastModified too.
        let piece = changed(clean(), 3, |page| {
            page.set("PieceInfo", dict! { "Mine" => dict! {} })
        });
        let doc = bytes::document(
            &written("1.2", &piece, Xref::Table),
            &bytes::Options::DEFAULT,
        );
        assert_eq!(file_version_of(&doc), Version::new(1, 2));
        let hold = Hold::All(Made::Built);
        let as_written = check(&doc, &hold, &Options::default());
        let options = Options {
            version: Some(own::Version::new(1, 4)),
            ..Options::default()
        };
        let at_1_4 = check(&doc, &hold, &options);
        let page = |report: &Report| {
            (report.findings.iter())
                .filter(|f| f.table == "PageObject")
                .map(|f| (f.key.clone(), f.rule))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            page(&as_written),
            [
                ("PieceInfo".to_string(), Rule::TooNew),
                ("PieceInfo".to_string(), Rule::Special)
            ],
            "{as_written}"
        );
        assert_eq!(
            page(&at_1_4),
            [
                ("PieceInfo".to_string(), Rule::Special),
                ("LastModified".to_string(), Rule::Missing)
            ],
            "{at_1_4}"
        );
    }

    /// Every PDF under `PDF_LINT_CORPUS` read, opened when it's encrypted
    /// by the empty password, and checked, every object held as merged: no panic, and
    /// every finding's place inside its file or its decoded data.
    #[test]
    #[ignore = "needs PDF_LINT_CORPUS, a folder of PDF files"]
    fn a_corpus_checks() {
        use std::path::PathBuf;
        use std::time::Instant;

        let dir = std::env::var_os("PDF_LINT_CORPUS").expect("PDF_LINT_CORPUS names a folder");
        let mut folders = vec![PathBuf::from(dir)];
        let mut files = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                {
                    files.push(path);
                }
            }
        }
        files.sort();
        let (mut objects, mut keys, mut placed, mut unplaced) = (0, 0, 0, 0);
        let mut rules: BTreeMap<Rule, usize> = BTreeMap::new();
        let mut unchecked = 0;
        let start = Instant::now();
        for path in &files {
            let data = std::fs::read(path).unwrap();
            let doc = std::panic::catch_unwind(|| bytes::document(&data, &bytes::Options::DEFAULT))
                .unwrap_or_else(|_| panic!("{} panicked reading", path.display()));
            let report = std::panic::catch_unwind(|| {
                check(&doc, &Hold::All(Made::Merged), &Options::default())
            })
            .unwrap_or_else(|_| panic!("{} panicked checking", path.display()));
            objects += report.objects();
            keys += report.keys;
            unchecked += report.unchecked.values().sum::<usize>();
            for f in &report.findings {
                *rules.entry(f.rule).or_default() += 1;
                match f.at {
                    Some(at) => {
                        let within = match at.stream() {
                            None => data.len(),
                            Some(stream) => doc.held(stream.id()).expect("held").len(),
                        };
                        let inside = at.start() <= at.end() && at.end() <= within;
                        assert!(inside, "{}: {f}", path.display());
                        placed += 1;
                    }
                    None => unplaced += 1,
                }
            }
        }
        println!(
            "{} files in {:.1} s: {objects} objects checked, {keys} keys, {unchecked} checks not made",
            files.len(),
            start.elapsed().as_secs_f64()
        );
        println!("findings: {placed} with their bytes, {unplaced} without");
        for (rule, n) in rules {
            println!("  {rule}: {n}");
        }
    }

    #[test]
    fn a_hold_file_names_objects_and_how_each_was_made() {
        let hold = Hold::parse("# held\n4 0 merged\n\n5 0 built\n").unwrap();
        let expected = BTreeMap::from([
            (ObjectRef::new(4, 0), Made::Merged),
            (ObjectRef::new(5, 0), Made::Built),
        ]);
        assert_eq!(hold, Hold::Only(expected));
        for (text, why) in [
            ("4 0", "line 1: not a number"),
            ("4 x built", "line 1: \"x\" isn't a generation"),
            ("4 0 made", "line 1: \"made\" isn't built or merged"),
            ("4 0 built\n4 0 merged", "line 2: 4 0 is held a second time"),
        ] {
            let e = Hold::parse(text).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{text:?}: {e:#}");
        }
    }

    #[test]
    fn an_exempt_file_names_keys_and_the_beginnings_of_keys() {
        let exempt = Exempt::parse("# mine\n/WriterAnnot\n\n  /Writer*  \n/A#20B\n/Star#2A\n");
        let key = |name: &[u8], prefix| Exempt {
            name: name.to_vec(),
            prefix,
        };
        assert_eq!(
            exempt.unwrap(),
            [
                key(b"WriterAnnot", false),
                key(b"Writer", true),
                key(b"A B", false),
                key(b"Star*", false),
            ]
        );
        for (text, why) in [
            ("WriterAnnot", "line 1: \"WriterAnnot\" isn't a name"),
            ("/Writer Annot", "line 1: \"/Writer Annot\" isn't a name"),
            ("*", "line 1: \"*\" isn't a name"),
            ("/", "line 1: an empty name"),
            ("/*", "line 1: an empty name"),
            ("/A#G1", "line 1: \"/A#G1\" has a # without two hex digits"),
            ("/A#00", "line 1: \"/A#00\" has #00"),
            ("/A\n/A#41*\n/A", "line 3: \"/A\" is exempt a second time"),
        ] {
            let e = Exempt::parse(text).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{text:?}: {e:#}");
        }
    }

    /// A hold file's line that doesn't read is said word for word: its
    /// number and why, a number's or a generation's after what std said
    /// parsing it, which is its source, written after it by the chain
    /// (`pdf_objects::chain`, as anyhow's `{:#}` writes it).
    #[test]
    fn a_hold_files_line_that_doesnt_read_says_why() {
        let number = |text: &str| text.parse::<u32>().unwrap_err();
        let generation = |text: &str| text.parse::<u16>().unwrap_err();
        let cases = [
            (
                "# held\n\n4 0",
                "line 3: not a number, a generation and built or merged".to_string(),
            ),
            (
                "x 0 built",
                format!("line 1: \"x\" isn't an object number: {}", number("x")),
            ),
            (
                "99999999999 0 built",
                format!(
                    "line 1: \"99999999999\" isn't an object number: {}",
                    number("99999999999")
                ),
            ),
            (
                "4 y built",
                format!("line 1: \"y\" isn't a generation: {}", generation("y")),
            ),
            (
                "4 70000 built",
                format!(
                    "line 1: \"70000\" isn't a generation: {}",
                    generation("70000")
                ),
            ),
            (
                "4 0 made",
                "line 1: \"made\" isn't built or merged".to_string(),
            ),
            (
                "4 0 built\n4 0 merged",
                "line 2: 4 0 is held a second time".to_string(),
            ),
        ];
        for (text, said) in cases {
            let e = Hold::parse(text).unwrap_err();
            assert_eq!(pdf_objects::chain(&e).to_string(), said, "{text:?}");
            let source = std::error::Error::source(&e).map(ToString::to_string);
            match &e {
                HoldError::Number { error, .. } | HoldError::Generation { error, .. } => {
                    assert_eq!(source, Some(error.to_string()), "{text:?}");
                    assert_eq!(format!("{e}: {error}"), said, "{text:?}");
                }
                _ => assert_eq!((source, e.to_string()), (None, said), "{text:?}"),
            }
        }
    }

    /// An exempt file's line that doesn't read is said word for word: its
    /// number, the line as written, and why.
    #[test]
    fn an_exempt_files_line_that_doesnt_read_says_why() {
        let cases = [
            (
                "# mine\n\nWriterAnnot",
                "line 3: \"WriterAnnot\" isn't a name, as /MyKey, or /My*",
            ),
            (
                "/A#G1",
                "line 1: \"/A#G1\" has a # without two hex digits after it",
            ),
            (
                "/A#00",
                "line 1: \"/A#00\" has #00, which a name may not hold",
            ),
            ("/", "line 1: an empty name"),
            ("/A\n/A", "line 2: \"/A\" is exempt a second time"),
        ];
        for (text, said) in cases {
            let e = Exempt::parse(text).unwrap_err();
            assert_eq!(format!("{e:#}"), said, "{text:?}");
        }
    }

    /// The bytes each finding says it's at, as text.
    fn bytes_at<'a>(bytes: &'a [u8], finding: &Finding) -> &'a str {
        let at = finding
            .at
            .unwrap_or_else(|| panic!("{finding} says nowhere"));
        std::str::from_utf8(&bytes[at.start()..at.end()]).unwrap()
    }

    /// Each finding says where in the file its bytes are: a key and its
    /// value, an array's element, the dictionary that lacks a key, the
    /// object nothing reaches.
    #[test]
    fn every_finding_says_where_its_bytes_were_written() {
        let faults = changed(clean(), 4, |annot| {
            annot.set("Rect", numbers(&[1, 2, 3]));
            annot.set("Contnets", text("A note"));
        });
        let faults = changed(faults, 3, |page| {
            page.remove(b"MediaBox");
            page.set("Annots", vec![r(4), r(9)]);
        });
        let mut faults = faults;
        faults.push((6, dict! { "Mine" => 1 }.into()));
        let bytes = written("1.7", &faults, Xref::Table);
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let at: Vec<(Rule, &str, &str)> = (report.findings.iter())
            .map(|f| (f.rule, f.key.as_str(), bytes_at(&bytes, f)))
            .collect();
        assert_eq!(
            at,
            [
                (
                    Rule::Missing,
                    "MediaBox",
                    "<< /Type /Page /Parent 2 0 R /Resources << >> /Annots [4 0 R 9 0 R] >>"
                ),
                (Rule::Unresolved, "1", "9 0 R"),
                (Rule::Type, "Rect", "/Rect [1 2 3]"),
                (Rule::Unlisted, "Contnets", "/Contnets (A note)"),
                (Rule::Unreached, "-", "<< /Mine 1 >>"),
            ],
            "{report}"
        );
        assert!(report.to_string().contains("[bytes "), "{report}");
    }

    #[test]
    fn a_key_written_twice_is_found_where_it_was_first_written() {
        let bytes = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R /Type /Catalog >>"),
                (2, b"<< /Type /Pages /Kids [] /Count 0 >>"),
            ],
            "<< /Size 3 /Root 1 0 R >>",
        );
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let duplicates: Vec<_> = (report.findings.iter())
            .filter(|f| f.rule == Rule::Duplicate)
            .map(|f| {
                (
                    f.table.as_str(),
                    f.key.as_str(),
                    f.value.as_str(),
                    bytes_at(&bytes, f),
                )
            })
            .collect();
        assert_eq!(
            duplicates,
            [(
                "Catalog",
                "Type",
                "/Catalog (its key written again later)",
                "/Type /Catalog"
            )],
            "{report}"
        );
        let at = report.findings[0].at.unwrap();
        assert_eq!(
            at.start(),
            find(&bytes, b"/Type"),
            "the first, not the second"
        );
    }

    #[test]
    fn what_the_reader_had_to_choose_is_found_in_held_objects_only() {
        let bytes = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> \
                      /Contents [4 0 R 5 0 R] >>",
                ),
                (4, b"<< /Length 3 >>stream\rq Q\nendstream"),
                (5, b"<< /Length 3 >>stream q Q\nendstream"),
            ],
            "<< /Size 6 /Root 1 0 R >>",
        );
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let read: Vec<_> = (report.findings.iter())
            .filter(|f| f.rule == Rule::Reader)
            .map(|f| (f.object, f.value.as_str(), bytes_at(&bytes, f)))
            .collect();
        assert_eq!(
            read,
            [
                (
                    Some(ObjectRef::new(4, 0)),
                    "a lone CR after `stream`, where ISO 32000-2 wants CR LF or LF",
                    "\r"
                ),
                (
                    Some(ObjectRef::new(5, 0)),
                    "no end of line after `stream`",
                    "stream"
                ),
                (
                    Some(ObjectRef::new(5, 0)),
                    "its /Length, 3, doesn't end at endstream",
                    "3"
                ),
            ],
            "{report}"
        );
        let other = Hold::Only(BTreeMap::from([(ObjectRef::new(3, 0), Made::Built)]));
        let report = checked_as(&bytes, &other);
        assert!(
            report.findings.iter().all(|f| f.rule != Rule::Reader),
            "{report}"
        );
    }

    /// Bytes before `%PDF-`, which ISO 32000-2 allows (7.5.2), are no
    /// finding, though the reader tells where the header is: it counts the
    /// file's offsets from there, so nothing is chosen. What it had to
    /// choose beside them, a lone CR after `stream`, is found as without
    /// them, its bytes past them.
    #[test]
    fn bytes_before_the_header_are_no_finding() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Resources << >> \
                      /Contents 4 0 R >>",
                ),
                (4, b"<< /Length 3 >>stream\rq Q\nendstream"),
            ],
            "<< /Size 5 /Root 1 0 R >>",
        );
        let junk = b"junk the header is past\n";
        let after = [&junk[..], &file].concat();
        let doc = bytes::document(&after, &bytes::Options::DEFAULT);
        let told = (doc.faults().iter()).any(|(_, f)| *f == Fault::HeaderAt { at: junk.len() });
        assert!(told, "{:?}", doc.faults());
        let read = |bytes: &[u8]| -> Vec<(Option<ObjectRef>, String, String)> {
            let report = checked_as(bytes, &Hold::All(Made::Built));
            (report.findings.iter())
                .filter(|f| f.rule == Rule::Reader)
                .map(|f| (f.object, f.value.clone(), bytes_at(bytes, f).to_string()))
                .collect()
        };
        let lone = "a lone CR after `stream`, where ISO 32000-2 wants CR LF or LF";
        let found = [(
            Some(ObjectRef::new(4, 0)),
            lone.to_string(),
            "\r".to_string(),
        )];
        assert_eq!(read(&file), found);
        assert_eq!(read(&after), found);
        let report = checked_as(&after, &Hold::All(Made::Built));
        let at = (report.findings.iter()).find_map(|f| f.at).unwrap();
        assert_eq!(at.start(), junk.len() + find(&file, b"stream\r") + 6);
    }

    /// A real too small for 64 bits, its digits not all zero, which the
    /// parser reads as 0, is a `reader` finding at its bytes, in the
    /// parser's words.
    #[test]
    fn a_real_too_small_for_64_bits_is_a_reader_finding() {
        let tiny = format!("0.{}1", "0".repeat(400));
        let page =
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [{tiny} 0 1 1] /Resources << >> >>");
        let bytes = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>"),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
                (3, page.as_bytes()),
            ],
            "<< /Size 4 /Root 1 0 R >>",
        );
        let report = checked_as(&bytes, &Hold::All(Made::Built));
        let read: Vec<_> = (report.findings.iter())
            .filter(|f| f.rule == Rule::Reader)
            .map(|f| (f.object, f.value.as_str(), bytes_at(&bytes, f)))
            .collect();
        assert_eq!(
            read,
            [(
                Some(ObjectRef::new(3, 0)),
                "a real too small for 64 bits, read as 0",
                tiny.as_str()
            )],
            "{report}"
        );
    }

    /// What depends on a string's bytes, when the reader gave ciphertext
    /// instead, is counted as a check not made.
    #[test]
    fn a_strings_bytes_unknown_are_checked_where_they_can_be() {
        let link = |uri: Str, date: Str| {
            let trailer = dict! { "Size" => 5, "Root" => r(1) };
            let mut doc = Document::new(Version::new(1, 7), trailer);
            doc.insert(
                1,
                dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) },
            );
            doc.insert(
                2,
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            );
            doc.insert(
                3,
                dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => r(2),
                    "MediaBox" => numbers(&[0, 0, 1, 1]),
                    "Resources" => dict! {},
                    "LastModified" => Object::new(Value::String(date, None)),
                    "Annots" => vec![r(4)],
                },
            );
            doc.insert(
                4,
                dict! {
                    "Type" => Object::name("Annot"),
                    "Subtype" => Object::name("Link"),
                    "Rect" => numbers(&[0, 0, 1, 1]),
                    "A" => dict! {
                        "S" => Object::name("URI"),
                        "URI" => Object::new(Value::String(uri, None)),
                    },
                },
            );
            check(&doc, &Hold::All(Made::Built), &Options::default())
        };
        let bytes = |b: &str| Str::bytes(b.as_bytes());
        let report = link(bytes("https://x"), bytes("D:20261024"));
        assert_eq!(report.findings, [], "{report}");
        let report = link(Str::bytes(b"https://\xE9"), bytes("D:20261324"));
        let types: Vec<_> = (found(&report).into_iter()).map(|f| (f.2, f.3)).collect();
        assert_eq!(
            types,
            [("LastModified", Rule::Type), ("URI", Rule::Type)],
            "{report}"
        );

        let report = link(Str::encrypted(b"\x01"), Str::encrypted(b"\x01"));
        assert_eq!(report.findings, [], "{report}");
        let not_made = |table: &str, key: &str| Unchecked {
            column: "Type",
            why: "the string's bytes".to_string(),
            table: table.to_string(),
            key: key.to_string(),
        };
        assert_eq!(
            report.unchecked.get(&not_made("ActionURI", "URI")),
            Some(&1),
            "{report}"
        );
        assert_eq!(
            report
                .unchecked
                .get(&not_made("PageObject", "LastModified")),
            Some(&1),
            "{report}"
        );
    }

    /// Whether the catalog's page tree has kids, as `file` resolves them.
    fn has_kids<'a, R: Resolve<'a>>(file: &FileCx<'a, R>) -> Truth {
        let kids = "fn:IsPresent(trailer::Catalog::Pages::Kids)";
        predicate::holds(kids, &file.at(&Object::null(), At::Key(b"X")))
    }

    /// One `FileCx` of a file goes across threads over its document or its
    /// reading, each a `Sync` resolver, and resolves there as on one.
    #[test]
    fn a_file_over_a_document_or_a_reading_is_send_and_sync() {
        fn shared<T: Send + Sync>(_: &T) {}
        let file = written("1.7", &clean(), Xref::Table);
        let doc = bytes::document(&file, &bytes::Options::DEFAULT);
        let reading = bytes::Reading::open(&file[..], &bytes::Options::DEFAULT).unwrap();
        let trailer = doc.trailer().dict();
        let over_doc = FileCx::new(trailer, Version::new(1, 7), &doc);
        let over_reading = FileCx::new(trailer, Version::new(1, 7), &reading);
        shared(&over_doc);
        shared(&over_reading);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| assert_eq!(has_kids(&over_doc), Truth::True));
                scope.spawn(|| assert_eq!(has_kids(&over_reading), Truth::True));
            }
        });
    }

    /// Whether `key`, a row of a container of its own, is in the name tree
    /// `root` as `file`'s `fn:InNameTree` reads it.
    fn in_name_tree<'a, R: Resolve<'a>>(file: &FileCx<'a, R>, root: &Object, key: &[u8]) -> Truth {
        let container = Object::from(dict! { "T" => root.clone(), "X" => Object::bytes(key) });
        predicate::holds("fn:InNameTree(T)", &file.at(&container, At::Key(b"X")))
    }

    /// The keys of the name tree `root` as pdf-semantics walks it, and whether
    /// it read all of it; what failed the walk is what's left unread.
    fn name_tree_keys<'a, R: Resolve<'a>>(objects: R, root: &'a Object) -> (Vec<&'a [u8]>, bool) {
        let mut walk =
            pdf_semantics::tree::names(objects, root, pdf_objects::limits::Budget::default(), ());
        let keys = walk
            .by_ref()
            .filter_map(Result::ok)
            .map(|(key, _)| key)
            .collect();
        (keys, walk.whole())
    }

    /// `fn:InNameTree` holds to what the walk says of the tree `root`: every
    /// key it gives is in the tree; a key it doesn't give isn't, when it read
    /// the whole tree, and can't be said not to be when it didn't.
    fn held_to_the_walk<'a, R: Resolve<'a> + Copy>(
        trailer: &'a Dict,
        objects: R,
        root: &'a Object,
        what: &str,
    ) {
        let (keys, whole) = name_tree_keys(objects, root);
        let file = FileCx::new(trailer, Version::new(1, 7), objects);
        for key in &keys {
            assert_eq!(
                in_name_tree(&file, root, key),
                Truth::True,
                "{what}: {key:?}"
            );
        }
        let absent = in_name_tree(&file, root, b"\xFFnot among them");
        if whole {
            assert_eq!(absent, Truth::False, "{what}");
        } else {
            assert_ne!(absent, Truth::False, "{what}");
        }
    }

    fn parsed_objects(objects: &[&str]) -> BTreeMap<ObjectId, Object> {
        let parsed = |text: &&str| {
            pdf_objects::parse::Parser::at(text.as_bytes(), 0)
                .value(&mut ())
                .unwrap()
        };
        (1..)
            .zip(objects)
            .map(|(n, text)| (ObjectId::new(n, 0), parsed(text)))
            .collect()
    }

    /// The tree each shape reads as, its root object 1: `fn:InNameTree`, which
    /// pdf-arlington reads for itself, against pdf-semantics' walk.
    #[test]
    fn in_name_tree_holds_to_the_walk_of_every_shape() {
        let leaf = "<< /Limits [(k) (k)] /Names [(k) 0] >>";
        let shapes: &[(&str, &[&str])] = &[
            ("flat", &["<< /Names [(a) 0 (b) 1] >>"]),
            ("empty", &["<< /Names [] >>"]),
            (
                "kids",
                &[
                    "<< /Kids [2 0 R 3 0 R] >>",
                    leaf,
                    "<< /Limits [(m) (m)] /Names [(m) 0] >>",
                ],
            ),
            ("both", &["<< /Names [(a) 0] /Kids [2 0 R] >>", leaf]),
            ("neither", &["<< >>"]),
            (
                "a node without /Limits",
                &["<< /Kids [2 0 R] >>", "<< /Names [(a) 0] >>"],
            ),
            (
                "a root with /Limits",
                &["<< /Limits [(a) (a)] /Names [(a) 0] >>"],
            ),
            ("out of order", &["<< /Names [(b) 0 (a) 0 (a) 1] >>"]),
            (
                "outside /Limits",
                &[
                    "<< /Kids [2 0 R] >>",
                    "<< /Limits [(x) (y)] /Names [(a) 0] >>",
                ],
            ),
            (
                "a loop",
                &[
                    "<< /Names [(a) 0] /Kids [1 0 R 2 0 R] >>",
                    "<< /Limits [(k) (k)] /Names [(k) 0] /Kids [1 0 R] >>",
                ],
            ),
            ("listed twice", &["<< /Kids [2 0 R 2 0 R] >>", leaf]),
            (
                "a kid written in place",
                &[
                    "<< /Kids [<< /Limits [(a) (a)] /Names [(a) 0] >> 2 0 R] >>",
                    leaf,
                ],
            ),
            (
                "by reference",
                &[
                    "<< /Kids 2 0 R >>",
                    "[3 0 R]",
                    "4 0 R",
                    "<< /Limits [(k) (k)] /Names 5 0 R >>",
                    "[6 0 R 0]",
                    "(k)",
                ],
            ),
            (
                "/Names shared",
                &[
                    "<< /Kids [2 0 R 3 0 R] >>",
                    "<< /Limits [(k) (k)] /Names 4 0 R >>",
                    "<< /Limits [(k) (k)] /Names 4 0 R >>",
                    "[(k) 0]",
                ],
            ),
            ("a key of another type", &["<< /Names [1 0 (a) 0] >>"]),
            ("a null key", &["<< /Names [null 0 (a) 0] >>"]),
            (
                "a key that's a reference to nothing",
                &["<< /Names [9 0 R 0 (a) 0] >>"],
            ),
            (
                "/Names not an array",
                &["<< /Names (a) /Kids [2 0 R] >>", leaf],
            ),
            ("/Kids not an array", &["<< /Names [(a) 0] /Kids 5 >>"]),
            (
                "a kid not a dictionary",
                &["<< /Kids [2 0 R 3 0 R] >>", "5", leaf],
            ),
            ("a null kid", &["<< /Kids [null 2 0 R] >>", leaf]),
            (
                "a kid that's a reference to nothing",
                &["<< /Kids [9 0 R 2 0 R] >>", leaf],
            ),
            ("a root not a dictionary", &["5"]),
            ("a null root", &["null"]),
        ];
        let trailer = Dict::new();
        for (what, objects) in shapes {
            let objects = parsed_objects(objects);
            let root = r(1);
            held_to_the_walk(&trailer, &objects, &root, what);
        }

        // A reference to nothing at the root, and a string whose bytes the
        // reader didn't give.
        let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
        let root = r(1);
        held_to_the_walk(&trailer, &objects, &root, "no root");
        let unread = Object::from(dict! {
            "Names" => vec![
                Object::new(Value::String(Str::encrypted(b"a"), None)),
                Object::from(0),
                Object::bytes("b"),
                Object::from(1),
            ],
        });
        held_to_the_walk(&trailer, &objects, &unread, "a key unread");
    }

    /// An odd last key, the one place the two part on what's in a tree:
    /// `fn:InNameTree` reads it as a key with no value, and the walk, with no
    /// value to give, says it and isn't whole.
    #[test]
    fn in_name_tree_reads_an_odd_last_key_where_the_walk_doesn_t() {
        let objects = parsed_objects(&["<< /Names [(a) 0 (b)] >>"]);
        let root = r(1);
        let (keys, whole) = name_tree_keys(&objects, &root);
        assert_eq!(keys, [b"a"]);
        assert!(!whole);
        let trailer = Dict::new();
        let file = FileCx::new(&trailer, Version::new(1, 7), &objects);
        assert_eq!(in_name_tree(&file, &root, b"a"), Truth::True);
        assert_eq!(in_name_tree(&file, &root, b"b"), Truth::True);
        assert_eq!(in_name_tree(&file, &root, b"c"), Truth::False);
    }

    /// A resolver over `objects` that fails each object `fails` names for
    /// its `Why`, as a reader fails one it can't read.
    #[derive(Clone, Copy)]
    struct Failing<'a> {
        objects: &'a BTreeMap<ObjectId, Object>,
        fails: &'a [(u32, pdf_objects::Why)],
    }

    impl<'a> Resolve<'a> for Failing<'a> {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'a Object>, Unreadable> {
            match self.fails.iter().find(|(n, _)| *n == id.number) {
                Some(&(_, why)) => Err(Unreadable::new(id, why, "made to fail")),
                None => Ok(self.objects.get(&id)),
            }
        }
    }

    /// A tree each part of which is a reference, its root object 1, read over
    /// a resolver that fails one of them, by damage and for a password:
    /// `fn:InNameTree` holds to pdf-semantics' walk, which knows why one
    /// doesn't read, as it does where each reads.
    #[test]
    fn in_name_tree_holds_to_the_walk_where_a_part_doesn_t_read() {
        let objects = parsed_objects(&[
            "<< /Kids [2 0 R 3 0 R] >>",
            "<< /Limits [(a) (b)] /Names 4 0 R >>",
            "<< /Kids 5 0 R >>",
            "[(a) 0 6 0 R 0]",
            "[7 0 R]",
            "(b)",
            "<< /Limits [(k) (k)] /Names [(k) 0] >>",
        ]);
        let trailer = Dict::new();
        let root = r(1);
        let parts = [
            (None, "nothing"),
            (Some(1), "the root"),
            (Some(4), "a /Names"),
            (Some(5), "a /Kids"),
            (Some(7), "a kid"),
            (Some(6), "a key"),
        ];
        for why in [pdf_objects::Why::Damaged, pdf_objects::Why::Locked] {
            for (part, what) in parts {
                let fails: Vec<_> = part.map(|n| (n, why)).into_iter().collect();
                let resolve = Failing {
                    objects: &objects,
                    fails: &fails,
                };
                held_to_the_walk(&trailer, resolve, &root, &format!("{what}, {why:?}"));
                let (keys, whole) = name_tree_keys(resolve, &root);
                assert_eq!(whole, part.is_none(), "{what}, {why:?}: {keys:?}");
            }
        }
    }

    /// `fn:InNameTree` of the tree the trailer names, over a reading whose
    /// catalog, and then whose catalog's `/Names`, doesn't read: no tree is
    /// read, and a key isn't said to be missing from it.
    #[test]
    fn in_name_tree_can_t_say_a_key_is_missing_where_the_way_to_the_tree_doesn_t_read() {
        let (catalog, names): (&[u8], &[u8]) = (b"<< /Names 2 0 R >>", b"<< /Dests 3 0 R >>");
        let tree: &[u8] = b"<< /Names [(a) 0] >>";
        let unknown = Truth::Unknown("fn:InNameTree".to_string());
        // Each read, then the catalog unterminated, then its /Names.
        let cases = [
            ("each read", catalog, names, "TF"),
            ("the catalog", b"<< /Names 2 0 R".as_slice(), names, "UU"),
            ("its /Names", catalog, b"<< /Dests 3 0 R".as_slice(), "UU"),
        ];
        let text = "fn:InNameTree(trailer::Catalog::Names::Dests)";
        for (what, catalog, names, said) in cases {
            let objects = [(1, catalog), (2, names), (3, tree)];
            let file = fixture::assembled("1.7", &objects, "<< /Root 1 0 R >>");
            let reading = bytes::Reading::open(&file[..], &bytes::Options::DEFAULT).unwrap();
            let file = FileCx::new(reading.trailer().dict(), Version::new(1, 7), &reading);
            for (key, said) in [b"a", b"z"].into_iter().zip(said.chars()) {
                let row = Object::from(dict! { "X" => Object::bytes(key) });
                let asked = predicate::holds(text, &file.at(&row, At::Key(b"X")));
                let truth = match said {
                    'T' => Truth::True,
                    'F' => Truth::False,
                    _ => unknown.clone(),
                };
                assert_eq!(asked, truth, "{what}: {key:?}");
            }
        }
    }

    /// A `/Names` that doesn't read, which only a resolver that says why can
    /// tell from one that isn't there: the walk isn't whole, and
    /// `fn:InNameTree`, which asks why too, has a key it doesn't hold as one
    /// it can't say is missing.
    #[test]
    fn in_name_tree_can_t_say_a_key_is_missing_from_a_names_that_doesn_t_read() {
        let file = fixture::assembled(
            "1.7",
            &[
                (1, b"<< /Names << /Dests 2 0 R >> >>"),
                (2, b"<< /Kids [3 0 R 4 0 R] >>"),
                (3, b"<< /Limits [(a) (a)] /Names [(a) 0] >>"),
                (4, b"<< /Limits [(k) (k)] /Names 5 0 R >>"),
                (5, b"[(k) 0"),
            ],
            "<< /Root 1 0 R >>",
        );
        let reading = bytes::Reading::open(&file[..], &bytes::Options::DEFAULT).unwrap();
        let objects = &reading;
        let root = r(2);
        let (keys, whole) = name_tree_keys(objects, &root);
        assert_eq!(keys, [b"a"]);
        assert!(!whole, "the walk knows why");
        let file = FileCx::new(reading.trailer().dict(), Version::new(1, 7), objects);
        assert_eq!(in_name_tree(&file, &root, b"a"), Truth::True);
        assert_eq!(
            in_name_tree(&file, &root, b"k"),
            Truth::Unknown("fn:InNameTree".to_string())
        );
    }

    /// An earlier revision's trailer reads the file's objects as the last
    /// one's does, saying why one doesn't read: so `fn:InNameTree` of a tree
    /// with a node that doesn't read can't say a key is missing from it, of
    /// the first trailer as of the last, where the first's resolver read the
    /// node as none and the key as missing.
    #[test]
    fn an_earlier_trailers_name_tree_with_a_node_that_doesnt_read_cant_say_a_key_is_missing() {
        let mut file = Sections::new("1.7");
        file.object(
            1,
            "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 3 0 R >> >>",
        )
        .object(2, PAGES)
        .object(3, "<< /Kids [4 0 R 5 0 R] >>")
        .object(4, "<< /Limits [(a) (a)] /Names [(a) 0] >>")
        .object(5, "<< /Limits [(k) (k)] /Names [(k) 0 >>");
        let first = file.table(&[0, 1, 2, 3, 4, 5], "/Size 6 /Root 1 0 R");
        file.end(first).object(6, "<< /Title (New) >>");
        let second = file.table(
            &[6],
            &format!("/Size 7 /Root 1 0 R /Info 6 0 R /Prev {first}"),
        );
        file.end(second);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        let revisions = doc.revisions();
        assert_eq!(revisions.len(), 2);
        let (root, unknown) = (r(3), Truth::Unknown("fn:InNameTree".to_string()));
        let (keys, whole) = name_tree_keys(&doc, &root);
        assert_eq!((keys.as_slice(), whole), (&[&b"a"[..]][..], false));
        // The last trailer, through the document.
        let last = FileCx::new(doc.trailer().dict(), Version::new(1, 7), &doc);
        assert_eq!(in_name_tree(&last, &root, b"a"), Truth::True);
        assert_eq!(in_name_tree(&last, &root, b"k"), unknown);
        // The first, through the objects its revision had.
        let (written, marked) = (listed_last(revisions), Cell::new(false));
        let as_of = AsOf {
            source: &doc,
            reads: None,
            written: &written,
            revision: 1,
            marked: &marked,
        };
        let damaged = as_of.resolve(ObjectId::new(5, 0)).unwrap_err();
        assert_eq!(damaged.why, pdf_objects::Why::Damaged);
        let trailer = revisions[0].trailer.dict();
        let first = FileCx::new(trailer, Version::new(1, 7), as_of);
        assert_eq!(in_name_tree(&first, &root, b"a"), Truth::True);
        assert_eq!(in_name_tree(&first, &root, b"k"), unknown);
        assert!(!marked.get(), "nothing it read was written over since");
    }

    /// The name trees of pdf-lint's fixtures, the fuzzer's seeds, over a
    /// document and over a reading: `fn:InNameTree` holds to the walk on them.
    #[test]
    fn in_name_tree_holds_to_the_walk_of_the_fixtures() {
        let mut trees = 0;
        for (name, seed) in crate::fuzz::seeds() {
            let file = &seed[2..];
            let document = bytes::document(file, &bytes::Options::DEFAULT);
            let reading = bytes::Reading::open(file, &bytes::Options::DEFAULT).unwrap();
            let objects = &reading;
            let trailer = reading.trailer().dict();
            let Ok(Some(catalog)) = pdf_semantics::catalog(objects, trailer) else {
                continue;
            };
            let Some(names) = catalog.get(b"Names") else {
                continue;
            };
            let Ok(Some(names)) = access::follow_non_null(objects, names) else {
                continue;
            };
            let Some(names) = names.object.as_dict() else {
                continue;
            };
            for (key, root) in names.iter() {
                let what = format!("{name}'s {}", String::from_utf8_lossy(key));
                held_to_the_walk(trailer, objects, root, &what);
                trees += 1;
            }
            let objects = &document;
            let trailer = document.trailer().dict();
            let names = document.catalog().and_then(|catalog| catalog.get(b"Names"));
            let names = names.and_then(|names| {
                let names = access::follow_non_null(objects, names).ok().flatten()?;
                Some(names.object)
            });
            for (key, root) in names
                .and_then(Object::as_dict)
                .into_iter()
                .flat_map(Dict::iter)
            {
                let what = format!("{name}'s {} of the document", String::from_utf8_lossy(key));
                held_to_the_walk(trailer, objects, root, &what);
            }
        }
        assert!(trees >= 1, "the fixtures hold name trees");
    }

    /// The file's objects as the predicates and the common structures'
    /// walks resolve them say why one doesn't read as a document's own
    /// resolver does: none for one the file hasn't; `Damaged` for one that
    /// doesn't parse; `Locked` for one in an object stream a password the
    /// reader wasn't given locks; and the object for one that reads. Without
    /// why, as the predicates ask, each is none but the one that reads.
    #[test]
    fn the_objects_say_why_one_doesnt_read_as_a_document_does() {
        use pdf_objects::Why;
        let mut file = Sections::new("1.7");
        file.object(1, CATALOG);
        file.object(2, PAGES);
        file.object(3, "<< /Type /Pages /Kids [ >>");
        file.object_stream(10, "", &[(4, "<< /Type /Page >>")]);
        let trailer = "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>";
        let at = file.stream(11, &[0, 1, 2, 3, 4, 10], trailer);
        file.end(at);
        let doc = bytes::document(&file.out, &bytes::Options::DEFAULT);
        let (own, objects): (_, &dyn Source) = (&doc, &doc);
        let whys = [
            (ObjectId::new(1, 0), None),
            (ObjectId::new(3, 0), Some(Why::Damaged)),
            (ObjectId::new(4, 0), Some(Why::Locked)),
            (ObjectId::new(9, 0), None),
        ];
        for (id, why) in whys {
            let said = own.resolve(id);
            assert_eq!(said.as_ref().err().map(|e| e.why), why, "{id:?}: {said:?}");
            assert_eq!(objects.resolve(id), said, "{id:?}");
        }
        assert!(objects.resolve(ObjectId::new(1, 0)).unwrap().is_some());
        assert_eq!(objects.resolve(ObjectId::new(9, 0)), Ok(None));
    }

    /// A tree one of whose nodes takes a password the reader wasn't given,
    /// in an object stream nothing decodes, is counted as not checked, once,
    /// its table and key the root's row's, where the root is held; and what
    /// was read of it before is found all the same.
    #[test]
    fn a_tree_whose_node_takes_a_password_is_counted_what_was_read_found() {
        let mut file = Sections::new("1.7");
        file.object(1, "<< /Type /Catalog /Pages 2 0 R /PageLabels 5 0 R >>");
        file.object(2, PAGES);
        file.object(5, "<< /Kids [6 0 R 7 0 R] >>");
        file.object(6, "<< /Limits [1 0] /Nums [0 << /S /D >>] >>");
        let locked = "<< /Limits [2 2] /Nums [2 << /S /r >>] >>";
        file.object_stream(10, "", &[(7, locked)]);
        let trailer = "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>";
        let at = file.stream(11, &[0, 1, 2, 5, 6, 7, 10], trailer);
        file.end(at);
        let unread = |report: &Report| -> Vec<_> {
            (report.unchecked.iter())
                .filter(|(u, _)| (u.column, u.table.as_str()) == ("-", "Catalog"))
                .map(|(u, &n)| (u.why.clone(), u.key.clone(), n))
                .collect()
        };
        let password = "a tree with an object that takes a password".to_string();
        let report = checked_as(&file.out, &Hold::All(Made::Merged));
        let bad = "a node's /Limits isn't its least and greatest keys";
        let trees: Vec<_> = (found(&report).into_iter())
            .filter(|f| f.3 == Rule::Tree)
            .collect();
        assert_eq!(
            trees,
            [(Some(6), "Catalog", "PageLabels", Rule::Tree, bad)],
            "{report}"
        );
        let counted = [(password, "PageLabels".to_string(), 1)];
        assert_eq!(unread(&report), counted, "{report}");
        let six = Hold::Only(BTreeMap::from([(ObjectRef::new(6, 0), Made::Merged)]));
        assert_eq!(unread(&checked_as(&file.out, &six)), []);
    }

    /// What only a check reads that takes a password the reader wasn't
    /// given, in an object stream nothing decodes, is counted as not
    /// checked, never found as the fault it was checked for: a root's
    /// `/Count`, a page tree row, where the catalog is held, and a viewer's
    /// row too, as a viewer goes by it; a tree node's `/Limits`, and a key
    /// of them, a tree row, where the root is held. Read in plain view,
    /// none is counted, and neither file has a finding of its own.
    #[test]
    fn what_only_a_check_reads_that_takes_a_password_is_counted_not_found() {
        let locked = |plain: bool, catalog: &str, two: &str, more: &[(u32, &str)], seven| {
            let mut file = Sections::new("1.7");
            file.object(1, catalog);
            file.object(2, two);
            let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";
            file.object(3, page);
            for &(n, body) in more {
                file.object(n, body);
            }
            let mut numbers = vec![0, 1, 2, 3, 7];
            numbers.extend(more.iter().map(|&(n, _)| n));
            let trailer = match plain {
                true => {
                    file.object(7, seven);
                    "/Root 1 0 R".to_string()
                }
                false => {
                    file.object_stream(10, "", &[(7, seven)]);
                    numbers.push(10);
                    "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>".to_string()
                }
            };
            numbers.sort_unstable();
            let at = file.stream(11, &numbers, &trailer);
            file.end(at);
            file.out
        };
        let counted = |report: &Report| -> Vec<_> {
            (report.unchecked.iter())
                .filter(|(u, _)| u.column == "-")
                .filter(|(u, _)| matches!(u.table.as_str(), "PageTreeNodeRoot" | "Catalog"))
                .map(|(u, &n)| (u.why.clone(), u.table.clone(), u.key.clone(), n))
                .collect()
        };
        /// A row counted as not checked: why, its table and key, how many.
        type Row = (String, String, String, usize);
        let row = |why: &str, table: &str, key: &str| -> Row {
            (why.to_string(), table.to_string(), key.to_string(), 1)
        };
        let structures = |report: &Report| {
            (report.findings.iter())
                .filter(|f| matches!(f.rule, Rule::PageTree | Rule::Viewer | Rule::Tree))
                .map(|f| f.value.clone())
                .collect::<Vec<_>>()
        };
        let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
        let count = "<< /Type /Pages /Kids [3 0 R] /Count 7 0 R >>";
        let labels = "<< /Type /Catalog /Pages 2 0 R /PageLabels 5 0 R >>";
        let pages = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
        let root = [(5, "<< /Kids [6 0 R] >>")];
        let limits = [root[0], (6, "<< /Limits 7 0 R /Nums [0 << /S /D >>] >>")];
        let key = [
            root[0],
            (6, "<< /Limits [7 0 R 0] /Nums [0 << /S /D >>] >>"),
        ];
        /// The catalog, the root, the objects besides, object 7 and the rows.
        type Shape<'s> = (&'s str, &'s str, &'s [(u32, &'s str)], &'s str, Vec<Row>);
        let shapes: [Shape; 3] = [
            (
                catalog,
                count,
                &[],
                "1",
                vec![
                    row(
                        "a page tree with an object that takes a password",
                        "PageTreeNodeRoot",
                        "-",
                    ),
                    row(
                        "a viewer's pages beside a page tree with an object that takes a password",
                        "PageTreeNodeRoot",
                        "-",
                    ),
                ],
            ),
            (
                labels,
                pages,
                &limits,
                "[0 0]",
                vec![row(
                    "a tree with an object that takes a password",
                    "Catalog",
                    "PageLabels",
                )],
            ),
            (
                labels,
                pages,
                &key,
                "0",
                vec![row(
                    "a tree with an object that takes a password",
                    "Catalog",
                    "PageLabels",
                )],
            ),
        ];
        for (catalog, two, more, seven, rows) in shapes {
            let file = locked(false, catalog, two, more, seven);
            let report = checked_as(&file, &Hold::All(Made::Merged));
            assert_eq!(structures(&report), [] as [String; 0], "{report}");
            assert_eq!(counted(&report), rows, "{report}");
            let plain = locked(true, catalog, two, more, seven);
            let report = checked_as(&plain, &Hold::All(Made::Merged));
            assert_eq!(structures(&report), [] as [String; 0], "{report}");
            assert_eq!(counted(&report), [], "{report}");
        }
    }

    /// A page tree one of whose kids takes a password the reader wasn't
    /// given, in an object stream nothing decodes, is counted as not
    /// checked, once, where the catalog is held, and what was told of it
    /// before is found all the same: a page listed again. Its pages not
    /// read, a target's page and annotation can't be told, counted.
    #[test]
    fn a_page_tree_whose_kid_takes_a_password_is_counted_what_was_read_found() {
        let mut file = Sections::new("1.7");
        file.object(1, "<< /Type /Catalog /Pages 2 0 R /OpenAction 20 0 R >>");
        file.object(2, "<< /Type /Pages /Kids [3 0 R 3 0 R 4 0 R] /Count 3 >>");
        let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>";
        file.object(3, page);
        file.object(
            20,
            "<< /S /GoToE /D [3 0 R /Fit] /T << /R /C /P 0 /A 0 >> >>",
        );
        file.object_stream(10, "", &[(4, page)]);
        let trailer = "/Root 1 0 R /Encrypt << /Filter /Standard /V 2 >>";
        let at = file.stream(11, &[0, 1, 2, 3, 4, 10, 20], trailer);
        file.end(at);
        let counted = |report: &Report| -> Vec<_> {
            (report.unchecked.iter())
                .filter(|(u, _)| matches!(u.table.as_str(), "PageTreeNodeRoot" | "Target"))
                .map(|(u, &n)| (u.column, u.why.clone(), u.table.clone(), u.key.clone(), n))
                .collect()
        };
        let row = |column, why: &str, table: &str, key: &str| {
            (
                column,
                why.to_string(),
                table.to_string(),
                key.to_string(),
                1,
            )
        };
        let password = "a page tree with an object that takes a password";
        let report = checked_as(&file.out, &Hold::All(Made::Merged));
        let told: Vec<_> = (found(&report).into_iter())
            .filter(|f| f.3 == Rule::PageTree)
            .collect();
        let again = "the page tree lists 3 0 R again";
        let found_again = (Some(2), "PageTreeNodeRoot", "Kids", Rule::PageTree, again);
        assert_eq!(told, [found_again], "{report}");
        assert_eq!(
            counted(&report),
            [
                row("-", password, "PageTreeNodeRoot", "-"),
                row("PossibleValues", "fn:NumberOfPages", "Target", "P"),
                row("PossibleValues", "fn:PageProperty", "Target", "A"),
            ],
            "{report}"
        );
        let only = |n| Hold::Only(BTreeMap::from([(ObjectRef::new(n, 0), Made::Merged)]));
        let report = checked_as(&file.out, &only(2));
        assert_eq!(counted(&report), [], "{report}");
        let report = checked_as(&file.out, &only(1));
        let catalog = [row("-", password, "PageTreeNodeRoot", "-")];
        assert_eq!(counted(&report), catalog, "{report}");
    }
}
