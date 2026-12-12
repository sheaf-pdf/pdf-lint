//! What reading annotations stops at, and what it spends.
//!
//! A page's annotations, and an annotation alone, are read within the caller's
//! [`Budget`](pdf_objects::limits::Budget): a unit of work for each entry of a
//! page's `/Annots` array, and of memory what's kept of each annotation read,
//! its own size, the text it decodes, its quadrilaterals, its points and its
//! actions, and what lexing its `/DA` keeps. Past what's left, the read is
//! refused ([`Error::Budget`](crate::Error::Budget)). A reference is followed
//! as far as pdf-objects' `HOPS`, an action chain as far as pdf-semantics'
//! `ACTION_CHAIN`, a destination name tree as deep as its `TREE_DEPTH`, a
//! page's `/Parent` chain as far as its `PAGE_DEPTH`, and a reply chain as
//! far as [`REPLY_DEPTH`].

/// How many `/IRT` hops a reply's thread is followed to its root: 256 (kind 4,
/// as `pdf_objects::limits` has the kinds). A chain that runs on past it, or
/// loops, is told ([`Fault::InvalidReplyChain`](crate::Fault::InvalidReplyChain))
/// and its annotation taken as a root of its own.
pub const REPLY_DEPTH: usize = 256;

/// Which of pdf-semantics' constants ended an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cap {
    /// Actions in an action chain exceeded `pdf-semantics`' `ACTION_CHAIN`.
    ActionChain,
    /// The `/Names/Dests` tree was past `pdf-semantics`' `TREE_DEPTH`.
    DestTree,
    /// A page's `/Parent` chain had more nodes than `pdf-semantics`'
    /// `PAGE_DEPTH`, climbed for the resources it inherits.
    PageDepth,
}

impl std::fmt::Display for Cap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cap::ActionChain => f.write_str("chained actions"),
            Cap::DestTree => f.write_str("destination name-tree depth"),
            Cap::PageDepth => f.write_str("page tree depth"),
        }
    }
}
