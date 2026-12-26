//! What the tests and the fuzz body read structures under, set small to
//! reach what's past a cap: the crate's constants ([`Caps`]) and the work
//! and bytes a call's budget gives, as one value, and the crate's walks
//! under it, each given a fresh budget, as a call is. Compiled only for
//! tests and under cargo-fuzz's `--cfg fuzzing`.

use pdf_objects::fault::Sink;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams};

use crate::Fault;
use crate::dest::{self, DestTable};
use crate::files::FileSpec;
use crate::labels::PageLabels;
use crate::limits::Caps;
use crate::outlines::OutlineItem;
use crate::pages::{self, Pages, WriteError, Written};
use crate::tree::{Names, Numbers};
use crate::xmp::{self, Claims, Metadata};

/// The constants a walk stops at, and the work and bytes its budget gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lim {
    /// [`TREE_DEPTH`](crate::TREE_DEPTH).
    pub(crate) tree_depth: usize,
    /// The work a walk of a name or number tree is given: a unit a node.
    pub(crate) tree_nodes: u64,
    /// [`PAGE_DEPTH`](crate::PAGE_DEPTH).
    pub(crate) page_depth: usize,
    /// [`PAGES`](crate::PAGES).
    pub(crate) pages: usize,
    /// The bounds' `stream_bytes`: an XMP packet's bytes.
    pub(crate) xmp_bytes: usize,
    /// [`XMP_DEPTH`](crate::XMP_DEPTH).
    pub(crate) xmp_depth: usize,
    /// [`XMP_BINDINGS`](crate::XMP_BINDINGS).
    pub(crate) xmp_bindings: usize,
    /// [`ACTION_CHAIN`](crate::ACTION_CHAIN).
    pub(crate) action_chain: usize,
    /// [`OUTLINE_DEPTH`](crate::OUTLINE_DEPTH).
    pub(crate) outline_depth: usize,
    /// The work an outline's walk is given: a unit an item.
    pub(crate) outline_items: u64,
}

impl Lim {
    /// The constants and the bounds as a call has them.
    pub(crate) const DEFAULT: Lim = Lim {
        tree_depth: Caps::DEFAULT.tree_depth,
        tree_nodes: Bounds::DEFAULT.work,
        page_depth: Caps::DEFAULT.page_depth,
        pages: Caps::DEFAULT.pages,
        xmp_bytes: Bounds::DEFAULT.stream_bytes,
        xmp_depth: Caps::DEFAULT.xmp_depth,
        xmp_bindings: Caps::DEFAULT.xmp_bindings,
        action_chain: Caps::DEFAULT.action_chain,
        outline_depth: Caps::DEFAULT.outline_depth,
        outline_items: Bounds::DEFAULT.work,
    };

    /// Its constants.
    pub(crate) const fn caps(&self) -> Caps {
        Caps {
            tree_depth: self.tree_depth,
            page_depth: self.page_depth,
            pages: self.pages,
            xmp_depth: self.xmp_depth,
            xmp_bindings: self.xmp_bindings,
            action_chain: self.action_chain,
            outline_depth: self.outline_depth,
            oc_depth: Caps::DEFAULT.oc_depth,
        }
    }

    /// A fresh budget giving `work`, and its XMP bytes as `stream_bytes`.
    pub(crate) const fn budget(&self, work: u64) -> Budget {
        Bounds::DEFAULT
            .with_stream_bytes(self.xmp_bytes)
            .with_work(work)
            .budget()
    }

    /// A fresh budget for a walk of a tree.
    pub(crate) const fn trees(&self) -> Budget {
        self.budget(self.tree_nodes)
    }
}

/// [`tree::names`](crate::tree::names) under `lim`.
pub(crate) fn names<'o, R: Resolve<'o>, S: Sink<Fault>>(
    objects: R,
    root: &'o Object,
    lim: &Lim,
    sink: S,
) -> Names<'o, R, S> {
    crate::tree::names_under(objects, root, lim.caps(), lim.trees(), sink)
}

/// [`tree::numbers`](crate::tree::numbers) under `lim`.
pub(crate) fn numbers<'o, R: Resolve<'o>, S: Sink<Fault>>(
    objects: R,
    root: &'o Object,
    lim: &Lim,
    sink: S,
) -> Numbers<'o, R, S> {
    crate::tree::numbers_under(objects, root, lim.caps(), lim.trees(), sink)
}

