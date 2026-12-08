//! What a plan stops at, and what a check spends: the constants a file's
//! numbers and pages can't pass, and the caller's budget.
//!
//! A plan of more object numbers than [`OBJECTS`] or more pages than [`PAGES`]
//! is refused ([`plan::Error`](crate::plan::Error)), as is a hint stream that
//! says the file has more pages than that ([`hint::Error`](crate::hint::Error)):
//! each is where ISO 32000 or PDFium stops (kind 3, as [`pdf_objects::limits`]
//! has the kinds), so a file laid out within them can be read back. Reading
//! what a file says of itself, its hint tables and the plan a check makes of
//! its graph, spends the caller's [`Budget`](pdf_objects::limits::Budget): a
//! unit of work for each entry a hint table asks a reader to hold and each
//! object and reference the lists of shared objects look at, and what's kept of
//! each entry, in bytes, of its memory. A plan made of a graph in memory, a
//! caller's own or a document's, spends none: its walks visit each object once
//! a list, so a graph with a cycle plans as one without.

/// How many object numbers a file may use, the object streams and the layout's
/// own objects among them: 8,388,606, so that its cross-reference sections,
/// with the free entry at 0, hold the 8,388,607 indirect objects a file may
/// hold (ISO 32000-1, Annex C). A layout past it couldn't be read back.
pub const OBJECTS: usize = 8_388_606;

/// How many pages a file may have, or its hint tables say it has: 1,048,574,
/// the most PDFium counts (pdf-semantics' `PAGES`, written here as a number,
/// as the engine builds without it). With `family`, a page tree's walk stops
/// there itself: a document's isn't linearized, and a file's is told as not
/// judged.
pub const PAGES: usize = 0xFFFFE;

/// The constants a plan and a check stop at, as a value of the crate's own: the
/// public paths stop at [`Caps::DEFAULT`], and the crate's tests and fuzz body
/// set them small to reach what's past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`OBJECTS`].
    pub(crate) objects: usize,
    /// [`PAGES`].
    pub(crate) pages: usize,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        objects: OBJECTS,
        pages: PAGES,
    };
}

#[cfg(all(test, feature = "family"))]
mod tests {
    use super::*;

    /// The pages a file may have are the most PDFium counts, pdf-semantics'
    /// `PAGES`, written here as a number, as the engine builds without it.
    #[test]
    fn the_pages_are_pdf_semantics() {
        assert_eq!(PAGES, pdf_semantics::PAGES);
        assert_eq!(OBJECTS, 8_388_606);
        assert_eq!(
            Caps::DEFAULT,
            Caps {
                objects: OBJECTS,
                pages: PAGES
            }
        );
    }
}
