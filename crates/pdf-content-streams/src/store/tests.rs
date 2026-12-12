//! The resource writer over a store: a resource written once and its number given, its objects
//! reserved then put in order; needs bound into a `/Resources` of their own reading nothing, and
//! into one there already, a referenced dictionary copied, never changed, by the read triage; and
//! a resource's references renumbered alone.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use pdf_objects::store::{ObjectStore, Overlay};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Stream, Unreadable, Why, dict};

use super::*;
use crate::write::Need;

fn id(n: u32) -> ObjectId {
    ObjectId::new(n, 0)
}

fn r(n: u32) -> Object {
    Object::from(id(n))
}

/// A store that writes down each call made of it, and reads nothing but what's put: so a
/// writer's order of reserves and puts, and whether it read, can be told.
#[derive(Default)]
struct Calls {
    puts: BTreeMap<ObjectId, Object>,
    next: u32,
    said: Vec<String>,
    lookups: Cell<usize>,
}

impl ObjectStore for Calls {
    fn lookup(&self, id: ObjectId) -> Result<Option<&Object>, Unreadable> {
        self.lookups.set(self.lookups.get() + 1);
        Ok(self.puts.get(&id))
    }

    fn reserve(&mut self) -> ObjectId {
        self.next += 1;
        self.said.push(format!("reserve {}", self.next));
        id(self.next)
    }

    fn put(&mut self, id: ObjectId, object: Object) {
        self.said.push(format!("put {}", id.number));
        self.puts.insert(id, object);
    }
}

/// A resolver of a map's objects that says why for each it lists that doesn't read.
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

/// A form that draws a font, reaching it as object 1 of its two, a reference past them, and the
/// font, each with a span, as a copy of a file's object has one.
fn form() -> Res {
    let form = Stream::new(
        dict! {
            "Subtype" => Object::name("Form"),
            "Resources" => dict! { "Font" => dict! { "F" => r(1) } },
            "Gone" => r(7),
            "Older" => Object::from(ObjectId::new(1, 2)),
        },
        b"BT /F 9 Tf (a) Tj ET".to_vec(),
    );
    let form = Object::from(form).with_span(Span::new(None, 40, 90));
    let font = Object::from(dict! { "Type" => Object::name("Font") });
    let font = font.with_span(Span::new(None, 100, 120));
    Res::of(Arc::<[Object]>::from([form, font])).unwrap()
}

/// A resource of objects is written once: its numbers all reserved, then each object put at its
/// own in order, its span dropped, a reference among them made its number, one past them or of
/// another generation null; its first number kept and given, and given again with nothing more
/// written. One already written is its own number, never put or kept.
#[test]
fn a_resource_is_written_once_and_its_number_given() {
    let mut store = Calls {
        next: 4,
        ..Calls::default()
    };
    let mut written = HashMap::new();
    let res = form();
    let first = res.object_in(&mut store, &mut written);
    assert_eq!(first, id(5));
    assert_eq!(store.said, ["reserve 5", "reserve 6", "put 5", "put 6"]);
    assert_eq!(store.lookups.get(), 0, "it reads nothing");
    let put = store.puts[&id(5)].as_stream().unwrap();
    assert_eq!(store.puts[&id(5)].at(), None);
    assert_eq!(
        store.puts[&id(6)].at(),
        None,
        "a span is no place at a new number"
    );
    let font = (put.dict.get(b"Resources").and_then(Object::as_dict))
        .and_then(|resources| resources.get(b"Font")?.as_dict()?.get(b"F"));
    assert_eq!(font, Some(&r(6)));
    assert!(put.dict.get(b"Gone").unwrap().is_null());
    assert!(put.dict.get(b"Older").unwrap().is_null());
    assert_eq!(
        put.data,
        Stream::new(Dict::new(), b"BT /F 9 Tf (a) Tj ET".to_vec()).data
    );
    assert_eq!(written.get(&res), Some(&id(5)));

    assert_eq!(res.object_in(&mut store, &mut written), first);
    assert_eq!(store.said.len(), 4, "written once");
    let again = form();
    assert_eq!(
        again.object_in(&mut store, &mut written),
        first,
        "an equal resource"
    );

    let made = Res::written(id(40));
    assert_eq!(made.object_in(&mut store, &mut written), id(40));
    assert_eq!(store.said.len(), 4);
    assert_eq!(written.len(), 1);
}

