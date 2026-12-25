//! What the template says of a form's fields: each field and exclusion group,
//! named as the AcroForm names it.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::sync::Arc;

use pdf_objects::fault::{Sink, quote_max};
use pdf_objects::limits::{Budget, BudgetExhausted};
use quick_xml::events::BytesStart;

use super::SHOWN;
use super::names::Names;
use super::xml::{Element, Halt, Item, Xml, versioned};
use crate::fault::Fault;

/// What the namespaces of a template begin with, the version after it.
const NAMESPACE: &[u8] = b"http://www.xfa.org/schema/xfa-template/";

/// No parent: what's in the template itself.
const TOP: u32 = u32::MAX;

/// What an entry of a map costs beside what it holds: its share of the map's
/// room, which is up to twice what's in it.
const ENTRY: usize = 24;

/// The objects of a template that take a place among those beside them, each
/// by what one with no name is called: `#` and its element's name.
const OBJECTS: [(Object, &str); 9] = [
    (Object::Subform, "#subform"),
    (Object::Area, "#area"),
    (Object::SubformSet, "#subformSet"),
    (Object::PageSet, "#pageSet"),
    (Object::PageArea, "#pageArea"),
    (Object::Field, "#field"),
    (Object::ExclGroup, "#exclGroup"),
    (Object::Draw, "#draw"),
    (Object::ContentArea, "#contentArea"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Object {
    Subform,
    Area,
    SubformSet,
    PageSet,
    PageArea,
    Field,
    ExclGroup,
    Draw,
    ContentArea,
}

/// Whether an [`XfaField`] is one field or a set of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum XfaFieldKind {
    /// A `field`.
    Field,
    /// An `exclGroup`: radio buttons, for which an AcroForm has one field.
    ExclGroup,
}

/// A field of the form's template ([`Xfa::fields`](super::Xfa::fields)).
///
/// `Debug` prints the name's first 64 bytes, escaped.
#[derive(Clone)]
pub struct XfaField {
    name: Option<Arc<str>>,
    kind: XfaFieldKind,
    /// The step its full name ends in.
    step: u32,
}

impl XfaField {
    /// Its own name, the last of its
    /// [full name](super::Xfa::full_name) without its place; none where it
    /// has none.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Whether it's one field or an exclusion group.
    #[must_use]
    pub const fn kind(&self) -> XfaFieldKind {
        self.kind
    }
}

impl fmt::Debug for XfaField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.name().map(|name| quote_max(name.as_bytes(), SHOWN));
        f.debug_struct("XfaField")
            .field("name", &name)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// The fields of a template, and the steps their full names are made of, each
/// kept once however many fields are under it.
#[derive(Clone, Default)]
pub(super) struct Fields {
    names: Names,
    list: Vec<XfaField>,
    steps: Vec<Step>,
    /// Each step by its parent, its name and its place.
    exact: HashMap<Step, u32>,
}

/// One step of a full name: `Row[1]` in `form1[0].Row[1].cell[0]`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Step {
    /// The step before it, or [`TOP`].
    parent: u32,
    name: u32,
    nth: u32,
}

impl Fields {
    /// Each field, in the packet's order.
    pub(super) fn list(&self) -> &[XfaField] {
        &self.list
    }

    /// The full name of the field at `index`.
    pub(super) fn full_name(&self, index: usize) -> Option<String> {
        let mut up = Vec::new();
        let mut at = self.list.get(index)?.step;
        while let Some(step) = self.steps.get(at as usize) {
            up.push(step);
            at = step.parent;
        }
        let mut full = String::new();
        for (at, step) in up.iter().rev().enumerate() {
            if at > 0 {
                full.push('.');
            }
            for c in self.names.name(step.name).chars() {
                if c == '.' {
                    full.push('\\');
                }
                full.push(c);
            }
            full.push_str(&format!("[{}]", step.nth));
        }
        Some(full)
    }

    /// `step`'s number, a new one where it hasn't been met, charged to the
    /// budget's memory then. Two objects are at one step only where one's name
    /// is what the other, unnamed, is called.
    fn step(&mut self, step: Step, budget: &mut Budget) -> Result<u32, BudgetExhausted> {
        match self.exact.entry(step) {
            Entry::Occupied(met) => Ok(*met.get()),
            Entry::Vacant(new) => {
                budget.charge_memory(2 * size_of::<Step>() + ENTRY)?;
                // Fewer than the packet's bytes, which are under 2^32.
                let at = self.steps.len() as u32;
                self.steps.push(step);
                Ok(*new.insert(at))
            }
        }
    }
}

/// An element open in the template, by what's read of it.
#[derive(Clone, Copy)]
enum Open {
    /// The template itself, or an object that holds others.
    Holder {
        /// The step it is, or [`TOP`].
        step: u32,
        /// Whether what's in it is counted apart from what's around it.
        counts: bool,
    },
    /// A field, or an exclusion group.
    Field {
        /// Whether what's in it is counted with what's around it, as in an
        /// exclusion group with no name.
        lends: bool,
    },
}

/// Where objects are counted among those of their name and of their kind.
struct Scope {
    number: u32,
    /// How many of each of [`OBJECTS`] it has.
    kinds: [u32; OBJECTS.len()],
}

/// The template as it's read.
#[derive(Default)]
pub(super) struct Builder {
    fields: Fields,
    /// The elements open, innermost last.
    open: Vec<Open>,
    /// The scopes open, innermost last, and how many there were.
    scopes: Vec<Scope>,
    scoped: u32,
    /// How many of each name each scope has, by both numbers.
    named: HashMap<(u32, u32), u32>,
    begun: bool,
    ended: bool,
}

