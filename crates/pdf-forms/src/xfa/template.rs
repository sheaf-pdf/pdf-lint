//! What the template says of a form's fields: each field and exclusion group,
//! named as the AcroForm names it, with how it binds, its texts for a person
//! who can't see it, and its presence.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::sync::Arc;

use pdf_objects::fault::{Sink, quote_max};
use pdf_objects::limits::{Budget, BudgetExhausted};
use quick_xml::events::BytesStart;

use super::SHOWN;
use super::names::Names;
use super::values::NoValue;
use super::xml::{Element, Halt, Item, Unknown, Xml, versioned};
use crate::fault::Fault;

/// What the namespaces of a template begin with, the version after it.
const NAMESPACE: &[u8] = b"http://www.xfa.org/schema/xfa-template/";

/// No step, and so no parent: what's in the template itself; and no field.
pub(super) const TOP: u32 = u32::MAX;

/// What an entry of a map costs beside what it holds: its share of the map's
/// room, which is up to twice what's in it.
pub(super) const ENTRY: usize = 24;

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
pub(super) enum Object {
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
    /// these, does. One whose `match` doesn't read is given as this too, and
    /// has no value ([`NoValue::AttributeUnread`](super::NoValue::AttributeUnread)).
    #[default]
    Once,
    /// Not at all (`none`).
    None,
    /// By its name, one value shared by every field of that name (`global`).
    Global,
    /// By a path to the data (`dataRef`), as it's written: empty where the
    /// `bind` has no `ref`, or one that doesn't read.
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
    /// Whether an attribute that would say more of it isn't known.
    unread: bool,
    /// Why how it binds isn't known, where it isn't: it, or its `bind`, is
    /// based on a prototype that may say, or has an attribute that isn't
    /// known, or the read stopped before one.
    unbound: Option<NoValue>,
    /// Whether it's a list of which more than one item may be chosen.
    multiple: bool,
    /// Whether it has a picture that its value may be shown, or be in the
    /// data, by.
    pictured: bool,
    /// The first [`STATES`] of a field's first `items`, or the first of each
    /// button's of an exclusion group: empty for one lost.
    items: Vec<Box<str>>,
    /// The step its full name ends in.
    step: u32,
    /// Where its element begins.
    offset: u32,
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

    /// Where its element begins: the offset in the decoded data
    /// ([`Packet::data`](super::Packet::data)) of the packet the template is
    /// read from, the first named `template` or the one that holds the whole.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset as usize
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

    /// Whether it, or a piece of it that's read (its `bind`, `assist`, `ui`,
    /// `items` or `format`, or a button of an exclusion group), is based on a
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

    /// Whether there may be more to it than was read.
    pub(super) const fn is_partly_read(&self) -> bool {
        self.prototype || self.cut || self.unread
    }

    /// How it binds, or why that isn't known.
    pub(super) fn binds(&self) -> Result<&Bind, NoValue> {
        self.unbound.map_or(Ok(&self.bind), Err)
    }

    /// Whether more than one item of it may be chosen, its value a list.
    pub(super) const fn is_multiple(&self) -> bool {
        self.multiple
    }

    /// Whether a picture may have the AcroForm's value written another way.
    pub(super) const fn is_pictured(&self) -> bool {
        self.pictured
    }

    /// What it has for its states: for a check box when it's on, off and
    /// neither, and for an exclusion group each button's when it's on; empty
    /// for one that isn't known.
    pub(super) fn items(&self) -> &[Box<str>] {
        &self.items
    }
}

impl fmt::Debug for XfaField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.name().map(|name| quote_max(name.as_bytes(), SHOWN));
        f.debug_struct("XfaField")
            .field("name", &name)
            .field("kind", &self.kind)
            .field("offset", &self.offset)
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

/// The template's field an AcroForm's field is found to be
/// ([`Xfa::find`](super::Xfa::find)), by its index in
/// [`Xfa::fields`](super::Xfa::fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Found {
    /// The one of that very name.
    Exact(usize),
    /// None has the name, and one alone has it but for its places: that one,
    /// of which the AcroForm's is most often another instance, as where a
    /// form's layout repeats a row. What the template says of the field is
    /// true of it, its tooltip say; that its value is the same isn't known.
    OtherInstance(usize),
}

