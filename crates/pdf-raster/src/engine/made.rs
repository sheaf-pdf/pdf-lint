//! The objects a made appearance draws with, put in an overlay over the render's objects at
//! numbers apart from the file's, each made resource at the numbers the render's cache gave it
//! the first time it was drawn.

use std::collections::HashMap;
use std::sync::Arc;

use pdf_content_streams::{Res, ResBody, ResourceNeeds};
use pdf_objects::limits::NUMBERS;
use pdf_objects::store::{ObjectStore, Overlay};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable};

/// The numbers made appearances' resources are drawn at, kept by a render's cache
/// ([`RenderCache`](crate::RenderCache)) for its life: each resource of objects
/// ([`ResBody::Objects`]) its own, given the first time it's drawn and given again each time
/// after, so what the cache keeps by number (its fonts) is, at a made number, always the
/// resource made there. A made appearance numbers what it draws with anew each time it's
/// drawn; two that numbered their resources alike would have the second drawn with what the
/// cache kept of the first's, a field's made font drawn as another field's.
///
/// It keeps one entry for each resource drawn that differs from every other, a few numbers
/// each: the standard 14 fonts a field falls back to, a field's font held in place in the
/// form's default resources, an annotation's opacity. A page drawn again keeps none more.
#[derive(Debug, Default)]
pub(crate) struct Made {
    /// Each made resource's numbers, its objects' in order.
    numbers: HashMap<Res, Arc<[ObjectId]>>,
    /// The largest number given, above which a new one is looked for.
    last: u32,
}

impl Made {
    /// How many made resources it numbers.
    pub(crate) fn len(&self) -> usize {
        self.numbers.len()
    }

    /// `needs` bound into a resources dictionary of their own ([`ResourceNeeds::bound`]), each
    /// resource written into an overlay over `objects`: at the numbers given it before, where
    /// `objects` still holds nothing at them, or else at numbers of its own, the first free
    /// above every number given before and above the most objects a file may hold
    /// ([`NUMBERS`]), which no reference of a file written to the standard names and which are
    /// asked of `objects`, so that what a damaged file holds there isn't shadowed. A resource
    /// already written ([`ResBody::Written`]) is the file's object, and is bound by its number.
    pub(crate) fn bound<'o, O: Resolve<'o>>(
        &mut self,
        objects: O,
        needs: &ResourceNeeds,
    ) -> (Overlay<'o, O>, Dict) {
        let mut overlay = Overlay::searching_from(objects, self.last.max(NUMBERS));
        let mut written = HashMap::new();
        for need in &needs.0 {
            if !matches!(need.res.body(), ResBody::Objects(_)) || written.contains_key(&need.res) {
                continue;
            }
            let again = (self.numbers.get(&need.res))
                .filter(|ids| {
                    (ids.iter()).all(|&id| matches!(overlay.base().resolve(id), Ok(None)))
                })
                .cloned();
            let mut numbering = Numbering {
                overlay: &mut overlay,
                again: again.as_deref().unwrap_or_default().iter(),
                given: Vec::new(),
            };
            need.res.object_in(&mut numbering, &mut written);
            let given = numbering.given;
            if again.is_none() {
                self.last = (given.iter()).fold(self.last, |last, id| last.max(id.number));
                self.numbers.insert(need.res.clone(), given.into());
            }
        }
        // Each resource of objects is in `written` now, so binding them puts nothing more.
        let resources = needs.bound(&mut overlay, &mut written);
        (overlay, resources)
    }
}

/// `overlay`, its numbers given as a resource asks for them ([`Res::object_in`] reserves a
/// number for each of its objects, in order, before it puts any): first `again`, the numbers
/// the resource was given before, then the overlay's own. What it gives is kept in `given`.
struct Numbering<'s, 'n, 'o, O> {
    overlay: &'s mut Overlay<'o, O>,
    again: std::slice::Iter<'n, ObjectId>,
    given: Vec<ObjectId>,
}

