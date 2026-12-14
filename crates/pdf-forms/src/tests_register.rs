//! A built annotation's font put in the form's default resources
//! (`default_resources::register`): where each of the form, its resources and
//! their fonts is held, the name `/DA` gives it, and the read triage.

use std::collections::{BTreeMap, HashMap};

use pdf_annots::{AnnotColor, BuiltAnnot, TextIcon};
use pdf_content_streams::Res;
use pdf_gfx::Rect;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::store::{ObjectStore, Overlay};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable, Why, dict};

use crate::Error;
use crate::default_resources::register;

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

fn id(n: u32) -> ObjectId {
    ObjectId::new(n, 0)
}

fn r(n: u32) -> Object {
    Object::from(id(n))
}

/// A note whose `/DA` is `da`, built in a font of its own.
fn note(da: &str) -> BuiltAnnot {
    let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut built = BuiltAnnot::text_note(rect, "note", TextIcon::Note, AnnotColor::Gray(0.0));
    built.dict.set("DA", Object::text(da));
    built.da_font = Some(Res::dict(dict! { "Type" => Object::name("Font") }).unwrap());
    built
}

/// The dictionary at `n` of `store`.
fn dict_at<S: ObjectStore + ?Sized>(store: &S, n: u32) -> &Dict {
    store.lookup(id(n)).unwrap().unwrap().as_dict().unwrap()
}

/// A file's catalog and what it reaches, the objects whose numbers a register
/// puts besides the font, and the name the font is given: under a label.
type Case = (
    &'static str,
    Vec<(ObjectId, Object)>,
    &'static [u32],
    &'static str,
);

