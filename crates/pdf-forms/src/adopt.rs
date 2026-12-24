//! The widgets PDFium makes fields of from the pages that list them: its
//! `CPDF_InteractiveForm::FixPageFields`, `LoadField` and `AddTerminalField`
//! (`core/fpdfdoc/cpdf_interactiveform.cpp`, as of chromium/8152), over the
//! tree the walk read. And the entries of `/Fields` that have a `/Parent`, by
//! PDFium's rules. Both climb from a field to the fields above it by its
//! `/Parent`s, and load each with none of its other kids.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::{Dict, Object, ObjectId, Resolve};

use crate::error::Error;
use crate::fault::Fault;
use crate::field::Widget;
use crate::form::{Node, Walk, array_key, enter, node, type_from};
use crate::pages::Key;
use crate::read::{ArrayAt, DictAt, Reader};

/// What a climb by `/Parent` from a field or a widget found above it.
#[derive(Default)]
pub(crate) struct Above<'o> {
    /// The ancestors the walk hasn't read, the nearest first, each with its
    /// number and the object its dictionary is in.
    unread: Vec<(DictAt<'o>, Option<ObjectId>)>,
    /// The field of the walk the climb came to, which it ended at.
    read: Option<usize>,
    /// Whether it ended for being too long.
    too_long: bool,
}

impl<'o> Above<'o> {
    /// Climbs from `dict`, object `id`, read within `within`, as PDFium does
    /// for a field's name and what it inherits: through each `/Parent` that
    /// is a dictionary, to a field the walk has read, the top, or where the
    /// chain closes on itself; as many as the walk is deep, a unit of work
    /// each. Nothing is told: each ancestor's faults are where it's loaded.
    pub(crate) fn of<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        reader: &mut Reader<'_, R, S>,
        walk: &Walk<'o>,
        (dict, id): DictAt<'o>,
        within: Option<ObjectId>,
    ) -> Result<Self, Error> {
        let mut above = Self::default();
        let (mut dict, mut within) = (dict, id.or(within));
        loop {
            reader.budget.charge_work(1)?;
            let parent = reader.quietly(|quiet| quiet.dict_entry(dict, within, "Parent"))?;
            let Some((parent, parent_id)) = parent else {
                return Ok(above);
            };
            if let Some(number) = parent_id {
                if parent_id == id || above.unread.iter().any(|((_, i), _)| *i == parent_id) {
                    return Ok(above);
                }
                above.read = walk.by_id.get(&number).copied();
                if above.read.is_some() {
                    return Ok(above);
                }
            }
            if above.unread.len() == walk.depth {
                above.too_long = true;
                return Ok(above);
            }
            above.unread.push(((parent, parent_id), within));
            (dict, within) = (parent, parent_id.or(within));
        }
    }

    /// How deep a field under what was found is.
    fn depth(&self, walk: &Walk<'_>) -> usize {
        self.read.map_or(0, |index| walk.depths[index] + 1) + self.unread.len()
    }

    /// The full name of what the climb was from, `own` its partial name: the
    /// partial names from the top down joined by periods, an empty one as
    /// none, as PDFium joins them (`CPDF_FormField::GetFullNameForDict`).
    fn full_name<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &self,
        reader: &mut Reader<'_, R, S>,
        walk: &Walk<'o>,
        own: Option<String>,
    ) -> Result<String, Error> {
        let mut name = match self.read {
            Some(index) => name_of(reader, walk, index)?,
            None => String::new(),
        };
        let mut parts = Vec::with_capacity(self.unread.len() + 1);
        for &((dict, id), within) in self.unread.iter().rev() {
            parts.push(reader.quietly(|quiet| quiet.text_entry(dict, id.or(within), "T"))?);
        }
        parts.push(own);
        for part in parts.into_iter().flatten().filter(|part| !part.is_empty()) {
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(&part);
        }
        reader.budget.charge_memory(name.len())?;
        Ok(name)
    }

    /// Loads the ancestors that were unread, from the top down, each by what
    /// it itself holds and with none of its other kids, and gives the
    /// nearest's index: none where there is none above.
    pub(crate) fn load<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        self,
        reader: &mut Reader<'_, R, S>,
        walk: &mut Walk<'o>,
    ) -> Result<Option<usize>, Error> {
        let mut nearest = self.read;
        for (at, within) in self.unread.into_iter().rev() {
            nearest = Some(enter(reader, walk, at, within, nearest, false)?);
        }
        Ok(nearest)
    }
}

