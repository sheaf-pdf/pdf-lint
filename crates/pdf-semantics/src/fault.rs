//! Where a file's structures depart from ISO 32000-2. What's read goes on
//! past each [`Fault`], told to a sink, pdf-objects'
//! [`Sink<Fault>`](pdf_objects::fault::Sink), with where it is, a
//! [`Place`](pdf_objects::fault::Place): the numbered object it's in, none
//! where a walk began in a value written in place and hasn't reached one
//! yet, and where it was written. Nothing told changes what's read: the
//! values given are the same whatever the sink, and a sink that doesn't
//! want faults, `()`, has none looked for.

use std::fmt;

use pdf_objects::{ObjectId, Why};

/// A place where a file's structure isn't what ISO 32000-2 says it shall
/// be. What each does to a walk is on the walk's own doc. Each names its
/// clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// A reference to an object the file lists but whose bytes aren't that
    /// object, or that doesn't lead to it: read as no object, as 7.3.10 has
    /// a reference to nothing, though the file meant one. A stream whose data
    /// is gone without, as a script's is where the file broke it or its filter
    /// isn't one the reader takes ([`Script::text`](crate::script::Script::text)),
    /// is one too.
    #[error("{id} R doesn't read")]
    Damaged {
        /// The object.
        id: ObjectId,
    },
    /// A chain of references that comes back to one it has passed, so it
    /// names no object: read as no object, where 7.3.10 has a reference name
    /// one. A chain of more references than a reader follows, none of them
    /// met twice, is no fault of the file's: it's the reader's
    /// [`Why::Capped`] error.
    #[error("the references from {id} R come back to it")]
    ReferenceLoop {
        /// The reference met again.
        id: ObjectId,
    },
    /// An object only a check reads, a page tree node's `/Count` or a
    /// `/Parent`, or a name or number tree node's `/Limits` or a key of
    /// them, that doesn't read for what isn't the file's fault: past a cap
    /// the reader reads under, for a password, or as the source didn't give
    /// its bytes. It's no departure from ISO 32000-2: what the object holds
    /// isn't checked, and the walk goes on, as only the check reads it. Told
    /// only to a sink that wants faults.
    #[error(fmt = unchecked_said)]
    Unchecked {
        /// The object.
        id: ObjectId,
        /// Why it doesn't read: [`Why::Bounds`], [`Why::Capped`],
        /// [`Why::Locked`] or [`Why::Source`].
        why: Why,
    },
    /// A node, or an array of one, that the tree reaches by reference for
    /// a second time, by a loop or by two parents: each node has one place
    /// in a tree (7.9.6). It isn't read again, so nothing's lost.
    #[error("the tree reaches {id} R again")]
    TreeRepeated {
        /// The object it reaches again.
        id: ObjectId,
    },
    /// A node below as many levels as the tree is read
    /// ([`TREE_DEPTH`](crate::TREE_DEPTH)): the node and what's under it
    /// aren't read. ISO 32000-2 sets no such cap.
    #[error("the tree goes deeper than it's read")]
    TreeTooDeep,
    /// More nodes than a tree is read: the walk's budget has no work left,
    /// a unit a node ([`tree`](crate::tree)), and it stops there. ISO 32000-2
    /// sets no such cap.
    #[error("the tree has more nodes than are read")]
    TreeTooManyNodes,
    /// A node that isn't a dictionary (7.9.6, 7.9.7), or a kid that's null
    /// or a reference to nothing.
    #[error("a node of the tree isn't a dictionary")]
    TreeNodeNotDictionary,
    /// A kid written in place: `/Kids` holds references to its nodes
    /// (7.9.6, Table 36; 7.9.7, Table 37). It's read as any other.
    #[error("a kid is written in place, not as a reference")]
    TreeKidDirect,
    /// A node with `/Kids` and `/Names` or `/Nums` too: a root has one of
    /// them and any other node is an intermediate node or a leaf (7.9.6).
    /// Both are read, its own entries first. One that's null, or a reference
    /// to nothing, isn't there (7.3.10).
    #[error("a node has both /Kids and its own entries")]
    TreeBothEntries,
    /// A node with none of `/Kids`, `/Names` and `/Nums`, one that's null or
    /// a reference to nothing being none (7.3.10; 7.9.6, Table 36; 7.9.7,
    /// Table 37).
    #[error("a node has neither /Kids nor entries of its own")]
    TreeNoEntries,
    /// A root with `/Limits`, which only the nodes under it have (7.9.6,
    /// Table 36; 7.9.7, Table 37).
    #[error("the root has /Limits")]
    TreeRootLimits,
    /// A node under the root without `/Limits` (7.9.6, Table 36; 7.9.7,
    /// Table 37).
    #[error("a node under the root has no /Limits")]
    TreeNoLimits,
    /// A `/Limits` that isn't two keys, least first, or that doesn't read
    /// (7.9.6, Table 36; 7.9.7, Table 37). Told only to a sink that wants
    /// faults, and what's under it isn't held to it.
    #[error("a node's /Limits isn't its least and greatest keys")]
    TreeBadLimits,
    /// `/Names`, `/Nums` or `/Kids` isn't an array (7.9.6, Table 36; 7.9.7,
    /// Table 37), so what it holds isn't read.
    #[error("a node's /{key} isn't an array")]
    TreeNotArray {
        /// Which of them.
        key: &'static str,
    },
    /// An array of keys and values that ends on a key (7.9.6, 7.9.7): with
    /// no value, it isn't given.
    #[error("the last key has no value")]
    TreeOddKey,
    /// A key that's another type than its tree's, or null (7.9.6 with its
    /// erratum 307; 7.9.7): it isn't given, nor its value.
    #[error("a key isn't of its tree's type")]
    TreeKeyKind,
    /// A key whose bytes the reader didn't give, as it's ciphertext in a
    /// file it couldn't decrypt: it isn't given, nor its value, since keys
    /// compare by their bytes (7.9.6).
    #[error("a key's bytes aren't known")]
    TreeKeyUnread,
    /// A key that isn't past the one before it, in the order the walk
    /// reaches them: keys ascend, and don't repeat (7.9.6, 7.9.7). It's
    /// given where it stands. Told only to a sink that wants faults.
    #[error("a key isn't past the one before it")]
    TreeKeyOrder,
    /// A key outside the `/Limits` of a node over it (7.9.6, 7.9.7). It's
    /// given. Told only to a sink that wants faults.
    #[error("a key is outside its node's /Limits")]
    TreeKeyOutsideLimits,
    /// A catalog's `/Pages` written in place, where it's an indirect reference
    /// (7.7.2, Table 29). It's read as any other.
    #[error("the catalog's /Pages is written in place, not as a reference")]
    PageTreeRootDirect,
    /// A `/Parent` on the root of the page tree (7.7.3.2, Table 30).
    #[error("the root of the page tree has a /Parent")]
    PageTreeRootParent,
    /// A page tree with no pages under its root: a node has at least one kid
    /// and a count of at least 1 (7.7.3.2, with its erratum 271).
    #[error("the page tree has no pages")]
    PageTreeEmpty,
    /// A kid written in place, where `/Kids` holds indirect references
    /// (7.7.3.2, Table 30). It's read as any other, with no number.
    #[error("a kid of the page tree is written in place, not as a reference")]
    PageTreeKidDirect,
    /// A kid that's null, or a reference to nothing, or to no page object or
    /// node (7.7.3.2, Table 30, with its erratum 271): it isn't a page, and no
    /// page's number is taken by it. A stream, whose dictionary is read all
    /// the same, is said too.
    #[error("a kid of the page tree isn't a dictionary")]
    PageTreeKidNotDictionary,
    /// A `/Type` that doesn't say what's there (7.7.3.2, Table 30; 7.7.3.3,
    /// Table 31): absent, or other than `/Pages` or `/Page`, so `/Kids` says
    /// which it is; or `/Page` with `/Kids`, a page by its `/Type`; or `/Page`
    /// at the root, the one page of the tree.
    #[error("a /Type in the page tree doesn't say what's there")]
    PageTreeType,
    /// A node with no kids: `/Kids` absent, or not an array, or empty (7.7.3.2,
    /// Table 30, with its erratum 271).
    #[error("a node of the page tree has no kids")]
    PageTreeNoKids,
    /// A page or a node that the tree lists again: there's one reference to
    /// each node (7.7.3.2). A page or a node listed again is walked again,
    /// numbering its pages again.
    #[error("the page tree lists {id} R again")]
    PageTreeRepeated {
        /// The object listed again.
        id: ObjectId,
    },
    /// A node listed inside itself, which by 7.7.3.2 can't be a tree. It isn't
    /// walked again, so a walk ends.
    #[error("the page tree lists {id} R inside itself")]
    PageTreeCycle {
        /// The node.
        id: ObjectId,
    },
    /// A `/Parent` that's absent, or isn't the node that lists it (7.7.3.2,
    /// Table 30; 7.7.3.3, Table 31). What's inherited still comes up `/Parent`
    /// (7.7.3.4). Told only to a sink that wants faults.
    #[error(fmt = parent_said)]
    PageTreeParent {
        /// The node that lists it; none where that node is written in place,
        /// which no `/Parent` can name.
        lister: Option<ObjectId>,
    },
    /// A `/Parent` written in place, where it's an indirect reference (7.7.3.2,
    /// Table 30; 7.7.3.3, Table 31). It's read as any other.
    #[error("a /Parent is written in place, not as a reference")]
    PageTreeParentDirect,
    /// A `/Parent` chain that comes back to itself: what's inherited stops
    /// there (7.7.3.4).
    #[error("a /Parent chain loops")]
    PageTreeParentLoop,
    /// A node's `/Count` that isn't the pages found under it, at least 1
    /// (7.7.3.2, Table 30, with its erratum 271). It isn't what the walk goes
    /// by. Told only to a sink that wants faults.
    #[error(fmt = count_said)]
    PageTreeCount {
        /// The `/Count` as written, its references followed, where it's an
        /// integer; none where it's absent or isn't one.
        count: Option<i64>,
        /// How many pages the walk found under the node.
        under: usize,
    },
    /// A page with no `/MediaBox`, its own or inherited, that's an array of
    /// four (7.7.3.3, Table 31; 7.9.5). Letter stands for it.
    #[error("a page has no /MediaBox")]
    PageNoMediaBox,
    /// XMP metadata whose first bytes say it isn't encoded as UTF-8, where
    /// it's to be (14.3.2, with its erratum 296): a mark of UTF-16 or UTF-32,
    /// or a zero byte among the first four, which UTF-8 XML hasn't. Nothing
    /// in it is read.
    #[error("XMP metadata isn't encoded as UTF-8")]
    XmpNotUtf8,
    /// An attribute in XMP metadata that doesn't read as XML, which 14.3.2 has
    /// it written in: no quotes, no value, or given twice. It's passed.
    #[error("an attribute in XMP metadata doesn't read")]
    XmpAttribute,
    /// A claim's value in XMP metadata that doesn't read as XML, which 14.3.2
    /// has it written in: an entity of no meaning without a DOCTYPE, which
    /// isn't read, or bytes that aren't UTF-8. It's as though it weren't written.
    #[error("a value in XMP metadata doesn't read")]
    XmpValue,
    /// A claim's element in XMP metadata that holds an element and, beside
    /// it, text of its own other than white space: mixed content, where the
    /// grammar 14.3.2 has the metadata written in reads a claim's value as
    /// text alone. It's as though it weren't written.
    #[error("a value in XMP metadata holds an element beside its text")]
    XmpMixed,
    /// A document information dictionary that isn't a dictionary (7.5.5,
    /// Table 15; 14.3.3): nothing in it is read.
    #[error("the document information dictionary isn't a dictionary")]
    InfoNotDictionary,
    /// An entry of a document information dictionary that isn't a text
    /// string, where Table 349 (14.3.3) has it one, a date among them
    /// (7.9.4): it's read as none.
    #[error("/{key} of the document information dictionary isn't a text string")]
    InfoNotText {
        /// Which entry.
        key: &'static str,
    },
    /// A document information dictionary's date that doesn't read as one
    /// (7.9.4; 14.3.3, Table 349): it's kept as its text
    /// ([`Dated::Text`](crate::info::Dated::Text)).
    #[error("/{key} isn't a date: {error}")]
    InfoDate {
        /// Which entry: `CreationDate` or `ModDate`.
        key: &'static str,
        /// Why it isn't one.
        error: crate::date::Error,
    },
    /// A `/Trapped` that isn't the name `/True`, `/False` or `/Unknown`
    /// (14.3.3, Table 349), as a boolean, which the table says it isn't:
    /// it's read as none.
    #[error("/Trapped isn't /True, /False or /Unknown")]
    InfoTrapped,
    /// A destination value or entry that isn't a well-formed destination
    /// array, name, byte string, or `/D` dictionary (12.3.2).
    #[error("a destination isn't an array, a name or a byte string")]
    DestInvalid,
    /// A destination within the current document whose explicit array names
    /// its target page by a 0-based integer index rather than an indirect
    /// page reference (12.3.2.2, Table 149; tolerated under `Rules::Pdfium`).
    #[error("a destination in this document names its page by number, not by reference")]
    DestIntegerPage,
    /// A named destination written as a name resolved in `/Names/Dests` or
    /// written as a string resolved in `/Dests` (12.3.2.3; tolerated under
    /// `Rules::Pdfium`).
    #[error("a named destination was found in the other table of destinations")]
    DestCrossResolved,
    /// An action entry that isn't a dictionary with `/S` and its required
    /// entries, or whose `/Next` chain revisits an indirect action (12.6.2,
    /// 12.6.4); or a value of the document's scripts (`/Names /JavaScript`)
    /// that isn't a JavaScript action (12.6.4.17).
    #[error("an action isn't a dictionary with /S, or its /Next chain loops")]
    ActionInvalid,
    /// An entry inside an action or file specification dictionary that isn't
    /// of the type ISO 32000-2 requires (7.11.3, 12.6.4).
    #[error("/{key} of an action or file specification isn't of its type")]
    ActionWrongType {
        /// Which dictionary key.
        key: &'static str,
    },
    /// A catalog `/Outlines` root or outline item that isn't a dictionary, or
    /// lacks a required `/Title` entry (12.3.3, Tables 150 and 151).
    #[error("an outline dictionary isn't a dictionary, or an item has no /Title")]
    OutlineInvalid,
    /// An entry of an outline root or item dictionary that isn't of the type
    /// ISO 32000-2 requires (12.3.3, Tables 150 and 151).
    #[error("/{key} of an outline dictionary isn't of its type")]
    OutlineWrongType {
        /// Which dictionary key.
        key: &'static str,
    },
    /// An outline item specifying both `/Dest` and `/A`, which ISO 32000-2
    /// makes mutually exclusive (12.3.3, Table 151).
    #[error("an outline item has both /Dest and /A")]
    OutlineBothDestAndAction,
    /// An outline dictionary's `/Count` that disagrees with the visible items
    /// under it (12.3.3, Tables 150 and 151).
    #[error(fmt = outline_count_said)]
    OutlineCount {
        /// The `/Count` written on the outline dictionary, if an integer.
        count: Option<i64>,
        /// The signed `/Count` expected from the item's open state and
        /// descendants.
        expected: i64,
    },
    /// An indirect outline item reached more than once via `/First` or `/Next`
    /// (12.3.3): skipped on repeat so traversal terminates.
    #[error("the document outline reaches {id} R again")]
    OutlineCycle {
        /// The repeated outline item object.
        id: ObjectId,
    },
    /// An outline item nested deeper than
    /// [`OUTLINE_DEPTH`](crate::OUTLINE_DEPTH).
    #[error("the document outline goes deeper than it's read")]
    OutlineTooDeep,
    /// More outline items than the walk's budget has work left for, a unit
    /// an item ([`outlines::read`](crate::outlines::read)).
    #[error("the document outline has more items than are read")]
    OutlineTooManyItems,
    /// A catalog `/PageLabels` entry or label range value that isn't a
    /// dictionary (12.4.2, Table 161), or lacks a range starting at page `0`.
    #[error("a page-label entry isn't a dictionary, or page 0 has no range")]
    PageLabelsInvalid,
    /// A `/PageLabels` number-tree key less than `0` (12.4.2).
    #[error("a page-label range starts at a negative page index")]
    PageLabelNegativeKey,
    /// A page-label `/St` value less than `1` (12.4.2, Table 161).
    #[error("a page-label /St is less than 1")]
    PageLabelInvalidStart,
    /// An entry of a page-label dictionary that isn't of its required type or
    /// standard `/S` name (12.4.2, Table 161).
    #[error("/{key} of a page-label dictionary isn't of its type")]
    PageLabelWrongType {
        /// Which dictionary key.
        key: &'static str,
    },
    /// A file specification or `/AF` entry that isn't a string or file
    /// specification dictionary (7.11, 14.13).
    #[error("a file specification isn't a string or dictionary")]
    FileSpecInvalid,
    /// An entry of a file specification or embedded-file stream dictionary
    /// that isn't of its required type (7.11.3, 7.11.4, Tables 43–45).
    #[error("/{key} of a file specification isn't of its type")]
    FileSpecWrongType {
        /// Which dictionary key.
        key: &'static str,
    },
    /// A date entry in an embedded file's `/Params` dictionary that doesn't
    /// parse as a PDF date (7.9.4; 7.11.4, Table 45).
    #[error("/{key} of an embedded file's /Params isn't a date: {error}")]
    FileSpecDate {
        /// Which entry: `CreationDate` or `ModDate`.
        key: &'static str,
        /// Why it didn't parse.
        error: crate::date::Error,
    },
    /// A catalog `/OCProperties`, `/OCG`, or `/OCMD` object that isn't a
    /// valid dictionary with its required entries (8.11.2, 8.11.4).
    #[error("an optional-content dictionary is malformed")]
    OcInvalid,
    /// An entry of an optional-content dictionary that isn't of its required
    /// type (8.11.2, 8.11.4, Tables 96–100).
    #[error("/{key} of an optional-content dictionary isn't of its type")]
    OcWrongType {
        /// Which dictionary key.
        key: &'static str,
    },
    /// An optional-content `/Order` array or `/VE` visibility expression
    /// nested deeper than [`OC_DEPTH`](crate::OC_DEPTH).
    #[error("an optional-content expression or /Order array nests deeper than it's read")]
    OcTooDeep,
    /// A catalog `/ViewerPreferences` entry that isn't a dictionary, or a
    /// `/PrintPageRange` with invalid bounds (12.2, Table 147).
    #[error("the catalog's /ViewerPreferences or /PrintPageRange is malformed")]
    ViewerPrefInvalid,
    /// An entry of `/ViewerPreferences` or a catalog display key (`/PageLayout`,
    /// `/PageMode`, `/Lang`) that isn't of its required type or name (7.7.2,
    /// 12.2).
    #[error("/{key} of the catalog or /ViewerPreferences isn't of its type")]
    ViewerPrefWrongType {
        /// Which dictionary key.
        key: &'static str,
    },
}