/// The font goes where the form holds its fonts: in the catalog's form, in
/// resources of their own, in a form of its own, or in fonts of their own,
/// each changed in the object it's in and put back, and nothing above it; a
/// form made with no fields where there's none. Its name is `/DA`'s, or the
/// first free one after it, an entry that's `null` free.
#[test]
fn a_font_is_put_where_the_form_holds_its_fonts() {
    let helv = dict! { "Helv" => r(7) };
    let cases: [Case; 5] = [
        // No form: one made in the catalog.
        ("none", vec![(id(1), dict! {}.into())], &[1], "Helv"),
        // A form in the catalog, its resources and fonts in it.
        (
            "direct",
            vec![(id(1), dict! { "AcroForm" => dict! { "Fields" => vec![r(8)], "DR" => dict! { "Font" => helv.clone() } } }.into())],
            &[1],
            "Helv1",
        ),
        // Resources of their own, `Helv1` taken too.
        (
            "resources",
            vec![
                (id(1), dict! { "AcroForm" => dict! { "DR" => r(2) } }.into()),
                (id(2), dict! { "Font" => dict! { "Helv" => r(7), "Helv1" => r(8) } }.into()),
            ],
            &[2],
            "Helv2",
        ),
        // A form of its own, by a reference to a reference.
        (
            "form",
            vec![
                (id(1), dict! { "AcroForm" => r(2) }.into()),
                (id(2), r(3)),
                (id(3), dict! { "DR" => dict! { "Font" => helv.clone() } }.into()),
            ],
            &[3],
            "Helv1",
        ),
        // Each an object of its own, `Helv1` null and so free.
        (
            "objects",
            vec![
                (id(1), dict! { "AcroForm" => r(2) }.into()),
                (id(2), dict! { "DR" => r(3) }.into()),
                (id(3), dict! { "Font" => r(4) }.into()),
                (id(4), dict! { "Helv" => r(7), "Helv1" => Object::null() }.into()),
            ],
            &[4],
            "Helv1",
        ),
    ];
    for (label, objects, changed, name) in cases {
        let file = BTreeMap::from_iter(objects);
        let mut store = Overlay::new(&file, 9);
        let mut built = note("/Helv 12 Tf 0 g");
        let mut written = HashMap::new();
        register(
            &mut store,
            id(1),
            &mut built,
            &mut written,
            &mut Budget::default(),
        )
        .unwrap();
        let font = id(10);
        assert_eq!(
            written.values().copied().collect::<Vec<_>>(),
            [font],
            "{label}"
        );
        let mut puts: Vec<u32> = store.puts().keys().map(|id| id.number).collect();
        puts.retain(|&n| n != 10);
        assert_eq!(puts, changed, "{label}");
        let da = format!("/{name} 12 Tf 0 g");
        assert_eq!(
            built.dict.get(b"DA").and_then(Object::as_bytes),
            Some(da.as_bytes()),
            "{label}"
        );
        assert_eq!(built.da_font, None);

        // The font, read back through the catalog.
        let catalog = dict_at(&store, 1);
        let follow = |value: Option<&Object>| -> Dict {
            let mut value = value.unwrap().clone();
            while let Some(at) = value.as_reference() {
                value = store.lookup(at).unwrap().unwrap().clone();
            }
            value.as_dict().unwrap().clone()
        };
        let form = follow(catalog.get(b"AcroForm"));
        let resources = follow(form.get(b"DR"));
        let fonts = follow(resources.get(b"Font"));
        assert_eq!(
            fonts.get(name.as_bytes()),
            Some(&Object::from(font)),
            "{label}"
        );
        // The other font kept where it was; with no form, the font is Helv.
        let helv = if label == "none" { font } else { id(7) };
        assert_eq!(fonts.get(b"Helv"), Some(&Object::from(helv)), "{label}");
        if label == "none" {
            assert_eq!(
                form.get(b"Fields"),
                Some(&Object::from(Vec::<Object>::new()))
            );
        }

        // Again, with the font there under its name: nothing more.
        let mut again = note(&format!("/{name} 12 Tf 0 g"));
        let before = store.puts().clone();
        register(
            &mut store,
            id(1),
            &mut again,
            &mut written,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(store.puts(), &before, "{label}");
        assert_eq!(
            again.dict.get(b"DA").and_then(Object::as_bytes),
            Some(da.as_bytes())
        );
    }
}

/// With no font kept, or a `/DA` that names none, nothing is written; a
/// `/DA` that names a font is renamed in place, every other byte as written.
/// One that doesn't read, as content doesn't lex or within a budget that
/// runs out, registers nothing and leaves the font kept, to say so.
#[test]
fn a_font_is_registered_only_under_a_name_da_gives() {
    let file = BTreeMap::from([(id(1), Object::from(dict! {}))]);
    let mut store = Overlay::new(&file, 9);
    let mut written = HashMap::new();

    let mut bare = note("/Helv 12 Tf 0 g");
    bare.da_font = None;
    register(
        &mut store,
        id(1),
        &mut bare,
        &mut written,
        &mut Budget::default(),
    )
    .unwrap();
    let mut unnamed = note("0 g");
    register(
        &mut store,
        id(1),
        &mut unnamed,
        &mut written,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(unnamed.da_font, None);
    assert!(store.puts().is_empty() && written.is_empty());
    assert_eq!(
        unnamed.dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"0 g"[..])
    );
    // An image whose data is compressed, decoded to find where it ends: work
    // the budget may not have.
    let imaged =
        &b"/Helv 12 Tf BI /W 1 /H 1 /BPC 8 /CS /G /F /Fl ID x\x9cc\x00\x00\x00\x01\x00\x01 EI 0 g"
            [..];
    let with_da = |da: &[u8]| {
        let mut built = note("");
        built.dict.set("DA", Object::bytes(da.to_vec()));
        built
    };
    let no_work = || Bounds::DEFAULT.with_work(0).budget();
    for (da, mut budget) in [
        (&b"/Helv 12 Tf (open"[..], Budget::default()),
        (imaged, no_work()),
    ] {
        let mut unread = with_da(da);
        let given = unread.clone();
        register(&mut store, id(1), &mut unread, &mut written, &mut budget).unwrap();
        assert!(unread == given, "{da:?}");
        assert!(store.puts().is_empty() && written.is_empty(), "{da:?}");
    }
    // The same string within a budget that has the work registers the font.
    let mut read = with_da(imaged);
    let budget = &mut Budget::default();
    register(&mut store, id(1), &mut read, &mut HashMap::new(), budget).unwrap();
    assert_eq!(read.da_font, None);

    // `Helv` taken: the name given is `Helv1`, and the string is renamed in
    // place, its numbers as written.
    let file = BTreeMap::from([(
        id(1),
        Object::from(
            dict! { "AcroForm" => dict! { "DR" => dict! { "Font" => dict! { "Helv" => r(7) } } } },
        ),
    )]);
    let mut store = Overlay::new(&file, 9);
    let mut built = note("/Helv 12.0 Tf 0.50 g");
    register(
        &mut store,
        id(1),
        &mut built,
        &mut written,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(
        built.dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"/Helv1 12.0 Tf 0.50 g"[..])
    );
}

/// The catalog and what's read under it follow the read triage: a catalog
/// that's none, another kind of object, a reference to the catalog, or one
/// the file damaged is no catalog; one that doesn't read for the caller's
/// reason fails, as does a form, resources or fonts that don't. One the file
/// damaged under it is a new one. Where it fails nothing is put and the
/// annotation is as it was.
#[test]
fn a_locked_form_fails_the_register_and_changes_nothing() {
    let file = BTreeMap::from([
        (
            id(1),
            Object::from(dict! { "Type" => Object::name("Catalog") }),
        ),
        (id(2), r(1)),
        (id(3), Object::from(4)),
        (id(4), Object::from(dict! { "AcroForm" => r(5) })),
        (id(5), Object::from(dict! { "DR" => r(6) })),
        (id(6), Object::from(dict! { "Font" => r(7) })),
        (id(7), Object::from(dict! { "Helv" => r(9) })),
    ]);
    let no_catalog = [(2, None), (3, None), (8, None), (1, Some(Why::Damaged))];
    for (catalog, damaged) in no_catalog {
        let unreads = Unreads {
            objects: &file,
            unread: damaged.map(|why| (id(catalog), why)).into_iter().collect(),
        };
        let mut store = Overlay::new(&unreads, 9);
        let mut built = note("/Helv 12 Tf 0 g");
        let err = register(
            &mut store,
            id(catalog),
            &mut built,
            &mut HashMap::new(),
            &mut Budget::default(),
        );
        assert_eq!(err, Err(Error::NoCatalog(id(catalog))));
        assert!(store.puts().is_empty() && built.da_font.is_some());
    }
    for (unread, why) in [
        (4, Why::Locked),
        (5, Why::Locked),
        (6, Why::Source),
        (7, Why::Bounds),
    ] {
        let unreads = Unreads {
            objects: &file,
            unread: BTreeMap::from([(id(unread), why)]),
        };
        let mut store = Overlay::new(&unreads, 9);
        let mut built = note("/Helv 12 Tf 0 g");
        let mut written = HashMap::new();
        let err = register(
            &mut store,
            id(4),
            &mut built,
            &mut written,
            &mut Budget::default(),
        );
        let Err(Error::Unreadable(unreadable)) = err else {
            panic!("{err:?}");
        };
        assert_eq!((unreadable.id, unreadable.why), (id(unread), why));
        assert!(store.puts().is_empty() && written.is_empty());
        assert!(built.da_font.is_some());
        assert_eq!(
            built.dict.get(b"DA").and_then(Object::as_bytes),
            Some(&b"/Helv 12 Tf 0 g"[..])
        );
    }

    // Damaged resources are new ones, in the form's object.
    let unreads = Unreads {
        objects: &file,
        unread: BTreeMap::from([(id(6), Why::Damaged)]),
    };
    let mut store = Overlay::new(&unreads, 9);
    let mut built = note("/Helv 12 Tf 0 g");
    register(
        &mut store,
        id(4),
        &mut built,
        &mut HashMap::new(),
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(
        store.puts().keys().copied().collect::<Vec<_>>(),
        [id(5), id(10)]
    );
    assert_eq!(
        dict_at(&store, 5).get(b"DR"),
        Some(&Object::from(dict! { "Font" => dict! { "Helv" => r(10) } }))
    );
}

/// A form given by a loop of references is the file's damage, read as none: a
/// new form in the catalog, with no fields. One given by a chain of more
/// references than [`HOPS`](pdf_objects::limits::HOPS), which ISO 32000-2
/// allows and the cap doesn't read, fails the register (`Why::Capped`), and
/// nothing is put.
#[test]
fn a_loop_is_no_form_and_a_chain_past_hops_fails_the_register() {
    let hops = u32::try_from(pdf_objects::limits::HOPS).unwrap();
    let mut file = BTreeMap::from([(id(2), r(3)), (id(3), r(2))]);
    for n in 100..101 + hops {
        file.insert(id(n), r(n + 1));
    }
    file.insert(
        id(101 + hops),
        Object::from(dict! { "Fields" => vec![] as Vec<Object> }),
    );
    let catalog = |form: Object| (id(1), Object::from(dict! { "AcroForm" => form }));
    let registered = |form: Object| {
        let mut file = file.clone();
        file.extend([catalog(form)]);
        let mut store = Overlay::new(&file, 500);
        let mut built = note("/Helv 12 Tf 0 g");
        let done = register(
            &mut store,
            id(1),
            &mut built,
            &mut HashMap::new(),
            &mut Budget::default(),
        );
        let catalog = (store.puts().get(&id(1)).cloned()).and_then(|o| o.as_dict().cloned());
        (done, catalog, store.puts().len())
    };
    let (done, catalog, _) = registered(r(2));
    assert_eq!(done, Ok(()));
    let form = catalog.unwrap();
    let form = form.get(b"AcroForm").and_then(Object::as_dict).unwrap();
    assert_eq!(
        form.get(b"Fields"),
        Some(&Object::from(Vec::<Object>::new()))
    );
    // From 102, a chain of `HOPS` references to the form; from 101, one more.
    let (done, _, puts) = registered(r(101));
    let Err(Error::Unreadable(unreadable)) = done else {
        panic!("{done:?}");
    };
    assert_eq!(unreadable.why, Why::Capped);
    assert_eq!(puts, 0);
    let (done, _, _) = registered(r(102));
    assert_eq!(done, Ok(()));
}
