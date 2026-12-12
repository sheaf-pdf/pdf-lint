use std::collections::BTreeMap;

use super::*;
use crate::{Why, dict};

/// A resolver that holds what a map does, and says why for each object it lists that doesn't
/// read.
struct Unreads<'m> {
    objects: &'m BTreeMap<ObjectId, Object>,
    unread: BTreeMap<ObjectId, Why>,
}

impl<'m> Resolve<'m> for &Unreads<'m> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
        match self.unread.get(&id) {
            Some(&why) => Err(Unreadable::new(id, why, format!("{id} R doesn't read"))),
            None => Ok(self.objects.get(&id)),
        }
    }
}

fn id(n: u32) -> ObjectId {
    ObjectId::new(n, 0)
}

/// An overlay reads what's put in it, and its base's objects where nothing is put at their
/// number, an object that doesn't read in the base as the base says it; the base is never
/// changed, by a put at its own numbers or at new ones.
#[test]
fn an_overlay_never_changes_its_base() {
    let base = BTreeMap::from([
        (
            id(1),
            Object::from(dict! { "Type" => Object::name("Catalog") }),
        ),
        (id(2), Object::from(2)),
    ]);
    let before = base.clone();
    let unreads = Unreads {
        objects: &base,
        unread: BTreeMap::from([(id(3), Why::Locked)]),
    };
    let mut overlay = Overlay::new(&unreads, 3);
    overlay.put(id(2), Object::from(20));
    overlay.put(id(3), Object::from(30));
    let added = overlay.add(Object::from(4));

    assert_eq!(overlay.lookup(id(2)), Ok(Some(&Object::from(20))));
    assert_eq!(overlay.lookup(id(3)), Ok(Some(&Object::from(30))));
    assert_eq!(overlay.lookup(added), Ok(Some(&Object::from(4))));
    assert_eq!(overlay.lookup(id(1)), Ok(base.get(&id(1))));
    assert_eq!(overlay.lookup(id(9)), Ok(None));
    assert_eq!(base, before);
    assert_eq!((&unreads).resolve(id(3)).unwrap_err().why, Why::Locked);

    // Where nothing's put, the base's reason is the overlay's.
    let fresh = Overlay::new(&unreads, 3);
    assert_eq!(fresh.lookup(id(3)).unwrap_err().why, Why::Locked);
    let puts: Vec<ObjectId> = overlay.into_puts().into_keys().collect();
    assert_eq!(puts, [id(2), id(3), added]);
}

/// Each object put is read back as put, through the store and through its view as a resolver,
/// the last put at a number the one read; and through a `dyn ObjectStore`, as the trait is
/// object-safe.
#[test]
fn a_put_is_read_back() {
    let base = BTreeMap::new();
    let mut overlay = Overlay::new(&base, 0);
    let store: &mut dyn ObjectStore = &mut overlay;
    let first = store.reserve();
    let second = store.add(Object::from(vec![Object::from(first)]));
    store.put(first, Object::name("Once"));
    store.put(first, Object::name("Twice"));
    assert_eq!(store.lookup(first), Ok(Some(&Object::name("Twice"))));
    let view = Stored::new(&*store);
    assert_eq!(view.resolve(first), Ok(Some(&Object::name("Twice"))));
    let array = view.resolve(second).unwrap().unwrap();
    assert_eq!(array.as_array().unwrap()[0].as_reference(), Some(first));
    // A view is a reference: copied, it reads the same store.
    let copied = view;
    assert_eq!(copied.resolve(second), view.resolve(second));
    assert_eq!(overlay.puts().len(), 2);
}

