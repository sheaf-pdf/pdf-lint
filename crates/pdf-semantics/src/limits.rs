//! What structures are walked under: the constants a walk stops at whatever
//! it's given, and the call's [`Budget`](pdf_objects::limits::Budget).
//!
//! A walk that reads what a file may make as large as it likes spends the
//! call's budget: each node of a name or number tree read ([`tree`](crate::tree)),
//! and each item of a document outline ([`outlines`](crate::outlines)), a
//! unit of its work; and an XMP packet ([`xmp`](crate::xmp)) comes to at
//! most its [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes). Past
//! what's left, what's left isn't read, and the walk says so, as past a
//! constant. The rest are constants: how deep things nest, and the page
//! tree's sizes, which are PDFium's.

/// How many levels below its root a name or number tree is read
/// ([`tree`](crate::tree)): a number of ours (kind 4, as
/// [`pdf_objects::limits`] has the kinds), ten times the deepest tree files
/// hold.
pub const TREE_DEPTH: usize = 32;

/// How many levels of nodes a page tree has, from its root down, and how
/// many nodes a `/Parent` chain has ([`pages`](crate::pages)): as PDFium's
/// walk goes (kind 3). The page tree's writer refuses a tree deeper
/// ([`pages::WriteError`](crate::pages::WriteError)).
pub const PAGE_DEPTH: usize = 1024;

/// How many pages a page tree lists, and how many of its nodes a walk
/// visits: the most PDFium counts (kind 3). A walk looks at four times as
/// many kids, as one that's neither costs as one that is. The page tree's
/// writer refuses a tree of more nodes
/// ([`pages::WriteError`](crate::pages::WriteError)).
pub const PAGES: usize = 0xF_FFFE;

/// How many levels of an XMP packet's elements are read: a number of ours
/// (kind 4), never more than 65,534, as the XML reader counts them in 16
/// bits.
pub const XMP_DEPTH: usize = 256;

/// How many namespaces may be bound at once in an XMP packet, on the
/// elements open at any point: a number of ours (kind 4), as each name read
/// looks through those bound. Together with the packet's bytes, at most the
/// budget's [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes),
/// that's what a packet can cost.
pub const XMP_BINDINGS: usize = 128;

/// How many actions a `/Next` action chain or tree may visit
/// ([`action`](crate::action)): a number of ours (kind 4).
pub const ACTION_CHAIN: usize = 256;

/// How many levels deep a document outline (`/Outlines`) hierarchy is read
/// or written ([`outlines`](crate::outlines)): a number of ours (kind 4).
pub const OUTLINE_DEPTH: usize = 256;

/// How many levels deep an optional content UI `/Order` array or `/VE`
/// visibility expression is read ([`ocg`](crate::ocg)): a number of ours
/// (kind 4).
pub const OC_DEPTH: usize = 64;

/// The constants walks stop at, as a value of the crate's own: the public
/// paths read under [`Caps::DEFAULT`], and the crate's tests and fuzz body
/// set them small, or past them, to reach what's past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`TREE_DEPTH`].
    pub(crate) tree_depth: usize,
    /// [`PAGE_DEPTH`].
    pub(crate) page_depth: usize,
    /// [`PAGES`].
    pub(crate) pages: usize,
    /// [`XMP_DEPTH`].
    pub(crate) xmp_depth: usize,
    /// [`XMP_BINDINGS`].
    pub(crate) xmp_bindings: usize,
    /// [`ACTION_CHAIN`].
    pub(crate) action_chain: usize,
    /// [`OUTLINE_DEPTH`].
    pub(crate) outline_depth: usize,
    /// [`OC_DEPTH`].
    pub(crate) oc_depth: usize,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        tree_depth: TREE_DEPTH,
        page_depth: PAGE_DEPTH,
        pages: PAGES,
        xmp_depth: XMP_DEPTH,
        xmp_bindings: XMP_BINDINGS,
        action_chain: ACTION_CHAIN,
        outline_depth: OUTLINE_DEPTH,
        oc_depth: OC_DEPTH,
    };
}
