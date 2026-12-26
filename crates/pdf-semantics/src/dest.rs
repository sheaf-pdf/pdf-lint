//! Explicit and named destinations (ISO 32000-2, 12.3.2).
//!
//! A destination names a page in a document and how to fit or position it in a
//! viewer window (Table 149). It can be written directly as an explicit array
//! (`[page /Fit ...]`) or indirectly by name—either as a byte string looked up
//! in the catalog's `/Names/Dests` name tree (PDF 1.2+) or as a `/` name looked
//! up in the legacy `/Dests` dictionary (PDF 1.1).
//!
//! Under [`Rules::Iso`], string names resolve only in `/Names/Dests`, `/` names
//! resolve only in `/Dests`, and local destinations must reference their target
//! page by an indirect `ObjectId`. Under [`Rules::Pdfium`] (as of
//! chromium/8152), named destinations fall back across `/Names/Dests` and
//! `/Dests` regardless of whether they were written as a string or a name
//! ([`Fault::DestCrossResolved`]), and 0-based integer page indices in local
//! destinations resolve to that page slot ([`Fault::DestIntegerPage`]).

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Str, Unreadable, Value, Why};

use crate::fault::Fault;
use crate::info::Len;
use crate::pages::Pages;
use crate::phases::phase;
use crate::tree;
use crate::{ByRef, Entries, telling};

/// Target page of an explicit destination array (ISO 32000-2, 12.3.2.2, Table
/// 149).
///
/// Exhaustive on purpose: a destination array's first element is either an
/// indirect page object reference (local destinations) or a 0-based page index
/// (remote `/GoToR` destinations, and tolerated for local destinations under
/// `Rules::Pdfium`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageTarget {
    /// Indirect object ID of the target `/Page` dictionary.
    PageRef(ObjectId),
    /// Zero-based page index (`0..page_count`).
    PageIndex(usize),
}

/// View magnification and scroll fit mode of an explicit destination (ISO
/// 32000-2, 12.3.2.2, Table 149).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub enum DestFit {
    /// `[page /XYZ left top zoom]`: position `(left, top)` at the upper-left
    /// corner with magnification `zoom` (`None` or `0` retains the current
    /// value).
    XYZ {
        /// Horizontal coordinate `left` (`None` when `null`).
        left: Option<f32>,
        /// Vertical coordinate `top` (`None` when `null`).
        top: Option<f32>,
        /// Magnification factor `zoom` (`None` when `null` or `0`).
        zoom: Option<f32>,
    },
    /// `[page /Fit]`: fit the entire page within the window.
    #[default]
    Fit,
    /// `[page /FitH top]`: fit the page width, positioning `top` at the top
    /// edge.
    FitH {
        /// Vertical coordinate `top` (`None` when `null`).
        top: Option<f32>,
    },
    /// `[page /FitV left]`: fit the page height, positioning `left` at the left
    /// edge.
    FitV {
        /// Horizontal coordinate `left` (`None` when `null`).
        left: Option<f32>,
    },
    /// `[page /FitR left bottom right top]`: fit the rectangle its four
    /// numbers give. Each is held as the array writes it, in its place, by
    /// either rules: ISO 32000-2 (12.3.2.2) names the operands by position,
    /// and PDFium's `FPDFDest_GetView` gives them in that order, so a
    /// rectangle written with its left past its right, or its bottom past
    /// its top, is held so. A caller that wants the corners ordered orders
    /// them. An array short of its four is told ([`Fault::DestInvalid`]):
    /// by ISO's rules it's no destination; by PDFium's it's read on, each
    /// number missing held as 0, where `FPDFDest_GetView` gives only the
    /// numbers written.
    FitR {
        /// The array's third entry, `left`, as written.
        left: f32,
        /// The fourth, `bottom`, as written.
        bottom: f32,
        /// The fifth, `right`, as written.
        right: f32,
        /// The sixth, `top`, as written.
        top: f32,
    },
    /// `[page /FitB]`: fit the page's bounding box within the window.
    FitB,
    /// `[page /FitBH top]`: fit the bounding-box width with `top` at the top
    /// edge.
    FitBH {
        /// Vertical coordinate `top` (`None` when `null`).
        top: Option<f32>,
    },
    /// `[page /FitBV left]`: fit the bounding-box height with `left` at the
    /// left edge.
    FitBV {
        /// Horizontal coordinate `left` (`None` when `null`).
        left: Option<f32>,
    },
    /// Destination array with no recognized fit keyword (tolerated under
    /// `Rules::Pdfium`, matching `PDFDEST_VIEW_UNKNOWN_MODE`).
    Unknown,
}

