//! What the data holds for each field of the template: the template's objects
//! bound to the data's nodes, as PDFium's XFA engine binds them.
//!
//! An object binds in a scope, the data group what it's in is bound to. The
//! template's own subform is bound to the record, the data's first group, and
//! each subform in it to a group of its name, where there's one: once a
//! subform isn't, what's in it binds in the scope around it. A node is bound
//! once by its name, so two fields of one name take two values, in turn; and
//! what the scope lacks is looked for in those around it.
//!
//! The template has a row once that its form has many times. The first of them
//! is the template's, and is bound as such, and the groups the others take are
//! taken. PDFium makes one more for as long as anything in it finds data, in
//! its scope or in those around it, so whose is what's left there of a name in
//! it isn't known: what takes some of it after them is said to be unsure of
//! its own. So is what comes after an object that isn't known to bind as it's
//! bound here.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;

use pdf_objects::limits::{Budget, BudgetExhausted};

use super::datasets::{DataKind, Datasets, Which, segment};
use super::template::{Bind, ENTRY, Fields, Object, Occur, Outlined, TOP};
use super::{Part, Xfa};

/// What the data holds for a field of the template
/// ([`Xfa::value`](super::Xfa::value)).
///
/// `Debug` prints lengths, never a value.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum XfaValue<'x> {
    /// A text, as the data has it: a field's display picture isn't applied, a
    /// number is in the data's form, and a check box or a set of radio buttons
    /// has the item that's on. Empty where the form has the field and nothing
    /// is in it.
    Text(&'x str),
    /// The items chosen in a list that takes more than one.
    List(XfaItems<'x>),
    /// None that's known, and why.
    None(NoValue),
}

impl fmt::Debug for XfaValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => write!(f, "Text({} bytes)", text.len()),
            Self::List(items) => f.debug_tuple("List").field(items).finish(),
            Self::None(why) => f.debug_tuple("None").field(why).finish(),
        }
    }
}

/// The items chosen in a list that takes more than one ([`XfaValue::List`]), in
/// the data's order, each found as it's asked for.
///
/// They're the values of the group the list is bound to, which is gone through
/// with what's in it: many fields may name one group, however large, so going
/// through each one's costs their count times its size.
///
/// `Debug` prints how many are left, never one.
#[derive(Clone)]
pub struct XfaItems<'x> {
    data: &'x Datasets,
    group: usize,
    /// The next node to look at.
    next: usize,
}

impl<'x> Iterator for XfaItems<'x> {
    type Item = &'x str;

    fn next(&mut self) -> Option<&'x str> {
        loop {
            let node = self.data.node(self.next)?;
            let parent = node.parent().filter(|parent| *parent >= self.group)?;
            self.next += 1;
            if parent == self.group && node.kind() == DataKind::Value {
                // None is lost, or there'd be no list.
                return node.text();
            }
        }
    }
}

impl std::iter::FusedIterator for XfaItems<'_> {}

impl PartialEq for XfaItems<'_> {
    /// Whether what's left of both is the same.
    fn eq(&self, other: &Self) -> bool {
        self.clone().eq(other.clone())
    }
}

impl Eq for XfaItems<'_> {}

impl fmt::Debug for XfaItems<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} items", self.clone().count())
    }
}

/// Why a field of the template has no value that's known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NoValue {
    /// It takes none from the data: it binds to none, or has no name to bind
    /// by, or it's in a subform the form never has, or in none that's bound.
    Unbound,
    /// The data, read whole, has none for it.
    NoData,
    /// It, or the subform it's in, binds by a reference that isn't followed,
    /// or by none: a script's expression, say, or one out of the data.
    NotFollowed,
    /// It binds by a name, or a reference, that several values have.
    Several,
    /// It, or the subform it's in, is based on a prototype, which isn't
    /// followed and may say how it binds.
    Prototype,
    /// How it, or the subform it's in, binds isn't known, as an attribute that
    /// says so, or may, doesn't read
    /// ([`Fault::XfaAttribute`](crate::Fault::XfaAttribute)).
    AttributeUnread,
    /// Its value holds a reference that stands for nothing known
    /// ([`Fault::XfaValue`](crate::Fault::XfaValue)).
    Lost,
    /// There are no datasets, or none of them was read, which
    /// [`Xfa::datasets`](super::Xfa::datasets) tells apart.
    NoDatasets,
    /// The read of the template or of the datasets stopped
    /// ([`Part::Read`](super::Part::Read)) before what would say.
    Stopped,
}

impl fmt::Display for NoValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unbound => "the field takes no value from the data",
            Self::NoData => "the data has no value for the field",
            Self::NotFollowed => "the field's value is by a reference that isn't followed",
            Self::Several => "several values of the data may be the field's",
            Self::Prototype => "the field's value is by a prototype, which isn't read",
            Self::AttributeUnread => "how the field binds is by an attribute that doesn't read",
            Self::Lost => "the field's value holds a reference to nothing known",
            Self::NoDatasets => "the XFA has no datasets that were read",
            Self::Stopped => "the read of the XFA stopped before the field's value",
        })
    }
}

/// What an object of the template is bound to.
#[derive(Clone, Copy)]
pub(super) struct Bound {
    /// Its node in the data.
    pub(super) node: Result<u32, NoValue>,
    /// Whether something before it may be in the form more than once, or not at
    /// all, or take otherwise from the data than it's known to, so that an
    /// AcroForm's field of its name may be another, or its node another's.
    pub(super) unsure: bool,
}

