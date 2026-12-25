//! What the template says of a form's fields: each field and exclusion group,
//! named as the AcroForm names it, with how it binds, its texts for a person
//! who can't see it, and its presence.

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

/// How a field takes its value from the form's data: the `match` of its
/// `bind`.
///
/// `Debug` prints a reference's first 64 bytes, escaped.
#[derive(Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Bind {
    /// By its name, in turn with the fields of that name: `once`, which is
    /// also what a field with no `bind`, and one whose `match` is none of
    /// these, does.
    #[default]
    Once,
    /// Not at all (`none`).
    None,
    /// By its name, one value shared by every field of that name (`global`).
    Global,
    /// By a path to the data (`dataRef`), as it's written: empty where the
    /// `bind` has no `ref`.
    DataRef(Box<str>),
}

impl fmt::Debug for Bind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Once => f.write_str("Once"),
            Self::None => f.write_str("None"),
            Self::Global => f.write_str("Global"),
            Self::DataRef(path) => (f.debug_tuple("DataRef"))
                .field(&quote_max(path.as_bytes(), SHOWN))
                .finish(),
        }
    }
}

/// Whether an object of the template shows and takes part in the form: its
/// `presence`, each stronger than the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[non_exhaustive]
pub enum Presence {
    /// It shows, as one whose presence is none of these does.
    #[default]
    Visible,
    /// It doesn't show, and the room it takes is kept (`invisible`).
    Invisible,
    /// It doesn't show and takes no room (`hidden`).
    Hidden,
    /// It's hidden, and out of the form: it runs nothing and is given no
    /// events (`inactive`).
    Inactive,
}

impl Presence {
    /// The presence an attribute's value names.
    fn named(value: Option<&str>) -> Self {
        match value {
            Some("invisible") => Self::Invisible,
            Some("hidden") => Self::Hidden,
            Some("inactive") => Self::Inactive,
            _ => Self::Visible,
        }
    }
}

/// A field of the form's template ([`Xfa::fields`](super::Xfa::fields)).
///
/// `Debug` prints the name's first 64 bytes, escaped, and the lengths of its
/// texts.
#[derive(Clone)]
pub struct XfaField {
    name: Option<Arc<str>>,
    kind: XfaFieldKind,
    bind: Bind,
    tooltip: Option<Box<str>>,
    speak: Option<Box<str>>,
    speak_disabled: bool,
    presence: Presence,
    effective: Presence,
    prototype: bool,
    cut: bool,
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

    /// How it takes its value from the data.
    #[must_use]
    pub const fn bind(&self) -> &Bind {
        &self.bind
    }

    /// Its tooltip (`toolTip`), each run of white space in it one space and
    /// none at its ends; none where it has none, where that's empty, and where
    /// it holds a reference that stands for nothing known
    /// ([`Fault::XfaValue`]).
    #[must_use]
    pub fn tooltip(&self) -> Option<&str> {
        self.tooltip.as_deref()
    }

    /// The text a screen reader is given for it (`speak`), as
    /// [`tooltip`](Self::tooltip) gives one, whether or not it's
    /// [disabled](Self::speak_is_disabled).
    #[must_use]
    pub fn speak(&self) -> Option<&str> {
        self.speak.as_deref()
    }

    /// Whether its `speak` says that it isn't to be spoken (`disable="1"`).
    #[must_use]
    pub const fn speak_is_disabled(&self) -> bool {
        self.speak_disabled
    }

    /// The text that says what it's for: its tooltip, else its spoken text,
    /// one that's disabled too, as a form may have its only description there.
    #[must_use]
    pub fn alternate_text(&self) -> Option<&str> {
        self.tooltip().or(self.speak())
    }

    /// The presence it gives itself.
    #[must_use]
    pub const fn presence(&self) -> Presence {
        self.presence
    }

    /// The strongest of its own presence and those of the subforms it's in,
    /// which is its own in effect: nothing in a hidden subform shows.
    #[must_use]
    pub const fn effective_presence(&self) -> Presence {
        self.effective
    }

    /// Whether it, or the `bind` or `assist` read of it, is based on a
    /// prototype (`use` or `usehref`). None is followed
    /// ([`Fault::XfaPrototype`]), so it may have what isn't said here.
    #[must_use]
    pub const fn has_prototype(&self) -> bool {
        self.prototype
    }

    /// Whether the read of the template stopped inside it, so it may have
    /// what isn't said here. Its name and its own presence are whole.
    #[must_use]
    pub const fn is_cut(&self) -> bool {
        self.cut
    }
}