/// Parsed explicit destination `[page /Fit ...]` before resolving `PageTarget`
/// to a concrete 0-based page index.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ExplicitDest {
    /// Target page reference or 0-based page index.
    pub page: PageTarget,
    /// Magnification and scroll fit mode.
    pub fit: DestFit,
}

/// How a named destination was written (`(string)` vs. `/Name`).
///
/// Exhaustive on purpose: ISO 32000-2 §12.3.2.3 defines string names (PDF 1.2+)
/// and `/` names (PDF 1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DestNameKind {
    /// Byte string `(name)` (PDF 1.2+, `/Names/Dests`).
    ByteString,
    /// Name object `/name` (PDF 1.1 legacy `/Dests`).
    Name,
}

/// Destination specified by `/Dest`, `/OpenAction`, or an action's `/D` entry
/// (ISO 32000-2, 12.3.2).
///
/// Its `Debug` implementation reports byte lengths rather than destination
/// names.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum Dest {
    /// Direct destination array `[page /Fit ...]`.
    Explicit(ExplicitDest),
    /// Named destination to be looked up in Catalog `/Names/Dests` or `/Dests`.
    Named {
        /// Raw destination name bytes.
        name: Vec<u8>,
        /// Whether the destination was written as a string or a `/` name.
        kind: DestNameKind,
    },
}

impl fmt::Debug for Dest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Explicit(exp) => f.debug_tuple("Explicit").field(exp).finish(),
            Self::Named { name, kind } => f
                .debug_struct("Named")
                .field("name", &Len(name.len()))
                .field("kind", kind)
                .finish(),
        }
    }
}

impl Dest {
    /// Constructs an explicit `[page_ref /Fit]` destination.
    #[must_use]
    pub const fn fit(page: ObjectId) -> Self {
        Self::Explicit(ExplicitDest {
            page: PageTarget::PageRef(page),
            fit: DestFit::Fit,
        })
    }

    /// Constructs an explicit `[page_ref /XYZ left top zoom]` destination.
    #[must_use]
    pub const fn xyz(
        page: ObjectId,
        left: Option<f32>,
        top: Option<f32>,
        zoom: Option<f32>,
    ) -> Self {
        Self::Explicit(ExplicitDest {
            page: PageTarget::PageRef(page),
            fit: DestFit::XYZ { left, top, zoom },
        })
    }

    /// Serializes this destination as a PDF [`Object`].
    #[must_use]
    pub fn to_object(&self) -> Object {
        match self {
            Self::Named { name, kind } => match kind {
                DestNameKind::ByteString => Object::bytes(name.clone()),
                DestNameKind::Name => Object::name(name.as_slice()),
            },
            Self::Explicit(exp) => explicit_to_object(*exp),
        }
    }
}

fn explicit_to_object(exp: ExplicitDest) -> Object {
    let page_obj = match exp.page {
        PageTarget::PageRef(id) => Object::from(id),
        PageTarget::PageIndex(idx) => Object::from(idx as i64),
    };
    let opt_num = |v: Option<f32>| match v {
        Some(n) => Object::from(f64::from(n)),
        None => Object::null(),
    };
    let mut arr = vec![page_obj];
    match exp.fit {
        DestFit::XYZ { left, top, zoom } => {
            arr.push(Object::name("XYZ"));
            arr.push(opt_num(left));
            arr.push(opt_num(top));
            arr.push(opt_num(zoom));
        }
        DestFit::Fit | DestFit::Unknown => arr.push(Object::name("Fit")),
        DestFit::FitH { top } => {
            arr.push(Object::name("FitH"));
            arr.push(opt_num(top));
        }
        DestFit::FitV { left } => {
            arr.push(Object::name("FitV"));
            arr.push(opt_num(left));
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
            arr.push(opt_num(top));
        }
        DestFit::FitBV { left } => {
            arr.push(Object::name("FitBV"));
            arr.push(opt_num(left));
        }
    }
    Object::from(arr)
}

/// Destination resolved to a concrete 0-based page index in a document.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ResolvedDest {
    /// Zero-based index into [`Pages`].
    pub page_index: usize,
    /// Indirect `ObjectId` of that page, if numbered.
    pub page_id: Option<ObjectId>,
    /// Magnification and scroll fit mode.
    pub fit: DestFit,
}

/// Why building or resolving a [`DestTable`] failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// `/Names/Dests` nested past [`TREE_DEPTH`](crate::TREE_DEPTH).
    #[error("the /Names/Dests tree is nested past the depth it's read to")]
    TooManyDests,
    /// `/Names/Dests` read past what's left of the budget's work, a unit a
    /// node.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object on the way could not be read due to reader caps, a missing
    /// password, or an I/O failure. Its words and its `source()` are the
    /// resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