impl Xfa<'_> {
    /// What the data holds for the field at `index` in
    /// [`fields`](Self::fields); none where there's no such field.
    ///
    /// The template's subform of the name of the data's first group, else its
    /// first, is bound to that group, and what's in it to what's in the group,
    /// each by its [`Bind`]:
    ///
    /// - `once`, by name: a subform to a group, a field to a value. The first
    ///   that nothing before it is bound to, of those in the group it's in or,
    ///   where that has none, in the groups around it. A subform with none
    ///   leaves what's in it to bind in the group around it.
    /// - `global`: the one value of its name. Where the data has several it has
    ///   none that's known ([`NoValue::Several`]).
    /// - `dataRef`: by a path from `$`, the group it's in, `$record`, the data's
    ///   first group, `$data`, the data itself, or a name found as `once` finds
    ///   one, on through names with a place (`$.row[1].n`) or without, which is
    ///   the first. `[*]` is followed where it's of one alone, and for a
    ///   subform, whose groups it is. No other is ([`NoValue::NotFollowed`]).
    /// - `none`: not at all, and what's in a subform binds in the group around
    ///   it.
    ///
    /// A subform that may be in the form more than once (its `occur`) is bound
    /// to as many groups as it may, and its fields' values here are its
    /// first's. PDFium has it there again for as long as anything in it finds
    /// data around it, which isn't followed: whose a value is that's left for a
    /// later field of such a name can't be told, so what's given here may be
    /// another's, and only [`value_is_certain`](Self::value_is_certain), and
    /// [`compare`](Self::compare), say so. The pages' own fields are bound after
    /// all others. Neither scripts nor the order a set of subforms may take from
    /// the data (`relation`) are heeded.
    ///
    /// It's the value of the data, whether or not the field is shown. It's
    /// lent, and costs nothing to ask for, though a list's items cost as many
    /// steps as its group is large to go through ([`XfaItems`]).
    #[must_use]
    pub fn value(&self, index: usize) -> Option<XfaValue<'_>> {
        let field = self.fields().get(index)?;
        let node = self.values[index]
            .node
            .map(|at| self.data.node(at as usize));
        let node = match node {
            Ok(node) => node?,
            Err(why) => return Some(XfaValue::None(why)),
        };
        let text = |node: super::DataNode<'_>| match self.data.is_cut(node.index() as u32) {
            true => NoValue::Stopped,
            false => NoValue::Lost,
        };
        if !field.is_multiple() {
            return Some(match node.text() {
                Some(text) => XfaValue::Text(text),
                None => XfaValue::None(text(node)),
            });
        }
        if self.data.is_cut(node.index() as u32) {
            return Some(XfaValue::None(NoValue::Stopped));
        }
        if self.data.kept()[node.index()].lacks {
            return Some(XfaValue::None(NoValue::Lost));
        }
        Some(XfaValue::List(XfaItems {
            data: &self.data,
            group: node.index(),
            next: node.index() + 1,
        }))
    }

    /// Whether the field at `index` in [`fields`](Self::fields) has a value
    /// ([`value`](Self::value)) that's known to be its own, and that of the one
    /// AcroForm's field of its [full name](Self::full_name).
    ///
    /// It isn't where something before the field in the template, or that it's
    /// in, may be in the form more than once, or not at all, or binds in a way
    /// that isn't wholly known. The value may then be one that the form gives
    /// to another field, or the AcroForm's field of the name be another; it's
    /// [`Untold::AfterRepeat`](super::Untold::AfterRepeat) to
    /// [`compare`](Self::compare). A caller that goes by `value` alone, as for
    /// a form with no field in its AcroForm to compare, asks this too.
    ///
    /// Nor is it where the field has no value that's known, or there's no such
    /// field.
    #[must_use]
    pub fn value_is_certain(&self, index: usize) -> bool {
        let value = self.value(index);
        matches!(value, Some(XfaValue::Text(_) | XfaValue::List(_))) && !self.values[index].unsure
    }
}

/// Binds the fields of a template, whose outline is `outline` and which was
/// read as `template` says, to `data`: what each is bound to.
pub(super) fn bind(
    fields: &Fields,
    outline: &[Outlined],
    template: &Part,
    data: &Datasets,
    datasets: &Part,
    budget: &mut Budget,
) -> Result<Vec<Bound>, BudgetExhausted> {
    let count = fields.list().len();
    budget.charge_memory(count * size_of::<Bound>())?;
    let none = |why| Bound {
        node: Err(why),
        unsure: false,
    };
    if !matches!(datasets, Part::Read { .. }) {
        return Ok(vec![none(NoValue::NoDatasets); count]);
    }
    budget.charge_work(outline.len() as u64)?;
    let stopped = !matches!(template, Part::Read { stopped: None });
    // What's in none of the subforms bound: another at the top, or a field.
    let mut bound = vec![none(NoValue::Unbound); count];
    if count == 0 {
        return Ok(bound);
    }
    let mut binder = Binder::new(fields, outline, data, budget)?;
    match binder.root() {
        Ok(None) if !stopped => {}
        Ok(Some(root)) if !stopped || binder.is_named(root) => {
            binder.run(root, stopped, &mut bound, budget)?;
            moved(outline, &mut bound, budget)?;
        }
        // The record isn't known, or the subform of its name may be past the
        // stop.
        _ => bound.fill(none(NoValue::Stopped)),
    }
    binder.let_go(budget);
    Ok(bound)
}

/// A time in the binding: an object's index in the outline, and for what's in
/// the pages, which are bound after all else, that past the outline's end. A
/// template is under 4 GiB, so it has far fewer than 2^31 objects.
type Time = u32;

/// What never comes.
const NEVER: Time = Time::MAX;

/// From when on which nodes of a name and kind are taken isn't known.
struct Loose {
    /// Of all of them.
    any: Time,
    /// Of those in the scopes around an object that may be in the form again:
    /// the end of the last such, and that of the next one to end.
    past: Time,
    next: Time,
    /// Whether it's what the read of the data stopped before that would say.
    stopped: bool,
}

/// The nodes of a name in all of the data.
#[derive(Clone, Copy)]
struct Global {
    node: u32,
    /// Whether it's in the record, which comes before one that isn't.
    is_in: bool,
    several: bool,
    /// Once a field has asked for it, whether it's another's.
    unsure: Option<bool>,
}

/// What an object binds in.
#[derive(Clone, Copy)]
struct Within {
    /// Where what binds in it ends in the outline.
    end: u32,
    /// The group, or [`TOP`] for the data itself.
    scope: u32,
    /// Why there's no scope that's known.
    none: Option<NoValue>,
    /// The end of the innermost object it's in that the form may have again, or
    /// otherwise than it's bound here: from then on whether what it takes is
    /// taken isn't known. Or [`NEVER`].
    until: Time,
    /// Whether what's in it may look for data in any group, and not only in
    /// those around that object.
    is_far: bool,
    /// The innermost object it's in that's in the form only where the data has
    /// something for it, by its place in [`Binder::lacking`], or [`TOP`].
    lacking: u32,
    unsure: bool,
}

impl Within {
    /// Whether what's in it may bind otherwise than it does here.
    fn varies(&self) -> bool {
        self.unsure || self.none.is_some_and(|why| why != NoValue::Unbound)
    }
}