/// New numbers start after the one the caller gives, each another, never one put at: a put past
/// them moves them past it, and a put before them doesn't. Past the largest number, each is the
/// next above the last given that nothing put holds and the base has no object at, from 1 after
/// the largest, never 0.
#[test]
fn ids_dont_collide_with_the_bases() {
    let base = BTreeMap::from([(id(1), Object::from(1)), (id(7), Object::from(7))]);
    let mut overlay = Overlay::new(&base, 7);
    assert_eq!(overlay.reserve(), id(8));
    assert_eq!(overlay.reserve(), id(9));
    overlay.put(ObjectId::new(12, 3), Object::null());
    assert_eq!(overlay.reserve(), id(13));
    overlay.put(id(2), Object::null());
    assert_eq!(overlay.reserve(), id(14));

    // At the largest number, and past it.
    let top = u32::MAX;
    let base = BTreeMap::from([(id(1), Object::from(1)), (id(3), Object::from(3))]);
    let mut overlay = Overlay::new(&base, top - 1);
    assert_eq!(overlay.reserve(), id(top));
    let mut taken = vec![];
    for _ in 0..3 {
        taken.push(overlay.reserve());
    }
    // 1 and 3 are the base's; 2 is free, then 4 and 5.
    assert_eq!(taken, [id(2), id(4), id(5)]);
    overlay.put(id(6), Object::null());
    assert_eq!(overlay.reserve(), id(7));

    // A put at the largest takes new numbers past it, to look for above the last given.
    let empty = BTreeMap::new();
    let mut overlay = Overlay::new(&empty, 10);
    overlay.put(ObjectId::new(top, 0), Object::null());
    assert_eq!(overlay.reserve(), id(11));
    assert_eq!(overlay.reserve(), id(12));
    let mut gone_round = Overlay::new(&empty, top);
    assert_eq!(gone_round.reserve(), id(1));
    assert_eq!(gone_round.reserve(), id(2));
}

/// Numbered by search, each new number is the first above the last given that nothing put holds,
/// at any generation, and the base has no object at; a put above the last given is passed over
/// when it's reached, and one below isn't looked at again.
#[test]
fn searching_numbers_what_neither_the_base_nor_a_put_holds() {
    let base = BTreeMap::from([(id(1), Object::from(1)), (id(3), Object::from(3))]);
    let mut overlay = Overlay::searching(&base);
    assert_eq!(overlay.reserve(), id(2));
    overlay.put(ObjectId::new(5, 2), Object::null());
    overlay.put(id(4), Object::null());
    assert_eq!(overlay.reserve(), id(6));
    assert_eq!(overlay.reserve(), id(7));
    assert_eq!(base.len(), 2);
}

/// A store of its own that keeps the trait's word and no more: a reserve gives the number past
/// every one it holds or gave, and a put is an insert.
struct Kept {
    objects: BTreeMap<ObjectId, Object>,
    given: u32,
}

impl ObjectStore for Kept {
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable> {
        Ok(self.objects.get(&id))
    }

    fn reserve(&mut self) -> ObjectId {
        let held = self.objects.last_key_value().map_or(0, |(id, _)| id.number);
        self.given = self.given.max(held) + 1;
        id(self.given)
    }

    fn put(&mut self, id: ObjectId, object: Object) {
        self.objects.insert(id, object);
    }
}

/// An overlay over a store, numbered past its largest number or by search, commits its puts into
/// it whole through `put`: what was put is there at its number, and the store's next number is
/// past every one of them, so nothing committed is written over.
#[test]
fn an_overlays_puts_commit_into_its_store() {
    for searching in [false, true] {
        let mut store = Kept {
            objects: BTreeMap::new(),
            given: 0,
        };
        let page = store.add(Object::name("Page"));
        let mut overlay = if searching {
            Overlay::searching(Stored::new(&store))
        } else {
            Overlay::new(Stored::new(&store), page.number)
        };
        let note = overlay.add(Object::name("Note"));
        overlay.put(page, Object::from(vec![Object::from(note)]));
        for (at, object) in overlay.into_puts() {
            store.put(at, object);
        }
        let other = store.add(Object::name("Other"));
        assert_eq!((page, note, other), (id(1), id(2), id(3)));
        assert_eq!(store.lookup(note), Ok(Some(&Object::name("Note"))));
        let annots = store.lookup(page).unwrap().unwrap().as_array().unwrap();
        assert_eq!(annots[0].as_reference(), Some(note));
    }
}

/// The two `Debug`s print nothing of an object: an overlay its counts and next number, a view
/// nothing of its store.
#[test]
fn neither_debug_prints_an_object() {
    let base = BTreeMap::from([(id(1), Object::bytes(b"a secret in the base".to_vec()))]);
    let mut overlay = Overlay::new(&base, 1);
    overlay.add(Object::bytes(b"a secret put".to_vec()));
    assert_eq!(
        format!("{overlay:?}"),
        "Overlay { puts: 1, next: Some(3), .. }"
    );
    assert_eq!(format!("{:?}", Stored::new(&overlay)), "Stored { .. }");
}
