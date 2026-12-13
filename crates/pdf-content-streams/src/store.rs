//! Resources written into an object store (pdf-objects' [`ObjectStore`]): each once a file,
//! through a cache the caller keeps, and what content draws with bound into its `/Resources`
//! (ISO 32000-2, 7.8.3).
//!
//! The cache is a `HashMap<Res, ObjectId>`, the caller's: [`Res::object_in`] says its rule.

use std::collections::HashMap;

use pdf_objects::access;
use pdf_objects::store::{ObjectStore, Stored};
use pdf_objects::{Dict, Object, ObjectId, Unreadable};

use crate::names::ResKind;
use crate::res::{Res, ResBody};
use crate::write::ResourceNeeds;

impl Res {
    /// Its object in `store`, written the first time `written` is asked for it, so that a
    /// resource many pages or appearances draw with is one object a file. One already written
    /// ([`ResBody::Written`]) is that object, and is neither put nor kept in `written`. One of
    /// objects ([`ResBody::Objects`]) is written as a number for each of its objects, all
    /// reserved first, in order, then each object put at its own in order, its own span dropped
    /// and its references among them made their numbers ([`renumber_placeholders`]); its first
    /// object's number is kept in `written` and given.
    ///
    /// It reads nothing, so it can't fail; a stream is put as it's held, and a store that
    /// compresses what's put does so itself.
    ///
    /// `written` is the cache, for one store: an entry says the resource is in the store at its
    /// number, which is true while the store holds what was put there. So a store that rolls
    /// back (a transaction dropped, a step undone) rolls `written` back with it: a copy of the
    /// map kept beside each state it can return to, or the entries whose numbers it took back
    /// taken out (`retain`). A cache kept past a rollback names objects the store no longer
    /// holds.
    ///
    /// ```
    /// use std::collections::{BTreeMap, HashMap};
    ///
    /// use pdf_content_streams::Res;
    /// use pdf_content_streams::pdf_objects::store::{ObjectStore, Overlay};
    /// use pdf_content_streams::pdf_objects::{Object, ObjectId, dict};
    ///
    /// let file = BTreeMap::from([(ObjectId::new(1, 0), Object::from(dict! {}))]);
    /// let mut store = Overlay::new(&file, 1);
    /// let mut written = HashMap::new();
    /// // A font and its widths, which it reaches as object 1 of the two.
    /// let font = Res::of(vec![
    ///     Object::from(dict! { "Type" => Object::name("Font"), "Widths" => Object::reference(1) }),
    ///     Object::from(vec![Object::from(500)]),
    /// ])
    /// .unwrap();
    /// let id = font.object_in(&mut store, &mut written);
    /// assert_eq!(id, ObjectId::new(2, 0));
    /// // Asked again, it's the same object: written once.
    /// assert_eq!(font.object_in(&mut store, &mut written), id);
    /// let widths = store.lookup(id).unwrap().unwrap().as_dict().unwrap().get(b"Widths");
    /// assert_eq!(widths.unwrap().as_reference(), Some(ObjectId::new(3, 0)));
    /// assert_eq!(store.puts().len(), 2);
    /// ```
    pub fn object_in<S: ObjectStore + ?Sized>(
        &self,
        store: &mut S,
        written: &mut HashMap<Res, ObjectId>,
    ) -> ObjectId {
        let objects = match &self.body {
            ResBody::Written(id) => return *id,
            ResBody::Objects(objects) => objects,
        };
        if let Some(&id) = written.get(self) {
            return id;
        }
        let ids: Vec<ObjectId> = objects.iter().map(|_| store.reserve()).collect();
        for (object, &id) in objects.iter().zip(&ids) {
            let mut object = object.clone();
            // Its own place, if it had one, is no place at its number.
            object.clear_span();
            renumber_placeholders(&mut object, &ids);
            store.put(id, object);
        }
        // A resource is one object at least: its constructors refuse one of none.
        written.insert(self.clone(), ids[0]);
        ids[0]
    }
}