/// Pre-indexed destination lookup table for `O(1)` resolution of named and
/// page-reference destinations across an entire document.
///
/// Its `Debug` implementation reports entry counts rather than destination
/// names.
#[derive(Clone, Default, PartialEq)]
pub struct DestTable {
    page_by_id: HashMap<ObjectId, usize>,
    page_ids: Vec<Option<ObjectId>>,
    tree_dests: BTreeMap<Vec<u8>, ExplicitDest>,
    dict_dests: BTreeMap<Vec<u8>, ExplicitDest>,
}

impl fmt::Debug for DestTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DestTable")
            .field("pages", &self.page_ids.len())
            .field("tree_dests", &self.tree_dests.len())
            .field("dict_dests", &self.dict_dests.len())
            .finish()
    }
}

impl DestTable {
    /// Builds a [`DestTable`] from `catalog` (`/Names/Dests` and `/Dests`) and
    /// `pages`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unreadable`] on locked/I/O/reader-cap failures,
    /// [`Error::Budget`] if `/Names/Dests` is read past what's left of
    /// `budget`'s work, a unit a node, or its memory, by the size of each
    /// destination kept and its name's (for the caller to give back once it
    /// lets the table go, [`Budget::release_memory`]), or [`Error::TooManyDests`] if it's
    /// nested past [`TREE_DEPTH`](crate::TREE_DEPTH).
    pub fn read<'o, R: Resolve<'o> + Copy, S: Sink<Fault> + ?Sized>(
        objects: R,
        catalog: Option<&'o Dict>,
        pages: &Pages<'o>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Self, Error> {
        phase!(DEBUG, "dest_table", pages = pages.len());
        let mut page_by_id = HashMap::with_capacity(pages.len());
        let mut page_ids = Vec::with_capacity(pages.len());
        for (idx, p) in pages.iter().enumerate() {
            page_ids.push(p.id);
            if let Some(id) = p.id {
                page_by_id.entry(id).or_insert(idx);
            }
        }

        let mut tree_dests = BTreeMap::new();
        let mut dict_dests = BTreeMap::new();

        let Some(cat) = catalog else {
            return Ok(Self {
                page_by_id,
                page_ids,
                tree_dests,
                dict_dests,
            });
        };

        let mut walk_read = Walk {
            objects,
            rules,
            sink,
        };

        // 1. Catalog `/Names` -> `/Dests` name tree (PDF 1.2+).
        if let Some((names_dict, names_id)) = walk_read.dict_entry(cat, None, "Names")?
            && let Some(dests_root) = names_dict.get(b"Dests")
        {
            let mut pairs = Vec::new();
            let (mut deep, mut spent) = (false, false);
            {
                let mut sink_proxy = TreeSink {
                    inner: walk_read.sink,
                    deep: &mut deep,
                    spent: &mut spent,
                };
                let mut walk = tree::names(objects, dests_root, budget.take(), &mut sink_proxy);
                // Past its depth or its work, the walk says so, and the
                // sink marks which.
                let read = walk.try_for_each(|item| {
                    let (key, val) = item?;
                    pairs.push((key, val));
                    Ok::<_, Unreadable>(())
                });
                *budget = walk.into_budget();
                read?;
            }
            if deep {
                return Err(Error::TooManyDests);
            }
            if spent {
                // The walk stopped where no work was left, so a unit more is
                // refused, saying what was spent.
                return Err(match budget.charge_work(1) {
                    Err(exhausted) => Error::Budget(exhausted),
                    Ok(()) => Error::TooManyDests,
                });
            }
            for (key, val) in pairs {
                if let Some(exp) = parse_dest_target(&mut walk_read, val, names_id, true)? {
                    // The last of one name is the one kept.
                    if !tree_dests.contains_key(key) {
                        budget.charge_memory(size_of::<(Vec<u8>, ExplicitDest)>() + key.len())?;
                    }
                    tree_dests.insert(key.to_vec(), exp);
                }
            }
        }

        // 2. Legacy Catalog `/Dests` dictionary (PDF 1.1).
        if let Some((dests_dict, dests_id)) = walk_read.dict_entry(cat, None, "Dests")? {
            for entry in dests_dict.entries() {
                if let Some(exp) = parse_dest_target(&mut walk_read, entry.value(), dests_id, true)?
                {
                    let key = entry.key();
                    if !dict_dests.contains_key(key) {
                        budget.charge_memory(size_of::<(Vec<u8>, ExplicitDest)>() + key.len())?;
                    }
                    dict_dests.insert(key.to_vec(), exp);
                }
            }
        }

        Ok(Self {
            page_by_id,
            page_ids,
            tree_dests,
            dict_dests,
        })
    }

    /// Number of named destinations indexed across `/Names/Dests` and `/Dests`.
    #[must_use]
    pub fn named_len(&self) -> usize {
        self.tree_dests.len() + self.dict_dests.len()
    }

