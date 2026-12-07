//! The caps a plan is made under and hint tables are read under: one value for
//! all of them.

/// The caps on what a graph may ask for, or a hint stream: past one, a plan is
/// refused, or a table, with the error that says which
/// ([`plan::Error`](crate::plan::Error), [`hint::Error`](crate::hint::Error)),
/// and a check says what it doesn't judge for it
/// ([`Grade::Unjudged`](crate::check::Grade::Unjudged)). With `family`, a
/// page tree's pages and a name tree's walks are under it too.
/// A caller sets them on a copy of [`Limits::DEFAULT`] (`limits.pages = 1000`,
/// say), as more may come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// How many object numbers a file may use, the object streams and the
    /// layout's own objects among them: 8,388,606 by default, so that its
    /// cross-reference sections, with the free entry at 0, hold the 8,388,607
    /// indirect objects a file may hold (ISO 32000-1, Annex C).
    pub objects: usize,
    /// How many pages a file may have, or its hint tables say it has: 1,048,574
    /// by default, the most PDFium counts. With `family`, a page tree that lists
    /// more pages than this isn't taken: a document's isn't linearized, and a
    /// file's is told as not judged. pdf-semantics' walk of it has caps of its
    /// own, how deep it goes and how many nodes it visits (`PAGE_DEPTH` and
    /// `PAGES`), past which it's taken as this one's.
    pub pages: usize,
    /// How many entries all the lists of shared objects hold together, which
    /// is what the hint tables will write of them
    /// ([`Plan::shared`](crate::Plan::shared)): 2^25 by default.
    pub shared_entries: usize,
    /// How many objects and references making those lists may look at:
    /// 2^28 by default. Each list is a walk of what its page reaches, so a
    /// graph where a million pages reach a million objects asks for a trillion
    /// of them, and is refused rather than run.
    pub shared_visits: u64,
    /// How many entries a file's hint tables may ask a reader to hold, all of
    /// them together ([`hint::tables`](crate::hint::tables)): 2^24 by default.
    /// A field of no bits reads nothing, so what the data holds doesn't bound
    /// them by itself.
    pub hint_entries: u64,
    /// With `family`, the work each name tree's walk is given, as a document's
    /// `/Dests`, `/EmbeddedFiles` and templates are read for where they go: a
    /// unit a node it reads, as pdf-semantics' walk spends it. 100,000 by
    /// default. Past it, what's left of the tree isn't read, so a destination
    /// there opens no page, and a file there isn't grouped as one. How deep a
    /// tree is read is pdf-semantics' (`TREE_DEPTH`). The engine, without
    /// `family`, reads no tree, nor this.
    pub tree_nodes: usize,
}

impl Limits {
    /// The caps used unless others are given.
    pub const DEFAULT: Limits = Limits {
        objects: 8_388_606,
        pages: 0xFFFFE,
        shared_entries: 1 << 25,
        shared_visits: 1 << 28,
        hint_entries: 1 << 24,
        tree_nodes: 100_000,
    };

    /// A fresh budget for a walk of a name tree: [`tree_nodes`](Limits::tree_nodes)
    /// of work, a unit a node.
    #[cfg(feature = "family")]
    pub(crate) fn tree_budget(&self) -> pdf_objects::limits::Budget {
        let work = u64::try_from(self.tree_nodes).unwrap_or(u64::MAX);
        pdf_objects::limits::Bounds::DEFAULT
            .with_work(work)
            .budget()
    }
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

#[cfg(all(test, feature = "family"))]
mod tests {
    use super::*;

    /// The pages a file may have are the most PDFium counts, pdf-semantics'
    /// `PAGES`, written here as a number, as the engine builds without it; and
    /// a name tree's walk is given 100,000 units of work by default.
    #[test]
    fn the_pages_are_pdf_semantics_and_a_trees_work_is_100_000() {
        assert_eq!(Limits::DEFAULT.pages, pdf_semantics::PAGES);
        assert_eq!(Limits::DEFAULT.tree_budget().work_limit(), 100_000);
    }

    /// A name tree's walk is given the work `tree_nodes` says, the caller's
    /// own, not a default.
    #[test]
    fn a_trees_work_is_the_callers() {
        let mut limits = Limits::DEFAULT;
        limits.tree_nodes = 4;
        assert_eq!(limits.tree_budget().work_limit(), 4);
    }
}