impl Found {
    /// The field's index in [`Xfa::fields`](super::Xfa::fields).
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Exact(index) | Self::OtherInstance(index) => index,
        }
    }
}

/// How many states a check box may have: on, off and neither. No more of a
/// field's `items` are kept, which may be a long list's.
const STATES: usize = 3;

/// An object of the template that takes a place, in the template's order, each
/// before what's in it. The data is bound over these once the whole template
/// is read, as a subform's `bind` and `occur` may come after what's in it.
pub(super) struct Outlined {
    pub(super) object: Object,
    /// Where what's in it ends among them.
    pub(super) end: u32,
    /// The scope it's counted in, and whether what's in it is counted there
    /// too.
    pub(super) scope: u32,
    pub(super) lends: bool,
    /// The number of the name it goes by, and whether that's its own.
    pub(super) name: u32,
    pub(super) named: bool,
    /// The field it is, or [`TOP`].
    pub(super) field: u32,
    /// A subform's first `bind`, and an object's first `occur`.
    bind: Option<Bind>,
    occur: Option<Occur>,
    /// Why it may be based on something that says more of it, and why its `bind`
    /// may: a prototype, or an attribute that isn't known.
    based: Option<NoValue>,
    bind_based: Option<NoValue>,
    /// Whether its `occur` may be too, or how often it occurs isn't told by that
    /// alone.
    occur_based: bool,
    /// Whether the read stopped inside it.
    pub(super) cut: bool,
}

/// How many times an object may be in the form its template makes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Occur {
    pub(super) least: u32,
    /// `u32::MAX` where there's no end to them.
    pub(super) most: u32,
}

impl Occur {
    pub(super) const ONCE: Self = Occur { least: 1, most: 1 };
    const ANY: Self = Occur {
        least: 0,
        most: u32::MAX,
    };

    /// What an `occur`'s attributes say: a `min` that isn't a count is 1, and
    /// a `max` the same as the `min` where it isn't one, and any number where
    /// it's negative. A `max` of 0 is of none, whatever the `min`.
    fn named(min: Option<&str>, max: Option<&str>) -> Self {
        let number = |value: Option<&str>| value.and_then(|value| value.trim().parse::<i32>().ok());
        let least = number(min).and_then(|min| min.try_into().ok()).unwrap_or(1);
        match number(max).map(u32::try_from) {
            Some(Ok(0)) => Occur { least, most: 0 },
            Some(Ok(most)) => Occur {
                least,
                most: most.max(least),
            },
            Some(Err(_)) => Occur {
                least,
                most: u32::MAX,
            },
            None => Occur {
                least,
                most: least.max(1),
            },
        }
    }
}

impl Outlined {
    /// How it binds, once where it says nothing, or why that isn't known.
    pub(super) fn binds(&self) -> Result<&Bind, NoValue> {
        match &self.bind {
            Some(bind) => self.bind_based.map_or(Ok(bind), Err),
            None => self.based.map_or(Ok(&Bind::Once), Err),
        }
    }

    /// How often it may occur, and none where that isn't known: a prototype, an
    /// attribute that doesn't read, or what the read stopped before, may say. A
    /// page, and a set of them, occurs as often as the form's length has it, and
    /// what isn't a subform, or a set of them, once.
    pub(super) fn occurs(&self) -> Option<Occur> {
        let unsaid = match self.object {
            Object::PageSet | Object::PageArea => Occur::ANY,
            Object::Subform | Object::SubformSet => Occur::ONCE,
            _ => return Some(Occur::ONCE),
        };
        match self.occur {
            Some(occur) => (!self.occur_based).then_some(occur),
            None => {
                let is_known = self.based.is_none() && !self.occur_based && !self.cut;
                is_known.then_some(unsaid)
            }
        }
    }
}

/// The fields of a template, and two trees their full names are looked up in,
/// each step kept once however many fields are under it.
#[derive(Clone, Default)]
pub(super) struct Fields {
    names: Names,
    list: Vec<XfaField>,
    /// The steps their full names are made of, each with the first field that
    /// ends there, or [`TOP`].
    steps: Vec<(Step, u32)>,
    /// Each step by its parent, its name and its place.
    exact: HashMap<Step, u32>,
    /// The steps of those names without their places, all of one name in one
    /// step being one, by its parent and its name.
    bare: HashMap<(u32, u32), u32>,
    /// What ends at each of them.
    ends: Vec<End>,
}

