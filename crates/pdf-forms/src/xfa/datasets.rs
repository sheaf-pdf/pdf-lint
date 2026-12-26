//! What the datasets hold: the data's groups and values, read into one list.

use std::borrow::Cow;
use std::fmt;

use pdf_objects::fault::{Sink, quote_max};
use pdf_objects::limits::{Budget, BudgetExhausted};

use super::SHOWN;
use super::names::Names;
use super::xml::{Halt, Item, Xml, versioned};
use crate::fault::Fault;

/// What the namespaces of XFA's data begin with, the version after it.
pub(super) const NAMESPACE: &[u8] = b"http://www.xfa.org/schema/xfa-data/";
/// XHTML's, which a value's rich text is in.
const XHTML: &[u8] = b"http://www.w3.org/1999/xhtml";
/// The namespace of `xsi:nil`.
const INSTANCE: &[u8] = b"http://www.w3.org/2001/XMLSchema-instance";

/// No parent: a child of the data itself.
pub(super) const TOP: u32 = u32::MAX;

/// The data of a form's datasets: a tree of groups and values, each at its
/// path.
///
/// A node is an element under the packet's first `data`, by its local name.
/// `xfa:dataNode` says whether it's a group or a value; else an
/// `xfa:contentType` makes it a value; else an element in it makes it a
/// group, but for XHTML's; else it's a value. A value's text is all that's in
/// it, CDATA and references among it, as it's written but for line ends, which
/// are `\n`. Rich text, a value's XHTML, is its text alone, each `br` a line
/// end, its paragraphs run together as PDFium's XFA reader runs them.
///
/// Left out: an element's other attributes, text written in a group beside its
/// elements, and what's in a value `xsi:nil` says has none.
///
/// `Debug` prints counts, never a name or a value, which are what a person
/// typed into the form.
#[derive(Clone, Default)]
pub struct Datasets {
    names: Names,
    nodes: Vec<Node>,
    /// Every value's text, each a range of it.
    text: String,
    /// The nodes by parent, name and place, which a path is looked up in.
    order: Vec<u32>,
    /// Whether the read stopped before the data's end.
    cut: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Node {
    /// The group or value it's in, or [`TOP`].
    pub(super) parent: u32,
    pub(super) name: u32,
    /// How many of its name are before it in its parent.
    nth: u32,
    /// Where its element begins in the packet.
    offset: u32,
    /// Its text, once it's closed.
    start: u32,
    end: u32,
    kind: Kind,
    nil: bool,
    /// Whether its text didn't read.
    lost: bool,
    /// Whether it's a group and a value of its own is so lost.
    pub(super) lacks: bool,
    /// Whether it's a value and its text, or some of it, was XHTML's.
    pub(super) rich: bool,
    /// Whether the read stopped inside it, so it may have more, and be a group
    /// where it's a value.
    pub(super) cut: bool,
}

impl Node {
    pub(super) fn is_group(&self) -> bool {
        self.kind == Kind::Group
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Group,
    /// A value, whatever's in it.
    Value,
    /// A value unless an element comes in it.
    Unsaid,
}

/// Whether a data node holds others or a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DataKind {
    /// It holds other nodes.
    Group,
    /// It holds a text. One marked as a value may have nodes in it too, whose
    /// text is part of its own.
    Value,
}

/// One node of a form's data ([`Datasets::nodes`]).
///
/// `Debug` prints the name's first 64 bytes, escaped, and a value's length.
#[derive(Clone, Copy)]
pub struct DataNode<'d> {
    data: &'d Datasets,
    index: usize,
    node: &'d Node,
}

