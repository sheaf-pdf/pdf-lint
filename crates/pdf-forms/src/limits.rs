//! What reading a form and making its appearances is bounded by: the call's
//! `pdf-objects` `Budget`, and the constants here.
//!
//! A form's walk spends a unit of work each field and widget it reaches, and
//! of memory what it keeps of each; a field's value, options and selected
//! indexes a unit of work each item, and of memory what's kept of it; a field's
//! group what it keeps of each widget's states and export value; a field's
//! font what its streams decompress to (`text-layout`); and making an
//! appearance the bytes of the text it's made of, and those of a text stream
//! decoded for it. A form read with its pages spends a unit of work each page
//! and each element of its `/Annots`, and of memory what it keeps of each
//! place, and its `/CO` a unit of work each element, and of memory what's
//! kept of it; a field's alternate name a unit of work each field it's
//! looked for in, and of memory its text, and its actions and scripts such
//! a unit too, and one each action gone through, and of memory what's kept of
//! them. What's kept of a field, an item or a widget holds the text decoded
//! for it: a string many of them reach by reference is kept, and charged, once
//! for each. A reference is followed as far as `pdf-objects`' `HOPS`.
//!
//! A form's XFA (`xfa`) spends a unit of work each pair of `/XFA`'s array, each
//! 64 bytes of a packet read, and each element, attribute and reference of its
//! XML; and of memory a packet's data while it's read, and what's kept of it.
//! Its fields are bound to its data for a unit each object of the template and
//! each node of the data, and each group one is looked for in; and for memory
//! what they're looked up by while that goes on, and what's kept of each.
//! Comparing one with the AcroForm's spends a unit each 64 bytes of the
//! field's full name, the two values and the items they're looked for in.

/// How deep the field tree is read: a field this deep under `/Fields` or deeper
/// is left out with [`Fault::TooDeep`](crate::Fault::TooDeep), and the tree
/// under it with it (kind 4, as `pdf_objects::limits` has the kinds: a number of
/// ours, which no real form comes near).
pub const FIELD_DEPTH: usize = 64;

/// The most cells a comb field's appearance divides its box into (`/MaxLen`),
/// `text-layout`; past it, [`Cap::CombCells`]. A divider may be drawn for each
/// cell whatever the text, so the cells bound what an empty comb field's
/// appearance holds (kind 4, as `pdf_objects::limits` has the kinds).
pub const COMB_CELLS: usize = 1_024;

/// How many levels of an XFA packet's elements are read (`xfa`); at a deeper
/// one the read stops, [`StopWhy::TooDeep`](crate::xfa::StopWhy::TooDeep)
/// (kind 4, as `pdf_objects::limits` has the kinds: a number of ours, which no
/// real form comes near).
#[cfg(feature = "xfa")]
pub const XFA_DEPTH: usize = 256;

/// How many namespaces may be bound at once in an XFA packet, on the elements
/// open at any point (`xfa`); past it the read stops,
/// [`StopWhy::TooManyBindings`](crate::xfa::StopWhy::TooManyBindings) (kind 4:
/// a number of ours, as each name read looks through those bound).
#[cfg(feature = "xfa")]
pub const XFA_BINDINGS: usize = 128;

/// The constants a read or an appearance is held to, which this crate's own
/// tests and fuzz body set small: the public paths take [`Caps::DEFAULT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`FIELD_DEPTH`].
    pub(crate) depth: usize,
    /// [`COMB_CELLS`].
    #[cfg_attr(not(feature = "text-layout"), allow(dead_code))]
    pub(crate) comb_cells: usize,
    /// [`XFA_DEPTH`].
    #[cfg(feature = "xfa")]
    pub(crate) xfa_depth: usize,
    /// [`XFA_BINDINGS`].
    #[cfg(feature = "xfa")]
    pub(crate) xfa_bindings: usize,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        depth: FIELD_DEPTH,
        comb_cells: COMB_CELLS,
        #[cfg(feature = "xfa")]
        xfa_depth: XFA_DEPTH,
        #[cfg(feature = "xfa")]
        xfa_bindings: XFA_BINDINGS,
    };
}

/// Which constant ended an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cap {
    /// One of `pdf-annots`' constants was passed while a widget was read, or
    /// the actions of a field (`pdf_annots::Cap::ActionChain`).
    Annots(pdf_annots::Cap),
    /// A comb field's cells exceeded [`COMB_CELLS`].
    CombCells,
}

impl std::fmt::Display for Cap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cap::Annots(cap) => write!(f, "{cap}"),
            Cap::CombCells => f.write_str("cells of a comb field"),
        }
    }
}