crate::kinds::kinds! {
    /// Which of [`Fault`]'s variants a fault is, without what the variant
    /// holds ([`Fault::kind`]): what a caller that tells each kind once, or
    /// names it, keys on, where a match on [`Fault`] would name each field.
    /// Each has a [`name`](FaultKind::name), and [`ALL`](FaultKind::ALL)
    /// lists them.
    ///
    /// `#[non_exhaustive]`, as [`Fault`] is: a kind joins it with its fault.
    Fault => FaultKind {
        Damaged => "damaged",
        ReferenceLoop => "reference-loop",
        Unchecked => "unchecked",
        TreeRepeated => "tree-repeated",
        TreeTooDeep => "tree-too-deep",
        TreeTooManyNodes => "tree-too-many-nodes",
        TreeNodeNotDictionary => "tree-node-not-dictionary",
        TreeKidDirect => "tree-kid-direct",
        TreeBothEntries => "tree-both-entries",
        TreeNoEntries => "tree-no-entries",
        TreeRootLimits => "tree-root-limits",
        TreeNoLimits => "tree-no-limits",
        TreeBadLimits => "tree-bad-limits",
        TreeNotArray => "tree-not-array",
        TreeOddKey => "tree-odd-key",
        TreeKeyKind => "tree-key-kind",
        TreeKeyUnread => "tree-key-unread",
        TreeKeyOrder => "tree-key-order",
        TreeKeyOutsideLimits => "tree-key-outside-limits",
        PageTreeRootDirect => "page-tree-root-direct",
        PageTreeRootParent => "page-tree-root-parent",
        PageTreeEmpty => "page-tree-empty",
        PageTreeKidDirect => "page-tree-kid-direct",
        PageTreeKidNotDictionary => "page-tree-kid-not-dictionary",
        PageTreeType => "page-tree-type",
        PageTreeNoKids => "page-tree-no-kids",
        PageTreeRepeated => "page-tree-repeated",
        PageTreeCycle => "page-tree-cycle",
        PageTreeParent => "page-tree-parent",
        PageTreeParentDirect => "page-tree-parent-direct",
        PageTreeParentLoop => "page-tree-parent-loop",
        PageTreeCount => "page-tree-count",
        PageNoMediaBox => "page-no-media-box",
        XmpNotUtf8 => "xmp-not-utf8",
        XmpAttribute => "xmp-attribute",
        XmpValue => "xmp-value",
        XmpMixed => "xmp-mixed",
        InfoNotDictionary => "info-not-dictionary",
        InfoNotText => "info-not-text",
        InfoDate => "info-date",
        InfoTrapped => "info-trapped",
        DestInvalid => "dest-invalid",
        DestIntegerPage => "dest-integer-page",
        DestCrossResolved => "dest-cross-resolved",
        ActionInvalid => "action-invalid",
        ActionWrongType => "action-wrong-type",
        OutlineInvalid => "outline-invalid",
        OutlineWrongType => "outline-wrong-type",
        OutlineBothDestAndAction => "outline-both-dest-and-action",
        OutlineCount => "outline-count",
        OutlineCycle => "outline-cycle",
        OutlineTooDeep => "outline-too-deep",
        OutlineTooManyItems => "outline-too-many-items",
        PageLabelsInvalid => "page-labels-invalid",
        PageLabelNegativeKey => "page-label-negative-key",
        PageLabelInvalidStart => "page-label-invalid-start",
        PageLabelWrongType => "page-label-wrong-type",
        FileSpecInvalid => "file-spec-invalid",
        FileSpecWrongType => "file-spec-wrong-type",
        FileSpecDate => "file-spec-date",
        OcInvalid => "oc-invalid",
        OcWrongType => "oc-wrong-type",
        OcTooDeep => "oc-too-deep",
        ViewerPrefInvalid => "viewer-pref-invalid",
        ViewerPrefWrongType => "viewer-pref-wrong-type",
    }
}

