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
//! is the template's, and is bound as such; what the others take is taken, and
//! what comes after them is said to be unsure of its own.

use std::collections::HashMap;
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
    List(Vec<&'x str>),
    /// None that's known, and why.
    None(NoValue),
}

impl fmt::Debug for XfaValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => write!(f, "Text({} bytes)", text.len()),
            Self::List(items) => write!(f, "List({})", items.len()),
            Self::None(why) => f.debug_tuple("None").field(why).finish(),
        }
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
            Self::Lost => "the field's value holds a reference to nothing known",
            Self::NoDatasets => "the XFA has no datasets that were read",
            Self::Stopped => "the read of the XFA stopped before the field's value",
        })
    }
}

/// What a field of the template is bound to.
#[derive(Clone, Copy)]
pub(super) struct Bound {
    /// Its node in the data.
    pub(super) node: Result<u32, NoValue>,
    /// Whether something before it may be in the form more than once, or not at
    /// all, so that an AcroForm's field of its name may be another, or its
    /// node another's.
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
    /// first's. The pages' own fields are bound after all others. Neither
    /// scripts nor the order a set of subforms may take from the data
    /// (`relation`) are heeded.
    ///
    /// It's the value of the data, whether or not the field is shown. A text
    /// is lent, and costs nothing to ask for; a list is made of its group each
    /// time it's asked for.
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
        let mut items = Vec::new();
        let inside = (node.index() + 1..)
            .map_while(|at| self.data.node(at))
            .take_while(|item| item.parent().is_some_and(|parent| parent >= node.index()));
        for item in inside {
            if item.parent() == Some(node.index()) && item.kind() == DataKind::Value {
                match item.text() {
                    Some(text) => items.push(text),
                    None => return Some(XfaValue::None(NoValue::Lost)),
                }
            }
        }
        Some(XfaValue::List(items))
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

/// The end of no object: what's never past.
const NEVER: u32 = u32::MAX;

/// The nodes of one name and kind in one group, or in the data itself.
struct List {
    /// The first that may not be bound, or [`TOP`].
    first: u32,
    /// The end of the innermost object that may be in the form many times and
    /// takes one of these each time: which is left for what's past it isn't
    /// known.
    until: u32,
}

/// The nodes of a name in all of the data.
#[derive(Clone, Copy)]
struct Global {
    node: u32,
    /// Whether it's in the record, which comes before one that isn't.
    is_in: bool,
    several: bool,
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
    /// The end of the innermost object around it that may be in the form many
    /// times, or [`NEVER`].
    until: u32,
    unsure: bool,
}

/// A node taken for an object.
struct Taken {
    node: u32,
    unsure: bool,
}

/// Which node an object is bound to: none for a reason, or for want of data.
type Took = Result<Taken, NoValue>;

struct Binder<'x> {
    fields: &'x Fields,
    outline: &'x [Outlined],
    data: &'x Datasets,
    /// The data's number of each of the template's names, or [`TOP`].
    names: Vec<u32>,
    /// The nodes of each group by name and whether they're groups, each node
    /// with the next of its list.
    lists: HashMap<(u32, u32, bool), List>,
    next: Vec<u32>,
    bound: Vec<bool>,
    /// The data's first group, and where what's in it ends.
    record: Option<(u32, u32)>,
    /// The nodes by name and whether they're groups, once a field asks.
    globals: Option<HashMap<(u32, bool), Global>>,
    /// What's charged to the budget's memory for these.
    charged: usize,
}