/// Reads the entries of `/Fields` that have a `/Parent`, `entries`, once the
/// others and their kids are read, by PDFium's rules: each as the kid of its
/// parent, which is loaded, and those above it, with none of its other kids
/// where `/Fields` doesn't reach it, as PDFium takes a field's name and what
/// it inherits from its `/Parent`s and reads the entry alone
/// (`CPDF_InteractiveForm::LoadField`, as of chromium/8152). One reached
/// before is skipped.
pub(crate) fn listed_kids<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    entries: &[&'o Object],
    within: Option<ObjectId>,
) -> Result<(), Error> {
    let mut listed = HashMap::new();
    for &raw in entries {
        if let Some((_, Some(id))) = listed_dict(reader, raw, within)? {
            listed.insert(id, raw);
        }
    }
    for &raw in entries {
        // An ancestor that's listed too is read first, each once, with its
        // kids, which may have the entry among them.
        while let Some((entry, above)) = unreached(reader, walk, raw, within)? {
            let ids = above.unread.iter().rev().filter_map(|((_, id), _)| *id);
            let first =
                (ids.filter(|id| !walk.seen.contains(id))).find_map(|id| listed.remove(&id));
            let Some(first) = first else {
                listed_kid(reader, walk, raw, entry, above, within)?;
                break;
            };
            if let Some((entry, above)) = unreached(reader, walk, first, within)? {
                listed_kid(reader, walk, first, entry, above, within)?;
            }
        }
    }
    Ok(())
}

/// The dictionary the entry `raw` of `/Fields` is or names, through its chain
/// of references as [`node`] reads it.
fn listed_dict<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    raw: &'o Object,
    within: Option<ObjectId>,
) -> Result<Option<DictAt<'o>>, Error> {
    let reached = reader.quietly(|quiet| quiet.reached(raw, within))?;
    Ok(reached.and_then(|(object, id)| Some((object.as_dict()?, raw.as_reference().and(id)))))
}

/// The dictionary the entry `raw` of `/Fields` names and what's above it,
/// unless the walk has read it. Of a chain longer than a field is read deep,
/// what's nearest is above it.
fn unreached<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &Walk<'o>,
    raw: &'o Object,
    within: Option<ObjectId>,
) -> Result<Option<(DictAt<'o>, Above<'o>)>, Error> {
    let entry = listed_dict(reader, raw, within)?;
    let Some(entry) = entry.filter(|(_, id)| id.is_none_or(|id| !walk.seen.contains(&id))) else {
        return Ok(None);
    };
    let mut above = Above::of(reader, walk, entry, within)?;
    above.unread.truncate(walk.depth.saturating_sub(1));
    Ok(Some((entry, above)))
}

/// Reads `raw`, one of [`listed_kids`], under what's `above` it, each loaded
/// alone.
fn listed_kid<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    raw: &'o Object,
    (dict, id): DictAt<'o>,
    above: Above<'o>,
    within: Option<ObjectId>,
) -> Result<(), Error> {
    if above.depth(walk) >= walk.depth {
        reader.say(id.or(within), None, Fault::TooDeep);
        return Ok(());
    }
    let climbed = !above.unread.is_empty();
    let Some(parent) = above.load(reader, walk)? else {
        let base = walk.base.clone();
        if let Node::Field(index) = node(reader, walk, raw, within, None, &base, 0, false, false)? {
            walk.roots.push(index);
        }
        return Ok(());
    };
    let inherited = walk.handed[parent].clone();
    let (depth, parent_id) = (walk.depths[parent] + 1, walk.fields[parent].id);
    match node(
        reader,
        walk,
        raw,
        within,
        Some((parent, parent_id)),
        &inherited,
        depth,
        false,
        false,
    )? {
        Node::Field(kid) => walk.fields[parent].kids.push(kid),
        Node::Widget(mut widget) => {
            // One that makes its parent a field, which no kid of the
            // parent's did, gives it its type where it has none of its own.
            let field = &mut walk.fields[parent];
            let makes = climbed
                || field.field_type.is_none()
                || (!field.kids.is_empty() && field.widgets.is_empty());
            let typed = |widget: &Widget<'_>| widget.dict.has(b"FT");
            if makes && !field.dict.has(b"FT") && typed(&widget) && !field.widgets.iter().any(typed)
            {
                type_from(reader, field, dict, id.or(within))?;
            }
            widget.index = walk.fields[parent].widgets.len();
            walk.add_widget(reader, parent, widget, within)?;
        }
        Node::Skipped => {}
    }
    let field = &walk.fields[parent];
    if field.is_terminal() && field.field_type.is_none() {
        reader.say(parent_id, None, Fault::MissingFieldType);
    }
    Ok(())
}

