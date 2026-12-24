//! The form read with its document's pages: where each widget is, and the
//! ones only a page lists.

use std::collections::HashSet;
use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::Sink;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Why};

use crate::adopt::Widgets;
use crate::error::Error;
use crate::fault::Fault;
use crate::form::Walk;
use crate::phases::phase;
use crate::read::Reader;

/// A page a form is read with ([`Form::read_on`](crate::Form::read_on)).
///
/// `Debug` prints its index and its number, not its dictionary, which may
/// hold every annotation of the page.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct FormPage<'o> {
    /// What [`Placed::page`] says of its widgets: the page's index in its
    /// document, or any number that tells the caller's pages apart.
    pub index: usize,
    /// The page's dictionary.
    pub dict: &'o Dict,
    /// The page's object number, or `None` for one written as a direct
    /// dictionary.
    pub id: Option<ObjectId>,
}

impl<'o> FormPage<'o> {
    /// The page `dict`, object `id`, whose widgets are placed on `index`.
    #[must_use]
    pub const fn new(index: usize, dict: &'o Dict, id: Option<ObjectId>) -> Self {
        Self { index, dict, id }
    }
}

impl fmt::Debug for FormPage<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormPage")
            .field("index", &self.index)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// One place a widget is on a page ([`Form::placed`](crate::Form::placed)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Placed {
    /// The page's [`FormPage::index`].
    pub page: usize,
    /// The widget's index in the page's `/Annots` array, whatever the
    /// elements before it are, as
    /// [`Annot::index`](pdf_annots::Annot::index) counts it.
    pub slot: usize,
    /// The index in [`Form::fields`](crate::Form::fields) of the widget's
    /// field.
    pub field: usize,
    /// The widget's index among that field's
    /// ([`Field::widgets`](crate::Field::widgets)).
    pub widget: usize,
}

/// Which dictionary a widget is: its object, or, for one written in place,
/// where it's held.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Object(ObjectId),
    Direct(usize),
}

impl Key {
    pub(crate) fn of(dict: &Dict, id: Option<ObjectId>) -> Self {
        match id {
            Some(id) => Self::Object(id),
            None => Self::Direct(std::ptr::from_ref(dict) as usize),
        }
    }
}

/// Finds where on `pages` each widget of `walk`'s fields is, telling each
/// widget of theirs that's none of the tree's, and under [`Rules::Pdfium`]
/// making it one of a field as PDFium does ([`Widgets::load`]). An element
/// that doesn't read for a reason of its own is told, and passed over.
pub(crate) fn place<'o, R, S, P>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    pages: P,
) -> Result<Vec<Placed>, Error>
where
    R: Resolve<'o>,
    S: Sink<Fault> + ?Sized,
    P: IntoIterator<Item = FormPage<'o>>,
{
    // The tree's widgets, indexed at the first page that lists annotations.
    let mut widgets: Option<Widgets> = None;
    walk.adopting = true;
    // Each widget the pages list, and where: one that's in no field yet may
    // be made one's by a later one, whose kid it is.
    let mut listed = Vec::new();
    let mut told = HashSet::new();
    let mut pages = pages.into_iter().peekable();
    while let Some(page) = pages.next() {
        reader.budget.charge_work(1)?;
        // Read quietly, as what's wrong in the array is told where the
        // page's annotations are read, but for what doesn't read.
        let objects: &dyn Resolve<'o> = &reader.objects;
        let annots = access::array_for_with(
            objects,
            page.dict,
            page.id,
            b"Annots",
            reader.rules,
            &mut (),
        );
        let (items, within) = match annots {
            Ok(Some((items, within, _))) => (items, within),
            Ok(None) => continue,
            Err(unreadable) => {
                pass_over(reader, page.id, page.dict.get(b"Annots"), unreadable.into())?;
                continue;
            }
        };
        reader.budget.charge_work(items.len() as u64)?;
        let widgets = match &mut widgets {
            Some(widgets) => widgets,
            None => {
                // Of a page read alone, as a render reads one, those it lists
                // are all there are to find.
                let alone = match pages.peek() {
                    None => Some(keys_of(reader, items, within)?),
                    Some(_) => None,
                };
                widgets.insert(Widgets::of(walk, alone.as_ref(), reader.budget)?)
            }
        };
        for (slot, item) in items.iter().enumerate() {
            match widget_at(reader, walk, widgets, &mut told, item, within) {
                Ok(Some(key)) => listed.push((page.index, slot, key)),
                Ok(None) => {}
                Err(error) => pass_over(reader, within, Some(item), error)?,
            }
        }
    }

    let mut placed = Vec::new();
    for (page, slot, key) in listed {
        if let Some((field, widget)) = widgets.as_ref().and_then(|widgets| widgets.get(key)) {
            reader.budget.charge_memory(size_of::<Placed>())?;
            placed.push(Placed {
                page,
                slot,
                field,
                widget,
            });
            walk.fields[field].widgets[widget].placed = true;
        }
    }
    phase!(DEBUG, "form_pages", placed = placed.len());
    Ok(placed)
}