    /// Resolves `dest` to a [`ResolvedDest`] under `rules`, reporting any ISO
    /// departures to `sink`.
    #[must_use]
    pub fn resolve<S: Sink<Fault> + ?Sized>(
        &self,
        dest: &Dest,
        rules: Rules,
        sink: &mut S,
    ) -> Option<ResolvedDest> {
        let pdfium = matches!(rules, Rules::Pdfium);
        let explicit = match dest {
            Dest::Explicit(exp) => *exp,
            Dest::Named { name, kind } => match (pdfium, kind) {
                (false, DestNameKind::ByteString) => *self.tree_dests.get(name)?,
                (false, DestNameKind::Name) => *self.dict_dests.get(name)?,
                (true, DestNameKind::ByteString) => {
                    if let Some(exp) = self.tree_dests.get(name) {
                        *exp
                    } else {
                        let exp = self.dict_dests.get(name)?;
                        if sink.wants() {
                            sink.fault(Place::new(None, None), Fault::DestCrossResolved);
                        }
                        *exp
                    }
                }
                (true, DestNameKind::Name) => {
                    if let Some(exp) = self.tree_dests.get(name) {
                        if sink.wants() && !self.dict_dests.contains_key(name) {
                            sink.fault(Place::new(None, None), Fault::DestCrossResolved);
                        }
                        *exp
                    } else {
                        *self.dict_dests.get(name)?
                    }
                }
            },
        };

        let page_index = match explicit.page {
            PageTarget::PageRef(id) => *self.page_by_id.get(&id)?,
            PageTarget::PageIndex(idx) => {
                if sink.wants() {
                    sink.fault(Place::new(None, None), Fault::DestIntegerPage);
                }
                if rules == Rules::Iso || idx >= self.page_ids.len() {
                    return None;
                }
                idx
            }
        };

        Some(ResolvedDest {
            page_index,
            page_id: self.page_ids.get(page_index).copied().flatten(),
            fit: explicit.fit,
        })
    }
}

/// A sink that marks where a walk of a name tree stopped short: past its
/// depth, or past its work.
pub(crate) struct TreeSink<'a, S: ?Sized> {
    pub(crate) inner: &'a mut S,
    pub(crate) deep: &'a mut bool,
    pub(crate) spent: &'a mut bool,
}

impl<S: Sink<Fault> + ?Sized> Sink<Fault> for TreeSink<'_, S> {
    fn wants(&self) -> bool {
        true
    }

    fn fault(&mut self, place: Place, fault: Fault) {
        match fault {
            Fault::TreeTooDeep => *self.deep = true,
            Fault::TreeTooManyNodes => *self.spent = true,
            _ => {}
        }
        if self.inner.wants() {
            self.inner.fault(place, fault);
        }
    }
}

/// Convenience wrapper resolving a single [`Dest`] without holding a
/// [`DestTable`].
///
/// # Errors
///
/// Same error conditions as [`DestTable::read`].
pub fn resolve_dest<'o, R: Resolve<'o> + Copy, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: Option<&'o Dict>,
    pages: &Pages<'o>,
    dest: &Dest,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<ResolvedDest>, Error> {
    let used = budget.memory_used();
    let table = DestTable::read(objects, catalog, pages, rules, budget, sink)?;
    // The table is let go here.
    budget.release_memory(budget.memory_used() - used);
    Ok(table.resolve(dest, rules, sink))
}

/// Parses a `/Dest` or `/D` object value (`local = true` for in-document
/// destinations such as `/Link` `/Dest`, `/GoTo` `/D`, or `/OpenAction`;
/// `local = false` for `/GoToR` and `/GoToE` remote destinations where integer
/// page numbers are standard).
///
/// # Errors
///
/// Returns [`Unreadable`] if an indirect reference or encrypted string cannot
/// be read.
pub fn read<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    value: &'o Object,
    within: Option<ObjectId>,
    local: bool,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<Dest>, Unreadable> {
    let mut w = Walk {
        objects,
        rules,
        sink,
    };
    parse_dest_value(&mut w, value, within, local)
}