/// The full name of the walk's field at `index`, as [`Above::full_name`]
/// joins one: a unit of work each field it's under, its bytes charged to
/// memory.
fn name_of<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &Walk<'o>,
    index: usize,
) -> Result<String, Error> {
    let mut parts = Vec::new();
    let mut at = Some(index);
    while let Some(index) = at {
        reader.budget.charge_work(1)?;
        let field = &walk.fields[index];
        // PDFium looks a field up before it copies a `/T` that's a reference
        // in place, which is how the walk has it.
        let named = match field.dict.get("T").and_then(Object::as_reference) {
            Some(_) => reader
                .quietly(|quiet| quiet.text_entry(field.dict, field.id, "T"))?
                .map(Cow::Owned),
            None => field.name.as_deref().map(Cow::Borrowed),
        };
        parts.extend(named.filter(|part| !part.is_empty()));
        at = field.parent;
    }
    parts.reverse();
    let bytes = parts.iter().map(|part| part.len() + 1).sum();
    reader.budget.charge_memory(bytes)?;
    Ok(parts.join("."))
}

/// The widgets of a form, those of its tree and those adopted from pages, and
/// the fields one can be adopted into.
pub(crate) struct Widgets {
    /// Each widget's field and its index there: the first field of one that
    /// two share, whose `/Kids` arrays hold one direct dictionary.
    at: HashMap<Key, (usize, usize)>,
    /// The field PDFium finds by each full name: the first of the name that
    /// is a field to it, one with a type that has widgets or no kids. Made
    /// once a widget needs it, of the tree as `/Fields` gives it, and each
    /// field made here added; a field stays one though it's given kids.
    names: Option<HashMap<String, usize>>,
    /// What's been loaded, each once.
    tried: HashSet<Key>,
    /// How many elements of a `/Kids` array ([`array_key`]) were loaded, and
    /// how deep they are: loaded again so deep, each would change nothing, so
    /// a widget that has the array too goes on from there.
    loaded: HashMap<(usize, usize), usize>,
    /// Whether `at` has every widget of the tree, or those one page lists.
    whole: bool,
}

/// Whether `dict` is a widget annotation as PDFium asks it: a `/Subtype`
/// that's the name `Widget` written in place.
fn is_widget(dict: &Dict) -> bool {
    dict.get("Subtype").and_then(Object::as_name) == Some(b"Widget")
}

/// Whether PDFium takes the kid `dict` for a field rather than a widget.
fn is_field(dict: &Dict) -> bool {
    dict.has(b"T") || dict.has(b"Kids")
}

impl Widgets {
    /// The widgets of the tree `walk` read, or, of them, those of the keys
    /// `alone`, all that a form read with one page has to find until one is
    /// to be loaded ([`Self::complete`]).
    pub(crate) fn of(
        walk: &Walk<'_>,
        alone: Option<&HashSet<Key>>,
        budget: &mut Budget,
    ) -> Result<Self, Error> {
        let mut widgets = Self {
            at: HashMap::new(),
            names: None,
            tried: HashSet::new(),
            loaded: HashMap::new(),
            whole: false,
        };
        match alone {
            Some(alone) => widgets.index(walk, |key| alone.contains(key), budget)?,
            None => widgets.complete(walk, budget)?,
        }
        Ok(widgets)
    }

    /// Has every widget of the tree in the index, as what's loaded asks of
    /// any. Nothing was loaded before.
    pub(crate) fn complete(&mut self, walk: &Walk<'_>, budget: &mut Budget) -> Result<(), Error> {
        if !self.whole {
            self.whole = true;
            self.index(walk, |_| true, budget)?;
        }
        Ok(())
    }

    fn index(
        &mut self,
        walk: &Walk<'_>,
        wanted: impl Fn(&Key) -> bool,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        for (index, field) in walk.fields.iter().enumerate() {
            for widget in &field.widgets {
                let key = Key::of(widget.dict, widget.id);
                if wanted(&key) {
                    budget.charge_memory(size_of::<(Key, (usize, usize))>())?;
                    self.at.entry(key).or_insert((index, widget.index));
                }
            }
        }
        Ok(())
    }