/// Needs bound into a `/Resources` of their own: each resource written once, in the needs'
/// order, under its name in its category, each category in the order first needed; nothing
/// read. With none, an empty dictionary.
#[test]
fn needs_are_bound_into_resources_of_their_own_reading_nothing() {
    let font = Res::dict(dict! { "Type" => Object::name("Font") }).unwrap();
    let gstate = Res::dict(dict! { "Type" => Object::name("ExtGState"), "ca" => 0.5 }).unwrap();
    let need = |kind, name: &str, res: &Res| Need {
        kind,
        name: name.as_bytes().to_vec(),
        res: res.clone(),
    };
    let needs = ResourceNeeds(vec![
        need(ResKind::Font, "F1", &font),
        need(ResKind::ExtGState, "G1", &gstate),
        need(ResKind::Font, "F2", &font),
    ]);
    let mut store = Calls::default();
    let mut written = HashMap::new();
    let bound = needs.bound(&mut store, &mut written);
    assert_eq!(store.lookups.get(), 0);
    assert_eq!(store.said, ["reserve 1", "put 1", "reserve 2", "put 2"]);
    let keys: Vec<&[u8]> = bound.iter().map(|(key, _)| key).collect();
    assert_eq!(keys, [&b"Font"[..], b"ExtGState"]);
    let fonts = bound.get(b"Font").unwrap().as_dict().unwrap();
    assert_eq!(fonts.get(b"F1"), Some(&r(1)));
    assert_eq!(fonts.get(b"F2"), Some(&r(1)));
    let states = bound.get(b"ExtGState").unwrap().as_dict().unwrap();
    assert_eq!(states.get(b"G1"), Some(&r(2)));
    assert_eq!(written.len(), 2);

    let none = ResourceNeeds::default();
    assert_eq!(none.bound(&mut store, &mut written), Dict::new());
}

/// Needs bound into a `/Resources` there already: the dictionary and each category a need goes
/// in, given by reference (a chain of them too), copied in, the shared ones never changed;
/// a category no need goes in left as it was, a reference still; a value that's no dictionary,
/// or names none, a new one. With no needs, a reference stays one, and nothing is read.
#[test]
fn needs_are_bound_into_resources_there_already_copying_what_is_shared() {
    let shared = dict! {
        "Font" => r(6),
        "ColorSpace" => r(9),
        "XObject" => Object::from(3),
    };
    let file = BTreeMap::from([
        (id(5), Object::from(shared.clone())),
        (id(6), r(7)),
        (id(7), Object::from(dict! { "F0" => r(8) })),
        (
            id(9),
            Object::from(dict! { "CS0" => Object::name("DeviceRGB") }),
        ),
    ]);
    let before = file.clone();
    let font = Res::dict(dict! { "Type" => Object::name("Font") }).unwrap();
    let form = Res::written(id(30));
    let needs = ResourceNeeds(vec![
        Need {
            kind: ResKind::Font,
            name: b"F1".to_vec(),
            res: font.clone(),
        },
        Need {
            kind: ResKind::XObject,
            name: b"X1".to_vec(),
            res: form,
        },
        Need {
            kind: ResKind::Pattern,
            name: b"P1".to_vec(),
            res: font,
        },
    ]);
    let mut store = Overlay::new(&file, 9);
    let mut written = HashMap::new();
    let mut resources = r(5);
    needs
        .bind(&mut store, &mut resources, &mut written)
        .unwrap();
    let bound = resources.as_dict().unwrap();
    let keys: Vec<&[u8]> = bound.iter().map(|(key, _)| key).collect();
    assert_eq!(keys, [&b"Font"[..], b"ColorSpace", b"XObject", b"Pattern"]);
    let fonts = bound.get(b"Font").unwrap().as_dict().unwrap();
    assert_eq!(fonts.get(b"F0"), Some(&r(8)));
    assert_eq!(fonts.get(b"F1"), Some(&r(10)));
    assert_eq!(bound.get(b"ColorSpace"), Some(&r(9)));
    assert_eq!(
        bound.get(b"XObject").unwrap().as_dict().unwrap().get(b"X1"),
        Some(&r(30))
    );
    assert_eq!(
        bound.get(b"Pattern").unwrap().as_dict().unwrap().get(b"P1"),
        Some(&r(10))
    );
    assert_eq!(file, before);
    assert_eq!(store.puts().keys().copied().collect::<Vec<_>>(), [id(10)]);

    // With nothing to bind, a reference stays one.
    let mut resources = r(5);
    ResourceNeeds::default()
        .bind(&mut store, &mut resources, &mut written)
        .unwrap();
    assert_eq!(resources, r(5));
    let mut calls = Calls::default();
    ResourceNeeds::default()
        .bind(&mut calls, &mut resources, &mut written)
        .unwrap();
    assert_eq!(calls.lookups.get(), 0);
}