pub(crate) struct Walk<'s, R, S: ?Sized> {
    pub(crate) objects: R,
    pub(crate) rules: Rules,
    pub(crate) sink: &'s mut S,
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Walk<'_, R, S> {
    /// `value`, written in object `within`, followed as the rules follow a
    /// destination's or an action's parts: by ISO's its chain
    /// ([`crate::reached`]), by PDFium's one reference
    /// ([`access::direct_with`], as `GetDirectObjectFor` and
    /// `GetDirectObjectAt` read them), a second none. What it comes to and
    /// the numbered object that is; none for null, or what doesn't read for
    /// the file's damage, which is told.
    pub(crate) fn reached(
        &mut self,
        value: &'o Object,
        within: Option<ObjectId>,
    ) -> Result<Option<(&'o Object, Option<ObjectId>)>, Unreadable> {
        if self.rules == Rules::Iso {
            return crate::reached(&self.objects, value, within, &mut *self.sink);
        }
        let mut sink = telling(&mut *self.sink, None);
        let found = access::direct_with(ByRef(&self.objects), value, within, &mut sink)?;
        Ok(found
            .filter(|found| !found.object.is_null())
            .map(|found| (found.object, found.owner)))
    }

    /// The entries of the dictionaries the walk reads, through `access`.
    pub(crate) fn entries(&mut self) -> Entries<'_, ByRef<'_, R>, S> {
        Entries {
            objects: ByRef(&self.objects),
            rules: self.rules,
            sink: &mut *self.sink,
        }
    }

    /// `key` as a dictionary ([`Entries::dict`]: `GetDictFor` by PDFium's
    /// rules), and the object it's in.
    pub(crate) fn dict_entry(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
        key: &'static str,
    ) -> Result<Option<(&'o Dict, Option<ObjectId>)>, Unreadable> {
        self.entries()
            .dict(dict, within, key, Fault::ActionWrongType { key })
    }

    pub(crate) fn say(&mut self, object: Option<ObjectId>, span: Option<Span>, fault: Fault) {
        if self.sink.wants() {
            self.sink.fault(Place::new(object, span), fault);
        }
    }
}

pub(crate) fn locked_string(within: Option<ObjectId>, key: &'static str) -> Unreadable {
    let id = within.unwrap_or(ObjectId::new(0, 0));
    Unreadable::new(
        id,
        Why::Locked,
        format!("{id} R holds /{key} as ciphertext: it takes a password"),
    )
}

pub(crate) fn parse_dest_value<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    raw: &'o Object,
    within: Option<ObjectId>,
    local: bool,
) -> Result<Option<Dest>, Unreadable> {
    let Some((obj, id)) = w.reached(raw, within)? else {
        return Ok(None);
    };
    match obj.value() {
        Value::String(Str::Bytes(bytes), _) => Ok(Some(Dest::Named {
            name: bytes.to_vec(),
            kind: DestNameKind::ByteString,
        })),
        Value::String(Str::Encrypted(_), _) => Err(locked_string(id, "Dest")),
        Value::Name(bytes) => Ok(Some(Dest::Named {
            name: bytes.to_vec(),
            kind: DestNameKind::Name,
        })),
        Value::Array(arr) => {
            Ok(parse_explicit_array(w, arr, id, obj.at(), local)?.map(Dest::Explicit))
        }
        Value::Dict(d) if matches!(w.rules, Rules::Pdfium) => {
            w.say(id, obj.at(), Fault::DestInvalid);
            if let Some(d_val) = d.get(b"D") {
                Ok(parse_dest_target(w, d_val, id, local)?.map(Dest::Explicit))
            } else {
                Ok(None)
            }
        }
        _ => {
            w.say(id, obj.at(), Fault::DestInvalid);
            Ok(None)
        }
    }
}

fn parse_dest_target<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    raw: &'o Object,
    within: Option<ObjectId>,
    local: bool,
) -> Result<Option<ExplicitDest>, Unreadable> {
    let Some((obj, id)) = w.reached(raw, within)? else {
        return Ok(None);
    };
    match obj.value() {
        Value::Array(arr) => parse_explicit_array(w, arr, id, obj.at(), local),
        Value::Dict(d) => match d.get(b"D") {
            Some(inner) => {
                let Some((inner_obj, inner_id)) = w.reached(inner, id)? else {
                    return Ok(None);
                };
                match inner_obj.as_array() {
                    Some(arr) => parse_explicit_array(w, arr, inner_id, inner_obj.at(), local),
                    None => {
                        w.say(inner_id, inner_obj.at(), Fault::DestInvalid);
                        Ok(None)
                    }
                }
            }
            None => {
                w.say(id, obj.at(), Fault::DestInvalid);
                Ok(None)
            }
        },
        _ => {
            w.say(id, obj.at(), Fault::DestInvalid);
            Ok(None)
        }
    }
}