/// What a reference names.
enum Named {
    /// This node; `is_fixed` where it's the same from whatever scope, and
    /// `is_cut` where more data could have it name several.
    Node {
        node: u32,
        is_fixed: bool,
        is_cut: bool,
    },
    /// Each group of the name in the scope.
    Each {
        scope: u32,
        name: u32,
        is_fixed: bool,
    },
    /// None that's known, or several.
    None(NoValue),
}

/// An object that's in the form only where the data has something for it.
struct Lacking {
    /// The innermost such it's in, or [`TOP`].
    around: u32,
    /// Whether it's known to be in the form.
    is_there: bool,
}

/// Whether a node is bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Taken {
    No,
    /// Since then.
    Since(Time),
    /// To a subform the times it's in the form after its first.
    Again,
}

struct Binder<'x> {
    fields: &'x Fields,
    outline: &'x [Outlined],
    data: &'x Datasets,
    /// The data's number of each of the template's names, or [`TOP`].
    names: Vec<u32>,
    /// The first node that may not be bound, or [`TOP`], of each group's, or the
    /// data's own, by name and whether they're groups; and each node's next of
    /// its list.
    lists: HashMap<(u32, u32, bool), u32>,
    next: Vec<u32>,
    taken: Vec<Taken>,
    /// The data's first group, and where what's in it ends.
    record: Option<(u32, u32)>,
    /// The nodes by name and whether they're groups, once a field asks.
    globals: Option<HashMap<(u32, bool), Global>>,
    lacking: Vec<Lacking>,
    /// The fields, each with the [`Lacking`] it's in, whose value by a
    /// reference doesn't tell whether that's in the form.
    shared: Vec<(u32, u32)>,
    /// What's known of a name's nodes, by it and whether they're groups.
    loose: HashMap<(u32, bool), Loose>,
    /// From when on any node may be taken otherwise.
    any: Time,
    /// Whether the read of the template stopped in an object that's met, and in
    /// a subform, which may be bound to any group.
    is_cut: bool,
    is_subform_cut: bool,
    /// What's added to an object's index for its time.
    late: Time,
    /// What's charged to the budget's memory for these.
    charged: usize,
}

/// What an entry of a [`Binder`]'s maps costs.
const LIST: usize = size_of::<((u32, u32, bool), u32)>() + ENTRY;
const GLOBAL: usize = size_of::<((u32, bool), Global)>() + ENTRY;
const LOOSE: usize = size_of::<((u32, bool), Loose)>() + ENTRY;
/// What a [`Lacking`] costs, and a field in one, the lists of them grown among
/// it.
const LACKING: usize = 2 * size_of::<Lacking>();
const SHARED: usize = 2 * size_of::<(u32, u32)>();
/// What a set of pages left for last costs, the list of them grown among it.
const PAGES: usize = 2 * size_of::<(u32, Within)>();
/// What an entry of [`moved`]'s map costs.
const UNTIL: usize = size_of::<((u32, u32, bool), u32)>() + ENTRY;

impl<'x> Binder<'x> {
    fn new(
        fields: &'x Fields,
        outline: &'x [Outlined],
        data: &'x Datasets,
        budget: &mut Budget,
    ) -> Result<Self, BudgetExhausted> {
        let nodes = data.kept();
        let names = fields.names().iter();
        budget.charge_work((names.len() + nodes.len()) as u64)?;
        let mut charged =
            names.len() * size_of::<u32>() + nodes.len() * (size_of::<u32>() + size_of::<Taken>());
        budget.charge_memory(charged)?;
        let names = names
            .map(|name| data.names().find(name).unwrap_or(TOP))
            .collect();
        let mut lists = HashMap::new();
        let mut next = vec![TOP; nodes.len()];
        for (at, node) in nodes.iter().enumerate().rev() {
            // What's in a value is its text.
            if (nodes.get(node.parent as usize)).is_some_and(|parent| !parent.is_group()) {
                continue;
            }
            let key = (node.parent, node.name, node.is_group());
            if let Some(list) = lists.get_mut(&key) {
                next[at] = std::mem::replace(list, at as u32);
                continue;
            }
            budget.charge_memory(LIST)?;
            charged += LIST;
            lists.insert(key, at as u32);
        }
        let record = (nodes.iter()).position(|node| node.parent == TOP && node.is_group());
        let record = record.map(|first| {
            let after = nodes[first + 1..].iter();
            let inside = after.take_while(|node| node.parent != TOP).count();
            (first as u32, (first + 1 + inside) as u32)
        });
        Ok(Binder {
            fields,
            outline,
            data,
            names,
            lists,
            next,
            taken: vec![Taken::No; nodes.len()],
            record,
            globals: None,
            lacking: Vec::new(),
            shared: Vec::new(),
            loose: HashMap::new(),
            any: NEVER,
            is_cut: false,
            is_subform_cut: false,
            late: 0,
            charged,
        })
    }

    /// Gives back what this was charged.
    fn let_go(self, budget: &mut Budget) {
        budget.release_memory(self.charged);
    }

    /// The template's subform that's bound to the record: the first of its
    /// name, else the first; none where there's none. An error where the read
    /// stopped before the record.
    fn root(&self) -> Result<Option<u32>, NoValue> {
        if self.record.is_none() && self.data.is_cut(TOP) {
            return Err(NoValue::Stopped);
        }
        let mut first = None;
        let mut at = 0;
        while let Some(object) = self.outline.get(at as usize) {
            if object.object == Object::Subform {
                if self.is_named(at) {
                    return Ok(Some(at));
                }
                first = first.or(Some(at));
            }
            at = object.end;
        }
        Ok(first)
    }

    /// Whether the subform at `at` has the record's name.
    fn is_named(&self, at: u32) -> bool {
        let object = &self.outline[at as usize];
        self.record.is_some_and(|(record, _)| {
            object.named
                && self.names[object.name as usize] == self.data.kept()[record as usize].name
        })
    }

    /// Binds what's in the subform at `root` to the record, or to the data
    /// itself where that has no group.
    fn run(
        &mut self,
        root: u32,
        stopped: bool,
        bound: &mut [Bound],
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        let scope = match self.record {
            Some((record, _)) => {
                self.taken[record as usize] = Taken::Since(0);
                record
            }
            None => TOP,
        };
        let within = Within {
            end: self.outline[root as usize].end,
            scope,
            none: None,
            until: NEVER,
            is_far: false,
            lacking: TOP,
            unsure: false,
        };
        // The pages are made as the body is laid out, so they're bound after
        // it.
        let mut pages = Vec::new();
        self.walk(root + 1, within, bound, Some(&mut pages), budget)?;
        self.late = self.outline.len() as Time;
        for (at, mut within) in pages {
            within.none = within.none.or(stopped.then_some(NoValue::Stopped));
            self.walk(at + 1, within, bound, None, budget)?;
        }
        for &(field, lacking) in &self.shared {
            if let Some(bound) = bound.get_mut(field as usize) {
                bound.unsure |= !self.lacking[lacking as usize].is_there;
            }
        }
        Ok(())
    }