/// Where `/Resources`, or a category a need goes in, reaches an object that doesn't read for
/// the caller's reason, the bind fails with why, and nothing is changed: nothing put, nothing
/// kept, the value as it was. One the file damaged is read as none, a new dictionary.
#[test]
fn what_does_not_read_for_the_callers_reason_fails_the_bind_and_changes_nothing() {
    let file = BTreeMap::from([(
        id(5),
        Object::from(dict! { "Font" => r(6), "XObject" => r(7) }),
    )]);
    let font = Res::dict(dict! { "Type" => Object::name("Font") }).unwrap();
    let needs = ResourceNeeds(vec![
        Need {
            kind: ResKind::ExtGState,
            name: b"G1".to_vec(),
            res: Res::dict(dict! { "ca" => 0.5 }).unwrap(),
        },
        Need {
            kind: ResKind::Font,
            name: b"F1".to_vec(),
            res: font,
        },
    ]);
    for (at, why) in [
        (5, Why::Locked),
        (6, Why::Bounds),
        (6, Why::Capped),
        (6, Why::Limit),
    ] {
        let unreads = Unreads {
            objects: &file,
            unread: BTreeMap::from([(id(at), why)]),
        };
        let mut store = Overlay::new(&unreads, 9);
        let mut written = HashMap::new();
        let mut resources = r(5);
        let error = needs.bind(&mut store, &mut resources, &mut written);
        assert_eq!(
            error.map_err(|error| (error.id, error.why)),
            Err((id(at), why))
        );
        assert_eq!(resources, r(5));
        assert!(store.puts().is_empty() && written.is_empty(), "{why:?}");
    }

    // Damaged, it's none: a new dictionary, bound into. An object no need's category names
    // isn't read.
    let unreads = Unreads {
        objects: &file,
        unread: BTreeMap::from([(id(6), Why::Damaged), (id(7), Why::Locked)]),
    };
    let mut store = Overlay::new(&unreads, 9);
    let mut written = HashMap::new();
    let mut resources = r(5);
    needs
        .bind(&mut store, &mut resources, &mut written)
        .unwrap();
    let fonts = resources.as_dict().unwrap().get(b"Font").unwrap();
    assert_eq!(fonts.as_dict().unwrap().get(b"F1"), Some(&r(11)));
    assert_eq!(resources.as_dict().unwrap().get(b"XObject"), Some(&r(7)));
}

/// A `/Resources` given by a loop of references is the file's damage, read as none: a new
/// dictionary, bound into. One given by a chain of more references than
/// [`HOPS`](pdf_objects::limits::HOPS), which ISO 32000-2 allows and the cap doesn't read, fails
/// the bind (`Why::Capped`), and nothing is changed; one of `HOPS` exactly is read.
#[test]
fn a_loop_is_none_and_a_chain_past_hops_fails_the_bind() {
    let hops = u32::try_from(pdf_objects::limits::HOPS).unwrap();
    let mut file = BTreeMap::from([(id(1), r(2)), (id(2), r(1))]);
    // From 100, a chain of `hops` references to the resources; from 99, one more.
    for n in 99..99 + hops {
        file.insert(id(n), r(n + 1));
    }
    file.insert(id(99 + hops), Object::from(dict! { "Font" => dict! {} }));
    let needs = ResourceNeeds(vec![Need {
        kind: ResKind::ExtGState,
        name: b"G1".to_vec(),
        res: Res::dict(dict! { "ca" => 0.5 }).unwrap(),
    }]);
    let bind = |resources: Object| {
        let mut store = Overlay::new(&file, 500);
        let mut resources = resources;
        let bound = needs.bind(&mut store, &mut resources, &mut HashMap::new());
        (
            bound.map_err(|error| (error.id, error.why)),
            resources,
            store.puts().len(),
        )
    };
    let (bound, resources, _) = bind(r(1));
    assert_eq!(bound, Ok(()));
    let keys: Vec<&[u8]> = resources
        .as_dict()
        .unwrap()
        .iter()
        .map(|(key, _)| key)
        .collect();
    assert_eq!(keys, [&b"ExtGState"[..]]);
    let (bound, resources, _) = bind(r(100));
    assert_eq!(bound, Ok(()));
    assert!(resources.as_dict().unwrap().has(b"Font"));
    let (bound, resources, puts) = bind(r(99));
    assert_eq!(bound, Err((id(99 + hops), Why::Capped)));
    assert_eq!((resources, puts), (r(99), 0));
}

/// A resource's references renumbered alone: `(i, 0)` the `i`th number, at any depth, a
/// stream's dictionary's among them; one past them, or of another generation, null; and
/// nothing else changed.
#[test]
fn a_resources_references_are_renumbered_to_where_its_objects_are_written() {
    let ids = [id(20), id(21), id(22)];
    let mut object = Object::from(vec![
        r(0),
        Object::from(dict! { "Deep" => vec![r(2), Object::from(7)] }),
        Object::from(Stream::new(dict! { "Ref" => r(1) }, b"data".to_vec())),
        r(3),
        Object::from(ObjectId::new(2, 1)),
        Object::name("Same"),
    ]);
    renumber_placeholders(&mut object, &ids);
    let want = Object::from(vec![
        r(20),
        Object::from(dict! { "Deep" => vec![r(22), Object::from(7)] }),
        Object::from(Stream::new(dict! { "Ref" => r(21) }, b"data".to_vec())),
        Object::null(),
        Object::null(),
        Object::name("Same"),
    ]);
    assert_eq!(object, want);
}
