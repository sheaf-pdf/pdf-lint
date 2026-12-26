//! Document outline / bookmarks (ISO 32000-2, §12.3.3, Tables 150–152).
//!
//! [`read`] walks a catalog's `/Outlines` doubly-linked hierarchy under
//! [`OUTLINE_DEPTH`](crate::OUTLINE_DEPTH), spending a unit of its budget's
//! work on each item, guarding against sibling and ancestor reference loops
//! while checking signed `/Count` totals against visible descendants.
//! [`write()`] constructs a complete doubly-linked `/Outlines` root and item
//! dictionaries over caller-supplied [`ObjectId`]s, an id given twice refused,
//! as it would make a loop.

use std::collections::HashSet;
use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::ObjectStore;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Str, Unreadable, Value, Why, dict, text};

use crate::action::{self, Action};
use crate::dest::{self, Dest};
use crate::info::Len;
use crate::limits::Caps;
use crate::phases::phase;
use crate::{ByRef, Entries, Fault, telling};

/// Visual style flags on an outline item (`/F`, ISO 32000-2 §12.3.3 Table 152).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct OutlineFlags(u32);

impl OutlineFlags {
    /// No style flags set (`0`).
    pub const NONE: Self = Self(0);
    /// Bit 1 (`1`): display item title in italic.
    pub const ITALIC: Self = Self(1 << 0);
    /// Bit 2 (`2`): display item title in bold.
    pub const BOLD: Self = Self(1 << 1);

    /// Wraps raw `/F` integer bits (preserving any higher bits as PDFium's
    /// `FPDFBookmark_GetStyle` does).
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Raw `/F` integer bits.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Returns `true` if [`Self::ITALIC`] is set.
    #[must_use]
    pub const fn is_italic(self) -> bool {
        (self.0 & Self::ITALIC.0) != 0
    }

    /// Returns `true` if [`Self::BOLD`] is set.
    #[must_use]
    pub const fn is_bold(self) -> bool {
        (self.0 & Self::BOLD.0) != 0
    }

    /// Combines two flag masks.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// One decoded item in the document outline hierarchy (ISO 32000-2 §12.3.3
/// Table 151).
///
/// Its `Debug` implementation reports `title`'s byte length rather than the
/// decoded title text, which may come from an encrypted document.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct OutlineItem {
    /// Indirect object ID of the outline item dictionary, if indirect.
    pub id: Option<ObjectId>,
    /// Decoded `/Title` text (`""` when `/Title` is absent or malformed).
    pub title: String,
    /// Whether child items are expanded by default (`true` unless `/Count < 0`).
    pub open: bool,
    /// Raw `/Count` integer written on the item dictionary, if present.
    pub raw_count: Option<i64>,
    /// Target destination (`/Dest`), if present.
    pub dest: Option<Dest>,
    /// Target action chain (`/A`), if present.
    pub actions: Vec<Action>,
    /// Optional RGB title color (`/C`, components in `0.0..=1.0`).
    pub color: Option<[f32; 3]>,
    /// Title style flags (`/F`).
    pub flags: OutlineFlags,
    /// Associated structure element (`/SE`), if an indirect reference.
    pub struct_elem: Option<ObjectId>,
    /// Direct child outline items in `/First` -> `/Next` order.
    pub children: Vec<OutlineItem>,
}

impl fmt::Debug for OutlineItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutlineItem")
            .field("id", &self.id)
            .field("title", &Len(self.title.len()))
            .field("open", &self.open)
            .field("raw_count", &self.raw_count)
            .field("has_dest", &self.dest.is_some())
            .field("actions", &self.actions.len())
            .field("color", &self.color)
            .field("flags", &self.flags)
            .field("struct_elem", &self.struct_elem)
            .field("children", &self.children.len())
            .finish()
    }
}

impl OutlineItem {
    /// Total number of descendants that are initially visible underneath this
    /// item (`0` if [`Self::open`] is `false` or [`Self::children`] is empty).
    #[must_use]
    pub fn visible_descendants(&self) -> usize {
        if !self.open || self.children.is_empty() {
            return 0;
        }
        self.children
            .iter()
            .map(|child| 1 + child.visible_descendants())
            .sum()
    }
}

/// Hard failure while reading `/Outlines`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An indirect object or encrypted string could not be read. Its words
    /// and its `source()` are the resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// An action chain on an outline item exceeded
    /// [`ACTION_CHAIN`](crate::ACTION_CHAIN).
    #[error("an outline item's /A chain exceeds the configured action_chain limit")]
    ActionTooLong,
    /// The call's budget ran out: its work, by the items read, or its
    /// memory, by the items kept, their titles and their action chains
    /// ([`action::read_chain`]).
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
}

impl From<action::Error> for Error {
    fn from(err: action::Error) -> Self {
        match err {
            action::Error::Unreadable(u) => Self::Unreadable(u),
            action::Error::TooLong => Self::ActionTooLong,
            action::Error::Budget(spent) => Self::Budget(spent),
        }
    }
}