/// Which dictionaries the elements `items` of a page's `/Annots`, in the
/// object `within`, are: none of one that doesn't read, which is told where
/// it's looked for.
fn keys_of<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    items: &'o [Object],
    within: Option<ObjectId>,
) -> Result<HashSet<Key>, Error> {
    let kept = items.len().saturating_mul(size_of::<Key>());
    reader.budget.charge_memory(kept)?;
    let dicts = items
        .iter()
        .filter_map(|item| reader.dict_element(item, within).ok().flatten());
    Ok(dicts.map(|(dict, id)| Key::of(dict, id)).collect())
}

/// Which widget the element `item` of a page's `/Annots`, in the object
/// `within`, is: one of the tree's, or one that's told as none, once in
/// `told`, and under [`Rules::Pdfium`] adopted where PDFium has it a field's.
/// None for what's no widget.
fn widget_at<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    widgets: &mut Widgets,
    told: &mut HashSet<Key>,
    item: &'o Object,
    within: Option<ObjectId>,
) -> Result<Option<Key>, Error> {
    let Some((dict, id)) = reader.dict_element(item, within)? else {
        return Ok(None);
    };
    let key = Key::of(dict, id);
    let known = widgets.get(key);
    if known.is_none() && !is_widget(reader, dict, id.or(within))? {
        return Ok(None);
    }
    let of_the_tree =
        known.is_some_and(|(field, index)| !walk.fields[field].widgets[index].adopted);
    reader
        .budget
        .charge_memory(size_of::<(usize, usize, Key)>() + size_of::<Key>())?;
    if !of_the_tree && told.insert(key) {
        // Said of the widget's object, or of its place in the array's.
        let at = item.at().filter(|_| id.is_none());
        reader.say(id.or(within), at, Fault::WidgetInNoField);
    }
    if known.is_none() && reader.rules == Rules::Pdfium {
        widgets.complete(walk, reader.budget)?;
        // What fails partway leaves what was read before it: the widget may
        // be a field's already.
        if let Err(error) = widgets.load(reader, walk, (dict, id), within, 0) {
            pass_over(reader, within, Some(item), error)?;
        }
    }
    Ok(Some(key))
}

/// Tells `error`, met reading `value`, an element of a page's `/Annots` or
/// that entry, in the object `within`, where it's an object's that doesn't
/// read for a reason of its own, which the form and the page's other widgets
/// are read without, as `pdf_annots::page_annots_each` reads a page's. Any
/// other is the call's.
fn pass_over<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    within: Option<ObjectId>,
    value: Option<&Object>,
    error: Error,
) -> Result<(), Error> {
    match error {
        Error::Unreadable(unreadable)
            if matches!(
                unreadable.why,
                Why::Damaged | Why::Limit | Why::Bounds | Why::Capped | Why::Filter | Why::Detached
            ) =>
        {
            reader.budget.charge_failed(&unreadable)?;
            reader.say(
                within,
                value.and_then(Object::at),
                Fault::AnnotUnread(unreadable),
            );
            Ok(())
        }
        error => Err(error),
    }
}

/// Whether `dict`, read within `within`, is a widget annotation: its
/// `/Subtype` is the name `Widget`, under [`Rules::Pdfium`] written in place,
/// as PDFium's `GetNameFor` reads it (as of chromium/8152).
fn is_widget<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &Reader<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
) -> Result<bool, Error> {
    let (objects, rules): (&dyn Resolve<'o>, Rules) = (&reader.objects, reader.rules);
    let subtype = access::name_for_with(objects, dict, within, b"Subtype", rules, &mut ())?;
    Ok(subtype == Some(b"Widget"))
}
