use std::collections::BTreeMap;

use super::*;
use crate::{Dict, Stream, Why, dict, limits};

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

/// Numbered by search from above a number given, each new number is the first above it that
/// nothing put holds and the base has no object at, an object the base holds up there, or one
/// that doesn't read there, passed over; past the largest number, from 1 again.
#[test]
fn searching_from_a_number_numbers_above_it() {
    let past = limits::NUMBERS;
    let base = BTreeMap::from([(id(past + 1), Object::from(1)), (id(3), Object::from(3))]);
    let unreads = Unreads {
        objects: &base,
        unread: BTreeMap::from([(id(past + 3), Why::Locked)]),
    };
    let mut overlay = Overlay::searching_from(&unreads, past);
    assert_eq!(overlay.reserve(), id(past + 2));
    assert_eq!(overlay.reserve(), id(past + 4));
    overlay.put(ObjectId::new(past + 5, 1), Object::null());
    assert_eq!(overlay.reserve(), id(past + 6));
    // From the largest number, round to 1 again, the base's 3 passed over.
    let mut overlay = Overlay::searching_from(&base, u32::MAX - 1);
    assert_eq!(overlay.reserve(), id(u32::MAX));
    assert_eq!(overlay.reserve(), id(1));
    assert_eq!(overlay.reserve(), id(2));
    assert_eq!(overlay.reserve(), id(4));
    // From 0, as searching numbers.
    let mut from_nothing = Overlay::searching_from(&base, 0);
    let mut searching = Overlay::searching(&base);
    for _ in 0..3 {
        assert_eq!(from_nothing.reserve(), searching.reserve());
    }
}

/// A base whose streams are each its data held in memory, and an object it lists as one that
/// doesn't decode, for why.
struct Decodes<'m> {
    objects: &'m BTreeMap<ObjectId, Object>,
    undecoded: BTreeMap<ObjectId, Why>,
}

impl<'m> Resolve<'m> for &Decodes<'m> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
        Ok(self.objects.get(&id))
    }
}

impl Streams for &Decodes<'_> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        if let Some(&why) = self.undecoded.get(&id) {
            return Err(Unreadable::new(id, why, "the base's"));
        }
        let data = (self.objects.get(&id))
            .and_then(Object::as_stream)
            .and_then(|stream| stream.data.bytes())
            .ok_or_else(|| Unreadable::new(id, Why::Damaged, "no stream"))?;
        if data.len() > limit {
            return Err(Unreadable::new(id, Why::Limit, "past the limit"));
        }
        Ok(Cow::Borrowed(data))
    }
}