/// What [`Fault::PageTreeParent`] says: the node that lists it, by its number,
/// or that it's written in place.
fn parent_said(lister: &Option<ObjectId>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match lister {
        Some(id) => write!(f, "a /Parent isn't {id} R, the node that lists it"),
        None => f.write_str("a /Parent isn't the node that lists it, which is written in place"),
    }
}

/// What [`Fault::OutlineCount`] says: the count as written, where it's an
/// integer, else none, beside the count expected.
fn outline_count_said(
    count: &Option<i64>,
    expected: &i64,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    match count {
        Some(count) => write!(
            f,
            "an outline's /Count is {count}, where {expected} was expected"
        ),
        None => write!(
            f,
            "an outline's /Count is none, where {expected} was expected"
        ),
    }
}

/// What [`Fault::Unchecked`] says: the object, and why it doesn't read.
fn unchecked_said(id: &ObjectId, why: &Why, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let what = match why {
        Why::Bounds | Why::Capped => "is past a cap it's read under",
        Why::Locked => "takes a password",
        Why::Source => "wasn't given by the source",
        _ => "doesn't read",
    };
    write!(f, "{id} R {what}, so what it holds isn't checked")
}

/// What [`Fault::PageTreeCount`] says: the count as written, where it's an
/// integer, beside the pages under the node; where it's those pages, as it
/// can be only for none, that a node has at least one.
fn count_said(count: &Option<i64>, under: &usize, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let one = *under == 1;
    match count {
        Some(0) if *under == 0 => f.write_str(
            "a node's /Count is 0, with no pages under it, where a node has at least one",
        ),
        Some(count) => {
            let pages = if one { "page" } else { "pages" };
            write!(
                f,
                "a node's /Count is {count}, with {under} {pages} under it"
            )
        }
        None => {
            let are = if one { "is" } else { "are" };
            write!(
                f,
                "a node's /Count isn't a number of pages: {under} {are} under it"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind's name is its variant's in kebab case, and no two are
    /// alike; a fault's kind is its variant, whatever it holds.
    #[test]
    fn each_kind_is_named_as_its_variant() {
        crate::kinds::assert_named(FaultKind::ALL, FaultKind::name);
        assert_eq!(FaultKind::ALL.len(), 65);
        assert_eq!(Fault::TreeKeyOrder.kind(), FaultKind::TreeKeyOrder);
        assert_eq!(Fault::TreeKeyOrder.kind().name(), "tree-key-order");
        let counts = [Some(2), None].map(|count| Fault::PageTreeCount { count, under: 1 });
        assert_eq!(counts[0].kind(), counts[1].kind());
        assert_eq!(counts[0].kind(), FaultKind::PageTreeCount);
        assert_ne!(counts[0].kind(), Fault::PageTreeEmpty.kind());
    }
}