/// Reads the document outline hierarchy from `catalog`'s `/Outlines` entry
/// (ISO 32000-2 §12.3.3).
///
/// Returns `Ok(None)` when `/Outlines` is absent, `null`, a dangling reference,
/// or not a dictionary (emitting [`Fault::OutlineInvalid`] in the last case).
///
/// Each item costs a unit of `budget`'s work, and its size, its title's and its
/// named destination's in memory, beside what its action chain costs
/// ([`action::read_chain`]), for the caller to give back once it lets them go
/// ([`Budget::release_memory`]): a file can name one long string from many
/// items.
///
/// # Errors
///
/// Returns [`Error::Budget`] past what's left of `budget`, so an outline cut
/// short is never given as a whole one, [`Error::ActionTooLong`] for an action
/// chain exceeding [`ACTION_CHAIN`](crate::ACTION_CHAIN), or
/// [`Error::Unreadable`] on reader caps and locked objects/strings.
pub fn read<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<Vec<OutlineItem>>, Error> {
    read_under(objects, catalog, rules, &Caps::DEFAULT, budget, sink)
}

/// [`read`], under `caps`.
pub(crate) fn read_under<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    caps: &Caps,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<Vec<OutlineItem>>, Error> {
    let mut w = Walk {
        objects: &objects,
        rules,
        caps,
        budget,
        sink,
        visited: HashSet::new(),
        items_read: 0,
        capped: false,
    };
    let Some((root_dict, root_id)) =
        w.entries()
            .dict(catalog, None, "Outlines", Fault::OutlineInvalid)?
    else {
        return Ok(None);
    };
    if let Some(id) = root_id {
        w.visited.insert(id);
    }

    let raw_root_count = w.int_entry(root_dict, root_id, "Count")?;
    let (items, visible) = w.read_siblings(root_dict.get(b"First"), root_id, 0)?;

    if w.sink.wants() && !w.capped {
        let expected = i64::try_from(visible).unwrap_or(i64::MAX);
        if let Some(c) = raw_root_count {
            if c < 0 || c != expected {
                w.say(
                    root_id,
                    root_dict.get(b"Count").and_then(Object::at),
                    Fault::OutlineCount {
                        count: Some(c),
                        expected,
                    },
                );
            }
        } else if !items.is_empty() && dict_has_non_null(root_dict, b"Count") {
            w.say(
                root_id,
                root_dict.get(b"Count").and_then(Object::at),
                Fault::OutlineCount {
                    count: None,
                    expected,
                },
            );
        }
    }

    phase!(DEBUG, "outlines::read", items = w.items_read);
    Ok(Some(items))
}

fn dict_has_non_null(dict: &Dict, key: &[u8]) -> bool {
    dict.get(key).is_some_and(|o| !o.is_null())
}