    /// Binds the objects from `at` to the end of `within`, but for sets of
    /// pages where they're to be put in `pages`.
    fn walk(
        &mut self,
        mut at: u32,
        within: Within,
        bound: &mut [Bound],
        mut pages: Option<&mut Vec<(u32, Within)>>,
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        let outline = self.outline;
        let end = within.end;
        let mut open = vec![within];
        while at < end {
            while open.last().is_some_and(|within| within.end <= at) {
                open.pop();
            }
            let Some(&around) = open.last() else {
                break;
            };
            let object = &outline[at as usize];
            let within = match object.object {
                Object::Draw | Object::ContentArea => {
                    at = object.end;
                    continue;
                }
                Object::Field | Object::ExclGroup => {
                    // One with no field is a button of a group.
                    if let Some(bound) = bound.get_mut(object.field as usize) {
                        *bound = self.field(at, around, budget)?;
                    }
                    at = object.end;
                    continue;
                }
                Object::Subform => self.subform(at, around, budget)?,
                Object::Area | Object::SubformSet | Object::PageArea => {
                    self.holder(at, around, budget)?
                }
                Object::PageSet => {
                    let within = self.holder(at, around, budget)?;
                    if let Some(pages) = &mut pages {
                        budget.charge_memory(PAGES)?;
                        self.charged += PAGES;
                        pages.push((at, within));
                        at = object.end;
                        continue;
                    }
                    within
                }
            };
            open.push(within);
            at += 1;
        }
        Ok(())
    }

    /// When the object at `at` is bound.
    const fn time(&self, at: u32) -> Time {
        at + self.late
    }

    /// What's in the object at `at` binds in, where it binds to nothing itself,
    /// `within` being where it is.
    fn holder(
        &mut self,
        at: u32,
        within: Within,
        budget: &mut Budget,
    ) -> Result<Within, BudgetExhausted> {
        let object = &self.outline[at as usize];
        let inside = self.may_lack(at, holds(object, within), budget)?;
        Ok(self.varied(at, within, inside))
    }

    /// `inside`, what's in the object at `at` binds in, as [`Lacking`] where the
    /// form may be without the object.
    fn may_lack(
        &mut self,
        at: u32,
        mut inside: Within,
        budget: &mut Budget,
    ) -> Result<Within, BudgetExhausted> {
        let object = &self.outline[at as usize];
        self.is_cut |= object.cut;
        // There are as many pages as the form is long.
        if !matches!(object.object, Object::PageSet | Object::PageArea)
            && (object.occurs()).is_none_or(|occurs| occurs.least == 0)
        {
            budget.charge_memory(LACKING)?;
            self.charged += LACKING;
            let around = std::mem::replace(&mut inside.lacking, self.lacking.len() as u32);
            self.lacking.push(Lacking {
                around,
                is_there: false,
            });
        }
        Ok(inside)
    }

    /// Has each [`Lacking`] that this is `within` known to be in the form, as
    /// something in it has a node of its own.
    fn is_there(&mut self, within: Within) {
        let mut at = within.lacking;
        while let Some(lacking) = (self.lacking.get_mut(at as usize)).filter(|of| !of.is_there) {
            lacking.is_there = true;
            at = lacking.around;
        }
    }

    /// Whether the form may be without what's `within`.
    fn is_lacking(&self, within: Within) -> bool {
        (self.lacking.get(within.lacking as usize)).is_some_and(|lacking| !lacking.is_there)
    }

    /// `inside`, what's in the object at `at` binds in, `within` being where
    /// that is, where the form may have the object again, or otherwise.
    fn varied(&self, at: u32, within: Within, mut inside: Within) -> Within {
        let object = &self.outline[at as usize];
        let repeats = object.occurs().is_none_or(|occurs| occurs.most > 1);
        if repeats || inside.varies() && !within.varies() {
            inside.until = self.time(object.end);
        }
        inside
    }

    /// The scope around `scope`.
    fn around(&self, scope: u32) -> u32 {
        (self.data.kept().get(scope as usize)).map_or(TOP, |node| node.parent)
    }

    /// What the field at `at` is bound to.
    fn field(
        &mut self,
        at: u32,
        within: Within,
        budget: &mut Budget,
    ) -> Result<Bound, BudgetExhausted> {
        let outline = self.outline;
        let object = &outline[at as usize];
        let field = &self.fields.list()[object.field as usize];
        let kind = field.is_multiple();
        let none = |why| Bound {
            node: Err(why),
            unsure: within.unsure,
        };
        let next = self.time(at + 1);
        let bound = match field.binds() {
            _ if within.none == Some(NoValue::Unbound) => none(NoValue::Unbound),
            Err(_) if field.is_cut() => none(NoValue::Stopped),
            Err(NoValue::Prototype) => {
                // It may take one by its name, or may not.
                self.once(at, within, kind, 0, budget)?;
                self.may_take(at, &Bind::Once, kind, next, within.is_far, budget)?;
                none(NoValue::Prototype)
            }
            Err(why) => {
                // It may take any.
                self.any = self.any.min(next);
                none(why)
            }
            Ok(Bind::None) => none(NoValue::Unbound),
            Ok(Bind::Once) => self.once(at, within, kind, 0, budget)?,
            Ok(Bind::Global) => self.global(at, within, kind, budget)?,
            Ok(Bind::DataRef(path)) => self.follow(at, path, within, kind, None, budget)?,
        };
        match field.binds() {
            // It's shared, however often it's asked for.
            Ok(Bind::Global) => {}
            bind => self.reach(at, bind.unwrap_or(&Bind::Once), kind, within, budget)?,
        }
        for button in at + 1..object.end {
            // PDFium has a set with no value take one of a button's name.
            if bound.node.is_err() || bound.unsure {
                self.may_take(button, &Bind::Once, false, next, within.is_far, budget)?;
            }
            self.reach(button, &Bind::Once, false, within, budget)?;
        }
        Ok(match bound.node {
            Ok(_) => bound,
            Err(why) => none(why),
        })
    }