impl fmt::Debug for XfaField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.name().map(|name| quote_max(name.as_bytes(), SHOWN));
        f.debug_struct("XfaField")
            .field("name", &name)
            .field("kind", &self.kind)
            .field("bind", &self.bind)
            .field("tooltip", &self.tooltip().map(str::len))
            .field("speak", &self.speak().map(str::len))
            .field("speak_is_disabled", &self.speak_disabled)
            .field("presence", &self.presence)
            .field("effective_presence", &self.effective)
            .field("has_prototype", &self.prototype)
            .field("is_cut", &self.cut)
            .finish()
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
        /// The strongest presence of it and what it's in.
        presence: Presence,
    },
    /// A field, or an exclusion group: the last of the list.
    Field {
        /// Whether what's in it is counted with what's around it, as in an
        /// exclusion group with no name.
        lends: bool,
    },
    /// The last field's `assist`.
    Assist,
    /// A text of it.
    Text(Said),
    /// An element in that text, which goes on through it.
    InText,
}

/// Which of a field's texts one is.
#[derive(Clone, Copy)]
enum Said {
    Tooltip,
    Speak,
}

/// What's been met of the field being read: the first of each is its own.
#[derive(Default)]
struct Met {
    bind: bool,
    tooltip: bool,
    speak: bool,
}

/// A text as it's read, its white space made one space as it comes.
#[derive(Default)]
struct Text {
    said: String,
    /// Whether white space came after what's there.
    space: bool,
    /// Whether it holds a reference to nothing known.
    lost: bool,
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
    /// What's met of the last field, and the text of it that's open.
    met: Met,
    text: Text,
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
        self.hold(TOP, true, Presence::Visible);
        while let Some(&within) = self.open.last() {
            match xml.next(budget, sink)? {
                Item::Start(tag) => {
                    if !self.opened(within, xml, &tag, budget, sink)? {
                        xml.skip(budget, sink)?;
                    }
                }
                Item::End => {
                    self.open.pop();
                    match within {
                        Open::Holder { counts: true, .. } => {
                            self.scopes.pop();
                        }
                        Open::Text(said) => self.said(said, budget),
                        _ => {}
                    }
                }
                Item::Text(text) => {
                    if let Open::Text(_) | Open::InText = within {
                        self.push(&text, budget)?;
                    }
                }
                Item::Unknown => {
                    if let Open::Text(_) | Open::InText = within
                        && !self.text.lost
                    {
                        self.text.lost = true;
                        xml.tell(sink, Fault::XfaValue);
                    }
                }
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
        if let Open::Text(_) | Open::InText = within {
            self.open.push(Open::InText);
            return Ok(true);
        }
        if !is_templates(&element) {
            return Ok(false);
        }
        match within {
            Open::Holder { step, presence, .. } => {
                let within = (step, presence);
                self.object(within, element.local, xml, tag, budget, sink)
            }
            Open::Field { .. } if element.local == b"bind" => {
                if !std::mem::replace(&mut self.met.bind, true) {
                    self.bind(xml, tag, budget, sink)?;
                }
                Ok(false)
            }
            Open::Field { .. } if element.local == b"assist" => {
                self.based(xml, tag, sink);
                self.open.push(Open::Assist);
                Ok(true)
            }
            Open::Field { lends } => {
                if lends && let Some((object, unnamed)) = object(element.local) {
                    let [name] = xml.attributes(tag, [b"name"], sink);
                    self.counted(object, unnamed, name.as_deref(), budget)?;
                }
                Ok(false)
            }
            Open::Assist => {
                let said = match element.local {
                    b"toolTip" if !std::mem::replace(&mut self.met.tooltip, true) => Said::Tooltip,
                    b"speak" if !std::mem::replace(&mut self.met.speak, true) => {
                        let [disable] = xml.attributes(tag, [b"disable"], sink);
                        if let Some(field) = self.fields.list.last_mut() {
                            field.speak_disabled = disable.as_deref() == Some("1");
                        }
                        Said::Speak
                    }
                    _ => return Ok(false),
                };
                self.based(xml, tag, sink);
                self.open.push(Open::Text(said));
                Ok(true)
            }
            Open::Text(_) | Open::InText => Ok(false),
        }
    }

    /// Reads the last field's `bind`.
    fn bind<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), BudgetExhausted> {
        self.based(xml, tag, sink);
        let [by, path] = xml.attributes(tag, [b"match", b"ref"], sink);
        let bind = match by.as_deref() {
            Some("none") => Bind::None,
            Some("global") => Bind::Global,
            Some("dataRef") => {
                let path = path.unwrap_or_default();
                budget.charge_memory(path.len())?;
                Bind::DataRef(path.into())
            }
            _ => Bind::Once,
        };
        if let Some(field) = self.fields.list.last_mut() {
            field.bind = bind;
        }
        Ok(())
    }