struct Walk<'a, 's, R, S: ?Sized> {
    objects: &'a R,
    rules: Rules,
    caps: &'a Caps,
    /// The call's, a unit of its work each item read, and what its actions
    /// cost.
    budget: &'a mut Budget,
    sink: &'s mut S,
    visited: HashSet<ObjectId>,
    items_read: usize,
    capped: bool,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Walk<'_, '_, R, S> {
    fn say(&mut self, id: Option<ObjectId>, at: Option<Span>, fault: Fault) {
        if self.sink.wants() {
            self.sink.fault(Place::new(id, at), fault);
        }
    }

    fn read_siblings(
        &mut self,
        first: Option<&'o Object>,
        parent_id: Option<ObjectId>,
        depth: usize,
    ) -> Result<(Vec<OutlineItem>, usize), Error> {
        let Some(mut cursor) = first else {
            return Ok((Vec::new(), 0));
        };
        if depth >= self.caps.outline_depth {
            self.capped = true;
            self.say(parent_id, cursor.at(), Fault::OutlineTooDeep);
            return Ok((Vec::new(), 0));
        }

        let mut items = Vec::new();
        let mut visible_total = 0usize;

        loop {
            self.budget.charge_work(1)?;
            // An item's dictionary, as `GetDictFor` reads `/First` and
            // `/Next` by PDFium's rules: through two references.
            let item = self
                .entries()
                .dict_of(cursor, parent_id, Fault::OutlineInvalid)?;
            let Some((dict, item_id)) = item else {
                break;
            };
            if let Some(id) = item_id
                && !self.visited.insert(id)
            {
                self.say(parent_id, cursor.at(), Fault::OutlineCycle { id });
                break;
            }

            self.items_read += 1;
            let (item, item_visible_under) = self.read_item(dict, item_id, depth)?;
            visible_total += 1 + if item.open { item_visible_under } else { 0 };
            items.push(item);

            match dict.get(b"Next") {
                Some(next) => cursor = next,
                None => break,
            }
        }

        Ok((items, visible_total))
    }

    fn read_item(
        &mut self,
        dict: &'o Dict,
        id: Option<ObjectId>,
        depth: usize,
    ) -> Result<(OutlineItem, usize), Error> {
        // A string through one reference by PDFium's rules
        // (`GetDirectObjectFor`), as `CPDF_Bookmark::GetTitle` reads it, a
        // name no title; the chain by ISO's.
        let title = match self.entries().entry(dict, id, "Title")? {
            Some(found) => match found.object.value() {
                Value::String(Str::Bytes(bytes), _) => text::decode_str(bytes, self.rules),
                Value::String(Str::Encrypted(_), _) => {
                    let oid = found.owner.unwrap_or(ObjectId::new(0, 0));
                    return Err(Error::Unreadable(Unreadable::new(
                        oid,
                        Why::Locked,
                        format!("{oid} R holds /Title as ciphertext: it takes a password"),
                    )));
                }
                Value::Null => {
                    self.say(
                        id,
                        dict.get(b"Title").and_then(Object::at),
                        Fault::OutlineInvalid,
                    );
                    String::new()
                }
                _ => {
                    let wrong = Fault::OutlineWrongType { key: "Title" };
                    self.say(found.owner, found.object.at(), wrong);
                    String::new()
                }
            },
            None => {
                self.say(
                    id,
                    dict.get(b"Title").and_then(Object::at),
                    Fault::OutlineInvalid,
                );
                String::new()
            }
        };

        let raw_count = self.int_entry(dict, id, "Count")?;
        let has_dest = dict_has_non_null(dict, b"Dest");
        let has_a = dict_has_non_null(dict, b"A");
        if has_dest && has_a {
            self.say(id, None, Fault::OutlineBothDestAndAction);
        }
        let dest = match dict.get(b"Dest") {
            Some(raw) => dest::read(ByRef(self.objects), raw, id, true, self.rules, self.sink)?,
            None => None,
        };
        let named = match &dest {
            Some(Dest::Named { name, .. }) => name.len(),
            Some(Dest::Explicit(_)) | None => 0,
        };
        self.budget
            .charge_memory(size_of::<OutlineItem>() + title.len() + named)?;
        // `/A` through its chain by ISO's rules, and by PDFium's as
        // `GetDictFor` reads it, which the chain's reader does.
        let actions = match dict.get(b"A") {
            Some(raw) => action::read_chain_under(
                ByRef(self.objects),
                raw,
                id,
                self.rules,
                self.caps,
                self.budget,
                self.sink,
            )?,
            None => Vec::new(),
        };
        let color = self.color_entry(dict, id)?;
        let flags = self
            .int_entry(dict, id, "F")?
            .map_or(OutlineFlags::NONE, |v| OutlineFlags::from_bits(v as u32));
        let struct_elem = match dict.get(b"SE") {
            Some(raw) => match raw.as_reference() {
                Some(se) => Some(se),
                None if !raw.is_null() => {
                    self.say(id, raw.at(), Fault::OutlineWrongType { key: "SE" });
                    None
                }
                None => None,
            },
            None => None,
        };

        let (children, child_visible) = self.read_siblings(dict.get(b"First"), id, depth + 1)?;
        let open = !raw_count.is_some_and(|c| c < 0);

        if self.sink.wants() && !self.capped {
            if children.is_empty() {
                if let Some(c) = raw_count
                    && c != 0
                {
                    self.say(
                        id,
                        dict.get(b"Count").and_then(Object::at),
                        Fault::OutlineCount {
                            count: Some(c),
                            expected: 0,
                        },
                    );
                }
            } else {
                let vis_i64 = i64::try_from(child_visible).unwrap_or(i64::MAX);
                let expected = if open { vis_i64 } else { -vis_i64 };
                if raw_count != Some(expected) {
                    self.say(
                        id,
                        dict.get(b"Count").and_then(Object::at),
                        Fault::OutlineCount {
                            count: raw_count,
                            expected,
                        },
                    );
                }
            }
        }

        let visible_under = if open { child_visible } else { 0 };
        Ok((
            OutlineItem {
                id,
                title,
                open,
                raw_count,
                dest,
                actions,
                color,
                flags,
                struct_elem,
                children,
            },
            visible_under,
        ))
    }

    /// The entries of the dictionaries the walk reads, through `access`.
    fn entries(&mut self) -> Entries<'_, ByRef<'_, R>, S> {
        Entries {
            objects: ByRef(self.objects),
            rules: self.rules,
            sink: &mut *self.sink,
        }
    }

    /// `key` as an integer (`GetIntegerFor` by PDFium's rules).
    fn int_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<i64>, Unreadable> {
        let wrong = Fault::OutlineWrongType { key };
        Ok(self
            .entries()
            .integer(dict, within, key, wrong)?
            .map(i64::from))
    }

    /// `/C`, three numbers each from 0 to 1 (an array through one reference
    /// by PDFium's rules, `GetArrayFor`, of exactly three); none, and told,
    /// where it isn't.
    fn color_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Option<[f32; 3]>, Unreadable> {
        let wrong = Fault::OutlineWrongType { key: "C" };
        let rules = self.rules;
        let read = {
            let mut sink = telling(&mut *self.sink, Some(wrong));
            let objects = ByRef(self.objects);
            access::numbers_for_with::<3, _, _>(objects, dict, within, b"C", rules, &mut sink)?
        };
        let Some(numbers) = read else {
            return Ok(None);
        };
        let rgb = numbers.map(|v| v as f32);
        let out = rgb
            .iter()
            .position(|v| !v.is_finite() || !(0.0..=1.0).contains(v));
        if let Some(out) = out {
            if self.sink.wants() {
                // Told at the component, in the array: found again, quietly,
                // as the read found it.
                let objects = ByRef(self.objects);
                let found = access::array_for_with(objects, dict, within, b"C", rules, &mut ());
                let (owner, at) = match found {
                    Ok(Some((items, owner, _))) => (owner, items.get(out).and_then(Object::at)),
                    _ => (within, dict.get(b"C").and_then(Object::at)),
                };
                self.say(owner, at, wrong);
            }
            return Ok(None);
        }
        Ok(Some(rgb))
    }
}

/// Target navigation entry for an [`OutlineNode`] builder.
///
/// Exhaustive on purpose: an outline item goes where its `/Dest` or its
/// `/A` says, the two ways ISO 32000-2 §12.3.3 gives it.
#[derive(Clone, PartialEq)]
pub enum OutlineTarget {
    /// `/Dest`: jump to an explicit or named destination.
    Dest(Dest),
    /// `/A`: execute an action dictionary (e.g. `/S /URI`).
    Action(Dict),
}

impl fmt::Debug for OutlineTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dest(d) => f.debug_tuple("Dest").field(d).finish(),
            Self::Action(d) => f.debug_struct("Action").field("entries", &d.len()).finish(),
        }
    }
}