    /// What's in the subform at `at` binds in, `within` being where it is.
    fn subform(
        &mut self,
        at: u32,
        within: Within,
        budget: &mut Budget,
    ) -> Result<Within, BudgetExhausted> {
        let outline = self.outline;
        let object = &outline[at as usize];
        let around = self.may_lack(at, holds(object, within), budget)?;
        if around.none == Some(NoValue::Unbound) {
            self.reach(
                at,
                object.binds().unwrap_or(&Bind::Once),
                true,
                within,
                budget,
            )?;
            return Ok(self.varied(at, within, around));
        }
        if object.cut {
            self.is_subform_cut = true;
            return Ok(Within {
                none: Some(NoValue::Stopped),
                ..around
            });
        }
        let occurs = object.occurs();
        let again = occurs.map_or(0, |occurs| occurs.most - 1);
        let none = |why| Bound {
            node: Err(why),
            unsure: within.unsure,
        };
        let bound = match object.binds() {
            Err(NoValue::Prototype) => {
                self.once(at, within, true, again, budget)?;
                none(NoValue::Prototype)
            }
            Err(why) => {
                self.any = self.any.min(self.time(at + 1));
                none(why)
            }
            Ok(Bind::None) => none(NoValue::NoData),
            Ok(Bind::Once | Bind::Global) => self.once(at, within, true, again, budget)?,
            Ok(Bind::DataRef(path)) => self.follow(at, path, within, true, Some(again), budget)?,
        };
        let bind = object.binds().unwrap_or(&Bind::Once);
        // How many groups it takes isn't known, or whether it takes one: PDFium
        // takes no more than a `max` that's less than the `min`.
        if object.binds().is_err() || occurs.is_none_or(|occurs| occurs.least > 1) {
            self.may_take(at, bind, true, self.time(at + 1), within.is_far, budget)?;
        }
        self.reach(at, bind, true, within, budget)?;
        // Whether it may be bound to a group that's in one nothing is bound to
        // yet, where what's in it looks for data too.
        let is_far = match (bound.node, bind) {
            (
                Err(
                    NoValue::NotFollowed
                    | NoValue::Several
                    | NoValue::Prototype
                    | NoValue::AttributeUnread,
                ),
                _,
            ) => true,
            (Ok(node), Bind::DataRef(_)) if self.is_apart(node, budget)? => true,
            (_, Bind::DataRef(path)) => {
                (within.varies() || within.until != NEVER) && !is_near(path)
            }
            _ => false,
        };
        let around = Within {
            is_far: within.is_far || is_far,
            ..around
        };
        let inside = match bound.node {
            Ok(node) => Within {
                scope: node,
                none: None,
                lacking: match bound.unsure {
                    true => around.lacking,
                    false => within.lacking,
                },
                unsure: bound.unsure,
                ..around
            },
            // What's in it binds around it. PDFium doesn't look at that, where the
            // reference is to none, for whether what may lack is in the form.
            Err(NoValue::NoData | NoValue::Unbound) => Within {
                unsure: bound.unsure || matches!(bind, Bind::DataRef(_)) && self.is_lacking(around),
                ..around
            },
            Err(why) => Within {
                none: Some(why),
                ..around
            },
        };
        Ok(self.varied(at, within, inside))
    }

    /// Takes the first node of the name of the object at `at` that nothing's
    /// bound to: a `group` or a value, in the scope it's `within` or the
    /// nearest around it that has one; and up to `again` more, for the times a
    /// subform is in the form after its first.
    fn once(
        &mut self,
        at: u32,
        within: Within,
        group: bool,
        again: u32,
        budget: &mut Budget,
    ) -> Result<Bound, BudgetExhausted> {
        let object = &self.outline[at as usize];
        let mut bound = Bound {
            node: Err(NoValue::Unbound),
            unsure: within.unsure,
        };
        if !object.named {
            return Ok(bound);
        }
        let name = self.names[object.name as usize];
        if let Some(why) = within.none {
            if why == NoValue::Stopped {
                self.stop(name, group, budget)?;
            }
            bound.node = Err(why);
            return Ok(bound);
        }
        if name == TOP {
            // Not in the data at all; where any of it's cut, so is the whole.
            bound.node = Err(self.lacks(TOP));
            return Ok(bound);
        }
        if self.is_stopped(name, group) {
            bound.node = Err(NoValue::Stopped);
            return Ok(bound);
        }
        let time = self.time(at);
        let mut again = again;
        let mut scope = within.scope;
        loop {
            budget.charge_work(1)?;
            if bound.node.is_err() {
                bound.unsure |= self.is_loose((scope, name, group), time);
            }
            if bound.node.is_err()
                && let Some(node) = self.first((scope, name, group), Taken::Since(time), budget)?
            {
                bound.node = Ok(node);
                if !bound.unsure {
                    self.is_there(within);
                }
            }
            while bound.node.is_ok()
                && again > 0
                && (self.first((scope, name, group), Taken::Again, budget)?).is_some()
            {
                again -= 1;
            }
            if bound.node.is_ok() && again == 0 {
                return Ok(bound);
            }
            let lacks = self.lacks(scope);
            if lacks == NoValue::Stopped {
                // Whether it takes one from around that isn't known.
                self.stop(name, group, budget)?;
            }
            if lacks == NoValue::Stopped || scope == TOP {
                bound.node = bound.node.or(Err(lacks));
                return Ok(bound);
            }
            scope = self.around(scope);
        }
    }

    /// Why there's no node in `scope`: it has none, or the read stopped in it.
    fn lacks(&self, scope: u32) -> NoValue {
        match self.data.is_cut(scope) {
            true => NoValue::Stopped,
            false => NoValue::NoData,
        }
    }

    /// Takes the first node that nothing's bound to of the list at `key`, as
    /// `taken` says. One passed over is never looked at here again.
    fn first(
        &mut self,
        key: (u32, u32, bool),
        taken: Taken,
        budget: &mut Budget,
    ) -> Result<Option<u32>, BudgetExhausted> {
        let Some(list) = self.lists.get_mut(&key) else {
            return Ok(None);
        };
        while let Some(is) = self.taken.get_mut(*list as usize) {
            budget.charge_work(1)?;
            let node = std::mem::replace(list, self.next[*list as usize]);
            if *is == Taken::No {
                *is = taken;
                return Ok(Some(node));
            }
        }
        Ok(None)
    }