/// What an entry of a [`Binder`]'s maps costs.
const LIST: usize = size_of::<((u32, u32, bool), List)>() + ENTRY;
const GLOBAL: usize = size_of::<((u32, bool), Global)>() + ENTRY;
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
            names.len() * size_of::<u32>() + nodes.len() * (size_of::<u32>() + size_of::<bool>());
        budget.charge_memory(charged)?;
        let names = names
            .map(|name| data.names().find(name).unwrap_or(TOP))
            .collect();
        let mut lists: HashMap<_, List> = HashMap::new();
        let mut next = vec![TOP; nodes.len()];
        for (at, node) in nodes.iter().enumerate().rev() {
            // What's in a value is its text.
            if (nodes.get(node.parent as usize)).is_some_and(|parent| !parent.is_group()) {
                continue;
            }
            let key = (node.parent, node.name, node.is_group());
            if let Some(list) = lists.get_mut(&key) {
                next[at] = std::mem::replace(&mut list.first, at as u32);
                continue;
            }
            budget.charge_memory(LIST)?;
            charged += LIST;
            let list = List {
                first: at as u32,
                until: NEVER,
            };
            lists.insert(key, list);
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
            bound: vec![false; nodes.len()],
            record,
            globals: None,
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
                self.bound[record as usize] = true;
                record
            }
            None => TOP,
        };
        let within = Within {
            end: self.outline[root as usize].end,
            scope,
            none: None,
            until: NEVER,
            unsure: false,
        };
        // The pages are made as the body is laid out, so they're bound after
        // it.
        let mut pages = Vec::new();
        self.walk(root + 1, within, bound, Some(&mut pages), budget)?;
        for (at, mut within) in pages {
            within.none = within.none.or(stopped.then_some(NoValue::Stopped));
            self.walk(at + 1, within, bound, None, budget)?;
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
                Object::Area | Object::SubformSet | Object::PageArea => holds(object, around),
                Object::PageSet => {
                    let within = holds(object, around);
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

    /// What the field at `at` is bound to.
    fn field(
        &mut self,
        at: u32,
        within: Within,
        budget: &mut Budget,
    ) -> Result<Bound, BudgetExhausted> {
        let object = &self.outline[at as usize];
        let field = &self.fields.list()[object.field as usize];
        let kind = field.is_multiple();
        let taken = if within.none == Some(NoValue::Unbound) {
            Err(NoValue::Unbound)
        } else {
            match field.binds() {
                None if field.is_cut() => Err(NoValue::Stopped),
                None => {
                    // It may take one by its name, or may not.
                    let within = Within {
                        until: at + 1,
                        ..within
                    };
                    let _ = self.once(at, within, kind, budget)?;
                    Err(NoValue::Prototype)
                }
                Some(Bind::None) => Err(NoValue::Unbound),
                Some(Bind::Once) => self.once(at, within, kind, budget)?,
                Some(Bind::Global) => self.global(at, kind, budget)?,
                Some(Bind::DataRef(path)) => self.follow(at, path, within, kind, None, budget)?,
            }
        };
        Ok(match taken {
            Ok(Taken { node, unsure }) => Bound {
                node: Ok(node),
                unsure,
            },
            Err(why) => Bound {
                node: Err(why),
                unsure: within.unsure,
            },
        })
    }

    /// What's in the subform at `at` binds in, `within` being where it is.
    fn subform(
        &mut self,
        at: u32,
        within: Within,
        budget: &mut Budget,
    ) -> Result<Within, BudgetExhausted> {
        let object = &self.outline[at as usize];
        let around = holds(object, within);
        if around.none == Some(NoValue::Unbound) {
            return Ok(around);
        }
        if object.cut {
            return Ok(Within {
                none: Some(NoValue::Stopped),
                ..around
            });
        }
        let occurs = object.occurs();
        // Where it isn't known how many groups it takes, or whether it takes
        // one, what's left for those past it isn't either.
        let takes = match occurs.is_some() && object.binds().is_some() {
            true => within,
            false => Within {
                until: object.end,
                ..within
            },
        };
        let again = occurs.map_or(0, |occurs| occurs.most - 1);
        let taken = match object.binds() {
            None => {
                let _ = self.once(at, takes, true, budget)?;
                Err(NoValue::Prototype)
            }
            Some(Bind::None) => Err(NoValue::NoData),
            Some(Bind::Once | Bind::Global) => {
                let taken = self.once(at, takes, true, budget)?;
                if let Ok(taken) = &taken {
                    self.more(taken.node, again, budget)?;
                }
                taken
            }
            Some(Bind::DataRef(path)) => self.follow(at, path, takes, true, Some(again), budget)?,
        };
        Ok(match taken {
            Ok(Taken { node, unsure }) => Within {
                scope: node,
                none: None,
                unsure,
                ..around
            },
            // What's in it binds around it.
            Err(NoValue::NoData | NoValue::Unbound) => around,
            Err(why) => Within {
                none: around.none.or(Some(why)),
                ..around
            },
        })
    }

    /// Takes the first node of the name of the object at `at` that nothing's
    /// bound to: a `group` or a value, in the scope it's `within` or the
    /// nearest around it that has one.
    fn once(
        &mut self,
        at: u32,
        within: Within,
        group: bool,
        budget: &mut Budget,
    ) -> Result<Took, BudgetExhausted> {
        let object = &self.outline[at as usize];
        if !object.named {
            return Ok(Err(NoValue::Unbound));
        }
        if let Some(why) = within.none {
            return Ok(Err(why));
        }
        let name = self.names[object.name as usize];
        if name == TOP {
            // Not in the data at all; where any of it's cut, so is the whole.
            return Ok(Err(self.lacks(TOP)));
        }
        let mut within = within;
        loop {
            budget.charge_work(1)?;
            if let Some(taken) = self.first(at, within, name, group, budget)? {
                return Ok(Ok(taken));
            }
            if within.scope == TOP || self.data.is_cut(within.scope) {
                return Ok(Err(self.lacks(within.scope)));
            }
            within = self.out(within);
        }
    }

    /// `within`, in the scope around its own.
    fn out(&self, within: Within) -> Within {
        Within {
            scope: (self.data.kept().get(within.scope as usize)).map_or(TOP, |node| node.parent),
            ..within
        }
    }

    /// Why there's no node in `scope`: it has none, or the read stopped in it.
    fn lacks(&self, scope: u32) -> NoValue {
        match self.data.is_cut(scope) {
            true => NoValue::Stopped,
            false => NoValue::NoData,
        }
    }

    /// Takes the first node that nothing's bound to, of a name and kind in the
    /// very scope it's `within`, for the object at `at`.
    /// One passed over is never looked at here again.
    fn first(
        &mut self,
        at: u32,
        within: Within,
        name: u32,
        group: bool,
        budget: &mut Budget,
    ) -> Result<Option<Taken>, BudgetExhausted> {
        let Some(list) = self.lists.get_mut(&(within.scope, name, group)) else {
            return Ok(None);
        };
        while (self.bound.get(list.first as usize)).is_some_and(|bound| *bound) {
            budget.charge_work(1)?;
            list.first = self.next[list.first as usize];
        }
        let node = list.first;
        let Some(bound) = self.bound.get_mut(node as usize) else {
            return Ok(None);
        };
        *bound = true;
        let unsure = within.unsure || at >= list.until;
        // Each time what's around it is in the form, it may take another.
        list.until = list.until.min(within.until);
        Ok(Some(Taken { node, unsure }))
    }

    /// Takes up to `again` more nodes of the list of `node`, for the times a
    /// subform is in the form after its first.
    fn more(
        &mut self,
        node: u32,
        mut again: u32,
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        let mut at = self.next[node as usize];
        while again > 0
            && let Some(bound) = self.bound.get_mut(at as usize)
        {
            budget.charge_work(1)?;
            again -= u32::from(!std::mem::replace(bound, true));
            at = self.next[at as usize];
        }
        Ok(())
    }

    /// The one node of the name of the object at `at` in all of the data, or
    /// in the record where it has some.
    fn global(
        &mut self,
        at: u32,
        group: bool,
        budget: &mut Budget,
    ) -> Result<Took, BudgetExhausted> {
        let object = &self.outline[at as usize];
        if !object.named {
            return Ok(Err(NoValue::Unbound));
        }
        if self.data.is_cut(TOP) {
            return Ok(Err(NoValue::Stopped));
        }
        if self.globals.is_none() {
            self.globals = Some(self.all(budget)?);
        }
        let key = (self.names[object.name as usize], group);
        let found = self.globals.as_ref().and_then(|globals| globals.get(&key));
        Ok(match found {
            None => Err(NoValue::NoData),
            Some(Global { several: true, .. }) => Err(NoValue::Several),
            Some(&Global { node, .. }) => {
                self.bound[node as usize] = true;
                let unsure = false;
                Ok(Taken { node, unsure })
            }
        })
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

    /// The node the reference `path` of the object at `at` names: a `group` or
    /// a value. `again` is how many groups more a subform may take, whose
    /// reference may be to each of a name; none for a field.
    fn follow(
        &mut self,
        at: u32,
        path: &str,
        within: Within,
        group: bool,
        again: Option<u32>,
        budget: &mut Budget,
    ) -> Result<Took, BudgetExhausted> {
        let Some((head, which, after)) = segment(path).filter(|(.., after)| is_path(*after)) else {
            return Ok(Err(NoValue::NotFollowed));
        };
        let (mut from, mut rest) = (within, after);
        // From the record, or the data, it's the same whatever's around it.
        let fixed = |scope| Within {
            scope,
            none: None,
            unsure: false,
            ..within
        };
        match &*head {
            "$" | "$record" | "$data" if which != Which::Nth(0) => {
                return Ok(Err(NoValue::NotFollowed));
            }
            "$" => {}
            "$data" => from = fixed(TOP),
            "$record" => match self.record {
                Some((record, _)) => from = fixed(record),
                None => return Ok(Err(self.lacks(TOP))),
            },
            // The XFA itself, its data among it.
            "xfa" => return Ok(Err(NoValue::NotFollowed)),
            name if !is_name(name) => return Ok(Err(NoValue::NotFollowed)),
            name if within.none.is_none() => {
                let number = self.data.names().find(name);
                while number.is_none_or(|name| self.data.child(from.scope, name, 0).is_none()) {
                    budget.charge_work(1)?;
                    if from.scope == TOP || self.data.is_cut(from.scope) {
                        return Ok(Err(self.lacks(from.scope)));
                    }
                    from = self.out(from);
                }
                rest = Some(path);
            }
            _ => {}
        }
        if let Some(why) = from.none {
            return Ok(Err(why));
        }
        while let Some(path) = rest {
            budget.charge_work(1)?;
            let Some((name, which, after)) = segment(path) else {
                return Ok(Err(NoValue::NotFollowed));
            };
            let Some(name) = self.data.names().find(&name) else {
                return Ok(Err(self.lacks(from.scope)));
            };
            if let (Which::All, None, Some(again)) = (which, after, again) {
                let taken = self.first(at, from, name, group, budget)?;
                if let Some(taken) = &taken {
                    self.more(taken.node, again, budget)?;
                }
                return Ok(taken.ok_or_else(|| self.lacks(from.scope)));
            }
            let nth = match which {
                Which::Nth(nth) => nth,
                Which::All => 0,
            };
            let Some(node) = self.data.child(from.scope, name, nth) else {
                return Ok(Err(self.lacks(from.scope)));
            };
            if which == Which::All {
                if self.data.child(from.scope, name, 1).is_some() {
                    return Ok(Err(NoValue::Several));
                }
                if self.data.is_cut(from.scope) {
                    return Ok(Err(NoValue::Stopped));
                }
            }
            from.scope = node;
            rest = after;
        }
        let node = from.scope;
        let Some(kept) = self.data.kept().get(node as usize) else {
            return Ok(Err(NoValue::NotFollowed));
        };
        if kept.is_group() != group {
            return Ok(Err(self.lacks(node)));
        }
        if again.is_some() && node == within.scope {
            // What it's in: it binds nothing of its own.
            return Ok(Err(NoValue::NoData));
        }
        let shared = std::mem::replace(&mut self.bound[node as usize], true);
        Ok(Ok(Taken {
            node,
            // Two subforms of one group have its values between them.
            unsure: from.unsure || shared && again.is_some(),
        }))
    }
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
        Some(occurs) if occurs.most == 0 => Within {
            none: Some(NoValue::Unbound),
            ..within
        },
        Some(occurs) if occurs.most == 1 => within,
        _ => Within {
            until: object.end,
            ..within
        },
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
        let moved = around.is_some_and(|held| held.moved)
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