pub(crate) fn parse_explicit_array<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    arr: &'o [Object],
    within: Option<ObjectId>,
    span: Option<Span>,
    local: bool,
) -> Result<Option<ExplicitDest>, Unreadable> {
    let Some(first) = arr.first() else {
        w.say(within, span, Fault::DestInvalid);
        return Ok(None);
    };
    let page = match first.value() {
        Value::Ref(page_id) => PageTarget::PageRef(*page_id),
        _ => {
            let Some((p_obj, p_id)) = w.reached(first, within)? else {
                w.say(within, first.at(), Fault::DestInvalid);
                return Ok(None);
            };
            if let Some(n) = p_obj.as_integer() {
                let Ok(idx) = usize::try_from(n) else {
                    w.say(p_id, p_obj.at(), Fault::DestInvalid);
                    return Ok(None);
                };
                if local && w.rules == Rules::Iso {
                    w.say(p_id, p_obj.at(), Fault::DestIntegerPage);
                    return Ok(None);
                }
                PageTarget::PageIndex(idx)
            } else if p_obj.as_dict().is_some()
                && let Some(pid) = p_id
            {
                PageTarget::PageRef(pid)
            } else {
                w.say(p_id, p_obj.at(), Fault::DestInvalid);
                return Ok(None);
            }
        }
    };

    let opt_param = |w: &mut Walk<'_, R, S>, idx: usize| -> Result<Option<f32>, Unreadable> {
        let Some(raw) = arr.get(idx) else {
            return Ok(None);
        };
        let Some((o, oid)) = w.reached(raw, within)? else {
            return Ok(None);
        };
        match o.as_number() {
            Some(v) if (v as f32).is_finite() => Ok(Some(v as f32)),
            _ => {
                w.say(oid, o.at(), Fault::DestInvalid);
                Ok(None)
            }
        }
    };

    let Some(mode_raw) = arr.get(1) else {
        w.say(within, span, Fault::DestInvalid);
        if matches!(w.rules, Rules::Pdfium) {
            return Ok(Some(ExplicitDest {
                page,
                fit: DestFit::Unknown,
            }));
        }
        return Ok(None);
    };
    let Some((mode_obj, mode_id)) = w.reached(mode_raw, within)? else {
        w.say(within, mode_raw.at(), Fault::DestInvalid);
        return Ok(None);
    };
    let Some(mode_name) = mode_obj.as_name() else {
        w.say(mode_id, mode_obj.at(), Fault::DestInvalid);
        return Ok(None);
    };

    let fit = match mode_name {
        b"XYZ" => DestFit::XYZ {
            left: opt_param(w, 2)?,
            top: opt_param(w, 3)?,
            // Per ISO 32000-2 §12.3.2.2 Table 149 and PDFium's
            // `FPDFDest_GetLocationInPage`, a `zoom` of `0` has the same
            // meaning as `null` (retain current magnification).
            zoom: opt_param(w, 4)?.filter(|&z| z != 0.0),
        },
        b"Fit" => DestFit::Fit,
        b"FitH" => DestFit::FitH {
            top: opt_param(w, 2)?,
        },
        b"FitV" => DestFit::FitV {
            left: opt_param(w, 2)?,
        },
        b"FitR" => {
            // In the array's order, as 12.3.2.2 names them by position and
            // `FPDFDest_GetView` gives them: never ordered here. A number
            // missing is 0 by PDFium's rules, there being four to hold, where
            // `FPDFDest_GetView` gives those written alone.
            let left = opt_param(w, 2)?.unwrap_or(0.0);
            let bottom = opt_param(w, 3)?.unwrap_or(0.0);
            let right = opt_param(w, 4)?.unwrap_or(0.0);
            let top = opt_param(w, 5)?.unwrap_or(0.0);
            if arr.len() < 6 {
                w.say(within, span, Fault::DestInvalid);
                if w.rules == Rules::Iso {
                    return Ok(None);
                }
            }
            DestFit::FitR {
                left,
                bottom,
                right,
                top,
            }
        }
        b"FitB" => DestFit::FitB,
        b"FitBH" => DestFit::FitBH {
            top: opt_param(w, 2)?,
        },
        b"FitBV" => DestFit::FitBV {
            left: opt_param(w, 2)?,
        },
        _ => {
            w.say(mode_id, mode_obj.at(), Fault::DestInvalid);
            if matches!(w.rules, Rules::Pdfium) {
                DestFit::Unknown
            } else {
                return Ok(None);
            }
        }
    };

    Ok(Some(ExplicitDest { page, fit }))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::limits::{Bounds, Budget};
    use pdf_objects::pdf_tokenizer::Rules;
    use pdf_objects::{Object, ObjectId, dict};

    use super::{
        Dest, DestFit, DestNameKind, DestTable, Error, ExplicitDest, PageTarget, read, resolve_dest,
    };
    use crate::Fault;
    use crate::pages::pages;
    use crate::tests::spends;

    #[test]
    fn dest_types_are_send_sync_and_debug_hygienic() {
        fn check<T: Send + Sync>() {}
        check::<PageTarget>();
        check::<DestFit>();
        check::<ExplicitDest>();
        check::<DestNameKind>();
        check::<Dest>();
        check::<DestTable>();
        check::<Error>();

        // A `Debug` is bounded: a name past 64 bytes never whole.
        let d = Dest::Named {
            name: crate::hygiene::long().into_bytes(),
            kind: DestNameKind::ByteString,
        };
        crate::hygiene::bounded("Dest", &format!("{d:?}"));
    }

    #[test]
    fn cross_table_and_integer_local_dest_iso_vs_pdfium() {
        let p1 = ObjectId::new(10, 0);
        let p2 = ObjectId::new(11, 0);
        let pages_id = ObjectId::new(9, 0);
        let mut objects = BTreeMap::new();
        objects.insert(
            pages_id,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::from(p1), Object::from(p2)],
                "Count" => 2,
            }),
        );
        objects.insert(
            p1,
            Object::from(dict! { "Type" => Object::name("Page"), "Parent" => pages_id }),
        );
        objects.insert(
            p2,
            Object::from(dict! { "Type" => Object::name("Page"), "Parent" => pages_id }),
        );
        let catalog = dict! {
            "Pages" => pages_id,
            "Names" => dict! {
                "Dests" => dict! {
                    "Names" => vec![
                        Object::text("chap2"),
                        Object::from(dict! { "D" => vec![Object::from(p2), Object::name("XYZ"), Object::from(0), Object::from(700), Object::from(0)] }),
                    ],
                },
            },
        };
        let table = pages(&objects, &catalog, Rules::Pdfium, &mut ()).unwrap();

        let cross = Dest::Named {
            name: b"chap2".to_vec(),
            kind: DestNameKind::Name,
        };
        assert_eq!(
            resolve_dest(
                &objects,
                Some(&catalog),
                &table,
                &cross,
                Rules::Iso,
                &mut Budget::default(),
                &mut ()
            )
            .unwrap(),
            None
        );
        let mut faults = Vec::new();
        let resolved = resolve_dest(
            &objects,
            Some(&catalog),
            &table,
            &cross,
            Rules::Pdfium,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap()
        .unwrap();
        assert_eq!(resolved.page_index, 1);
        assert_eq!(
            resolved.fit,
            DestFit::XYZ {
                left: Some(0.0),
                top: Some(700.0),
                zoom: None,
            }
        );
        assert!(faults.iter().any(|(_, f)| *f == Fault::DestCrossResolved));

        let int_local = Object::from(vec![Object::from(1), Object::name("Fit")]);
        assert_eq!(
            read(&objects, &int_local, None, true, Rules::Iso, &mut ()).unwrap(),
            None
        );
        let parsed_pdfium = read(&objects, &int_local, None, true, Rules::Pdfium, &mut ())
            .unwrap()
            .unwrap();
        let res_int = resolve_dest(
            &objects,
            Some(&catalog),
            &table,
            &parsed_pdfium,
            Rules::Pdfium,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap()
        .unwrap();
        assert_eq!(res_int.page_index, 1);
    }

    /// A FitR destination's four numbers are held as the array writes them,
    /// by either rules, a rectangle written inverted too (12.3.2.2 names them
    /// by position; `FPDFDest_GetView` gives them in that order), and
    /// `Dest::to_object` writes them back in their places. A short array is
    /// a fault by either rules: no destination by ISO's, and by PDFium's
    /// read on with its missing number 0. That 0 is this reading's, as
    /// `DestFit::FitR` holds four: `FPDFDest_GetView` gives the three
    /// written alone.
    #[test]
    fn a_fit_r_holds_its_numbers_as_written_and_writes_them_back() {
        let page = ObjectId::new(3, 0);
        let objects =
            BTreeMap::from([(page, Object::from(dict! { "Type" => Object::name("Page") }))]);
        let fit_r = |numbers: &[i64]| {
            let mut arr = vec![Object::from(page), Object::name("FitR")];
            arr.extend(numbers.iter().map(|&n| Object::from(n)));
            Object::from(arr)
        };
        let inverted = DestFit::FitR {
            left: 100.0,
            bottom: 200.0,
            right: 10.0,
            top: 20.0,
        };
        let written = fit_r(&[100, 200, 10, 20]);
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut faults = Vec::new();
            let dest = read(&objects, &written, None, true, rules, &mut faults)
                .unwrap()
                .unwrap();
            assert!(faults.is_empty(), "{rules:?}: {faults:?}");
            assert_eq!(
                dest,
                Dest::Explicit(ExplicitDest {
                    page: PageTarget::PageRef(page),
                    fit: inverted,
                }),
                "{rules:?}"
            );

            let back = dest.to_object();
            let arr = back.as_array().unwrap();
            assert_eq!(arr[0].as_reference(), Some(page));
            assert_eq!(arr[1].as_name(), Some(&b"FitR"[..]));
            let numbers: Vec<_> = arr[2..].iter().map(Object::as_number).collect();
            assert_eq!(
                numbers,
                [Some(100.0), Some(200.0), Some(10.0), Some(20.0)],
                "{rules:?}"
            );
            assert_eq!(
                read(&objects, &back, None, true, rules, &mut ()).unwrap(),
                Some(dest),
                "{rules:?}"
            );
        }

        let short = fit_r(&[100, 200, 10]);
        let mut faults = Vec::new();
        assert_eq!(
            read(&objects, &short, None, true, Rules::Iso, &mut faults).unwrap(),
            None
        );
        assert!(faults.iter().any(|(_, f)| *f == Fault::DestInvalid));
        let mut faults = Vec::new();
        assert_eq!(
            read(&objects, &short, None, true, Rules::Pdfium, &mut faults).unwrap(),
            Some(Dest::Explicit(ExplicitDest {
                page: PageTarget::PageRef(page),
                fit: DestFit::FitR {
                    left: 100.0,
                    bottom: 200.0,
                    right: 10.0,
                    top: 0.0,
                },
            }))
        );
        assert!(faults.iter().any(|(_, f)| *f == Fault::DestInvalid));
    }

    /// `/Names/Dests` is walked spending the budget, a unit a node: past
    /// what's left, the table isn't built, as past a cap; with enough, it is,
    /// and what's left is the caller's.
    #[test]
    fn the_dests_tree_spends_the_budget_and_past_it_is_too_many() {
        let (root, kid) = (ObjectId::new(1, 0), ObjectId::new(2, 0));
        let (page, node) = (ObjectId::new(3, 0), ObjectId::new(4, 0));
        let target = || vec![Object::from(page), Object::name("Fit")];
        let objects = BTreeMap::from([
            (
                root,
                Object::from(dict! { "Kids" => vec![Object::from(kid)] }),
            ),
            (
                kid,
                Object::from(dict! {
                    "Limits" => vec![Object::text("a"), Object::text("b")],
                    "Names" => vec![
                        Object::text("a"), Object::from(target()),
                        Object::text("b"), Object::from(target()),
                    ],
                }),
            ),
            (
                page,
                Object::from(dict! { "Type" => Object::name("Page"), "Parent" => node }),
            ),
            (
                node,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::from(page)],
                    "Count" => 1,
                }),
            ),
        ]);
        let catalog = dict! { "Pages" => node, "Names" => dict! { "Dests" => root } };
        let table = pages(&objects, &catalog, Rules::Iso, &mut ()).unwrap();
        let with = |work| {
            let mut budget = Bounds::DEFAULT.with_work(work).budget();
            let read = DestTable::read(
                &objects,
                Some(&catalog),
                &table,
                Rules::Iso,
                &mut budget,
                &mut (),
            );
            (read.map(|read| read.tree_dests.len()), budget.work_used())
        };
        assert_eq!(with(2), (Ok(2), 2));
        assert_eq!(with(3), (Ok(2), 2));
        // All of it spent, and a unit more refused.
        let spent = |used| {
            let mut budget = Bounds::DEFAULT.with_work(used).budget();
            budget.charge_work(used).unwrap();
            Err(Error::Budget(budget.charge_work(1).unwrap_err()))
        };
        assert_eq!(with(1), (spent(1), 1));
        assert_eq!(with(0), (spent(0), 0));
    }

    /// Each name kept is charged, and a table let go is given back.
    #[test]
    fn a_table_is_charged_for_its_names() {
        let id = |number| ObjectId::new(number, 0);
        let long = 5000;
        let page = dict! { "Type" => Object::name("Page"), "Parent" => id(2) };
        let root = dict! {
            "Type" => Object::name("Pages"),
            "Kids" => vec![Object::from(id(1))],
            "Count" => 1,
        };
        let mut objects =
            BTreeMap::from([(id(1), Object::from(page)), (id(2), Object::from(root))]);
        let mut names = Vec::new();
        for n in 0..20 {
            objects.insert(id(10 + n), Object::text(&"a".repeat(long + n as usize)));
            names.push(Object::from(id(10 + n)));
            names.push(Object::from(vec![Object::from(id(1)), Object::name("Fit")]));
        }
        let catalog = dict! {
            "Pages" => id(2),
            "Names" => dict! { "Dests" => dict! { "Names" => names } },
        };
        let table = pages(&objects, &catalog, Rules::Iso, &mut ()).unwrap();
        for rules in [Rules::Pdfium, Rules::Iso] {
            spends(20 * long, |budget| {
                DestTable::read(&objects, Some(&catalog), &table, rules, budget, &mut ())
            });
            let mut budget = Budget::default();
            let dest = Dest::Named {
                name: vec![b'a'; long],
                kind: DestNameKind::ByteString,
            };
            let _ = resolve_dest(
                &objects,
                Some(&catalog),
                &table,
                &dest,
                rules,
                &mut budget,
                &mut (),
            );
            assert_eq!(budget.memory_used(), 0);
        }
    }
}