impl ResourceNeeds {
    /// A resources dictionary of their own for content that draws with them, as a form or a
    /// page written anew wants: each need's resource written into `store` once through
    /// `written` ([`Res::object_in`]), in the order of the needs, and bound under its name in its
    /// category, each category a dictionary in the order first needed. With no needs, an empty
    /// dictionary. It reads nothing, so it can't fail.
    ///
    /// ```
    /// use std::collections::{BTreeMap, HashMap};
    ///
    /// use pdf_content_streams::{ContentWriter, Res, Reserved};
    /// use pdf_content_streams::pdf_objects::store::Overlay;
    /// use pdf_content_streams::pdf_objects::{Object, ObjectId, dict};
    ///
    /// let mut content = ContentWriter::new();
    /// let font = Res::dict(dict! { "Type" => Object::name("Font") }).unwrap();
    /// content.font(font, 12.0);
    /// let (_, needs) = content.finish(&Reserved::default());
    ///
    /// let file = BTreeMap::new();
    /// let mut store = Overlay::new(&file, 0);
    /// let mut written = HashMap::new();
    /// let resources = needs.bound(&mut store, &mut written);
    /// let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
    /// assert_eq!(fonts.get(&needs.0[0].name).unwrap().as_reference(), Some(ObjectId::new(1, 0)));
    /// ```
    pub fn bound<S: ObjectStore + ?Sized>(
        &self,
        store: &mut S,
        written: &mut HashMap<Res, ObjectId>,
    ) -> Dict {
        let mut bound = Dict::new();
        self.bound_in(store, &mut bound, written);
        bound
    }

    /// Each need bound into `resources`, a `/Resources` value there already, about to be
    /// written: its resource written into `store` once through `written` ([`Res::object_in`]),
    /// and bound under its name in its category. `resources` and each category a need goes in
    /// are copied first where they're given by reference, the dictionary a chain of references
    /// names read through `store` ([`HOPS`](pdf_objects::limits::HOPS) in a row at most), so
    /// that a dictionary other pages share is never changed: `resources` becomes a dictionary
    /// of its own. A value that's no dictionary, or a reference to none, is a new one, as is a
    /// chain that ends at an object the file damaged ([`Unreadable::triage`]) or a loop of
    /// references. With no needs, `resources` is left as it is and nothing is read.
    ///
    /// Everything is read before anything is put, so a call that fails has changed nothing.
    ///
    /// ```
    /// use std::collections::{BTreeMap, HashMap};
    ///
    /// use pdf_content_streams::{ContentWriter, Res, Reserved};
    /// use pdf_content_streams::pdf_objects::store::{ObjectStore, Overlay};
    /// use pdf_content_streams::pdf_objects::{Object, ObjectId, dict};
    ///
    /// // A font dictionary two pages share by reference.
    /// let shared = ObjectId::new(5, 0);
    /// let file = BTreeMap::from([(shared, Object::from(dict! { "F1" => Object::reference(6) }))]);
    /// let mut store = Overlay::new(&file, 6);
    /// let mut written = HashMap::new();
    /// let mut content = ContentWriter::new();
    /// let font = Res::dict(dict! { "Type" => Object::name("Font") }).unwrap();
    /// content.font(font, 12.0);
    /// let (_, needs) = content.finish(&Reserved::default());
    ///
    /// let mut resources = Object::from(dict! { "Font" => Object::from(shared) });
    /// needs.bind(&mut store, &mut resources, &mut written).unwrap();
    /// let fonts = resources.as_dict().unwrap().get(b"Font").unwrap().as_dict().unwrap();
    /// assert_eq!(fonts.len(), 2);
    /// // The shared one is as it was: only the font was put.
    /// assert_eq!(store.lookup(shared).unwrap().unwrap().as_dict().unwrap().len(), 1);
    /// assert_eq!(store.puts().len(), 1);
    /// ```
    ///
    /// # Errors
    ///
    /// [`Unreadable`], with nothing changed, where `resources` or a category a need goes in is a
    /// reference whose chain reaches an object that doesn't read for the caller's reason: past a
    /// limit or a cap (a chain of more than [`HOPS`](pdf_objects::limits::HOPS) references among
    /// them), behind a password, through a filter not taken, or whose source didn't give its
    /// bytes, which is never read as none.
    pub fn bind<S: ObjectStore + ?Sized>(
        &self,
        store: &mut S,
        resources: &mut Object,
        written: &mut HashMap<Res, ObjectId>,
    ) -> Result<(), Unreadable> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut bound = owned(&*store, resources)?;
        let mut read: Vec<ResKind> = Vec::new();
        for need in &self.0 {
            if read.contains(&need.kind) {
                continue;
            }
            let key = need.kind.key();
            let category = match bound.get(key) {
                Some(category) => owned(&*store, category)?,
                None => Dict::new(),
            };
            bound.set(key, category);
            read.push(need.kind);
        }
        self.bound_in(store, &mut bound, written);
        *resources = Object::from(bound);
        Ok(())
    }

    /// Each need's resource written into `store` once through `written` and bound under its
    /// name in its category of `bound`, a category that's no dictionary of its own there a new
    /// one.
    fn bound_in<S: ObjectStore + ?Sized>(
        &self,
        store: &mut S,
        bound: &mut Dict,
        written: &mut HashMap<Res, ObjectId>,
    ) {
        for need in &self.0 {
            let id = need.res.object_in(store, written);
            let key = need.kind.key();
            match bound.get_mut(key).and_then(Object::as_dict_mut) {
                Some(category) => category.set(&need.name, id),
                None => {
                    let mut category = Dict::new();
                    category.set(&need.name, id);
                    bound.set(key, category);
                }
            }
        }
    }
}