impl Datasets {
    /// How many nodes there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Each node, in the packet's order: a group before what's in it.
    pub fn nodes(&self) -> impl ExactSizeIterator<Item = DataNode<'_>> {
        (self.nodes.iter().enumerate()).map(|(index, node)| DataNode {
            data: self,
            index,
            node,
        })
    }

    /// The node at `index` in [`nodes`](Self::nodes).
    #[must_use]
    pub fn node(&self, index: usize) -> Option<DataNode<'_>> {
        let node = self.nodes.get(index)?;
        Some(DataNode {
            data: self,
            index,
            node,
        })
    }

    /// The path of the node at `index`, made when it's asked for: the names
    /// from the data's own children down to it, joined with periods, each with
    /// its place among its parent's of that name where that isn't the first
    /// (`form1.row[1].n`). A period, `[` or `\` in a name has a `\` before it.
    /// [`get`](Self::get) finds the node by it.
    #[must_use]
    pub fn path(&self, index: usize) -> Option<String> {
        let mut up = vec![self.nodes.get(index)?];
        while let Some(parent) = up
            .last()
            .and_then(|node| self.nodes.get(node.parent as usize))
        {
            up.push(parent);
        }
        let mut path = String::new();
        for (at, node) in up.iter().rev().enumerate() {
            if at > 0 {
                path.push('.');
            }
            for c in self.names.name(node.name).chars() {
                if matches!(c, '.' | '[' | '\\') {
                    path.push('\\');
                }
                path.push(c);
            }
            if node.nth > 0 {
                path.push_str(&format!("[{}]", node.nth));
            }
        }
        Some(path)
    }

    /// The node at `path`, written as [`path`](Self::path) writes one: a name
    /// without a place means the first of it, and `[0]` says so. None where
    /// there's none, or it isn't a path.
    #[must_use]
    pub fn get(&self, path: &str) -> Option<DataNode<'_>> {
        let (mut parent, mut rest) = (TOP, Some(path));
        while let Some(path) = rest {
            let (name, Which::Nth(nth), after) = segment(path)? else {
                return None;
            };
            parent = self.child(parent, self.names.find(&name)?, nth)?;
            rest = after;
        }
        self.node(parent as usize)
    }

    /// The nodes as they're kept.
    pub(super) fn kept(&self) -> &[Node] {
        &self.nodes
    }

    /// The names they go by.
    pub(super) const fn names(&self) -> &Names {
        &self.names
    }

    /// Whether the read stopped inside the group `scope`, or in the data
    /// itself for [`TOP`], so that it may have more than is here.
    pub(super) fn is_cut(&self, scope: u32) -> bool {
        match self.nodes.get(scope as usize) {
            Some(node) => node.cut,
            None => self.cut,
        }
    }

    /// The `nth` child of a name in `parent`.
    pub(super) fn child(&self, parent: u32, name: u32, nth: u32) -> Option<u32> {
        let key = |&at: &u32| {
            let node = &self.nodes[at as usize];
            (node.parent, node.name, node.nth)
        };
        let at = self.order.binary_search_by_key(&(parent, name, nth), key);
        at.ok().map(|at| self.order[at])
    }
}

/// Which of a name a path's segment is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    /// The one at this place, the first where it gives none.
    Nth(u32),
    /// Each (`[*]`).
    All,
}

/// The first segment of a path: its name, which of it, and the rest of the
/// path after its period, if there's one.
pub(super) fn segment(path: &str) -> Option<(Cow<'_, str>, Which, Option<&str>)> {
    let mut escaped = false;
    let end = path.char_indices().find(|&(_, c)| {
        let ends = !escaped && matches!(c, '.' | '[');
        escaped = !escaped && c == '\\';
        ends
    });
    let end = end.map_or(path.len(), |(at, _)| at);
    let (name, after) = path.split_at(end);
    let (which, after) = match after.strip_prefix('[') {
        Some(after) => match after.split_once(']')? {
            ("*", after) => (Which::All, after),
            (nth, after) => {
                // `parse` alone would take a sign.
                let digits = nth.bytes().all(|b| b.is_ascii_digit());
                let nth = nth.parse().ok().filter(|_| digits)?;
                (Which::Nth(nth), after)
            }
        },
        None => (Which::Nth(0), after),
    };
    let rest = match after {
        "" => None,
        after => Some(after.strip_prefix('.')?),
    };
    if !name.contains('\\') {
        return Some((Cow::Borrowed(name), which, rest));
    }
    let mut plain = String::with_capacity(name.len());
    let mut chars = name.chars();
    while let Some(c) = chars.next() {
        plain.push(match c {
            '\\' => chars.next()?,
            c => c,
        });
    }
    Some((Cow::Owned(plain), which, rest))
}

impl fmt::Debug for Datasets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Datasets")
            .field("nodes", &self.nodes.len())
            .field("text", &format_args!("{} bytes", self.text.len()))
            .finish()
    }
}

impl<'d> DataNode<'d> {
    /// Its place in [`Datasets::nodes`].
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// Its name, without a prefix.
    #[must_use]
    pub fn name(&self) -> &'d str {
        self.data.names.name(self.node.name)
    }

    /// How many of its name come before it in its parent.
    #[must_use]
    pub const fn nth(&self) -> usize {
        self.node.nth as usize
    }

    /// Where its element begins: the offset in the decoded data
    /// ([`Packet::data`](super::Packet::data)) of the packet the datasets are
    /// read from, the first named `datasets` or the one that holds the whole.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.node.offset as usize
    }

    /// The index of the node it's in; none for one of the data's own.
    #[must_use]
    pub const fn parent(&self) -> Option<usize> {
        match self.node.parent {
            TOP => None,
            parent => Some(parent as usize),
        }
    }

    /// Whether it's a group or a value.
    #[must_use]
    pub fn kind(&self) -> DataKind {
        match self.node.kind {
            Kind::Group => DataKind::Group,
            Kind::Value | Kind::Unsaid => DataKind::Value,
        }
    }

    /// A value's text; none for a group, and for a value that
    /// [didn't read](Self::is_lost).
    #[must_use]
    pub fn text(&self) -> Option<&'d str> {
        let Node { start, end, .. } = *self.node;
        let whole = self.kind() == DataKind::Value && !self.node.lost;
        whole.then(|| &self.data.text[start as usize..end as usize])
    }

    /// Whether it's a value whose text isn't known: it holds a reference that
    /// stands for nothing known ([`Fault::XfaValue`]), or the read stopped in
    /// it.
    #[must_use]
    pub const fn is_lost(&self) -> bool {
        self.node.lost
    }

    /// Whether it's a value `xsi:nil="true"` says is none, whose text is
    /// empty.
    #[must_use]
    pub fn is_nil(&self) -> bool {
        self.node.nil && self.kind() == DataKind::Value
    }
}