impl<'o, O: Resolve<'o>> ObjectStore for Numbering<'_, '_, 'o, O> {
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable> {
        self.overlay.lookup(id)
    }

    fn reserve(&mut self) -> ObjectId {
        let id = match self.again.next() {
            Some(&id) => id,
            None => self.overlay.reserve(),
        };
        self.given.push(id);
        id
    }

    fn put(&mut self, id: ObjectId, object: Object) {
        self.overlay.put(id, object);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_content_streams::{ContentWriter, Reserved};
    use pdf_objects::{Why, dict};

    use super::*;

    /// A file that holds objects past the most a file may, one of them unreadable.
    struct Past<'m> {
        objects: &'m BTreeMap<ObjectId, Object>,
        locked: ObjectId,
    }

    impl<'m> Resolve<'m> for &Past<'m> {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
            if id == self.locked {
                return Err(Unreadable::new(id, Why::Locked, "behind a password"));
            }
            Ok(self.objects.get(&id))
        }
    }

    /// Content that draws in each of `fonts`, its needs.
    fn drawing_in(fonts: &[Res]) -> ResourceNeeds {
        let mut content = ContentWriter::new();
        for font in fonts {
            content.font(font.clone(), 12.0);
        }
        content.finish(&Reserved::default()).1
    }

    /// The number `needs`' resources dictionary binds its `n`th font at.
    fn font_at(resources: &Dict, needs: &ResourceNeeds, n: usize) -> ObjectId {
        let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
        fonts.get(&needs.0[n].name).unwrap().as_reference().unwrap()
    }

    /// Each made resource is put at numbers above the most a file may hold, past what the file
    /// holds or doesn't read up there; the same resource drawn again is put at the numbers it
    /// was given first, whatever else is drawn beside it, and one that differs at numbers of its
    /// own, never another's. A resource the file already holds is its object.
    #[test]
    fn a_made_resource_is_drawn_at_its_own_numbers_each_time() {
        let file = BTreeMap::from([
            (ObjectId::new(NUMBERS + 1, 0), Object::from(1)),
            (ObjectId::new(5, 0), Object::from(dict! {})),
        ]);
        let past = Past {
            objects: &file,
            locked: ObjectId::new(NUMBERS + 2, 0),
        };
        let helvetica = Res::dict(dict! { "BaseFont" => Object::name("Helvetica") }).unwrap();
        let courier = Res::dict(dict! { "BaseFont" => Object::name("Courier") }).unwrap();
        let written = Res::written(ObjectId::new(5, 0));
        let mut made = Made::default();

        let needs = drawing_in(&[helvetica.clone(), written.clone()]);
        let (overlay, resources) = made.bound(&past, &needs);
        let first = font_at(&resources, &needs, 0);
        assert_eq!(first, ObjectId::new(NUMBERS + 3, 0));
        assert_eq!(font_at(&resources, &needs, 1), ObjectId::new(5, 0));
        assert_eq!(overlay.puts().keys().copied().collect::<Vec<_>>(), [first]);

        // Courier first this time: Helvetica keeps its number, Courier one of its own.
        let needs = drawing_in(&[courier.clone(), helvetica.clone()]);
        let (overlay, resources) = made.bound(&past, &needs);
        let other = font_at(&resources, &needs, 0);
        assert_eq!(other, ObjectId::new(NUMBERS + 4, 0));
        assert_eq!(font_at(&resources, &needs, 1), first);
        let put = overlay.lookup(first).unwrap().unwrap().as_dict().unwrap();
        assert_eq!(put.get(b"BaseFont"), Some(&Object::name("Helvetica")));

        // Alone, each again at its own, and nothing more kept.
        for (font, at) in [(courier, other), (helvetica, first)] {
            let needs = drawing_in(&[font]);
            assert_eq!(font_at(&made.bound(&past, &needs).1, &needs, 0), at);
        }
        assert_eq!(made.len(), 2);
    }

    /// A resource of several objects is put at as many numbers again, its references among them
    /// made those numbers each time.
    #[test]
    fn a_resource_of_objects_keeps_its_numbers_and_its_references() {
        let file = BTreeMap::new();
        let past = Past {
            objects: &file,
            locked: ObjectId::new(0, 0),
        };
        let font = Res::of(vec![
            Object::from(dict! { "Widths" => Object::reference(1) }),
            Object::from(vec![Object::from(500)]),
        ])
        .unwrap();
        let mut made = Made::default();
        for _ in 0..2 {
            let needs = drawing_in(std::slice::from_ref(&font));
            let (overlay, resources) = made.bound(&past, &needs);
            let at = font_at(&resources, &needs, 0);
            assert_eq!(at, ObjectId::new(NUMBERS + 1, 0));
            let dict = overlay.lookup(at).unwrap().unwrap().as_dict().unwrap();
            let widths = dict.get(b"Widths").unwrap().as_reference();
            assert_eq!(widths, Some(ObjectId::new(NUMBERS + 2, 0)));
        }
    }

    /// A resource whose numbers another file holds an object at, as a cache drawn over two
    /// files would meet, is given new ones, never drawn over the file's object.
    #[test]
    fn a_number_the_file_holds_is_never_given_again() {
        let font = Res::dict(dict! { "BaseFont" => Object::name("Helvetica") }).unwrap();
        let needs = drawing_in(&[font]);
        let mut made = Made::default();
        let empty = BTreeMap::new();
        let none = Past {
            objects: &empty,
            locked: ObjectId::new(0, 0),
        };
        let first = font_at(&made.bound(&none, &needs).1, &needs, 0);
        let holding = BTreeMap::from([(first, Object::from(1))]);
        let other = Past {
            objects: &holding,
            locked: ObjectId::new(0, 0),
        };
        let (overlay, resources) = made.bound(&other, &needs);
        let again = font_at(&resources, &needs, 0);
        assert_eq!(again, ObjectId::new(first.number + 1, 0));
        assert_eq!(overlay.lookup(first), Ok(Some(&Object::from(1))));
    }
}