/// An overlay's streams, read through its view: what's put at a number is never the base's,
/// whatever the base holds there; a stream put with its data in memory and no filter is its
/// data, within the limit; one that names a filter doesn't decode, one whose data isn't held is
/// detached, and what's no stream is damaged; and a number nothing's put at is the base's, its
/// reason why one doesn't decode among it.
#[test]
fn an_overlays_streams_are_what_is_put_and_else_the_bases() {
    let stream = |dict: crate::Dict, data: &[u8]| Object::from(Stream::new(dict, data.to_vec()));
    let base = BTreeMap::from([
        (id(1), stream(dict! {}, b"the base's")),
        (id(2), stream(dict! {}, b"the base's too")),
        (id(3), stream(dict! {}, b"held")),
    ]);
    let decodes = Decodes {
        objects: &base,
        undecoded: BTreeMap::from([(id(3), Why::Locked)]),
    };
    let mut overlay = Overlay::new(&decodes, 3);
    overlay.put(id(1), stream(dict! {}, b"put"));
    let named = |filter: Object| stream(dict! { "Filter" => filter }, b"put");
    let unfiltered = [
        overlay.add(named(Object::null())),
        overlay.add(named(Object::from(Vec::<Object>::new()))),
    ];
    let filtered = [
        overlay.add(named(Object::name("FlateDecode"))),
        overlay.add(named(Object::from(vec![Object::name("ASCIIHexDecode")]))),
        overlay.add(named(Object::reference(9))),
    ];
    let mut away = Stream::new(dict! {}, Vec::new());
    away.data = crate::object::Data::At(crate::object::Span::new(None, 0, 4));
    let detached = overlay.add(Object::from(away));
    let no_stream = overlay.add(Object::from(7));
    let streams = Stored::new(&overlay);

    assert_eq!(&*streams.decoded(id(1), 3).unwrap(), b"put");
    assert_eq!(streams.decoded(id(1), 2).unwrap_err().why, Why::Limit);
    let standard = streams.decoded_standard(id(1), 3).unwrap();
    assert_eq!(
        (&*standard.data, standard.tail.is_none()),
        (&b"put"[..], true)
    );
    for put in unfiltered {
        assert_eq!(&*streams.decoded(put, 3).unwrap(), b"put");
    }
    for put in filtered {
        assert_eq!(streams.decoded(put, 64).unwrap_err().why, Why::Filter);
        assert_eq!(
            streams.decoded_standard(put, 64).unwrap_err().why,
            Why::Filter
        );
    }
    assert_eq!(
        streams.decoded(detached, 64).unwrap_err().why,
        Why::Detached
    );
    assert_eq!(
        streams.decoded(no_stream, 64).unwrap_err().why,
        Why::Damaged
    );
    // Nothing put: the base's, as it gives it.
    assert_eq!(&*streams.decoded(id(2), 64).unwrap(), b"the base's too");
    assert_eq!(streams.decoded(id(3), 64).unwrap_err().why, Why::Locked);
    assert_eq!(
        streams.decoded_standard(id(3), 64).unwrap_err().why,
        Why::Locked
    );
    assert_eq!(streams.decoded(id(99), 64).unwrap_err().why, Why::Damaged);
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

/// The dictionary at a number is read whole by the triage: the object and its dictionary, a
/// stream's among them; none where there's none, it's no dictionary, or the file damaged it;
/// and why where it doesn't read for the caller's reason. A reference there isn't followed.
#[test]
fn the_dictionary_at_a_number_is_read_by_the_triage() {
    let stream = Object::from(Stream::new(dict! { "Length" => 0 }, Vec::new()));
    let base = BTreeMap::from([
        (
            id(1),
            Object::from(dict! { "Type" => Object::name("Catalog") }),
        ),
        (id(2), stream.clone()),
        (id(3), Object::from(3)),
        (id(4), Object::from(id(1))),
    ]);
    let unreads = Unreads {
        objects: &base,
        unread: BTreeMap::from([
            (id(5), Why::Damaged),
            (id(6), Why::Locked),
            (id(7), Why::Bounds),
        ]),
    };
    let store = Overlay::new(&unreads, 7);
    let (object, dict) = dict_at(&store, id(1)).unwrap().unwrap();
    assert_eq!(
        (object, dict.get(b"Type")),
        (&base[&id(1)], Some(&Object::name("Catalog")))
    );
    let (object, dict) = dict_at(&store, id(2)).unwrap().unwrap();
    assert_eq!(
        (object, dict.get(b"Length")),
        (&stream, Some(&Object::from(0)))
    );
    for none in [3, 4, 5, 8] {
        assert_eq!(dict_at(&store, id(none)), Ok(None), "{none}");
    }
    for (at, why) in [(6, Why::Locked), (7, Why::Bounds)] {
        let unreadable = dict_at(&store, id(at)).unwrap_err();
        assert_eq!((unreadable.id, unreadable.why), (id(at), why));
    }
}

/// A dictionary is copied out as its value is or names it, through a chain of references to the
/// number at its end, a stream's with its data: none, a new one to change, for no value, one
/// that's no dictionary, a reference to none, a loop or a damaged object; and why where the
/// chain reaches an object that doesn't read for the caller's reason, or runs past `HOPS`.
#[test]
fn a_dictionary_is_copied_out_by_the_triage() {
    let stream = Object::from(Stream::new(dict! { "Length" => 2 }, b"q\n".to_vec()));
    let mut base = BTreeMap::from([
        (id(1), Object::from(dict! { "F1" => Object::from(id(9)) })),
        (id(2), Object::from(id(1))),
        (id(3), stream.clone()),
        (id(4), Object::from(4)),
        (id(5), Object::from(id(6))),
        (id(6), Object::from(id(5))),
    ]);
    // A chain of `HOPS` references to the dictionary from a reference to 100, and one of a
    // reference more from a reference to 200.
    let hops = limits::HOPS as u32;
    for n in 0..hops - 2 {
        base.insert(id(100 + n), Object::from(id(101 + n)));
    }
    base.insert(id(100 + hops - 2), Object::from(id(1)));
    for n in 0..hops - 1 {
        base.insert(id(200 + n), Object::from(id(201 + n)));
    }
    base.insert(id(200 + hops - 1), Object::from(id(1)));
    let unreads = Unreads {
        objects: &base,
        unread: BTreeMap::from([
            (id(7), Why::Damaged),
            (id(8), Why::Locked),
            (id(10), Why::Bounds),
        ]),
    };
    let store = Overlay::new(&unreads, 300);

    let chained = copied(&store, Some(&Object::from(id(2)))).unwrap();
    assert_eq!(
        (chained.at, chained.object.as_ref()),
        (Some(id(1)), Some(&base[&id(1)]))
    );
    let far = copied(&store, Some(&Object::from(id(100)))).unwrap();
    assert_eq!(far.at, Some(id(1)));
    let streamed = copied(&store, Some(&Object::from(id(3)))).unwrap();
    assert_eq!(
        (streamed.at, streamed.object.as_ref()),
        (Some(id(3)), Some(&stream))
    );
    assert_eq!(
        streamed.dict().and_then(|dict| dict.get(b"Length")),
        Some(&Object::from(2))
    );
    assert_eq!(streamed.into_dict(), dict! { "Length" => 2 });
    let own = Object::from(dict! { "F2" => Object::from(id(9)) });
    let direct = copied(&store, Some(&own)).unwrap();
    assert_eq!((direct.at, direct.object.as_ref()), (None, Some(&own)));

    let none = [
        None,
        Some(Object::from(4)),
        Some(Object::from(id(4))),
        Some(Object::from(id(5))),
        Some(Object::from(id(7))),
        Some(Object::from(id(11))),
    ];
    for value in &none {
        let copy = copied(&store, value.as_ref()).unwrap();
        assert_eq!(copy, Copied::default(), "{value:?}");
        assert!(copy.dict().is_none());
        assert_eq!(copy.into_dict(), Dict::new());
    }

    for (at, why) in [(8, Why::Locked), (10, Why::Bounds)] {
        let unreadable = copied(&store, Some(&Object::from(id(at)))).unwrap_err();
        assert_eq!((unreadable.id, unreadable.why), (id(at), why));
    }
    let past = copied(&store, Some(&Object::from(id(200)))).unwrap_err();
    assert_eq!(past.why, Why::Capped);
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