    /// Marks the last field, and tells, where `tag`, a piece of it, is based
    /// on a prototype.
    fn based<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        sink: &mut S,
    ) {
        if has_prototype(xml, tag, sink)
            && let Some(field) = self.fields.list.last_mut()
        {
            field.prototype = true;
        }
    }

    /// Adds to the text that's open.
    fn push(&mut self, more: &str, budget: &mut Budget) -> Result<(), BudgetExhausted> {
        let Text { said, space, lost } = &mut self.text;
        if *lost {
            return Ok(());
        }
        let before = said.len();
        for c in more.chars() {
            if c.is_whitespace() {
                *space = true;
                continue;
            }
            if std::mem::take(space) && !said.is_empty() {
                said.push(' ');
            }
            said.push(c);
        }
        budget.charge_memory(said.len() - before)
    }

    /// Gives the text that closed to the last field, unless it's lost or
    /// empty.
    fn said(&mut self, which: Said, budget: &mut Budget) {
        let Text { said, lost, .. } = std::mem::take(&mut self.text);
        if lost {
            budget.release_memory(said.len());
            return;
        }
        let Some(field) = self.fields.list.last_mut().filter(|_| !said.is_empty()) else {
            return;
        };
        match which {
            Said::Tooltip => field.tooltip = Some(said.into()),
            Said::Speak => field.speak = Some(said.into()),
        }
    }

    /// Reads the object `tag`, named `local`, that's in the one at the step
    /// and of the presence `within`, opening it if it's one that holds fields or is one; anything
    /// else, a prototype among it, is left out.
    fn object<S: Sink<Fault> + ?Sized>(
        &mut self,
        (parent, around): (u32, Presence),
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
        if let Object::Draw | Object::ContentArea = object {
            return Ok(false);
        }
        let step = self.fields.step(step, budget)?;
        let prototype = has_prototype(xml, tag, sink);
        let own = |sink: &mut S| {
            let [presence] = xml.attributes(tag, [b"presence"], sink);
            Presence::named(presence.as_deref())
        };
        let kind = match object {
            Object::Field => XfaFieldKind::Field,
            Object::ExclGroup => XfaFieldKind::ExclGroup,
            Object::Subform => {
                let presence = around.max(own(sink));
                self.hold(step, named, presence);
                return Ok(true);
            }
            // The rest have no presence of their own.
            _ => {
                let counts = match object {
                    Object::PageSet => true,
                    Object::PageArea => named,
                    _ => false,
                };
                self.hold(step, counts, around);
                return Ok(true);
            }
        };
        let presence = own(sink);
        budget.charge_memory(size_of::<XfaField>())?;
        self.fields.list.push(XfaField {
            name: named.then(|| self.fields.names.shared(number)),
            kind,
            bind: Bind::default(),
            tooltip: None,
            speak: None,
            speak_disabled: false,
            presence,
            effective: around.max(presence),
            prototype,
            cut: false,
            step,
        });
        self.met = Met::default();
        self.open.push(Open::Field {
            lends: !named && kind == XfaFieldKind::ExclGroup,
        });
        Ok(true)
    }

    /// Opens an object that holds others, at `step`, a scope of its own where
    /// it `counts`, what's in it of `presence` at least.
    fn hold(&mut self, step: u32, counts: bool, presence: Presence) {
        self.open.push(Open::Holder {
            step,
            counts,
            presence,
        });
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

    /// The fields read, the last cut where it's still open, and what counted
    /// them let go.
    pub(super) fn finish(mut self, budget: &mut Budget) -> Fields {
        budget.release_memory(self.named.len() * NAMED + self.text.said.len());
        let is_open = |open: &Open| matches!(open, Open::Field { .. });
        if self.open.iter().any(is_open)
            && let Some(field) = self.fields.list.last_mut()
        {
            field.cut = true;
        }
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

/// Whether `tag` is based on a prototype, which is told, as none is followed.
fn has_prototype<S: Sink<Fault> + ?Sized>(
    xml: &Xml<'_>,
    tag: &BytesStart<'_>,
    sink: &mut S,
) -> bool {
    let named = xml.attributes(tag, [b"use", b"usehref"], sink);
    let based = (named.iter().flatten()).any(|named| !named.is_empty());
    if based {
        xml.tell(sink, Fault::XfaPrototype);
    }
    based
}

/// The object an element named `local` is, and what it's called unnamed.
fn object(local: &[u8]) -> Option<(Object, &'static str)> {
    let is = |unnamed: &str| unnamed.as_bytes().strip_prefix(b"#") == Some(local);
    OBJECTS.into_iter().find(|&(_, unnamed)| is(unnamed))
}