/// An outline item to serialize via [`write()`].
///
/// Its `Debug` implementation reports `title`'s byte length rather than raw text.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct OutlineNode {
    /// Bookmark `/Title`.
    pub title: String,
    /// Whether child items start expanded (`true` by default).
    pub open: bool,
    /// Optional `/Dest` or `/A` target.
    pub target: Option<OutlineTarget>,
    /// Optional `/C` RGB color (`0.0..=1.0`).
    pub color: Option<[f32; 3]>,
    /// `/F` style flags.
    pub flags: OutlineFlags,
    /// Optional `/SE` structure element reference.
    pub struct_elem: Option<ObjectId>,
    /// Child outline items.
    pub children: Vec<OutlineNode>,
}

impl fmt::Debug for OutlineNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutlineNode")
            .field("title", &Len(self.title.len()))
            .field("open", &self.open)
            .field("target", &self.target)
            .field("color", &self.color)
            .field("flags", &self.flags)
            .field("struct_elem", &self.struct_elem)
            .field("children", &self.children.len())
            .finish()
    }
}

impl OutlineNode {
    /// Creates an expanded outline node with `title` and no children.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            open: true,
            target: None,
            color: None,
            flags: OutlineFlags::NONE,
            struct_elem: None,
            children: Vec::new(),
        }
    }

    /// Sets a `/Dest` destination target.
    #[must_use]
    pub fn with_dest(mut self, dest: Dest) -> Self {
        self.target = Some(OutlineTarget::Dest(dest));
        self
    }

    /// Sets a `/S /URI` action target.
    #[must_use]
    pub fn with_uri(mut self, uri: impl AsRef<[u8]>) -> Self {
        self.target = Some(OutlineTarget::Action(dict! {
            "Type" => Object::name("Action"),
            "S" => Object::name("URI"),
            "URI" => Object::bytes(uri.as_ref()),
        }));
        self
    }

    /// Marks this node's children collapsed (`open = false`).
    #[must_use]
    pub const fn closed(mut self) -> Self {
        self.open = false;
        self
    }

    /// Sets RGB title color (`0.0..=1.0`).
    #[must_use]
    pub const fn with_color(mut self, rgb: [f32; 3]) -> Self {
        self.color = Some(rgb);
        self
    }

    /// Sets `/F` style flags.
    #[must_use]
    pub const fn with_flags(mut self, flags: OutlineFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Appends child outline nodes.
    #[must_use]
    pub fn with_children(mut self, children: impl IntoIterator<Item = OutlineNode>) -> Self {
        self.children.extend(children);
        self
    }
}

/// Output of [`write()`]: the `/Outlines` root ID and every dictionary to insert
/// into a document.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct WrittenOutlines {
    /// Indirect object ID of the `/Type /Outlines` root dictionary (wire to
    /// catalog `/Outlines`).
    pub root: ObjectId,
    /// `(id, dict)` pairs for the `/Outlines` root and all outline items.
    pub nodes: Vec<(ObjectId, Dict)>,
}

/// Reason [`write()`] refused an outline tree.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// Tree depth exceeded [`OUTLINE_DEPTH`](crate::OUTLINE_DEPTH).
    #[error("the outline tree exceeds OUTLINE_DEPTH ({max})")]
    TooDeep {
        /// The depth limit.
        max: usize,
    },
    /// An RGB component in `/C` is non-finite or outside `0.0..=1.0`.
    #[error("an outline item's /C RGB component is outside 0.0..=1.0")]
    InvalidColor,
    /// `next_id` returned a duplicate [`ObjectId`].
    #[error("the ObjectId allocator returned {id} R twice")]
    DuplicateId {
        /// Repeated ID.
        id: ObjectId,
    },
}

/// Builds a doubly-linked `/Outlines` dictionary hierarchy from `items`.
///
/// # Errors
///
/// Returns [`WriteError`] if `items` nest deeper than
/// [`OUTLINE_DEPTH`](crate::OUTLINE_DEPTH), contain an invalid RGB color, or
/// `next_id` yields a duplicate [`ObjectId`], which would make the items'
/// links a loop. `items` own their children, so they hold no loop of their
/// own, and every item is written.
pub fn write(
    items: &[OutlineNode],
    next_id: impl FnMut() -> ObjectId,
) -> Result<WrittenOutlines, WriteError> {
    write_under(items, &Caps::DEFAULT, next_id)
}