/// [`pages::pages`] under `lim`.
pub(crate) fn pages<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    lim: &Lim,
    sink: &mut S,
) -> Result<Pages<'o>, pages::Error> {
    pages::pages_under(objects, catalog, rules, &lim.caps(), sink)
}

/// [`pages::inherited`] under `lim`.
pub(crate) fn inherited<'o, R: Resolve<'o>>(
    objects: R,
    page: &'o Dict,
    attribute: pages::Inheritable,
    rules: Rules,
    lim: &Lim,
) -> Result<Option<pages::Attribute<'o>>, pages::Error> {
    pages::inherited_under(objects, page, attribute, rules, &lim.caps())
}

/// [`pages::counted`] under `lim`.
#[cfg(test)]
pub(crate) fn counted<'o, R: Resolve<'o>>(
    objects: R,
    catalog: &'o Dict,
    lim: &Lim,
) -> Result<usize, pages::Error> {
    pages::counted_under(objects, catalog, &lim.caps())
}

/// [`pages::write`] under `lim`.
pub(crate) fn write(
    pages: &[ObjectId],
    fanout: usize,
    lim: &Lim,
    ids: impl FnMut() -> ObjectId,
) -> Result<Written, WriteError> {
    pages::write_under(pages, fanout, &lim.caps(), ids)
}

/// [`outlines::read`](crate::outlines::read) under `lim`.
pub(crate) fn read_outlines<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    lim: &Lim,
    sink: &mut S,
) -> Result<Option<Vec<OutlineItem>>, crate::outlines::Error> {
    let mut budget = lim.budget(lim.outline_items);
    crate::outlines::read_under(objects, catalog, rules, &lim.caps(), &mut budget, sink)
}

/// [`action::read_chain`](crate::action::read_chain) under `lim`.
pub(crate) fn read_chain<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    root: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    lim: &Lim,
    sink: &mut S,
) -> Result<Vec<crate::action::Action>, crate::action::Error> {
    let mut budget = Budget::default();
    crate::action::read_chain_under(objects, root, within, rules, &lim.caps(), &mut budget, sink)
}

/// [`labels::read`](crate::labels::read) under `lim`.
pub(crate) fn read_labels<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    lim: &Lim,
    sink: &mut S,
) -> Result<Option<PageLabels>, crate::labels::Error> {
    crate::labels::read(objects, catalog, rules, &mut lim.trees(), sink)
}

/// [`files::embedded_files`](crate::files::embedded_files) under `lim`.
pub(crate) fn embedded_files<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    lim: &Lim,
    sink: &mut S,
) -> Result<Vec<FileSpec>, crate::files::Error> {
    crate::files::embedded_files(objects, catalog, rules, &mut lim.trees(), sink)
}

/// [`DestTable::read`] under `lim`.
pub(crate) fn dest_table<'o, R: Resolve<'o> + Copy, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: Option<&'o Dict>,
    pages: &Pages<'o>,
    rules: Rules,
    lim: &Lim,
    sink: &mut S,
) -> Result<DestTable, dest::Error> {
    DestTable::read(objects, catalog, pages, rules, &mut lim.trees(), sink)
}

/// [`xmp::read`] under `lim`.
#[allow(clippy::result_large_err)]
pub(crate) fn read_xmp<S: Sink<Fault> + ?Sized>(
    xml: &[u8],
    stream: Option<ObjectId>,
    lim: &Lim,
    sink: &mut S,
) -> Result<Claims, xmp::Error> {
    xmp::read_under(xml, stream, &lim.caps(), lim.xmp_bytes, sink)
}

/// [`xmp::read_from`] under `lim`.
#[allow(clippy::result_large_err)]
pub(crate) fn read_xmp_from<'o, O: Resolve<'o> + Streams, S: Sink<Fault> + ?Sized>(
    objects: O,
    catalog: &'o Dict,
    lim: &Lim,
    sink: &mut S,
) -> Result<Option<Claims>, xmp::Error> {
    xmp::read_from_under(
        objects,
        catalog,
        &lim.caps(),
        &mut lim.budget(Bounds::DEFAULT.work),
        sink,
    )
}

/// [`xmp::read_metadata`] under `lim`.
#[allow(clippy::result_large_err)]
pub(crate) fn read_metadata<S: Sink<Fault> + ?Sized>(
    xml: &[u8],
    stream: Option<ObjectId>,
    lim: &Lim,
    sink: &mut S,
) -> Result<Metadata, xmp::Error> {
    xmp::read_metadata_under(xml, stream, &lim.caps(), lim.xmp_bytes, sink)
}