    /// Binds `node`, found by no name in its scope: whether it was free, and is
    /// known to have been.
    fn take(
        &mut self,
        node: u32,
        time: Time,
        budget: &mut Budget,
    ) -> Result<bool, BudgetExhausted> {
        let kept = &self.data.kept()[node as usize];
        if self.taken[node as usize] != Taken::No {
            return Ok(false);
        }
        self.taken[node as usize] = Taken::Since(time);
        Ok(
            !self.is_loose((kept.parent, kept.name, kept.is_group()), time)
                && !self.is_in_loose(kept.parent, time, budget)?,
        )
    }

    /// Whether what's bound in `scope` isn't known at `time`, as it's the group,
    /// or in the group, that a subform has when it's in the form again.
    fn is_in_loose(
        &self,
        mut scope: u32,
        time: Time,
        budget: &mut Budget,
    ) -> Result<bool, BudgetExhausted> {
        while let Some(kept) = self.data.kept().get(scope as usize) {
            budget.charge_work(1)?;
            if self.taken[scope as usize] == Taken::Again
                || self.is_loose((kept.parent, kept.name, true), time)
            {
                return Ok(true);
            }
            scope = kept.parent;
        }
        Ok(false)
    }

    /// Whether the group `node` is in one that nothing is bound to.
    fn is_apart(&self, node: u32, budget: &mut Budget) -> Result<bool, BudgetExhausted> {
        let mut scope = self.around(node);
        while let Some(taken) = self.taken.get(scope as usize) {
            budget.charge_work(1)?;
            if *taken == Taken::No {
                return Ok(true);
            }
            scope = self.around(scope);
        }
        Ok(false)
    }

    /// Whether which of the nodes of a list are taken isn't known at `time`.
    fn is_loose(&self, (scope, name, group): (u32, u32, bool), time: Time) -> bool {
        let Some(loose) = self.loose.get(&(name, group)) else {
            return self.any <= time;
        };
        // What ended before a group was bound didn't look for data in it.
        let since = match self.taken.get(scope as usize) {
            Some(Taken::Since(since)) => *since,
            _ => 0,
        };
        let ended = if loose.next <= time {
            loose.next
        } else {
            loose.past
        };
        self.any.min(loose.any) <= time || ended > since
    }

    /// Whether what the read of either packet stopped before would say which
    /// nodes of the name are taken.
    fn is_stopped(&self, name: u32, group: bool) -> bool {
        group && self.is_subform_cut
            || (self.loose.get(&(name, group))).is_some_and(|loose| loose.stopped)
    }

    /// What's known of the nodes of a name; none for one the data doesn't have.
    fn loose(
        &mut self,
        name: u32,
        group: bool,
        budget: &mut Budget,
    ) -> Result<Option<&mut Loose>, BudgetExhausted> {
        if name == TOP {
            return Ok(None);
        }
        Ok(Some(match self.loose.entry((name, group)) {
            Entry::Occupied(met) => met.into_mut(),
            Entry::Vacant(new) => {
                budget.charge_memory(LOOSE)?;
                self.charged += LOOSE;
                new.insert(Loose {
                    any: NEVER,
                    past: 0,
                    next: NEVER,
                    stopped: false,
                })
            }
        }))
    }

    /// Has which nodes of the name are taken not known, as what the read of the
    /// data stopped before would say.
    fn stop(&mut self, name: u32, group: bool, budget: &mut Budget) -> Result<(), BudgetExhausted> {
        if let Some(loose) = self.loose(name, group, budget)? {
            loose.stopped = true;
        }
        Ok(())
    }

    /// Has which nodes of the name are taken, wherever they are, not known from
    /// `until` on.
    fn loosen(
        &mut self,
        name: u32,
        group: bool,
        until: Time,
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        if let Some(loose) = self.loose(name, group, budget)? {
            loose.any = loose.any.min(until);
        }
        Ok(())
    }

    /// Marks what the object at `at`, in what it's `within`, may take when
    /// that's in the form again, or bound otherwise.
    fn reach(
        &mut self,
        at: u32,
        bind: &Bind,
        group: bool,
        within: Within,
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        let until = match within.varies() {
            true => self.time(at + 1),
            false => within.until,
        };
        if until == NEVER {
            return Ok(());
        }
        self.may_take(at, bind, group, until, within.is_far, budget)
    }

    /// Has it not known from `until` on whether the object at `at` takes one
    /// more of what it's bound by, of a scope around it or, where it `is_far`,
    /// of any.
    fn may_take(
        &mut self,
        at: u32,
        bind: &Bind,
        group: bool,
        until: Time,
        is_far: bool,
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        let object = &self.outline[at as usize];
        let (name, is_far) = match bind {
            Bind::None => return Ok(()),
            // What's named from the record, or the data, is the same again, but
            // for the next of each.
            Bind::DataRef(path)
                if is_fixed(path)
                    && !(object.object == Object::Subform && path.ends_with("[*]")) =>
            {
                return Ok(());
            }
            Bind::DataRef(path) => (self.last(path), is_far || !is_near(path)),
            Bind::Once | Bind::Global if object.named => (self.names[object.name as usize], is_far),
            Bind::Once | Bind::Global => return Ok(()),
        };
        if is_far {
            return self.loosen(name, group, until, budget);
        }
        let time = self.time(at);
        if let Some(loose) = self.loose(name, group, budget)? {
            if loose.next <= time {
                loose.past = loose.next;
                loose.next = NEVER;
            }
            // Of two to come the one is in the other, and past that nothing's
            // left that was bound between their ends.
            loose.next = loose.next.min(until);
        }
        Ok(())
    }

    /// The one node of the name of the object at `at` in all of the data, or
    /// in the record where it has some.
    fn global(
        &mut self,
        at: u32,
        within: Within,
        group: bool,
        budget: &mut Budget,
    ) -> Result<Bound, BudgetExhausted> {
        let object = &self.outline[at as usize];
        let none = |why| Bound {
            node: Err(why),
            unsure: within.unsure,
        };
        if !object.named {
            return Ok(none(NoValue::Unbound));
        }
        if self.globals.is_none() {
            self.globals = Some(self.all(budget)?);
        }
        let name = self.names[object.name as usize];
        let found = (self.globals.as_ref()).and_then(|globals| globals.get(&(name, group)));
        let bound = match found.copied() {
            None => none(NoValue::NoData),
            Some(Global { several: true, .. }) => {
                // PDFium takes the first that's left, for all of them.
                self.loosen(name, group, self.time(at + 1), budget)?;
                none(NoValue::Several)
            }
            Some(Global { node, .. }) if self.is_lacking(within) => {
                // It's no one's yet where the form lacks this.
                self.loosen(name, group, self.time(at + 1), budget)?;
                if self.is_cut {
                    self.stop(name, group, budget)?;
                }
                Bound {
                    node: Ok(node),
                    unsure: true,
                }
            }
            Some(Global { node, unsure, .. }) => {
                let unsure = match unsure {
                    Some(unsure) => unsure,
                    // PDFium doesn't find one that's another's already.
                    None => !self.take(node, self.time(at), budget)?,
                };
                if let Some(global) =
                    (self.globals.as_mut()).and_then(|globals| globals.get_mut(&(name, group)))
                {
                    global.unsure = Some(unsure);
                }
                let node = Ok(node);
                Bound { node, unsure }
            }
        };
        if self.data.is_cut(TOP) {
            self.stop(name, group, budget)?;
            return Ok(none(NoValue::Stopped));
        }
        Ok(bound)
    }