    /// The field and the index there of the widget `key`.
    pub(crate) fn get(&self, key: Key) -> Option<(usize, usize)> {
        self.at.get(&key).copied()
    }

    /// Loads `dict`, a widget of a page or a kid of one, `level` deep, read
    /// within `within`, as PDFium loads an entry of `/Fields` (`LoadField`):
    /// as a terminal field where it has no `/Kids` or its first kid is a
    /// widget; as its kids, each loaded so, where that's a field; as nothing
    /// where that's no dictionary. Each is loaded once, so a loop ends.
    pub(crate) fn load<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &mut self,
        reader: &mut Reader<'_, R, S>,
        walk: &mut Walk<'o>,
        (dict, id): DictAt<'o>,
        within: Option<ObjectId>,
        level: usize,
    ) -> Result<(), Error> {
        reader.budget.charge_work(1)?;
        reader.budget.charge_memory(size_of::<Key>())?;
        if level >= walk.depth {
            reader.say(id.or(within), None, Fault::TooDeep);
            return Ok(());
        }
        if !self.tried.insert(Key::of(dict, id)) {
            return Ok(());
        }
        let kids = reader.array_entry(dict, id.or(within), "Kids")?;
        let Some((entries, kids_within)) = kids else {
            return self.terminal(reader, walk, (dict, id), within, None, level);
        };
        let first = match entries.first() {
            Some(raw) => reader.dict_element(raw, kids_within)?,
            None => None,
        };
        match first {
            None => Ok(()),
            Some((first, _)) if !is_field(first) => {
                self.terminal(reader, walk, (dict, id), within, kids, level)
            }
            Some(_) => self.each_kid(entries, level, |widgets, raw| {
                reader.budget.charge_work(1)?;
                match reader.dict_element(raw, kids_within)? {
                    Some(kid) => widgets.load(reader, walk, kid, kids_within, level + 1),
                    None => Ok(()),
                }
            }),
        }
    }

    /// Loads by `load` each element of `entries`, a `/Kids` array `level`
    /// deep, that wasn't loaded so deep before, for another widget that has
    /// the array. One that fails is loaded again by the next, which finds
    /// what was loaded of it.
    fn each_kid<'o>(
        &mut self,
        entries: &'o [Object],
        level: usize,
        mut load: impl FnMut(&mut Self, &'o Object) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(key) = array_key(entries).map(|key| (key, level)) else {
            return Ok(());
        };
        let mut done = self.loaded.get(&key).copied().unwrap_or(0);
        let mut result = Ok(());
        for raw in &entries[done..] {
            result = load(self, raw);
            if result.is_err() {
                break;
            }
            done += 1;
        }
        self.loaded.insert(key, done);
        result
    }

    /// Finds or makes the field `dict` is a terminal field or a widget of,
    /// and gives it its widgets (`AddTerminalField`): `dict`, or the kids of
    /// its `/Kids`, `kids`, with `dict` itself last where it's a widget too,
    /// as the walk has one. A kid that's a field is loaded as one.
    fn terminal<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &mut self,
        reader: &mut Reader<'_, R, S>,
        walk: &mut Walk<'o>,
        (dict, id): DictAt<'o>,
        within: Option<ObjectId>,
        kids: Option<ArrayAt<'o>>,
        level: usize,
    ) -> Result<(), Error> {
        let at = id.or(within);
        // A type of its own or its parent's, whatever the entry holds: one
        // from further up is none to PDFium here.
        if !dict.has(b"FT") {
            let parent = reader.quietly(|quiet| quiet.dict_entry(dict, at, "Parent"))?;
            if !parent.is_some_and(|(parent, _)| parent.has(b"FT")) {
                return Ok(());
            }
        }
        let above = Above::of(reader, walk, (dict, id), within)?;
        if above.too_long {
            reader.say(at, None, Fault::TooDeep);
            return Ok(());
        }
        let own = reader.quietly(|quiet| quiet.text_entry(dict, at, "T"))?;
        let name = above.full_name(reader, walk, own)?;
        if name.is_empty() {
            return Ok(());
        }
        let field = match self.names(reader, walk)?.get(&name) {
            Some(&field) => field,
            None => {
                let Some(field) = make(reader, walk, above, (dict, id), within)? else {
                    reader.say(at, None, Fault::TooDeep);
                    return Ok(());
                };
                reader.budget.charge_memory(size_of::<(String, usize)>())?;
                self.names.get_or_insert_default().insert(name, field);
                field
            }
        };

        if let Some((entries, kids_within)) = kids {
            self.each_kid(entries, level, |widgets, raw| {
                reader.budget.charge_work(1)?;
                match reader.dict_element(raw, kids_within)? {
                    Some(kid) if is_field(kid.0) => {
                        widgets.load(reader, walk, kid, kids_within, level + 1)
                    }
                    Some(kid) if is_widget(kid.0) => {
                        widgets.attach(reader, walk, field, kid, kids_within, false)
                    }
                    _ => Ok(()),
                }
            })?;
        }
        if is_widget(dict) {
            self.attach(reader, walk, field, (dict, id), within, kids.is_some())?;
        }
        Ok(())
    }

    /// The fields by their full names, made the first time they're asked for.
    fn names<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &mut self,
        reader: &mut Reader<'_, R, S>,
        walk: &Walk<'o>,
    ) -> Result<&HashMap<String, usize>, Error> {
        if self.names.is_none() {
            let mut names = HashMap::new();
            for (index, field) in walk.fields.iter().enumerate() {
                let typed = field.field_type.is_some() || field.dict.has(b"FT");
                if typed && (field.is_terminal() || !field.widgets.is_empty()) {
                    let name = name_of(reader, walk, index)?;
                    if !name.is_empty() {
                        reader.budget.charge_memory(size_of::<(String, usize)>())?;
                        names.entry(name).or_insert(index);
                    }
                }
            }
            self.names = Some(names);
        }
        Ok(self.names.get_or_insert_default())
    }

    /// Makes `dict` one more of the widgets of the field at `field`, unless
    /// it's a widget already, as PDFium keeps a control once (`AddControl`).
    fn attach<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &mut self,
        reader: &mut Reader<'_, R, S>,
        walk: &mut Walk<'o>,
        field: usize,
        (dict, id): DictAt<'o>,
        within: Option<ObjectId>,
        has_kids: bool,
    ) -> Result<(), Error> {
        let key = Key::of(dict, id);
        if self.at.contains_key(&key) {
            return Ok(());
        }
        reader.budget.charge_work(1)?;
        let kept = size_of::<Widget<'_>>() + size_of::<(Key, (usize, usize))>();
        reader.budget.charge_memory(kept)?;
        let into = &walk.fields[field];
        let index = into.widgets.len();
        let merged = key == Key::of(into.dict, into.id);
        self.at.insert(key, (field, index));
        walk.seen.extend(id);
        walk.add_widget(
            reader,
            field,
            Widget {
                dict,
                id,
                merged,
                has_kids,
                placed: false,
                adopted: true,
                index,
            },
            within,
        )
    }
}