/// Which fields' names end at a step without its place.
#[derive(Clone, Copy)]
enum End {
    None,
    One(u32),
    Several,
}

/// Where an object is in both trees.
#[derive(Clone, Copy)]
struct At {
    /// Its step, or [`TOP`].
    step: u32,
    /// Its step without its place, or [`TOP`].
    bare: u32,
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
    /// Each name, by its number.
    pub(super) const fn names(&self) -> &Names {
        &self.names
    }

    /// Each field, in the packet's order.
    pub(super) fn list(&self) -> &[XfaField] {
        &self.list
    }

    /// The full name of the field at `index`.
    pub(super) fn full_name(&self, index: usize) -> Option<String> {
        let mut up = Vec::new();
        let mut at = self.list.get(index)?.step;
        while let Some((step, _)) = self.steps.get(at as usize) {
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

    /// The field an AcroForm's of the full name `name` is.
    pub(super) fn find(&self, name: &str) -> Option<Found> {
        let exact = self.exactly(name).map(Found::Exact);
        exact.or_else(|| self.without_places(name).map(Found::OtherInstance))
    }

    /// The first field of the full name `name`.
    fn exactly(&self, name: &str) -> Option<usize> {
        let field = self.steps[self.step(name)? as usize].1;
        (field != TOP).then_some(field as usize)
    }

    /// Whether `name` is the full name of an object that holds others, and of
    /// no field.
    pub(super) fn is_holders(&self, name: &str) -> bool {
        (self.step(name)).is_some_and(|step| self.steps[step as usize].1 == TOP)
    }

    /// The step the full name `name` ends in.
    fn step(&self, name: &str) -> Option<u32> {
        let mut parent = TOP;
        for written in steps_of(name) {
            let (name, nth) = placed(written);
            let name = self.names.find(&unescaped(name))?;
            // As `full_name` writes it: `[01]` is no place of its.
            let digits = nth.filter(|nth| *nth == "0" || !nth.starts_with('0'))?;
            let nth = digits.parse().ok()?;
            parent = *self.exact.get(&Step { parent, name, nth })?;
        }
        Some(parent)
    }

    /// The one field whose full name is `name` but for their places.
    fn without_places(&self, name: &str) -> Option<usize> {
        match self.end(name)? {
            End::One(field) => Some(field as usize),
            End::None | End::Several => None,
        }
    }

    /// Whether several fields' full names are `name` but for their places.
    pub(super) fn is_several(&self, name: &str) -> bool {
        matches!(self.end(name), Some(End::Several))
    }

    /// What ends at `name` without its places.
    fn end(&self, name: &str) -> Option<End> {
        let mut parent = TOP;
        for written in steps_of(name) {
            let name = self.names.find(&unescaped(placed(written).0))?;
            parent = *self.bare.get(&(parent, name))?;
        }
        self.ends.get(parent as usize).copied()
    }

    /// Where an object is, the `nth` of the name `name` in the one at
    /// `parent`: new steps where it's at none that's been met, charged to the
    /// budget's memory then. Two objects are at one step only where one's name
    /// is what the other, unnamed, is called.
    fn at(
        &mut self,
        parent: At,
        name: u32,
        nth: u32,
        budget: &mut Budget,
    ) -> Result<At, BudgetExhausted> {
        // Either tree has fewer steps than the packet has bytes, which are
        // under 2^32.
        let step = Step {
            parent: parent.step,
            name,
            nth,
        };
        let step = match self.exact.entry(step) {
            Entry::Occupied(met) => *met.get(),
            Entry::Vacant(new) => {
                budget.charge_memory(STEP)?;
                self.steps.push((step, TOP));
                *new.insert(self.steps.len() as u32 - 1)
            }
        };
        let bare = match self.bare.entry((parent.bare, name)) {
            Entry::Occupied(met) => *met.get(),
            Entry::Vacant(new) => {
                budget.charge_memory(BARE)?;
                self.ends.push(End::None);
                *new.insert(self.ends.len() as u32 - 1)
            }
        };
        Ok(At { step, bare })
    }

    /// Adds `field`, whose name ends `at` there.
    fn add(&mut self, field: XfaField, at: At) {
        let index = self.list.len() as u32;
        self.list.push(field);
        if let Some((_, first)) = self.steps.get_mut(at.step as usize)
            && *first == TOP
        {
            *first = index;
        }
        if let Some(end) = self.ends.get_mut(at.bare as usize) {
            *end = match end {
                End::None => End::One(index),
                End::One(_) | End::Several => End::Several,
            };
        }
    }

    /// How many steps there are without their places.
    #[cfg(test)]
    pub(super) fn bare_steps(&self) -> usize {
        self.ends.len()
    }
}

/// What a step of a full name costs to keep, and one without its place.
const STEP: usize = size_of::<(Step, u32)>() + size_of::<(Step, u32)>() + ENTRY;
const BARE: usize = size_of::<((u32, u32), u32)>() + size_of::<End>() + ENTRY;

/// The steps of a full name: what's between its periods, but for those with a
/// `\` before them, which are a name's own.
fn steps_of(name: &str) -> impl Iterator<Item = &str> {
    let mut before = '.';
    name.split(move |c| {
        let ends = c == '.' && before != '\\';
        before = c;
        ends
    })
}

/// A step's name, as it's written, and the digits of its place, if it has one.
fn placed(step: &str) -> (&str, Option<&str>) {
    let split = step
        .strip_suffix(']')
        .and_then(|step| step.rsplit_once('['));
    match split {
        Some((name, nth)) if !nth.is_empty() && nth.bytes().all(|b| b.is_ascii_digit()) => {
            (name, Some(nth))
        }
        _ => (step, None),
    }
}

/// A name whose periods are written `\.`.
fn unescaped(name: &str) -> Cow<'_, str> {
    match name.contains("\\.") {
        true => Cow::Owned(name.replace("\\.", ".")),
        false => Cow::Borrowed(name),
    }
}

/// An element open in the template, by what's read of it.
#[derive(Clone, Copy)]
enum Open {
    /// The template itself, or an object that holds others.
    Holder {
        at: At,
        /// Whether what's in it is counted apart from what's around it.
        counts: bool,
        /// The strongest presence of it and what it's in.
        presence: Presence,
        /// Which of the outline it is, or [`TOP`] for the template.
        object: u32,
    },
    /// A field, or an exclusion group: the last of the list.
    Field {
        /// Which of the outline it is.
        object: u32,
        /// Whether what's in it is counted with what's around it, as in an
        /// exclusion group with no name.
        lends: bool,
    },
    /// The last field's `assist`, and its `ui`.
    Assist,
    Ui,
    /// Its `format` or its `bind`, either of which may hold a picture.
    Format,
    /// A field of it, where it's an exclusion group: one of its buttons.
    Button,
    /// The first `items` of it, or of the button that's open.
    Items {
        button: bool,
    },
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
    Picture,
    Item,
}

/// What's been met of the field being read: the first of each is its own.
#[derive(Default)]
struct Met {
    /// Why the field itself may be based on something that says more of it.
    based: Option<NoValue>,
    bind: bool,
    /// Whether whether it's a list isn't known.
    choice_unread: bool,
    tooltip: bool,
    speak: bool,
    /// Its `items`, or those of the button of it that's open, and how many of
    /// them.
    items: bool,
    counted: usize,
}

/// A text as it's read, its white space made one space as it comes, unless
/// it's an item's.
#[derive(Default)]
struct Text {
    said: String,
    /// Whether its white space is kept.
    raw: bool,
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
    outline: Vec<Outlined>,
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
        let top = At {
            step: TOP,
            bare: TOP,
        };
        self.hold(top, true, Presence::Visible, TOP);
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
                        Open::Holder { counts, object, .. } => {
                            if counts {
                                self.scopes.pop();
                            }
                            self.closed(object);
                        }
                        Open::Field { object, .. } => {
                            self.closed(object);
                            // One with no `bind` binds once.
                            if !self.met.bind {
                                self.binds(self.met.based);
                            }
                        }
                        Open::Text(said) => self.said(said, budget)?,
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
            Open::Holder { object, .. } if element.local == b"bind" => {
                self.subforms_bind(object, xml, tag, budget, sink)?;
                Ok(false)
            }
            Open::Holder { object, .. } if element.local == b"occur" => {
                self.occur(object, xml, tag, sink);
                Ok(false)
            }
            Open::Holder { at, presence, .. } => {
                let within = (at, presence);
                self.object(within, element.local, xml, tag, budget, sink)
            }
            Open::Field { .. } if element.local == b"bind" => {
                if std::mem::replace(&mut self.met.bind, true) {
                    return Ok(false);
                }
                self.bind(xml, tag, budget, sink)?;
                self.open.push(Open::Format);
                Ok(true)
            }
            Open::Field { .. } if element.local == b"format" => {
                self.based(xml, tag, sink);
                self.open.push(Open::Format);
                Ok(true)
            }
            Open::Field { .. } if element.local == b"items" && !self.is_group() => {
                Ok(self.items(false, xml, tag, sink))
            }
            Open::Field { .. } if element.local == b"assist" => {
                self.based(xml, tag, sink);
                self.open.push(Open::Assist);
                Ok(true)
            }
            Open::Field { .. } if element.local == b"ui" => {
                self.based(xml, tag, sink);
                self.open.push(Open::Ui);
                Ok(true)
            }
            Open::Field { lends, .. } => {
                if lends && let Some((object, unnamed)) = object(element.local) {
                    let name = name_of(xml, tag, sink);
                    self.counted(object, unnamed, name.as_deref(), budget)?;
                }
                if element.local != b"field" || !self.is_group() {
                    return Ok(false);
                }
                // In a set with a name it's counted with none it could move, but
                // it may take a value of its own.
                if !lends && let Some(name) = name_of(xml, tag, &mut ()) {
                    let number = self.fields.names.number(&name, budget)?;
                    self.outline(Object::Field, TOP, number, true, budget)?;
                }
                self.based(xml, tag, sink);
                self.met.items = false;
                self.open.push(Open::Button);
                Ok(true)
            }
            Open::Button if element.local == b"items" => Ok(self.items(true, xml, tag, sink)),
            Open::Button => Ok(false),
            Open::Items { button } => {
                let most = if button { 1 } else { STATES };
                if self.met.counted == most {
                    return Ok(false);
                }
                self.met.counted += 1;
                self.based(xml, tag, sink);
                self.text.raw = true;
                self.open.push(Open::Text(Said::Item));
                Ok(true)
            }
            Open::Format => {
                let is_picture = element.local == b"picture";
                if is_picture {
                    self.based(xml, tag, sink);
                    self.open.push(Open::Text(Said::Picture));
                }
                Ok(is_picture)
            }
            Open::Ui => {
                if element.local == b"choiceList" {
                    self.based(xml, tag, sink);
                    let [open] = xml.attributes(tag, [b"open"], sink);
                    match open {
                        Ok(open) => {
                            if let Some(field) = self.fields.list.last_mut() {
                                field.multiple |= open.as_deref() == Some("multiSelect");
                            }
                        }
                        // What it binds to, a group or a value, isn't known.
                        Err(Unknown) => {
                            self.met.choice_unread = true;
                            if self.met.bind {
                                self.binds(self.fields.list.last().and_then(|field| field.unbound));
                            }
                        }
                    }
                }
                Ok(false)
            }
            Open::Assist => {
                let said = match element.local {
                    b"toolTip" if !std::mem::replace(&mut self.met.tooltip, true) => Said::Tooltip,
                    b"speak" if !std::mem::replace(&mut self.met.speak, true) => {
                        let [disable] = xml.attributes(tag, [b"disable"], sink);
                        if let Some(field) = self.fields.list.last_mut() {
                            field.speak_disabled = known(disable).as_deref() == Some("1");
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

    /// Whether the last field is an exclusion group.
    fn is_group(&self) -> bool {
        (self.fields.list.last()).is_some_and(|field| field.kind == XfaFieldKind::ExclGroup)
    }

    /// Opens the `items` that `tag` starts, of a `button` or of the last field
    /// itself, where they're the first of it.
    fn items<S: Sink<Fault> + ?Sized>(
        &mut self,
        button: bool,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        sink: &mut S,
    ) -> bool {
        if std::mem::replace(&mut self.met.items, true) {
            return false;
        }
        self.based(xml, tag, sink);
        self.met.counted = 0;
        self.open.push(Open::Items { button });
        true
    }

    /// Reads the last field's `bind`.
    fn bind<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), BudgetExhausted> {
        let based = self.based(xml, tag, sink);
        let (bind, unread) = bind_of(xml, tag, budget, sink)?;
        if let Some(field) = self.fields.list.last_mut() {
            field.bind = bind;
        }
        self.binds(based.or(unread));
        Ok(())
    }

    /// Has how the last field binds known, but for why it isn't.
    fn binds(&mut self, unbound: Option<NoValue>) {
        let is_unread = self.met.choice_unread;
        if let Some(field) = self.fields.list.last_mut() {
            field.unbound = unbound.or(is_unread.then_some(NoValue::AttributeUnread));
        }
    }

    /// Reads the first `bind` of the outline's `object`, a subform.
    fn subforms_bind<S: Sink<Fault> + ?Sized>(
        &mut self,
        object: u32,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<(), BudgetExhausted> {
        let of = self.outline.get_mut(object as usize);
        if let Some(of) = of.filter(|of| of.object == Object::Subform && of.bind.is_none()) {
            let based = based_on(xml, tag, sink);
            let (bind, unread) = bind_of(xml, tag, budget, sink)?;
            of.bind_based = based.or(unread);
            of.bind = Some(bind);
        }
        Ok(())
    }

    /// Reads the first `occur` of the outline's `object`.
    fn occur<S: Sink<Fault> + ?Sized>(
        &mut self,
        object: u32,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        sink: &mut S,
    ) {
        let of = self.outline.get_mut(object as usize);
        // An area has none.
        if let Some(of) = of.filter(|of| of.object != Object::Area && of.occur.is_none()) {
            of.occur_based |= based_on(xml, tag, sink).is_some();
            let [min, max] = xml.attributes(tag, [b"min", b"max"], sink);
            of.occur_based |= min.is_err() || max.is_err();
            let (min, max) = (known(min), known(max));
            of.occur = Some(Occur::named(min.as_deref(), max.as_deref()));
        }
    }

    /// Closes the outline's `object`: what's in it ends here.
    fn closed(&mut self, object: u32) {
        let end = self.outline.len() as u32;
        if let Some(object) = self.outline.get_mut(object as usize) {
            object.end = end;
        }
    }

    /// Marks the last field, and tells, where `tag`, a piece of it, is based
    /// on a prototype, or may be: why it may have more than it says.
    fn based<S: Sink<Fault> + ?Sized>(
        &mut self,
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        sink: &mut S,
    ) -> Option<NoValue> {
        let based = based_on(xml, tag, sink);
        if let Some(field) = self.fields.list.last_mut() {
            field.prototype |= based == Some(NoValue::Prototype);
            field.unread |= based == Some(NoValue::AttributeUnread);
        }
        based
    }

    /// Adds to the text that's open.
    fn push(&mut self, more: &str, budget: &mut Budget) -> Result<(), BudgetExhausted> {
        let Text {
            said,
            raw,
            space,
            lost,
        } = &mut self.text;
        if *lost {
            return Ok(());
        }
        if *raw {
            budget.charge_memory(more.len())?;
            said.push_str(more);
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

    /// Gives the text that closed to the last field: a tooltip or a spoken
    /// text unless it's lost or empty, an item whatever it is, and of a picture
    /// whether there is one.
    fn said(&mut self, which: Said, budget: &mut Budget) -> Result<(), BudgetExhausted> {
        let Text { said, lost, .. } = std::mem::take(&mut self.text);
        let length = said.len();
        let is_some = lost || !said.is_empty();
        let said: Option<Box<str>> = (!lost && !said.is_empty()).then(|| said.into());
        let Some(field) = self.fields.list.last_mut() else {
            return Ok(());
        };
        let is_kept = match which {
            Said::Item => {
                // Its place, the list of them grown among it.
                budget.charge_memory(2 * size_of::<Box<str>>())?;
                field.items.push(said.unwrap_or_default());
                !lost
            }
            Said::Picture => {
                field.pictured |= is_some;
                false
            }
            Said::Tooltip => {
                field.tooltip = said;
                !lost
            }
            Said::Speak => {
                field.speak = said;
                !lost
            }
        };
        if !is_kept {
            budget.release_memory(length);
        }
        Ok(())
    }

    /// Reads the object `tag`, named `local`, that's in the one there and of
    /// the presence `within`, opening it if it's a field or holds some;
    /// anything else, a prototype among it, is left out.
    fn object<S: Sink<Fault> + ?Sized>(
        &mut self,
        (parent, around): (At, Presence),
        local: &[u8],
        xml: &Xml<'_>,
        tag: &BytesStart<'_>,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<bool, Halt> {
        let Some((object, unnamed)) = object(local) else {
            return Ok(false);
        };
        let name = name_of(xml, tag, sink);
        let (number, nth) = self.counted(object, unnamed, name.as_deref(), budget)?;
        let named = name.is_some();
        if let Object::Draw | Object::ContentArea = object {
            return Ok(false);
        }
        let at = self.fields.at(parent, number, nth, budget)?;
        let based = based_on(xml, tag, sink);
        let index = self.outline.len() as u32 - 1;
        let outlined = &mut self.outline[index as usize];
        outlined.based = based;
        let own = |sink: &mut S| {
            let [presence] = xml.attributes(tag, [b"presence"], sink);
            Presence::named(known(presence).as_deref())
        };
        let kind = match object {
            Object::Field => XfaFieldKind::Field,
            Object::ExclGroup => XfaFieldKind::ExclGroup,
            Object::Subform => {
                let presence = around.max(own(sink));
                outlined.lends = !named;
                self.hold(at, named, presence, index);
                return Ok(true);
            }
            // The rest have no presence of their own.
            _ => {
                let counts = match object {
                    Object::PageSet => true,
                    Object::PageArea => named,
                    _ => false,
                };
                outlined.lends = !counts;
                if object == Object::SubformSet {
                    // Which of what's in it occur is then the data's to say.
                    let [relation] = xml.attributes(tag, [b"relation"], sink);
                    outlined.occur_based = match relation {
                        Ok(relation) => relation.is_some_and(|relation| relation != "ordered"),
                        Err(Unknown) => true,
                    };
                }
                self.hold(at, counts, around, index);
                return Ok(true);
            }
        };
        let presence = own(sink);
        budget.charge_memory(size_of::<XfaField>())?;
        let field = XfaField {
            name: named.then(|| self.fields.names.shared(number)),
            kind,
            bind: Bind::default(),
            tooltip: None,
            speak: None,
            speak_disabled: false,
            presence,
            effective: around.max(presence),
            prototype: based == Some(NoValue::Prototype),
            cut: false,
            unread: based == Some(NoValue::AttributeUnread),
            unbound: Some(NoValue::Stopped),
            multiple: false,
            pictured: false,
            items: Vec::new(),
            step: at.step,
            offset: xml.offset(),
        };
        outlined.field = self.fields.list.len() as u32;
        // The buttons of a set with no name are counted beside it.
        let lends = !named && kind == XfaFieldKind::ExclGroup;
        outlined.lends = lends;
        self.fields.add(field, at);
        self.met = Met {
            based,
            ..Met::default()
        };
        self.open.push(Open::Field {
            object: index,
            lends,
        });
        Ok(true)
    }

    /// Opens an object that holds others, `at` there and the outline's
    /// `object`, a scope of its own where it `counts`, what's in it of
    /// `presence` at least.
    fn hold(&mut self, at: At, counts: bool, presence: Presence, object: u32) {
        self.open.push(Open::Holder {
            at,
            counts,
            presence,
            object,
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
    /// of its kind, and adds it to the outline: the number of the name it goes
    /// by, its own or `unnamed`, and how many of that were before it.
    fn counted(
        &mut self,
        object: Object,
        unnamed: &str,
        name: Option<&str>,
        budget: &mut Budget,
    ) -> Result<(u32, u32), BudgetExhausted> {
        let number = self.fields.names.number(name.unwrap_or(unnamed), budget)?;
        // The template's own scope is open while anything's read in it.
        let Some(scope) = self.scopes.last_mut() else {
            return Ok((number, 0));
        };
        let within = scope.number;
        self.outline(object, within, number, name.is_some(), budget)?;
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

    /// Adds an object to the outline, in `scope`, by the number of the `name` it
    /// goes by, and whether that's its own.
    fn outline(
        &mut self,
        object: Object,
        scope: u32,
        name: u32,
        named: bool,
        budget: &mut Budget,
    ) -> Result<(), BudgetExhausted> {
        budget.charge_memory(size_of::<Outlined>())?;
        self.outline.push(Outlined {
            object,
            end: self.outline.len() as u32 + 1,
            scope,
            lends: false,
            name,
            named,
            field: TOP,
            bind: None,
            occur: None,
            based: None,
            bind_based: None,
            occur_based: false,
            cut: false,
        });
        Ok(())
    }

    /// The fields read, the last cut where it's still open, and the outline of
    /// the template, charged to the budget yet, each object still open cut;
    /// what counted them is let go.
    pub(super) fn finish(mut self, budget: &mut Budget) -> (Fields, Vec<Outlined>) {
        budget.release_memory(self.named.len() * NAMED + self.text.said.len());
        for open in std::mem::take(&mut self.open) {
            let (Open::Holder { object, .. } | Open::Field { object, .. }) = open else {
                continue;
            };
            self.closed(object);
            if let Some(object) = self.outline.get_mut(object as usize) {
                object.cut = true;
            }
            if let Open::Field { .. } = open
                && let Some(field) = self.fields.list.last_mut()
            {
                field.cut = true;
            }
        }
        (self.fields, self.outline)
    }
}

/// What `outline` was charged to the budget's memory.
pub(super) fn outlined(outline: &[Outlined]) -> usize {
    let path = |object: &Outlined| match &object.bind {
        Some(Bind::DataRef(path)) => path.len(),
        _ => 0,
    };
    size_of_val(outline) + outline.iter().map(path).sum::<usize>()
}

/// What `tag`, a `bind`, says, and why that isn't known, where it isn't.
fn bind_of<S: Sink<Fault> + ?Sized>(
    xml: &Xml<'_>,
    tag: &BytesStart<'_>,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<(Bind, Option<NoValue>), BudgetExhausted> {
    let [by, path] = xml.attributes(tag, [b"match", b"ref"], sink);
    let Ok(by) = by else {
        return Ok((Bind::Once, Some(NoValue::AttributeUnread)));
    };
    let bind = match by.as_deref() {
        Some("none") => Bind::None,
        Some("global") => Bind::Global,
        Some("dataRef") => {
            let unread = path.is_err().then_some(NoValue::AttributeUnread);
            let path = known(path).unwrap_or_default();
            budget.charge_memory(path.len())?;
            return Ok((Bind::DataRef(path.into()), unread));
        }
        _ => Bind::Once,
    };
    Ok((bind, None))
}

/// An attribute's value, or none where it has none that's known.
fn known(value: Result<Option<Cow<'_, str>>, Unknown>) -> Option<Cow<'_, str>> {
    value.ok().flatten()
}

/// Whether `element` may be a template's: in a namespace of XFA's templates, or
/// in none. A template has elements of other versions than its own, pasted in
/// from another form.
pub(super) fn is_templates(element: &Element<'_>) -> bool {
    (element.namespace).is_none_or(|name| versioned(name, NAMESPACE))
}

/// What a name's count in a scope costs to keep.
const NAMED: usize = size_of::<((u32, u32), u32)>() + ENTRY;

/// The name `tag` gives itself; an empty one is none.
fn name_of<'t, 'x, S: Sink<Fault> + ?Sized>(
    xml: &Xml<'x>,
    tag: &'t BytesStart<'x>,
    sink: &mut S,
) -> Option<Cow<'t, str>> {
    let [name] = xml.attributes(tag, [b"name"], sink);
    known(name).filter(|name| !name.is_empty())
}

/// Why `tag` may have more than it says: it's based on a prototype, which is
/// told, as none is followed, or may be, by an attribute that isn't known.
fn based_on<S: Sink<Fault> + ?Sized>(
    xml: &Xml<'_>,
    tag: &BytesStart<'_>,
    sink: &mut S,
) -> Option<NoValue> {
    let named = xml.attributes(tag, [b"use", b"usehref"], sink);
    let is_known = named.iter().all(Result::is_ok);
    if (named.into_iter().filter_map(known)).any(|named| !named.is_empty()) {
        xml.tell(sink, Fault::XfaPrototype);
        return Some(NoValue::Prototype);
    }
    (!is_known).then_some(NoValue::AttributeUnread)
}

/// The object an element named `local` is, and what it's called unnamed.
fn object(local: &[u8]) -> Option<(Object, &'static str)> {
    let is = |unnamed: &str| unnamed.as_bytes().strip_prefix(b"#") == Some(local);
    OBJECTS.into_iter().find(|&(_, unnamed)| is(unnamed))
}