    /// Every node by its name and whether it's a group.
    fn all(
        &mut self,
        budget: &mut Budget,
    ) -> Result<HashMap<(u32, bool), Global>, BudgetExhausted> {
        let nodes = self.data.kept();
        budget.charge_work(nodes.len() as u64)?;
        let mut all: HashMap<_, Global> = HashMap::new();
        for (at, node) in (0..).zip(nodes) {
            if (nodes.get(node.parent as usize)).is_some_and(|parent| !parent.is_group()) {
                continue;
            }
            let is_in = (self.record).is_some_and(|(record, end)| at > record && at < end);
            let found = Global {
                node: at,
                is_in,
                several: false,
                unsure: None,
            };
            let key = (node.name, node.is_group());
            match all.get_mut(&key) {
                Some(met) if met.is_in == is_in => met.several = true,
                Some(met) if is_in => *met = found,
                Some(_) => {}
                None => {
                    budget.charge_memory(GLOBAL)?;
                    self.charged += GLOBAL;
                    all.insert(key, found);
                }
            }
        }
        Ok(all)
    }

    /// Takes the node the reference `path` of the object at `at` names: a
    /// `group` or a value. `again` is how many groups more a subform may take,
    /// whose reference may be to each of a name; none for a field.
    fn follow(
        &mut self,
        at: u32,
        path: &str,
        within: Within,
        group: bool,
        again: Option<u32>,
        budget: &mut Budget,
    ) -> Result<Bound, BudgetExhausted> {
        let scope = within.none.map_or(Ok(within.scope), Err);
        // Whatever it takes, the form may be without it.
        let may_lack = within.varies() && self.is_lacking(within);
        let (time, next) = (self.time(at), self.time(at + 1));
        let none = |why| Bound {
            node: Err(why),
            unsure: within.unsure,
        };
        Ok(
            match self.named(path, scope, group, again.is_some(), budget)? {
                Named::None(why) => {
                    match why {
                        NoValue::Several => self.loosen(self.last(path), group, next, budget)?,
                        NoValue::Stopped => self.stop(self.last(path), group, budget)?,
                        // It may be to any.
                        NoValue::NotFollowed => self.any = self.any.min(next),
                        _ => {}
                    }
                    none(why)
                }
                // What it's in: it binds nothing of its own.
                Named::Node { node, .. } if again.is_some() && scope == Ok(node) => {
                    none(NoValue::NoData)
                }
                Named::Node {
                    node,
                    is_fixed,
                    is_cut,
                } => {
                    let was_free = self.take(node, time, budget)?;
                    if is_cut {
                        self.stop(self.last(path), group, budget)?;
                        return Ok(none(NoValue::Stopped));
                    }
                    // Two fields may have one value; but PDFium leaves a subform
                    // whose group is another's with none.
                    if within.lacking != TOP {
                        if may_lack {
                            self.loosen(self.last(path), group, next, budget)?;
                        } else if was_free {
                            self.is_there(within);
                        }
                        if again.is_none() {
                            budget.charge_memory(SHARED)?;
                            self.charged += SHARED;
                            self.shared
                                .push((self.outline[at as usize].field, within.lacking));
                        }
                    }
                    Bound {
                        node: Ok(node),
                        unsure: !is_fixed && within.unsure
                            || again.is_some() && (may_lack || !was_free),
                    }
                }
                Named::Each {
                    scope,
                    name,
                    is_fixed,
                } => {
                    if self.is_stopped(name, group) {
                        return Ok(none(NoValue::Stopped));
                    }
                    let key = (scope, name, group);
                    // PDFium has none where a value of the name comes first.
                    let is_mixed = self.lists.contains_key(&(scope, name, !group));
                    if is_mixed || may_lack {
                        self.loosen(name, group, next, budget)?;
                    }
                    let is_loose = is_mixed
                        || may_lack
                        || self.is_loose(key, time)
                        || self.is_in_loose(scope, time, budget)?;
                    let node = self.first(key, Taken::Since(time), budget)?;
                    if node.is_some() && !is_loose {
                        self.is_there(within);
                    }
                    for _ in 0..again.unwrap_or(0) {
                        if self.first(key, Taken::Again, budget)?.is_none() {
                            break;
                        }
                    }
                    let is_fixed = is_fixed && node.is_some();
                    Bound {
                        node: node.ok_or_else(|| self.lacks(scope)),
                        unsure: !is_fixed && within.unsure || is_loose,
                    }
                }
            },
        )
    }