/// Writes `items` as the document outline of the document whose catalog is
/// object `catalog` in `store`, and gives its root's number: each node
/// [`write()`] makes an object of its own, numbered by `store` in the order
/// it makes them, and the catalog's `/Outlines` the root, in place of any it
/// named, which is left as it was, named by nothing (ISO 32000-2, 12.3.3).
///
/// The catalog is read whole at its number by the read triage (pdf-objects'
/// [`store::dict_at`](pdf_objects::store::dict_at)), before anything's put,
/// and put back whole, changed.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_semantics::outlines::{self, OutlineNode};
/// use pdf_semantics::pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_semantics::pdf_objects::{Object, ObjectId, dict};
///
/// let catalog = ObjectId::new(1, 0);
/// let file = BTreeMap::from([(catalog, Object::from(dict! { "Type" => Object::name("Catalog") }))]);
/// let mut store = Overlay::new(&file, 1);
/// let root = outlines::set(&mut store, catalog, &[OutlineNode::new("Chapter 1")]).unwrap();
/// let written = store.lookup(catalog).unwrap().unwrap().as_dict().unwrap();
/// assert_eq!(written.get(b"Outlines"), Some(&Object::from(root)));
/// // The root and its item, numbered in that order, and the catalog.
/// let puts: Vec<ObjectId> = store.into_puts().into_keys().collect();
/// assert_eq!(puts, [catalog, ObjectId::new(2, 0), ObjectId::new(3, 0)]);
/// ```
///
/// # Errors
///
/// With nothing put: [`Error::NoCatalog`](crate::Error::NoCatalog) where
/// object `catalog` holds no dictionary, or one the file damaged;
/// [`Error::Unreadable`](crate::Error::Unreadable) where it doesn't read for
/// the caller's reason; and
/// [`Error::OutlinesWrite`](crate::Error::OutlinesWrite) where [`write()`]
/// refuses `items`.
pub fn set<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    items: &[OutlineNode],
) -> Result<ObjectId, crate::Error> {
    let mut object = crate::catalog_object(&*store, catalog)?;
    let written = write(items, || store.reserve())?;
    for (id, node) in written.nodes {
        store.put(id, Object::from(node));
    }
    crate::set_in(&mut object, "Outlines", written.root);
    store.put(catalog, object);
    Ok(written.root)
}

/// [`write()`], under `caps`.
pub(crate) fn write_under(
    items: &[OutlineNode],
    caps: &Caps,
    mut next_id: impl FnMut() -> ObjectId,
) -> Result<WrittenOutlines, WriteError> {
    let mut seen = HashSet::new();
    let mut alloc = || {
        let id = next_id();
        if !seen.insert(id) {
            return Err(WriteError::DuplicateId { id });
        }
        Ok(id)
    };

    let root = alloc()?;
    let mut out = Vec::new();
    let root_slot = out.len();
    out.push((root, Dict::new()));

    let (first_last, visible) = write_siblings(items, root, 0, caps, &mut alloc, &mut out)?;

    let mut root_dict = dict! {
        "Type" => Object::name("Outlines"),
    };
    if let Some((first, last)) = first_last {
        root_dict.set("First", first);
        root_dict.set("Last", last);
        root_dict.set("Count", i64::try_from(visible).unwrap_or(i64::MAX));
    }
    out[root_slot].1 = root_dict;

    Ok(WrittenOutlines { root, nodes: out })
}

fn write_siblings(
    items: &[OutlineNode],
    parent: ObjectId,
    depth: usize,
    caps: &Caps,
    alloc: &mut impl FnMut() -> Result<ObjectId, WriteError>,
    out: &mut Vec<(ObjectId, Dict)>,
) -> Result<(Option<(ObjectId, ObjectId)>, usize), WriteError> {
    if items.is_empty() {
        return Ok((None, 0));
    }
    if depth >= caps.outline_depth {
        return Err(WriteError::TooDeep {
            max: caps.outline_depth,
        });
    }

    let mut ids = Vec::with_capacity(items.len());
    let mut slots = Vec::with_capacity(items.len());
    for _ in items {
        let id = alloc()?;
        ids.push(id);
        slots.push(out.len());
        out.push((id, Dict::new()));
    }

    let mut total_visible = 0usize;
    for (idx, node) in items.iter().enumerate() {
        let id = ids[idx];
        let (child_fl, child_vis) =
            write_siblings(&node.children, id, depth + 1, caps, alloc, out)?;

        let mut d = dict! {
            "Title" => Object::text(&node.title),
            "Parent" => parent,
        };
        if idx > 0 {
            d.set("Prev", ids[idx - 1]);
        }
        if idx + 1 < ids.len() {
            d.set("Next", ids[idx + 1]);
        }
        if let Some((c_first, c_last)) = child_fl {
            d.set("First", c_first);
            d.set("Last", c_last);
            let vis_i64 = i64::try_from(child_vis).unwrap_or(i64::MAX);
            d.set("Count", if node.open { vis_i64 } else { -vis_i64 });
        }
        match &node.target {
            Some(OutlineTarget::Dest(dest)) => {
                d.set("Dest", dest_to_object(dest));
            }
            Some(OutlineTarget::Action(act)) => {
                d.set("A", act.clone());
            }
            None => {}
        }
        if let Some([r, g, b]) = node.color {
            if ![r, g, b]
                .iter()
                .all(|c| c.is_finite() && (0.0..=1.0).contains(c))
            {
                return Err(WriteError::InvalidColor);
            }
            d.set(
                "C",
                vec![
                    Object::from(f64::from(r)),
                    Object::from(f64::from(g)),
                    Object::from(f64::from(b)),
                ],
            );
        }
        if node.flags.bits() != 0 {
            d.set("F", i64::from(node.flags.bits()));
        }
        if let Some(se) = node.struct_elem {
            d.set("SE", se);
        }

        out[slots[idx]].1 = d;
        total_visible += 1 + if node.open { child_vis } else { 0 };
    }

    Ok((ids.first().copied().zip(ids.last().copied()), total_visible))
}