impl fmt::Debug for DataNode<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataNode")
            .field("index", &self.index)
            .field("name", &quote_max(self.name().as_bytes(), SHOWN))
            .field("nth", &self.nth())
            .field("offset", &self.offset())
            .field("parent", &self.parent())
            .field("kind", &self.kind())
            .field("text", &self.text().map(str::len))
            .finish()
    }
}

/// An element open in the datasets, by what's read of it.
#[derive(Clone, Copy)]
enum Open {
    /// The datasets themselves, whose `data` is read.
    Datasets,
    /// The `data`.
    Data,
    /// A node.
    Node(u32),
    /// XHTML in a value.
    Rich(u32),
    /// What's left out.
    Out,
}

/// The datasets as they're read.
#[derive(Default)]
pub(super) struct Builder {
    data: Datasets,
    /// The elements open, innermost last.
    open: Vec<Open>,
    begun: bool,
    ended: bool,
    /// Whether the first `data` was met.
    met: bool,
}

impl Builder {
    /// Whether the datasets' start was met.
    pub(super) const fn begun(&self) -> bool {
        self.begun
    }

    /// Whether their end was.
    pub(super) const fn ended(&self) -> bool {
        self.ended
    }

    /// Reads the datasets whose element just started, through its end.
    pub(super) fn read<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &mut Xml<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), Halt> {
        self.begun = true;
        self.open.push(Open::Datasets);
        while let Some(&within) = self.open.last() {
            match xml.next(budget, sink)? {
                Item::Start(tag) => {
                    let opened = self.opened(within, xml, &tag, budget, sink)?;
                    self.open.push(opened);
                }
                Item::End => {
                    self.open.pop();
                    if let Open::Node(at) = within {
                        self.closed(at);
                    }
                }
                Item::Text(text) => {
                    if let Some(at) = self.takes_text(within) {
                        self.push(at, &text, budget)?;
                    }
                }
                Item::Unknown => {
                    if let Some(at) = self.takes_text(within) {
                        self.data.nodes[at as usize].lost = true;
                        xml.tell(sink, Fault::XfaValue);
                    }
                }
                Item::Done => break,
            }
        }
        self.ended = true;
        Ok(())
    }

    /// What the element `tag`, started in `within`, is read as.
    fn opened<S: Sink<Fault> + ?Sized>(
        &mut self,
        within: Open,
        xml: &Xml<'_>,
        tag: &quick_xml::events::BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Open, Halt> {
        let element = xml.element(tag);
        let parent = match within {
            Open::Out => return Ok(Open::Out),
            Open::Datasets if !self.met && element.is(b"data", NAMESPACE) => {
                self.met = true;
                return Ok(Open::Data);
            }
            Open::Datasets => return Ok(Open::Out),
            Open::Data => None,
            Open::Rich(at) => return self.rich(at, element.local, budget),
            Open::Node(at) => Some(at),
        };
        if let Some(at) = parent {
            let node = &self.data.nodes[at as usize];
            if node.kind != Kind::Group && element.namespace == Some(XHTML) {
                return self.rich(at, element.local, budget);
            }
            match node.kind {
                Kind::Value if node.nil => return Ok(Open::Out),
                Kind::Unsaid => self.is_group(at, budget),
                Kind::Group | Kind::Value => {}
            }
        }
        // What's in a value is a value, as its text is that value's.
        let valued = parent.is_some_and(|at| self.data.nodes[at as usize].kind == Kind::Value);
        let (kind, nil) = match valued {
            true => (Kind::Value, false),
            false => says(xml, tag, sink),
        };
        // The packet is UTF-8, and so is a name cut at its colon.
        let name = std::str::from_utf8(element.local).unwrap_or_default();
        let name = self.data.names.number(name, budget)?;
        budget.charge_memory(size_of::<Node>() + size_of::<u32>())?;
        let at = self.data.nodes.len() as u32;
        let start = self.data.text.len() as u32;
        self.data.nodes.push(Node {
            parent: parent.unwrap_or(TOP),
            name,
            nth: 0,
            offset: xml.offset(),
            start,
            end: start,
            kind,
            nil,
            lost: false,
            lacks: false,
            rich: false,
            cut: false,
        });
        Ok(Open::Node(at))
    }

    /// An element named `local` in value `at`'s rich text, which is a line end
    /// where it's a `br`.
    fn rich(&mut self, at: u32, local: &[u8], budget: &mut Budget) -> Result<Open, Halt> {
        let rich = Open::Rich(at);
        let node = &mut self.data.nodes[at as usize];
        node.rich = !node.nil;
        if local.eq_ignore_ascii_case(b"br") && self.takes_text(rich).is_some() {
            self.push(at, "\n", budget)?;
        }
        Ok(rich)
    }

    /// Makes a group of node `at`, an element having come in it: what was read
    /// as its text, white space more often than not, is no value's.
    fn is_group(&mut self, at: u32, budget: &mut Budget) {
        let node = &mut self.data.nodes[at as usize];
        node.kind = Kind::Group;
        node.lost = false;
        node.rich = false;
        let start = node.start as usize;
        budget.release_memory(self.data.text.len() - start);
        self.data.text.truncate(start);
    }

    /// The value text in `within` belongs to, where that's one whose text is
    /// read.
    fn takes_text(&self, within: Open) -> Option<u32> {
        let (Open::Node(at) | Open::Rich(at)) = within else {
            return None;
        };
        let node = &self.data.nodes[at as usize];
        (node.kind != Kind::Group && !node.nil && !node.lost).then_some(at)
    }

    /// Adds to the text of value `at`, the innermost open.
    fn push(&mut self, at: u32, text: &str, budget: &mut Budget) -> Result<(), BudgetExhausted> {
        budget.charge_memory(text.len())?;
        self.data.text.push_str(text);
        self.data.nodes[at as usize].end = self.data.text.len() as u32;
        Ok(())
    }

    /// Closes node `at`. A value it's in has its text, and loses its own where
    /// that's lost.
    fn closed(&mut self, at: u32) {
        let node = self.data.nodes[at as usize];
        if let Some(Open::Node(parent)) = self.open.last() {
            let parent = &mut self.data.nodes[*parent as usize];
            if parent.kind == Kind::Value {
                parent.lost |= node.lost;
                parent.rich |= node.rich;
                parent.end = self.data.text.len() as u32;
            }
        }
    }

    /// The datasets read, each value still open lost, as its text may go on.
    pub(super) fn finish(mut self, budget: &mut Budget) -> Result<Datasets, BudgetExhausted> {
        let mut data = self.data;
        data.cut = self.begun && !self.ended && !self.met;
        for open in self.open.drain(..) {
            match open {
                Open::Data => data.cut = true,
                Open::Node(at) => {
                    let node = &mut data.nodes[at as usize];
                    node.lost = node.kind != Kind::Group;
                    node.cut = true;
                }
                Open::Datasets | Open::Rich(_) | Open::Out => {}
            }
        }
        // A sort's steps are what its nodes were charged, times the few their
        // count's logarithm is.
        let nodes = &mut data.nodes;
        budget.charge_work(nodes.len() as u64)?;
        data.order = (0..nodes.len() as u32).collect();
        (data.order).sort_unstable_by_key(|&at| {
            let node = &nodes[at as usize];
            (node.parent, node.name, at)
        });
        let mut last = None;
        let mut nth = 0;
        for &at in &data.order {
            let node = &mut nodes[at as usize];
            let key = (node.parent, node.name);
            nth = if last == Some(key) { nth + 1 } else { 0 };
            node.nth = nth;
            last = Some(key);
            let (lost, parent) = (node.lost, node.parent);
            if let Some(parent) = nodes.get_mut(parent as usize) {
                parent.lacks |= lost;
            }
        }
        Ok(data)
    }
}

/// What `tag`'s attributes say of a node: its kind, and whether it's nil.
fn says<S: Sink<Fault> + ?Sized>(
    xml: &Xml<'_>,
    tag: &quick_xml::events::BytesStart<'_>,
    sink: &mut S,
) -> (Kind, bool) {
    let data = |name: &[u8]| versioned(name, NAMESPACE);
    let kind = match xml.attribute(tag, b"dataNode", data, sink).as_deref() {
        Some("dataGroup") => Kind::Group,
        Some("dataValue") => Kind::Value,
        _ => match xml.attribute(tag, b"contentType", data, sink).as_deref() {
            None | Some("") => Kind::Unsaid,
            Some(_) => Kind::Value,
        },
    };
    let nil = xml.attribute(tag, b"nil", |name| name == INSTANCE, sink);
    (kind, nil.as_deref() == Some("true"))
}