    /// What the reference `path` names from `scope`, or why that isn't known: a
    /// `group` or a value, or `each` of the groups its end is of.
    fn named(
        &self,
        path: &str,
        scope: Result<u32, NoValue>,
        group: bool,
        each: bool,
        budget: &mut Budget,
    ) -> Result<Named, BudgetExhausted> {
        let none = |why| Ok(Named::None(why));
        let Some((head, which, after)) = segment(path).filter(|(.., after)| is_path(*after)) else {
            return none(NoValue::NotFollowed);
        };
        let mut rest = after;
        // From the record, or the data, it's the same whatever's around it.
        let is_fixed = matches!(&*head, "$record" | "$data");
        let scope = match &*head {
            "$" | "$record" | "$data" if which != Which::Nth(0) => {
                return none(NoValue::NotFollowed);
            }
            "$" => scope,
            "$data" => Ok(TOP),
            "$record" => match self.record {
                Some((record, _)) => Ok(record),
                None => return none(self.lacks(TOP)),
            },
            // The XFA itself, its data among it.
            "xfa" => return none(NoValue::NotFollowed),
            name if !is_name(name) => return none(NoValue::NotFollowed),
            name => {
                rest = Some(path);
                let number = self.data.names().find(name);
                let lacks =
                    |scope| number.is_none_or(|name| self.data.child(scope, name, 0).is_none());
                let mut scope = scope;
                while let Ok(at) = scope
                    && lacks(at)
                {
                    budget.charge_work(1)?;
                    scope = match at == TOP || self.data.is_cut(at) {
                        true => Err(self.lacks(at)),
                        false => Ok(self.around(at)),
                    };
                }
                scope
            }
        };
        let mut scope = match scope {
            Ok(scope) => scope,
            Err(why) => return none(why),
        };
        let mut is_cut = false;
        // One of several, were there more data, isn't known.
        let lacks = |scope, is_cut| match is_cut {
            true => none(NoValue::Stopped),
            false => none(self.lacks(scope)),
        };
        while let Some(path) = rest {
            budget.charge_work(1)?;
            let Some((name, which, after)) = segment(path) else {
                return none(NoValue::NotFollowed);
            };
            let Some(name) = self.data.names().find(&name) else {
                return lacks(scope, is_cut);
            };
            if which == Which::All && after.is_none() && each {
                if is_cut {
                    return none(NoValue::Stopped);
                }
                return Ok(Named::Each {
                    scope,
                    name,
                    is_fixed,
                });
            }
            let nth = match which {
                Which::Nth(nth) => nth,
                Which::All => 0,
            };
            let Some(node) = self.data.child(scope, name, nth) else {
                return lacks(scope, is_cut);
            };
            if which == Which::All {
                if self.data.child(scope, name, 1).is_some() {
                    return none(NoValue::Several);
                }
                is_cut |= self.data.is_cut(scope);
            }
            scope = node;
            rest = after;
        }
        Ok(match self.data.kept().get(scope as usize) {
            None => Named::None(NoValue::NotFollowed),
            Some(kept) if kept.is_group() != group => return lacks(scope, is_cut),
            Some(_) => Named::Node {
                node: scope,
                is_fixed,
                is_cut,
            },
        })
    }

    /// The data's number of the last name of the reference `path`, or [`TOP`].
    fn last(&self, path: &str) -> u32 {
        let (mut last, mut rest) = (TOP, Some(path));
        while let Some((name, _, after)) = rest.and_then(segment) {
            last = self.data.names().find(&name).unwrap_or(TOP);
            rest = after;
        }
        last
    }
}

/// Whether the reference `path` is from the record, or from the data.
fn is_fixed(path: &str) -> bool {
    segment(path).is_some_and(|(head, ..)| matches!(&*head, "$record" | "$data"))
}

/// Whether what the reference `path` names is in the scope it's from or in one
/// around it: that's a single name.
fn is_near(path: &str) -> bool {
    let Some((head, _, after)) = segment(path) else {
        return false;
    };
    let rest = if &*head == "$" {
        after.and_then(segment)
    } else {
        Some((head, Which::All, after))
    };
    rest.is_some_and(|(_, _, after)| after.is_none())
}

/// Whether the rest of a reference, after its first segment, is names alone.
fn is_path(mut rest: Option<&str>) -> bool {
    while let Some(path) = rest {
        match segment(path) {
            Some((name, _, after)) if is_name(&name) => rest = after,
            _ => return false,
        }
    }
    true
}

/// Whether a segment of a reference is a name, and nothing else a reference
/// may have there.
fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(['$', '#', '!', '*']) && !name.contains(['(', '"', '='])
}

/// What's in `object` binds in, where it binds to nothing itself, `within`
/// being where it is.
fn holds(object: &Outlined, within: Within) -> Within {
    let within = Within {
        end: object.end,
        ..within
    };
    match object.occurs() {
        // PDFium has a `max` of none, and a `min` of some, there once.
        Some(occurs) if occurs.most == 0 => Within {
            none: Some(NoValue::Unbound),
            unsure: within.unsure || occurs.least > 0,
            ..within
        },
        // Which of a set's occur, and in what order, is the data's to say.
        None if object.object == Object::SubformSet => Within {
            unsure: true,
            ..within
        },
        _ => within,
    }
}

/// Marks each field `bound` whose full name the form may give another, as one
/// counted before it is in the form more than once, or may be, or not at all.
fn moved(
    outline: &[Outlined],
    bound: &mut [Bound],
    budget: &mut Budget,
) -> Result<(), BudgetExhausted> {
    /// An object that others are in.
    #[derive(Clone, Copy)]
    struct Held {
        end: u32,
        moved: bool,
        /// Where the innermost object that may repeat ends, and the scope what's
        /// in it is counted in, where that's around it.
        lent: Option<(u32, u32)>,
    }
    // Where the first object of each name, and of each kind, that may repeat
    // ends, in each scope.
    let mut until: HashMap<(u32, u32, bool), u32> = HashMap::new();
    let mut open: Vec<Held> = Vec::new();
    for (at, object) in (0..).zip(outline) {
        while open.last().is_some_and(|held| held.end <= at) {
            open.pop();
        }
        let around = open.last().copied();
        let once = |occurs: Occur| occurs == Occur::ONCE;
        let varies = !object.occurs().is_some_and(once);
        let lent = around.and_then(|held| held.lent);
        let ends = match varies {
            true => Some(object.end),
            false => (lent.filter(|(_, scope)| *scope == object.scope)).map(|(end, _)| end),
        };
        let kind = (object.scope, object.object as u32, false);
        let name = (object.scope, object.name, true);
        let own = if object.named { name } else { kind };
        let is_mixed = object.object == Object::SubformSet && object.occurs().is_none();
        let moved = around.is_some_and(|held| held.moved)
            || is_mixed
            || until.get(&own).is_some_and(|until| *until <= at);
        if let Some(ends) = ends {
            for key in [Some(kind), object.named.then_some(name)]
                .into_iter()
                .flatten()
            {
                if let Some(until) = until.get_mut(&key) {
                    *until = ends.min(*until);
                    continue;
                }
                budget.charge_memory(UNTIL)?;
                until.insert(key, ends);
            }
        }
        if let Some(bound) = bound.get_mut(object.field as usize) {
            bound.unsure |= moved;
        }
        if object.end > at + 1 {
            open.push(Held {
                end: object.end,
                moved,
                lent: match (object.lends, varies) {
                    (true, true) => Some((object.end, object.scope)),
                    (true, false) => lent,
                    (false, _) => None,
                },
            });
        }
    }
    budget.release_memory(until.len() * UNTIL);
    Ok(())
}