impl Builder {
    /// Whether the template's start was met.
    pub(super) const fn begun(&self) -> bool {
        self.begun
    }

    /// Whether its end was.
    pub(super) const fn ended(&self) -> bool {
        self.ended
    }

    /// Reads the template whose element just started, through its end.
    pub(super) fn read<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &mut Xml<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), Halt> {
        self.begun = true;
        self.hold(TOP, true);
        while let Some(&within) = self.open.last() {
            match xml.next(budget, sink)? {
                Item::Start(tag) => {
                    if !self.opened(within, xml, &tag, budget, sink)? {
                        xml.skip(budget, sink)?;
                    }
                }
                Item::End => {
                    self.open.pop();
                    if let Open::Holder { counts: true, .. } = within {
                        self.scopes.pop();
                    }
                }
                Item::Text(_) | Item::Unknown => {}
                Item::Done => break,
            }
        }
        self.ended = true;
        Ok(())
    }

    /// Opens the element `tag`, started in `within`, unless it holds nothing
    /// that's read, or isn't the template's.
    fn opened<S: Sink<Fault> + ?Sized>(
        &mut self,
        within: Open,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<bool, Halt> {
        let element = xml.element(tag);
        if !is_templates(&element) {
            return Ok(false);
        }
        match within {
            Open::Holder { step, .. } => self.object(step, element.local, xml, tag, budget, sink),
            Open::Field { lends } => {
                if lends && let Some((object, unnamed)) = object(element.local) {
                    let [name] = xml.attributes(tag, [b"name"], sink);
                    self.counted(object, unnamed, name.as_deref(), budget)?;
                }
                Ok(false)
            }
        }
    }

    /// Reads the object `tag`, named `local`, that's in the one at the step
    /// `parent`, opening it if it's one that holds fields or is one; anything
    /// else, a prototype among it, is left out.
    fn object<S: Sink<Fault> + ?Sized>(
        &mut self,
        parent: u32,
        local: &[u8],
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<bool, Halt> {
        let Some((object, unnamed)) = object(local) else {
            return Ok(false);
        };
        let [name] = xml.attributes(tag, [b"name"], sink);
        let name = name.filter(|name| !name.is_empty());
        let (number, nth) = self.counted(object, unnamed, name.as_deref(), budget)?;
        let named = name.is_some();
        let step = Step {
            parent,
            name: number,
            nth,
        };
        let kind = match object {
            Object::Draw | Object::ContentArea => return Ok(false),
            Object::Field => XfaFieldKind::Field,
            Object::ExclGroup => XfaFieldKind::ExclGroup,
            Object::Area | Object::SubformSet => {
                let step = self.fields.step(step, budget)?;
                self.hold(step, false);
                return Ok(true);
            }
            Object::Subform | Object::PageArea | Object::PageSet => {
                let step = self.fields.step(step, budget)?;
                self.hold(step, named || object == Object::PageSet);
                return Ok(true);
            }
        };
        let step = self.fields.step(step, budget)?;
        budget.charge_memory(size_of::<XfaField>())?;
        self.fields.list.push(XfaField {
            name: named.then(|| self.fields.names.shared(number)),
            kind,
            step,
        });
        self.open.push(Open::Field {
            lends: !named && kind == XfaFieldKind::ExclGroup,
        });
        Ok(true)
    }

    /// Opens an object that holds others, at `step`, a scope of its own where
    /// it `counts`.
    fn hold(&mut self, step: u32, counts: bool) {
        self.open.push(Open::Holder { step, counts });
        if counts {
            self.scopes.push(Scope {
                number: self.scoped,
                kinds: [0; OBJECTS.len()],
            });
            self.scoped += 1;
        }
    }

    /// Counts an object in the innermost scope, among those of its `name` and
    /// of its kind: the number of the name it goes by, its own or `unnamed`,
    /// and how many of that were before it.
    fn counted(
        &mut self,
        object: Object,
        unnamed: &str,
        name: Option<&str>,
        budget: &mut Budget,
    ) -> Result<(u32, u32), BudgetExhausted> {
        let name = name.filter(|name| !name.is_empty());
        let number = self.fields.names.number(name.unwrap_or(unnamed), budget)?;
        // The template's own scope is open while anything's read in it.
        let Some(scope) = self.scopes.last_mut() else {
            return Ok((number, 0));
        };
        let of_kind = &mut scope.kinds[object as usize];
        *of_kind += 1;
        if name.is_none() {
            return Ok((number, *of_kind - 1));
        }
        let of_name = match self.named.entry((scope.number, number)) {
            Entry::Occupied(met) => met.into_mut(),
            Entry::Vacant(new) => {
                budget.charge_memory(NAMED)?;
                new.insert(0)
            }
        };
        *of_name += 1;
        Ok((number, *of_name - 1))
    }

    /// The fields read, what counted them let go.
    pub(super) fn finish(self, budget: &mut Budget) -> Fields {
        budget.release_memory(self.named.len() * NAMED);
        self.fields
    }
}

/// Whether `element` may be a template's: in a namespace of XFA's templates, or
/// in none. A template has elements of other versions than its own, pasted in
/// from another form.
pub(super) fn is_templates(element: &Element<'_>) -> bool {
    (element.namespace).is_none_or(|name| versioned(name, NAMESPACE))
}

/// What a name's count in a scope costs to keep.
const NAMED: usize = size_of::<((u32, u32), u32)>() + ENTRY;

/// The object an element named `local` is, and what it's called unnamed.
fn object(local: &[u8]) -> Option<(Object, &'static str)> {
    let is = |unnamed: &str| unnamed.as_bytes().strip_prefix(b"#") == Some(local);
    OBJECTS.into_iter().find(|&(_, unnamed)| is(unnamed))
}