/// Makes the field PDFium makes for `dict`, `above` what's above it: its own
/// dictionary's, or its parent's for a widget with no `/T`, which gives a
/// parent with no `/FT` its own, and its `/Ff`. Each ancestor the walk hasn't
/// read is loaded with none of its other kids. None where it would be deeper
/// than the walk reads.
fn make<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    above: Above<'o>,
    (dict, id): DictAt<'o>,
    within: Option<ObjectId>,
) -> Result<Option<usize>, Error> {
    let nameless = !dict.has(b"T") && is_widget(dict);
    let deep = above.depth(walk);
    if deep > walk.depth || (deep == walk.depth && !nameless) {
        return Ok(None);
    }
    let read = id.and_then(|id| walk.by_id.get(&id).copied());
    let field = match above.load(reader, walk)? {
        Some(parent) if nameless => {
            if !walk.fields[parent].dict.has(b"FT") && dict.has(b"FT") {
                type_from(reader, &mut walk.fields[parent], dict, id.or(within))?;
            }
            parent
        }
        // An ancestor of a field loaded before is one already.
        parent => match read {
            Some(field) => field,
            None => enter(reader, walk, (dict, id), within, parent, true)?,
        },
    };
    let made = &walk.fields[field];
    if made.field_type.is_none() {
        reader.say(made.id.or(within), None, Fault::MissingFieldType);
    }
    Ok(Some(field))
}
