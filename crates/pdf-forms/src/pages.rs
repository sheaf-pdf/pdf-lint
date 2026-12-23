//! The form read with its document's pages: where each widget is, and the
//! ones only a page lists.

use std::collections::HashSet;
use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::Sink;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve};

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
/// making it one of a field as PDFium does ([`Widgets::load`]).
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
    let mut widgets = Widgets::of(walk, reader.budget)?;
    // Each widget the pages list, and where: one that's in no field yet may
    // be made one's by a later one, whose kid it is.
    let mut listed = Vec::new();
    let mut told = HashSet::new();
    for page in pages {
        reader.budget.charge_work(1)?;
        // Read quietly, as what's wrong in the array is told where the
        // page's annotations are read.
        let objects: &dyn Resolve<'o> = &reader.objects;
        let annots = access::array_for_with(
            objects,
            page.dict,
            page.id,
            b"Annots",
            reader.rules,
            &mut (),
        )?;
        let Some((items, within, _)) = annots else {
            continue;
        };
        reader.budget.charge_work(items.len() as u64)?;
        for (slot, item) in items.iter().enumerate() {
            let Some((dict, id)) = reader.dict_element(item, within)? else {
                continue;
            };
            let key = Key::of(dict, id);
            let known = widgets.get(key);
            if known.is_none() && !is_widget(reader, dict, id.or(within))? {
                continue;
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
                widgets.load(reader, walk, (dict, id), within, 0)?;
            }
            listed.push((page.index, slot, key));
        }
    }

    let mut placed = Vec::new();
    for (page, slot, key) in listed {
        if let Some((field, widget)) = widgets.get(key) {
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