pub(crate) fn dest_to_object(dest: &Dest) -> Object {
    use crate::dest::{DestFit, DestNameKind, PageTarget};

    match dest {
        Dest::Named { name, kind } => match kind {
            DestNameKind::ByteString => Object::bytes(name.as_slice()),
            DestNameKind::Name => Object::name(name.as_slice()),
        },
        Dest::Explicit(exp) => {
            let page_obj = match exp.page {
                PageTarget::PageRef(id) => Object::from(id),
                PageTarget::PageIndex(idx) => Object::from(i64::try_from(idx).unwrap_or(0)),
            };
            let opt = |v: Option<f32>| v.map_or_else(Object::null, |n| Object::from(f64::from(n)));
            let mut arr = vec![page_obj];
            match exp.fit {
                DestFit::XYZ { left, top, zoom } => {
                    arr.push(Object::name("XYZ"));
                    arr.push(opt(left));
                    arr.push(opt(top));
                    arr.push(opt(zoom));
                }
                DestFit::Fit | DestFit::Unknown => arr.push(Object::name("Fit")),
                DestFit::FitH { top } => {
                    arr.push(Object::name("FitH"));
                    arr.push(opt(top));
                }
                DestFit::FitV { left } => {
                    arr.push(Object::name("FitV"));
                    arr.push(opt(left));
                }
                DestFit::FitR {
                    left,
                    bottom,
                    right,
                    top,
                } => {
                    arr.push(Object::name("FitR"));
                    arr.push(Object::from(f64::from(left)));
                    arr.push(Object::from(f64::from(bottom)));
                    arr.push(Object::from(f64::from(right)));
                    arr.push(Object::from(f64::from(top)));
                }
                DestFit::FitB => arr.push(Object::name("FitB")),
                DestFit::FitBH { top } => {
                    arr.push(Object::name("FitBH"));
                    arr.push(opt(top));
                }
                DestFit::FitBV { left } => {
                    arr.push(Object::name("FitBV"));
                    arr.push(opt(left));
                }
            }
            Object::from(arr)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::pdf_tokenizer::Rules;
    use pdf_objects::{Object, ObjectId, dict};

    use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
    use pdf_objects::parse::Parser;

    use super::{Error, OutlineFlags, OutlineItem, OutlineNode, WriteError, read, write};
    use crate::Fault;
    use crate::dest::{Dest, DestFit, ExplicitDest, PageTarget};
    use crate::tests::spends;

    #[test]
    fn round_trip_outlines_and_debug_hygiene() {
        let p1 = ObjectId::new(1, 0);
        let p2 = ObjectId::new(2, 0);
        let tree = vec![
            OutlineNode::new("Confidential Executive Summary")
                .with_dest(Dest::fit(p1))
                .with_color([0.25, 0.5, 1.0])
                .with_flags(OutlineFlags::BOLD.union(OutlineFlags::ITALIC))
                .with_children([
                    OutlineNode::new("Section 1.1").with_dest(Dest::xyz(
                        p1,
                        Some(0.0),
                        Some(720.0),
                        None,
                    )),
                    OutlineNode::new("Section 1.2")
                        .closed()
                        .with_children([OutlineNode::new("Hidden Leaf").with_dest(Dest::fit(p2))]),
                ]),
            OutlineNode::new("External Reference").with_uri("https://secret.example/report"),
        ];

        let mut next = 10u32;
        let written = write(&tree, || {
            let id = ObjectId::new(next, 0);
            next += 1;
            id
        })
        .unwrap();

        let mut objects: BTreeMap<ObjectId, Object> = written
            .nodes
            .into_iter()
            .map(|(id, d)| (id, Object::from(d)))
            .collect();
        let catalog = dict! { "Outlines" => written.root };
        objects.insert(p1, Object::from(dict! { "Type" => Object::name("Page") }));
        objects.insert(p2, Object::from(dict! { "Type" => Object::name("Page") }));

        let mut faults = Vec::new();
        let decoded = read(
            &objects,
            &catalog,
            Rules::Iso,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap()
        .unwrap();
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].title, "Confidential Executive Summary");
        assert!(decoded[0].open);
        assert_eq!(decoded[0].visible_descendants(), 2);
        assert_eq!(decoded[0].raw_count, Some(2));
        assert!(decoded[0].flags.is_bold() && decoded[0].flags.is_italic());
        assert_eq!(decoded[0].color, Some([0.25, 0.5, 1.0]));
        assert!(!decoded[0].children[1].open);
        assert_eq!(decoded[0].children[1].raw_count, Some(-1));

        // A `Debug` is bounded: a title or a URI past 64 bytes never whole.
        let long = crate::hygiene::long();
        let mut item = decoded[0].clone();
        item.title.clone_from(&long);
        let node = OutlineNode::new(&long).with_uri(&long);
        crate::hygiene::bounded("an outline", &format!("{item:?} {node:?}"));
    }

    #[test]
    fn cyclic_siblings_and_bad_counts_terminate_and_report_faults() {
        let root_id = ObjectId::new(10, 0);
        let a_id = ObjectId::new(11, 0);
        let b_id = ObjectId::new(12, 0);
        let objects = BTreeMap::from([
            (
                root_id,
                Object::from(dict! {
                    "First" => a_id,
                    "Last" => b_id,
                    "Count" => 99,
                }),
            ),
            (
                a_id,
                Object::from(dict! {
                    "Title" => Object::text("A"),
                    "Next" => b_id,
                    "Count" => 3,
                }),
            ),
            (
                b_id,
                Object::from(dict! {
                    "Title" => Object::text("B"),
                    "Next" => a_id,
                }),
            ),
        ]);
        let catalog = dict! { "Outlines" => root_id };
        let mut faults = Vec::new();
        let items: Vec<OutlineItem> = read(
            &objects,
            &catalog,
            Rules::Pdfium,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap()
        .unwrap();
        assert_eq!(items.len(), 2);
        assert!(
            faults
                .iter()
                .any(|(_, f)| matches!(f, Fault::OutlineCycle { id } if *id == a_id))
        );
        assert!(
            faults
                .iter()
                .any(|(_, f)| matches!(f, Fault::OutlineCount { .. }))
        );
    }

    /// Each item read spends a unit of the budget's work: past what's
    /// left, the walk stops where it is and says so, once, and the counts
    /// aren't checked, as past a cap; what's left is the caller's.
    #[test]
    fn items_spend_the_budgets_work_and_stop_where_it_runs_out() {
        let (root, a, b, c) = (
            ObjectId::new(10, 0),
            ObjectId::new(11, 0),
            ObjectId::new(12, 0),
            ObjectId::new(13, 0),
        );
        let objects = BTreeMap::from([
            (
                root,
                Object::from(dict! { "First" => a, "Last" => b, "Count" => 9 }),
            ),
            (
                a,
                Object::from(dict! {
                    "Title" => Object::text("A"),
                    "Next" => b,
                    "First" => c,
                    "Last" => c,
                    "Count" => 1,
                }),
            ),
            (
                b,
                Object::from(dict! { "Title" => Object::text("B"), "Prev" => a }),
            ),
            (
                c,
                Object::from(dict! { "Title" => Object::text("C"), "Parent" => a }),
            ),
        ]);
        let catalog = dict! { "Outlines" => root };
        let with = |work| {
            let mut budget = Bounds::DEFAULT.with_work(work).budget();
            let mut faults = Vec::new();
            let items = read(&objects, &catalog, Rules::Iso, &mut budget, &mut faults);
            let titles = |items: &[OutlineItem]| -> Vec<String> {
                let mut titles = Vec::new();
                for item in items {
                    titles.push(item.title.clone());
                    titles.extend(item.children.iter().map(|child| child.title.clone()));
                }
                titles
            };
            let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
            (
                items.map(|items| titles(&items.unwrap())),
                faults,
                budget.work_used(),
            )
        };
        let (all, faults, used) = with(4);
        assert_eq!(
            (all.unwrap(), used),
            (vec!["A".into(), "C".into(), "B".into()], 3)
        );
        assert!(
            faults
                .iter()
                .any(|f| matches!(f, Fault::OutlineCount { .. }))
        );
        let (all, exactly, _) = with(3);
        assert_eq!((all.unwrap().len(), exactly), (3, faults), "exactly enough");
        // Fewer than its items is the call's error, not a part of it.
        for work in [0, 1, 2] {
            let (cut, _, used) = with(work);
            let Err(Error::Budget(BudgetExhausted::Work { limit, .. })) = cut else {
                panic!("{work}: {cut:?}");
            };
            assert_eq!((limit, used), (work, work));
        }
    }

    /// One long title that many items share is charged for each of them, and
    /// so is a named destination's name.
    #[test]
    fn a_title_many_items_share_is_charged_for_each() {
        let id = |number| ObjectId::new(number, 0);
        let (items, long) = (20u32, 5000);
        let mut objects = BTreeMap::from([
            (id(4), Object::text(&"a".repeat(long))),
            (id(5), Object::from(dict! { "First" => id(10) })),
        ]);
        for n in 0..items {
            let mut item = dict! { "Title" => id(4), "Dest" => id(4) };
            if n + 1 < items {
                item.set("Next", id(11 + n));
            }
            objects.insert(id(10 + n), Object::from(item));
        }
        let catalog = dict! { "Outlines" => id(5) };
        for rules in [Rules::Pdfium, Rules::Iso] {
            spends(items as usize * 2 * long, |budget| {
                read(&objects, &catalog, rules, budget, &mut ())
            });
        }
    }

    /// An outline is read [`OUTLINE_DEPTH`](crate::OUTLINE_DEPTH) levels
    /// deep: an item at the deepest is read, one below it isn't, and the
    /// reader says so once.
    #[test]
    fn an_outline_is_read_as_deep_as_outline_depth_and_no_deeper() {
        let read_deep = |levels: u32| {
            let id = |n: u32| ObjectId::new(n, 0);
            let mut objects = BTreeMap::new();
            objects.insert(
                id(1),
                Object::from(dict! { "First" => id(2), "Last" => id(2) }),
            );
            for n in 2..levels + 2 {
                let mut item = dict! { "Title" => Object::text("x"), "Parent" => id(n - 1) };
                if n < levels + 1 {
                    item.set("First", id(n + 1));
                    item.set("Last", id(n + 1));
                }
                objects.insert(id(n), Object::from(item));
            }
            let catalog = dict! { "Outlines" => id(1) };
            let mut faults = Vec::new();
            let items = read(
                &objects,
                &catalog,
                Rules::Iso,
                &mut Budget::default(),
                &mut faults,
            )
            .unwrap()
            .unwrap();
            let (mut deep, mut at) = (0, &items);
            while let Some(first) = at.first() {
                deep += 1;
                at = &first.children;
            }
            let told = faults
                .iter()
                .filter(|(_, f)| *f == Fault::OutlineTooDeep)
                .count();
            (deep, told)
        };
        let most = u32::try_from(crate::OUTLINE_DEPTH).unwrap();
        assert_eq!(read_deep(most), (most, 0));
        assert_eq!(read_deep(most + 1), (most, 1));
    }

    /// The writer writes every item, however many, and refuses a tree past
    /// its depth or an id given twice, which would make a loop.
    #[test]
    fn the_writer_has_no_count_of_items_and_refuses_a_loop() {
        let many: Vec<OutlineNode> = (0..1000).map(|n| OutlineNode::new(n.to_string())).collect();
        let mut next = 1u32;
        let written = write(&many, || {
            next += 1;
            ObjectId::new(next, 0)
        })
        .unwrap();
        assert_eq!(written.nodes.len(), 1001);

        let mut deep = OutlineNode::new("leaf");
        for _ in 0..crate::OUTLINE_DEPTH {
            deep = OutlineNode::new("node").with_children([deep]);
        }
        let mut next = 1u32;
        let refused = write(&[deep], || {
            next += 1;
            ObjectId::new(next, 0)
        });
        assert_eq!(
            refused.unwrap_err(),
            WriteError::TooDeep {
                max: crate::OUTLINE_DEPTH
            }
        );

        let pair = [OutlineNode::new("a"), OutlineNode::new("b")];
        let mut ids = [1, 2, 2].into_iter();
        let looped = write(&pair, || ObjectId::new(ids.next().unwrap(), 0));
        assert_eq!(
            looped.unwrap_err(),
            WriteError::DuplicateId {
                id: ObjectId::new(2, 0)
            }
        );
    }

    /// An item's FitR destination is written with its four numbers in their
    /// places, a rectangle inverted too, and read back as it was given, by
    /// either rules.
    #[test]
    fn a_fit_r_dest_is_written_as_given_and_reads_back() {
        let page = ObjectId::new(1, 0);
        let dest = Dest::Explicit(ExplicitDest {
            page: PageTarget::PageRef(page),
            fit: DestFit::FitR {
                left: 100.0,
                bottom: 200.0,
                right: 10.0,
                top: 20.0,
            },
        });
        let tree = [OutlineNode::new("FitR").with_dest(dest.clone())];
        let mut next = 10u32;
        let written = write(&tree, || {
            let id = ObjectId::new(next, 0);
            next += 1;
            id
        })
        .unwrap();

        let item = written
            .nodes
            .iter()
            .find_map(|(_, d)| d.get(b"Dest"))
            .unwrap();
        let arr = item.as_array().unwrap();
        assert_eq!(arr[0].as_reference(), Some(page));
        assert_eq!(arr[1].as_name(), Some(&b"FitR"[..]));
        let numbers: Vec<_> = arr[2..].iter().map(Object::as_number).collect();
        assert_eq!(numbers, [Some(100.0), Some(200.0), Some(10.0), Some(20.0)]);

        let mut objects: BTreeMap<ObjectId, Object> = written
            .nodes
            .into_iter()
            .map(|(id, d)| (id, Object::from(d)))
            .collect();
        objects.insert(page, Object::from(dict! { "Type" => Object::name("Page") }));
        let catalog = dict! { "Outlines" => written.root };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut faults = Vec::new();
            let items = read(
                &objects,
                &catalog,
                rules,
                &mut Budget::default(),
                &mut faults,
            )
            .unwrap()
            .unwrap();
            assert!(faults.is_empty(), "{rules:?}: {faults:?}");
            assert_eq!(items[0].dest.as_ref(), Some(&dest), "{rules:?}");
        }
    }

    /// A `/C` with a component out of 0 to 1 is none, told at the component
    /// in the object that holds the array, by either rules.
    #[test]
    fn a_color_out_of_range_is_told_at_its_component() {
        let id = |number| ObjectId::new(number, 0);
        let parsed = |text: &str| Parser::at(text.as_bytes(), 0).value(&mut ()).unwrap();
        let item = "<< /Title (A) /C [0 1.5 0] >>";
        let array = "[0 0 -1]";
        let shapes = [
            (item, None, (11, "1.5")),
            ("<< /Title (A) /C 12 0 R >>", Some(array), (12, "-1")),
        ];
        for (item, color, (holder, component)) in shapes {
            let mut objects = BTreeMap::from([
                (id(10), parsed("<< /First 11 0 R /Last 11 0 R >>")),
                (id(11), parsed(item)),
            ]);
            objects.extend(color.map(|color| (id(12), parsed(color))));
            let held = color.unwrap_or(item);
            let catalog = dict! { "Outlines" => id(10) };
            for rules in [Rules::Iso, Rules::Pdfium] {
                let mut faults = Vec::new();
                let budget = &mut Budget::default();
                let items = read(&objects, &catalog, rules, budget, &mut faults);
                let items = items.unwrap().unwrap();
                assert_eq!(items[0].color, None);
                let [(place, fault)] = &faults[..] else {
                    panic!("{faults:?}");
                };
                assert_eq!(*fault, Fault::OutlineWrongType { key: "C" });
                assert_eq!(place.object, Some(id(holder)), "{rules:?}");
                let at = place.at().unwrap();
                assert_eq!(&held[at.start()..at.end()], component, "{rules:?}");
            }
        }
    }
}