/// A copy of the dictionary `value` is, or of the one a chain of references from it names in
/// `store` ([`HOPS`](pdf_objects::limits::HOPS) in a row at most), to change; a new one for
/// anything else: a value that's no dictionary, a reference to none, a loop of references,
/// or one that ends at an object the file damaged. Where the chain reaches an object that
/// doesn't read for the caller's reason, or runs past [`HOPS`](pdf_objects::limits::HOPS)
/// (`Why::Capped`), why ([`Unreadable::triage`]).
fn owned<S: ObjectStore + ?Sized>(store: &S, value: &Object) -> Result<Dict, Unreadable> {
    let reached = access::follow(Stored::new(store), value)?;
    let dict = reached.and_then(|reached| reached.object.as_dict());
    Ok(dict.cloned().unwrap_or_default())
}

/// `object`, one of a resource's objects ([`ResBody::Objects`]), with each reference among them
/// made the number its object is written at: a reference `(i, 0)` is to the `i`th, made `ids[i]`,
/// and any other reference, one past them or of another generation, made `null`, as a reference
/// to no object reads (ISO 32000-2, 7.3.10). Every span on the way to a reference changed is
/// dropped ([`Object::renumber`]).
///
/// For a writer that has its numbers already: one that writes a resource's objects again at the
/// numbers it wrote them at before, as an embedded font written at each save is.
///
/// ```
/// use pdf_content_streams::pdf_objects::{Object, ObjectId, dict};
///
/// let ids = [ObjectId::new(20, 0), ObjectId::new(21, 0)];
/// let mut font = Object::from(dict! {
///     "FontDescriptor" => Object::reference(1),
///     "Gone" => Object::reference(2),
///     "Other" => Object::from(ObjectId::new(1, 4)),
/// });
/// pdf_content_streams::renumber_placeholders(&mut font, &ids);
/// let font = font.as_dict().unwrap();
/// assert_eq!(font.get(b"FontDescriptor").unwrap().as_reference(), Some(ids[1]));
/// assert!(font.get(b"Gone").unwrap().is_null());
/// assert!(font.get(b"Other").unwrap().is_null());
/// ```
pub fn renumber_placeholders(object: &mut Object, ids: &[ObjectId]) {
    object.renumber(|to| match to.generation {
        0 => (usize::try_from(to.number).ok()).and_then(|i| ids.get(i).copied()),
        _ => None,
    });
}

#[cfg(test)]
mod tests;
