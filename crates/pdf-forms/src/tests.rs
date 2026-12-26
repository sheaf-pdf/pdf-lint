//! Unit, invariant, resource-cap, and hygiene tests for `pdf-forms`.

use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted, HOPS};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Str, Stream, Value, Why, dict};

use crate::limits::Caps;
use crate::{
    Cap, Error, FIELD_DEPTH, Fault, Field, FieldFlags, FieldKind, FieldType, FieldValue, Form,
    Quadding, Widget, fuzz,
};

#[derive(Default)]
struct Store {
    objects: BTreeMap<ObjectId, Object>,
    next: u32,
}

impl Store {
    fn put(&mut self, obj: impl Into<Object>) -> ObjectId {
        let id = self.reserve();
        self.objects.insert(id, obj.into());
        id
    }

    fn reserve(&mut self) -> ObjectId {
        self.next += 1;
        ObjectId::new(self.next, 0)
    }

    fn set(&mut self, id: ObjectId, obj: impl Into<Object>) {
        self.objects.insert(id, obj.into());
    }
}

fn refs(ids: &[ObjectId]) -> Vec<Object> {
    ids.iter().map(|&id| Object::from(id)).collect()
}

fn rect() -> Vec<Object> {
    [10, 20, 110, 40].into_iter().map(Object::from).collect()
}

fn catalog_of(fields: Vec<Object>) -> Dict {
    dict! { "AcroForm" => dict! { "Fields" => fields } }
}

fn read<'o>(store: &'o Store, catalog: &'o Dict) -> Form<'o> {
    Form::read(
        &store.objects,
        catalog,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap()
    .unwrap()
}

fn read_by<'o>(store: &'o Store, catalog: &'o Dict, rules: Rules) -> (Form<'o>, Vec<Fault>) {
    let mut sink: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut Budget::default();
    let form = Form::read_with(&store.objects, catalog, rules, budget, &mut sink);
    let faults = sink.into_iter().map(|(_, fault)| fault).collect();
    (form.unwrap().unwrap(), faults)
}

fn read_told<'o>(store: &'o Store, catalog: &'o Dict, bounds: &Bounds) -> (Form<'o>, Vec<Fault>) {
    let mut sink: Vec<(Place, Fault)> = Vec::new();
    let form = Form::read_with(
        &store.objects,
        catalog,
        Rules::Pdfium,
        &mut bounds.budget(),
        &mut sink,
    )
    .unwrap()
    .unwrap();
    (form, sink.into_iter().map(|(_, fault)| fault).collect())
}

#[test]
fn public_types_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Cap>();
    check::<Error>();
    check::<Fault>();
    check::<FieldType>();
    check::<FieldKind>();
    check::<FieldFlags>();
    check::<FieldValue<'static>>();
    check::<Field<'static>>();
    check::<Widget<'static>>();
    check::<Form<'static>>();
    check::<crate::FormKind>();
    #[cfg(feature = "xfa")]
    {
        check::<crate::xfa::Xfa<'static>>();
        check::<crate::xfa::DataNode<'static>>();
        check::<crate::xfa::XfaField>();
        check::<crate::xfa::Part>();
        check::<crate::xfa::XfaValue<'static>>();
        check::<crate::xfa::Agreement>();
    }
}

#[test]
fn a_catalog_without_a_form_reads_as_none() {
    let store = Store::default();
    let none = dict! { "Type" => Object::name("Catalog") };
    assert!(
        Form::read(&store.objects, &none, Rules::Iso, &mut Budget::default())
            .unwrap()
            .is_none()
    );
    // A form that isn't a dictionary is none too, with a fault.
    let wrong = dict! { "AcroForm" => 7 };
    let mut sink: Vec<(Place, Fault)> = Vec::new();
    let form = Form::read_with(
        &store.objects,
        &wrong,
        Rules::Iso,
        &mut Budget::default(),
        &mut sink,
    );
    assert!(form.unwrap().is_none());
    assert_eq!(sink[0].1, Fault::WrongType { key: "AcroForm" });
}

#[test]
fn a_field_inherits_what_it_doesnt_hold() {
    let mut store = Store::default();
    let (top, mid, leaf, own) = (
        store.reserve(),
        store.reserve(),
        store.reserve(),
        store.reserve(),
    );
    store.set(
        top,
        dict! {
            "T" => Object::text("top"),
            "FT" => Object::name("Tx"),
            "Ff" => i64::from((FieldFlags::MULTILINE | FieldFlags::REQUIRED).bits()),
            "V" => Object::text("from top"),
            "DV" => Object::text("default"),
            "DA" => Object::text("/Helv 9 Tf"),
            "Q" => 1,
            "MaxLen" => 12,
            "Kids" => refs(&[mid]),
        },
    );
    store.set(
        mid,
        dict! { "T" => Object::text("mid"), "Parent" => top, "Kids" => refs(&[leaf, own]) },
    );
    store.set(
        leaf,
        dict! { "T" => Object::text("leaf"), "Parent" => mid, "Rect" => rect() },
    );
    store.set(
        own,
        dict! {
            "T" => Object::text("own"),
            "Parent" => mid,
            "FT" => Object::name("Ch"),
            "Ff" => i64::from(FieldFlags::COMBO.bits()),
            "V" => Object::text("mine"),
            "DA" => Object::text("/Cour 7 Tf"),
            "Q" => 2,
            "MaxLen" => 3,
            "Rect" => rect(),
        },
    );
    let catalog = catalog_of(refs(&[top]));
    let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
    assert_eq!(faults, []);
    assert_eq!(form.roots(), [0]);

    let leaf = &form.fields()[form.find("top.mid.leaf").unwrap()];
    assert_eq!(leaf.field_type(), Some(FieldType::Text));
    assert_eq!(leaf.kind(), Some(FieldKind::Text));
    assert!(leaf.flags().contains(FieldFlags::MULTILINE));
    assert_eq!(leaf.value(), Some(&FieldValue::Text("from top".into())));
    assert_eq!(
        leaf.default_value(),
        Some(&FieldValue::Text("default".into()))
    );
    assert_eq!(leaf.default_appearance(), Some(&b"/Helv 9 Tf"[..]));
    assert_eq!(leaf.quadding(), Quadding::Center);
    assert_eq!(leaf.max_len(), Some(12));
    assert_eq!(leaf.parent(), Some(1));
    assert!(leaf.is_terminal());

    let own = &form.fields()[form.find("top.mid.own").unwrap()];
    assert_eq!(own.kind(), Some(FieldKind::Combo));
    assert!(!own.flags().contains(FieldFlags::MULTILINE));
    assert_eq!(own.value(), Some(&FieldValue::Text("mine".into())));
    assert_eq!(own.default_appearance(), Some(&b"/Cour 7 Tf"[..]));
    assert_eq!(own.quadding(), Quadding::Right);
    assert_eq!(own.max_len(), Some(3));

    let mid = &form.fields()[1];
    assert!(!mid.is_terminal());
    assert_eq!(mid.kids(), [2, 3]);
    assert_eq!(form.terminals().map(|(i, _)| i).collect::<Vec<_>>(), [2, 3]);
}

/// A `/V` or `/DV` that reaches nothing (null, a reference to no object or
/// to null) is an absent one by ISO 32000-2's rules, and the parent's is
/// inherited, as every other inherited entry is read; by PDFium's only a
/// reference to no object is, and a `null` held is the field's own, as
/// `GetFieldAttr` holds it. A value of the wrong type is the field's own,
/// and no value.
#[test]
fn a_value_that_reaches_nothing_is_inherited() {
    let mut store = Store::default();
    let top = store.reserve();
    let null = store.put(Object::from(Value::Null));
    let dangling = ObjectId::new(9_999, 0);
    let mut kids = Vec::new();
    for (name, value) in [
        ("dangling", Object::from(dangling)),
        ("null", Object::from(Value::Null)),
        ("by-reference", Object::from(null)),
        ("wrong", Object::from(4)),
        ("own", Object::text("mine")),
    ] {
        kids.push(store.put(dict! {
            "T" => Object::text(name),
            "Parent" => top,
            "V" => value.clone(),
            "DV" => value,
            "Rect" => rect(),
        }));
    }
    store.set(
        top,
        dict! {
            "T" => Object::text("top"),
            "FT" => Object::name("Tx"),
            "V" => Object::text("from top"),
            "DV" => Object::text("default"),
            "Kids" => refs(&kids),
        },
    );
    let catalog = catalog_of(refs(&[top]));
    for rules in [Rules::Iso, Rules::Pdfium] {
        let form = Form::read(&store.objects, &catalog, rules, &mut Budget::default())
            .unwrap()
            .unwrap();
        let values = |name: &str| {
            let field = &form.fields()[form.find(name).unwrap()];
            (field.value().cloned(), field.default_value().cloned())
        };
        let text = |s: &str| Some(FieldValue::Text(s.into()));
        for (name, inherits) in [
            ("top.dangling", true),
            ("top.null", rules == Rules::Iso),
            ("top.by-reference", rules == Rules::Iso),
        ] {
            let expected = match inherits {
                true => (text("from top"), text("default")),
                false => (None, None),
            };
            assert_eq!(values(name), expected, "{name} {rules:?}");
        }
        assert_eq!(values("top.wrong"), (None, None));
        assert_eq!(values("top.own"), (text("mine"), text("mine")));
    }
}

/// `find` gives the first field whose full name is the one asked for,
/// through names that hold periods, are empty, or are missing.
#[test]
fn find_is_the_first_field_of_that_full_name() {
    let mut store = Store::default();
    let top = store.reserve();
    let mid = store.reserve();
    let nameless = store.reserve();
    let leaf = |store: &mut Store, name: &str, parent| {
        store.put(dict! { "T" => Object::text(name), "Parent" => parent, "FT" => Object::name("Tx"), "Rect" => rect() })
    };
    let a = leaf(&mut store, "b.c", top);
    let b = leaf(&mut store, "c", mid);
    let c = leaf(&mut store, "", top);
    let d = leaf(&mut store, "x", nameless);
    let e = leaf(&mut store, "b", top);
    store.set(
        top,
        dict! { "T" => Object::text("a"), "Kids" => refs(&[a, mid, c, nameless, e]) },
    );
    store.set(
        mid,
        dict! { "T" => Object::text("b"), "Parent" => top, "Kids" => refs(&[b]) },
    );
    store.set(nameless, dict! { "Parent" => top, "Kids" => refs(&[d]) });
    let lone = store
        .put(dict! { "T" => Object::text("a.b"), "FT" => Object::name("Tx"), "Rect" => rect() });
    let catalog = catalog_of(refs(&[top, lone]));
    let form = read(&store, &catalog);

    let names: Vec<String> = (0..form.fields().len())
        .map(|i| form.full_name(i).unwrap())
        .collect();
    assert!(names.len() >= 9, "{names:?}");
    let asked = [
        "", "a", "a.", "a.b", "a.b.c", "a.x", "a..x", ".a", "b", "b.c", "c", "x", "a.b.c.d", "aa",
        "a.bb", "a.b.", ".",
    ];
    for name in names.iter().map(String::as_str).chain(asked) {
        let by_scan = names.iter().position(|full| full == name);
        assert_eq!(form.find(name), by_scan, "{name:?} among {names:?}");
    }
    // Two fields share `a.b.c` and two `a.b`; the first of each is found.
    assert_eq!(names.iter().filter(|n| *n == "a.b.c").count(), 2);
    assert_eq!(names.iter().filter(|n| *n == "a.b").count(), 3);
    assert_eq!(form.find("nowhere"), None);
}

#[test]
fn the_forms_da_and_q_stand_behind_a_fields() {
    let mut store = Store::default();
    let plain = store.put(dict! { "T" => Object::text("plain"), "FT" => Object::name("Tx") });
    let catalog = dict! {
        "AcroForm" => dict! {
            "Fields" => refs(&[plain]),
            "DA" => Object::text("/Helv 0 Tf 0 g"),
            "Q" => 2,
            "NeedAppearances" => true,
            "SigFlags" => 3,
            "XFA" => Vec::<Object>::new(),
        },
    };
    let form = read(&store, &catalog);
    assert_eq!(form.default_appearance(), Some(&b"/Helv 0 Tf 0 g"[..]));
    assert_eq!(form.quadding(), Quadding::Right);
    assert!(form.need_appearances());
    assert_eq!(form.sig_flags(), 3);
    assert!(form.has_xfa());
    assert_eq!(form.id(), None);
    let plain = &form.fields()[0];
    assert_eq!(plain.default_appearance(), Some(&b"/Helv 0 Tf 0 g"[..]));
    assert_eq!(plain.quadding(), Quadding::Right);
    // No widget: the field has no /Rect and no /Subtype.
    assert_eq!(plain.widgets().len(), 0);
}

#[test]
fn kids_without_names_are_widgets_and_a_field_can_be_its_own() {
    let mut store = Store::default();
    let (group, a, b, merged) = (
        store.reserve(),
        store.reserve(),
        store.reserve(),
        store.reserve(),
    );
    store.set(
        group,
        dict! {
            "T" => Object::text("group"),
            "FT" => Object::name("Btn"),
            "Ff" => i64::from(FieldFlags::RADIO.bits()),
            "V" => Object::name("b"),
            "Kids" => refs(&[a, b]),
        },
    );
    for (id, state) in [(a, "a"), (b, "b")] {
        store.set(
            id,
            dict! {
                "Parent" => group,
                "Subtype" => Object::name("Widget"),
                "Rect" => rect(),
                "AS" => Object::name(state),
            },
        );
    }
    store.set(
        merged,
        dict! {
            "T" => Object::text("merged"),
            "FT" => Object::name("Btn"),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect(),
        },
    );
    let catalog = catalog_of(refs(&[group, merged]));
    let form = read(&store, &catalog);
    assert_eq!(form.fields().len(), 2);

    let group_field = &form.fields()[0];
    assert_eq!(group_field.kind(), Some(FieldKind::Radio));
    assert!(group_field.is_terminal());
    assert_eq!(group_field.value(), Some(&FieldValue::State(b"b")));
    let widgets = group_field.widgets();
    assert_eq!(widgets.len(), 2);
    assert_eq!(widgets[1].id(), Some(b));
    assert!(!widgets[0].is_merged());
    let annot = widgets[1]
        .annot(&store.objects, Rules::Pdfium, &mut Budget::default())
        .unwrap();
    assert_eq!(annot.rect().x1, 110.0);
    assert_eq!(
        annot.dict().get("AS").and_then(Object::as_name),
        Some(&b"b"[..])
    );

    let merged_field = &form.fields()[1];
    assert_eq!(merged_field.kind(), Some(FieldKind::CheckBox));
    assert_eq!(merged_field.widgets().len(), 1);
    assert!(merged_field.widgets()[0].is_merged());
    assert_eq!(merged_field.widgets()[0].id(), Some(merged));
    assert!(std::ptr::eq(
        merged_field.widgets()[0].dict(),
        merged_field.dict()
    ));
}

#[test]
fn kinds_follow_the_type_and_flags() {
    let mut store = Store::default();
    let mut ids = Vec::new();
    let cases = [
        ("Btn", FieldFlags::default(), FieldKind::CheckBox),
        ("Btn", FieldFlags::RADIO, FieldKind::Radio),
        ("Btn", FieldFlags::PUSHBUTTON, FieldKind::PushButton),
        ("Tx", FieldFlags::COMB, FieldKind::Text),
        ("Ch", FieldFlags::default(), FieldKind::List),
        ("Ch", FieldFlags::COMBO | FieldFlags::EDIT, FieldKind::Combo),
        ("Sig", FieldFlags::default(), FieldKind::Signature),
    ];
    for (ft, flags, _) in cases {
        ids.push(store.put(dict! {
            "T" => Object::text("f"),
            "FT" => Object::name(ft),
            "Ff" => i64::from(flags.bits()),
        }));
    }
    let catalog = catalog_of(refs(&ids));
    let form = read(&store, &catalog);
    for (field, (ft, flags, kind)) in form.fields().iter().zip(cases) {
        assert_eq!(field.kind(), Some(kind));
        assert_eq!(field.flags(), flags);
        assert_eq!(field.field_type().unwrap().name(), ft);
    }
    assert_eq!(FieldType::from_name(b"Other"), None);

    // Both button flags: ISO 32000-2 reads a push button, PDFium a radio.
    let both = store.put(dict! {
        "T" => Object::text("both"),
        "FT" => Object::name("Btn"),
        "Ff" => i64::from((FieldFlags::PUSHBUTTON | FieldFlags::RADIO).bits()),
    });
    let catalog = catalog_of(refs(&[both]));
    assert_eq!(
        read(&store, &catalog).fields()[0].kind(),
        Some(FieldKind::Radio)
    );
    let iso = Form::read(&store.objects, &catalog, Rules::Iso, &mut Budget::default())
        .unwrap()
        .unwrap();
    assert_eq!(iso.fields()[0].kind(), Some(FieldKind::PushButton));
}

#[test]
fn values_are_typed_as_written() {
    let mut store = Store::default();
    let text_stream = store.put(Object::from(Stream::new(Dict::new(), b"long".to_vec())));
    let item = store.put(Object::text("two"));
    let list = store.put(dict! {
        "T" => Object::text("list"),
        "FT" => Object::name("Ch"),
        "V" => vec![Object::text("one"), Object::from(item), Object::from(7)],
    });
    let sig = store.put(dict! {
        "T" => Object::text("sig"),
        "FT" => Object::name("Sig"),
        "V" => dict! { "Type" => Object::name("Sig") },
    });
    let long = store.put(dict! {
        "T" => Object::text("long"),
        "FT" => Object::name("Tx"),
        "V" => text_stream,
    });
    let odd = store.put(dict! {
        "T" => Object::text("odd"),
        "FT" => Object::name("Tx"),
        "V" => 4,
        "DV" => Object::from(Value::Null),
    });
    let utf16 = store.put(dict! {
        "T" => Object::text("Łukasz"),
        "FT" => Object::name("Tx"),
        "V" => Object::text("Ölçer"),
    });
    let catalog = catalog_of(refs(&[list, sig, long, odd, utf16]));
    let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
    let value = |name: &str| form.fields()[form.find(name).unwrap()].value().cloned();
    assert_eq!(
        value("list"),
        Some(FieldValue::Items(vec!["one".into(), "two".into()]))
    );
    assert!(matches!(value("sig"), Some(FieldValue::Dict(d, None)) if d.has_type("Sig")));
    assert_eq!(value("long"), Some(FieldValue::Stream(Some(text_stream))));
    assert_eq!(value("odd"), None);
    assert_eq!(value("Łukasz"), Some(FieldValue::Text("Ölçer".into())));
    assert_eq!(
        faults,
        [Fault::WrongType { key: "V" }, Fault::WrongType { key: "V" }]
    );
}

/// A dictionary's number is its own object's, whether the field's `/V` names
/// it, through one reference or two, a parent's does, or two fields' do; and
/// none for one written in the field, though the field is an object.
#[test]
fn a_dictionary_value_has_its_objects_number() {
    let mut store = Store::default();
    let signed = store.put(dict! { "Type" => Object::name("Sig") });
    let through = store.put(Object::from(signed));
    let field = |name: &str, value: Object| dict! { "T" => Object::text(name), "V" => value };
    let own = store.put(field("own", signed.into()));
    let shares = store.put(field("shares", signed.into()));
    let chained = store.put(field("chained", through.into()));
    let direct = store.put(field(
        "direct",
        dict! { "Type" => Object::name("Sig") }.into(),
    ));
    let (parent, kid) = (store.reserve(), store.reserve());
    store.set(
        parent,
        dict! { "T" => Object::text("over"), "V" => signed, "Kids" => refs(&[kid]) },
    );
    store.set(
        kid,
        dict! { "T" => Object::text("under"), "Parent" => parent },
    );
    let catalog = catalog_of(refs(&[own, shares, chained, direct, parent]));
    for rules in [Rules::Iso, Rules::Pdfium] {
        let form = Form::read(&store.objects, &catalog, rules, &mut Budget::default());
        let form = form.unwrap().unwrap();
        let number = |name: &str| match form.fields()[form.find(name).unwrap()].value() {
            Some(FieldValue::Dict(dict, id)) => {
                assert!(dict.has_type("Sig"));
                Some(*id)
            }
            other => {
                assert_eq!(other, None, "{name}");
                None
            }
        };
        for name in ["own", "shares", "over", "over.under"] {
            assert_eq!(number(name), Some(Some(signed)), "{name}, {rules:?}");
        }
        assert_eq!(number("direct"), Some(None), "{rules:?}");
        // PDFium's getter follows one reference.
        let chained = (rules == Rules::Iso).then_some(Some(signed));
        assert_eq!(number("chained"), chained, "{rules:?}");
    }
}

#[test]
fn a_cycle_and_a_field_listed_twice_are_each_read_once() {
    let mut store = Store::default();
    let (a, b) = (store.reserve(), store.reserve());
    store.set(
        a,
        dict! { "T" => Object::text("a"), "FT" => Object::name("Tx"), "Kids" => refs(&[b]) },
    );
    store.set(
        b,
        dict! { "T" => Object::text("b"), "Parent" => a, "Kids" => refs(&[a, b]) },
    );
    let catalog = catalog_of(refs(&[a, a]));
    let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
    assert_eq!(form.fields().len(), 2);
    assert_eq!(form.roots(), [0]);
    assert_eq!(form.full_name(1).as_deref(), Some("a.b"));
    assert_eq!(
        faults,
        [
            Fault::FieldLoop(a),
            Fault::FieldLoop(b),
            Fault::FieldLoop(a)
        ]
    );
}

#[test]
fn departures_are_faults_and_the_form_still_reads() {
    let mut store = Store::default();
    let parent = store.reserve();
    let stray = store.put(dict! { "T" => Object::text("stray"), "FT" => Object::name("Tx") });
    let untyped = store.put(dict! { "T" => Object::text("untyped"), "Parent" => parent });
    store.set(
        parent,
        dict! { "T" => Object::text("parent"), "Kids" => refs(&[stray, untyped]) },
    );
    let nameless = store.put(dict! { "FT" => Object::name("Tx"), "Rect" => rect() });
    let number = store.put(7);
    let dangling = ObjectId::new(99, 0);
    let fields = vec![
        Object::from(parent),
        Object::from(nameless),
        Object::from(number),
        Object::from(dangling),
        Object::from(dict! { "T" => Object::text("direct"), "FT" => Object::name("Zz") }),
    ];
    let catalog = catalog_of(fields);
    let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
    assert_eq!(
        faults,
        [
            Fault::ParentMismatch,
            Fault::MissingFieldType,
            Fault::MissingName,
            Fault::FieldNotDict,
            Fault::DirectField,
            Fault::WrongType { key: "FT" },
            Fault::MissingFieldType,
        ]
    );
    let names: Vec<_> = (0..form.fields().len())
        .map(|i| form.full_name(i).unwrap())
        .collect();
    assert_eq!(
        names,
        ["parent", "parent.stray", "parent.untyped", "", "direct"]
    );
    assert_eq!(form.fields()[4].id(), None);
    assert_eq!(form.fields()[4].field_type(), None);
    // The same form without a sink.
    assert_eq!(read(&store, &catalog).fields().len(), 5);
}

#[test]
fn a_real_for_an_integer_is_taken_only_under_pdfiums_rules() {
    let mut store = Store::default();
    let field = store.put(dict! {
        "T" => Object::text("f"),
        "FT" => Object::name("Tx"),
        "Ff" => Object::from(4096.0),
        "MaxLen" => -3,
    });
    let catalog = catalog_of(refs(&[field]));
    let pdfium = read(&store, &catalog);
    assert!(pdfium.fields()[0].flags().contains(FieldFlags::MULTILINE));
    assert_eq!(pdfium.fields()[0].max_len(), None);
    let iso = Form::read(&store.objects, &catalog, Rules::Iso, &mut Budget::default())
        .unwrap()
        .unwrap();
    assert_eq!(iso.fields()[0].flags(), FieldFlags::default());
}

/// Under PDFium's rules a field with no `/MaxLen` of its own or an
/// ancestor's takes the first of its widgets' own: the first widget whose
/// dictionary has the entry, whatever it holds. An entry the field or an
/// ancestor holds keeps the widgets unread, `null` included, as PDFium finds
/// it; a reference to no object is none. What's held is read as
/// `GetInteger` reads it, 0 for what holds no integer, as PDFium's
/// `GetMaxLen` gives it. Under ISO 32000-2's rules the entry is a field's
/// alone, and a widget's is never read.
#[test]
fn a_widgets_own_max_len_is_read_under_pdfiums_rules_alone() {
    let mut store = Store::default();
    let missing = store.reserve();
    let null = store.put(Object::from(Value::Null));
    // A field of widget kids, each with the `/MaxLen` given or none, under
    // `parent`, holding `own` itself.
    let field = |store: &mut Store,
                 name: &str,
                 own: Option<Object>,
                 parent: Option<ObjectId>,
                 widgets: Vec<Option<Object>>| {
        let id = store.reserve();
        let kids: Vec<_> = (widgets.into_iter())
            .map(|max_len| {
                let mut kid = dict! {
                    "Parent" => id,
                    "Subtype" => Object::name("Widget"),
                    "Rect" => rect(),
                };
                if let Some(max_len) = max_len {
                    kid.push("MaxLen", max_len);
                }
                store.put(kid)
            })
            .collect();
        let mut dict = dict! { "T" => Object::text(name), "FT" => Object::name("Tx") };
        if let Some(own) = own {
            dict.push("MaxLen", own);
        }
        if let Some(parent) = parent {
            dict.push("Parent", parent);
        }
        (id, dict, kids)
    };
    let n = |n: i64| Some(Object::from(n));
    let mut roots = Vec::new();
    let mut fields = Vec::new();
    for (name, own, widgets) in [
        ("second", None, vec![None, n(4)]),
        ("first", None, vec![n(7), n(4)]),
        ("own", n(6), vec![None, n(4)]),
        ("zero", None, vec![n(0), n(4)]),
        ("real", None, vec![Some(Object::from(3.7)), None]),
        ("text", None, vec![Some(Object::text("4")), n(4)]),
        ("negative", None, vec![n(-2), n(4)]),
        ("dangling", None, vec![Some(Object::from(missing)), n(4)]),
        ("own-text", Some(Object::text("x")), vec![n(4)]),
        ("none", None, vec![None, None]),
        ("own-null", Some(Object::from(Value::Null)), vec![n(4)]),
        ("own-to-null", Some(Object::from(null)), vec![n(4)]),
        ("own-dangling", Some(Object::from(missing)), vec![n(4)]),
        (
            "first-null",
            None,
            vec![Some(Object::from(Value::Null)), n(4)],
        ),
    ] {
        let (id, mut dict, kids) = field(&mut store, name, own, None, widgets);
        dict.push("Kids", refs(&kids));
        store.set(id, dict);
        roots.push(id);
        fields.push(name);
    }
    // A field's own merged widget, and fields under a parent that has a
    // `/MaxLen`, under one that has none, and under one whose is `null`.
    roots.push(store.put(dict! {
        "T" => Object::text("merged"),
        "FT" => Object::name("Tx"),
        "Subtype" => Object::name("Widget"),
        "Rect" => rect(),
    }));
    for (name, own) in [
        ("held", n(5)),
        ("bare", None),
        ("held-null", Some(Object::from(Value::Null))),
    ] {
        let (parent, mut dict, _) = field(&mut store, name, own, None, Vec::new());
        let (kid, mut kid_dict, kids) = field(&mut store, "kid", None, Some(parent), vec![n(4)]);
        kid_dict.push("Kids", refs(&kids));
        store.set(kid, kid_dict);
        dict.push("Kids", refs(&[kid]));
        store.set(parent, dict);
        roots.push(parent);
    }
    let catalog = catalog_of(refs(&roots));

    let read = |rules| {
        let mut sink: Vec<(Place, Fault)> = Vec::new();
        let form = Form::read_with(
            &store.objects,
            &catalog,
            rules,
            &mut Budget::default(),
            &mut sink,
        )
        .unwrap()
        .unwrap();
        let max_lens: Vec<_> = [
            "merged",
            "held",
            "held.kid",
            "bare",
            "bare.kid",
            "held-null",
            "held-null.kid",
        ]
        .iter()
        .chain(&fields)
        .map(|name| (*name, form.fields()[form.find(name).unwrap()].max_len()))
        .collect();
        let faults: Vec<_> = sink.into_iter().map(|(_, fault)| fault).collect();
        // The same form read without a sink.
        let quiet = Form::read(&store.objects, &catalog, rules, &mut Budget::default())
            .unwrap()
            .unwrap();
        let quiet: Vec<_> = quiet.fields().iter().map(Field::max_len).collect();
        assert_eq!(
            quiet,
            form.fields().iter().map(Field::max_len).collect::<Vec<_>>()
        );
        (max_lens, faults)
    };

    let (pdfium, faults) = read(Rules::Pdfium);
    assert_eq!(
        pdfium,
        [
            ("merged", None),
            ("held", Some(5)),
            ("held.kid", Some(5)),
            ("bare", None),
            ("bare.kid", Some(4)),
            ("held-null", Some(0)),
            ("held-null.kid", Some(0)),
            ("second", Some(4)),
            ("first", Some(7)),
            ("own", Some(6)),
            ("zero", Some(0)),
            ("real", Some(3)),
            ("text", Some(0)),
            ("negative", None),
            ("dangling", Some(0)),
            ("own-text", Some(0)),
            ("none", None),
            ("own-null", Some(0)),
            ("own-to-null", Some(0)),
            ("own-dangling", Some(4)),
            ("first-null", Some(0)),
        ]
    );
    // The widgets' entries read are told as any field's are: the real, the
    // text and the field's own text. A `null` read as 0 (a field's own, a
    // parent's, one by reference, and the first widget's) is no value, as a
    // reference to nothing is, and is told nowhere.
    assert_eq!(faults, vec![Fault::WrongType { key: "MaxLen" }; 3]);

    // Under ISO 32000-2's rules, the field's own or an ancestor's alone.
    let (iso, faults) = read(Rules::Iso);
    let own = |name: &str| match name {
        "own" => Some(6),
        "held" | "held.kid" => Some(5),
        _ => None,
    };
    assert_eq!(
        iso,
        iso.iter()
            .map(|&(name, _)| (name, own(name)))
            .collect::<Vec<_>>()
    );
    assert_eq!(faults, [Fault::WrongType { key: "MaxLen" }]);
}

/// A field that is its own widget has one dictionary and one `/MaxLen`: an
/// entry that reaches no object is told once under either rules, not again
/// as the widget's. By PDFium's rules a loop is a reference to a reference,
/// which `GetInteger` reads as 0, told as no integer.
#[test]
fn a_merged_widgets_max_len_is_read_once() {
    /// A store one of whose objects is damaged.
    struct Damaged<'o>(&'o BTreeMap<ObjectId, Object>, ObjectId);
    impl<'o> pdf_objects::Resolve<'o> for Damaged<'o> {
        fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, pdf_objects::Unreadable> {
            if id == self.1 {
                return Err(pdf_objects::Unreadable::new(id, Why::Damaged, "damaged"));
            }
            Ok(self.0.get(&id))
        }
    }

    let mut store = Store::default();
    let looping = store.reserve();
    store.set(looping, Object::from(looping));
    let damaged = store.reserve();
    let missing = store.reserve();
    let merged = |store: &mut Store, name: &str, max_len: ObjectId| {
        store.put(dict! {
            "T" => Object::text(name),
            "FT" => Object::name("Tx"),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect(),
            "MaxLen" => max_len,
        })
    };
    let roots = [
        merged(&mut store, "looping", looping),
        merged(&mut store, "damaged", damaged),
        merged(&mut store, "missing", missing),
    ];
    let catalog = catalog_of(refs(&roots));
    for rules in [Rules::Iso, Rules::Pdfium] {
        let mut sink: Vec<(Place, Fault)> = Vec::new();
        let form = Form::read_with(
            Damaged(&store.objects, damaged),
            &catalog,
            rules,
            &mut Budget::default(),
            &mut sink,
        )
        .unwrap()
        .unwrap();
        let pdfium = rules == Rules::Pdfium;
        for field in form.fields() {
            let looping = field.partial_name() == Some("looping");
            let max_len = (pdfium && looping).then_some(0);
            assert_eq!(field.max_len(), max_len, "{rules:?}");
            assert_eq!(field.widgets().len(), 1, "{rules:?}");
        }
        let faults: Vec<_> = sink.into_iter().map(|(_, fault)| fault).collect();
        let looped = match pdfium {
            true => Fault::WrongType { key: "MaxLen" },
            false => Fault::ReferenceLoop,
        };
        assert_eq!(faults, [looped, Fault::DamagedObject(damaged)], "{rules:?}");
    }
}

#[test]
fn the_caps_and_the_budget_hold() {
    let mut store = Store::default();
    // A chain six deep, each field with one widget kid beside its field kid,
    // which is the field's own widget by PDFium's rules.
    let ids: Vec<_> = (0..6).map(|_| store.reserve()).collect();
    for (i, &id) in ids.iter().enumerate() {
        let widget = store.put(dict! { "Parent" => id, "Rect" => rect() });
        let mut kids = vec![Object::from(widget)];
        if let Some(&next) = ids.get(i + 1) {
            kids.push(Object::from(next));
        }
        let mut field =
            dict! { "T" => Object::text("n"), "FT" => Object::name("Tx"), "Kids" => kids };
        if i > 0 {
            field.push("Parent", ids[i - 1]);
        }
        store.set(id, field);
    }
    let catalog = catalog_of(refs(&ids[..1]));

    // The depth, set small.
    let mut caps = Caps::DEFAULT;
    caps.depth = 3;
    let mut sink: Vec<(Place, Fault)> = Vec::new();
    let form = Form::read_under(
        &store.objects,
        &catalog,
        Rules::Pdfium,
        &caps,
        &mut Budget::default(),
        &mut sink,
    )
    .unwrap()
    .unwrap();
    assert_eq!(form.fields().len(), 3);
    let faults: Vec<_> = sink.into_iter().map(|(_, fault)| fault).collect();
    assert_eq!(faults, [Fault::TooDeep]);

    // Six fields and a widget each, a unit of work each and one more as an
    // element of a `/Kids`, but for the first, and a field's size of memory,
    // and the six that are named their name's byte: within that and no less.
    let nodes = 12 + 11;
    assert_eq!(read(&store, &catalog).fields().len(), 6);
    let within = |bounds: Bounds| {
        Form::read(
            &store.objects,
            &catalog,
            Rules::Pdfium,
            &mut bounds.budget(),
        )
        .map(|_| ())
    };
    assert_eq!(within(Bounds::DEFAULT.with_work(nodes)), Ok(()));
    assert_eq!(
        within(Bounds::DEFAULT.with_work(nodes - 1)),
        Err(Error::Budget(BudgetExhausted::Work {
            used: nodes - 1,
            requested: 1,
            limit: nodes - 1,
        }))
    );
    let kept = 12 * size_of::<crate::Field<'_>>() + 6;
    assert_eq!(within(Bounds::DEFAULT.with_memory(kept)), Ok(()));
    assert!(matches!(
        within(Bounds::DEFAULT.with_memory(kept - 1)),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));

    // A value's items, a unit of work each beside the field's own.
    let mut store = Store::default();
    let list = store.put(dict! {
        "T" => Object::text("list"),
        "FT" => Object::name("Ch"),
        "V" => vec![Object::text("a"), Object::text("b"), Object::text("c")],
    });
    let catalog = catalog_of(refs(&[list]));
    let within = |bounds: Bounds| {
        Form::read(
            &store.objects,
            &catalog,
            Rules::Pdfium,
            &mut bounds.budget(),
        )
        .map(|_| ())
    };
    assert_eq!(within(Bounds::DEFAULT.with_work(4)), Ok(()));
    assert_eq!(
        within(Bounds::DEFAULT.with_work(3)),
        Err(Error::Budget(BudgetExhausted::Work {
            used: 1,
            requested: 3,
            limit: 3,
        }))
    );
}

/// A string many fields or items reach by reference is decoded and kept
/// once for each, and charged to memory as each is: a few bytes of
/// references to one long string stop the read on memory, though they cost
/// a unit of work each.
#[test]
fn text_many_reach_by_reference_is_charged_once_for_each() {
    const LONG: usize = 1_024;
    let size = size_of::<crate::Field<'_>>();
    let fields = |store: &Store, catalog: &Dict, bounds: Bounds| {
        Form::read(&store.objects, catalog, Rules::Pdfium, &mut bounds.budget())
            .map(|form| form.map(|form| form.fields().len()))
    };
    let mut store = Store::default();
    let long = store.put(Object::bytes(vec![b'a'; LONG]));

    // Sixty-four fields, each named by it: a unit of work each.
    let named: Vec<_> = (0..64).map(|_| store.put(dict! { "T" => long })).collect();
    let catalog = catalog_of(refs(&named));
    let kept = 64 * (size + LONG);
    let bounds = Bounds::DEFAULT.with_work(64);
    assert_eq!(
        fields(&store, &catalog, bounds.with_memory(kept)),
        Ok(Some(64))
    );
    assert_eq!(
        fields(&store, &catalog, bounds.with_memory(kept - 1)),
        Err(Error::Budget(BudgetExhausted::Memory {
            used: kept - LONG,
            requested: LONG,
            limit: kept - 1,
        }))
    );

    // A field whose value is sixty-four references to it, and whose default
    // value is it: each item kept and charged, past what the items'
    // strings cost.
    let valued = store.put(dict! {
        "T" => Object::text("v"),
        "FT" => Object::name("Ch"),
        "V" => vec![Object::from(long); 64],
        "DV" => long,
    });
    let catalog = catalog_of(refs(&[valued]));
    let kept = size + 1 + 64 * size_of::<String>() + 65 * LONG;
    let bounds = Bounds::DEFAULT.with_work(65);
    assert_eq!(
        fields(&store, &catalog, bounds.with_memory(kept)),
        Ok(Some(1))
    );
    assert_eq!(
        fields(&store, &catalog, bounds.with_memory(kept - 1)),
        Err(Error::Budget(BudgetExhausted::Memory {
            used: kept - LONG,
            requested: LONG,
            limit: kept - 1,
        }))
    );

    // A value many fields hold by one reference is decoded once for them
    // all, and charged once.
    let sharing: Vec<_> = (0..64)
        .map(|_| store.put(dict! { "T" => Object::text("s"), "V" => long }))
        .collect();
    let catalog = catalog_of(refs(&sharing));
    let kept = 64 * (size + 1) + LONG;
    assert_eq!(
        fields(&store, &catalog, Bounds::DEFAULT.with_memory(kept)),
        Ok(Some(64))
    );
    assert!(matches!(
        fields(&store, &catalog, Bounds::DEFAULT.with_memory(kept - 1)),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));
}

/// The field tree is read `FIELD_DEPTH` deep: a field under it is left out
/// and told, and the tree under it with it.
#[test]
fn the_tree_is_read_field_depth_deep() {
    let chain = |length: usize| {
        let mut store = Store::default();
        let ids: Vec<_> = (0..length).map(|_| store.reserve()).collect();
        for (i, &id) in ids.iter().enumerate() {
            let mut field = dict! { "T" => Object::text("n"), "FT" => Object::name("Tx") };
            if let Some(&next) = ids.get(i + 1) {
                field.push("Kids", vec![Object::from(next)]);
            }
            if i > 0 {
                field.push("Parent", ids[i - 1]);
            }
            store.set(id, field);
        }
        let catalog = catalog_of(refs(&ids[..1]));
        let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
        (form.fields().len(), faults)
    };
    assert_eq!(chain(FIELD_DEPTH), (FIELD_DEPTH, vec![]));
    assert_eq!(chain(FIELD_DEPTH + 1), (FIELD_DEPTH, vec![Fault::TooDeep]));
    assert_eq!(FIELD_DEPTH, 64);
}

/// A field is followed through `HOPS` references at most: one reference
/// further is past the cap, which ISO 32000-2 doesn't set, so the read fails
/// (`Why::Capped`); a chain that meets a reference again is a loop, the file's
/// damage, no field and told, however long.
#[test]
fn a_chain_of_references_is_followed_as_far_as_hops() {
    let far = |length: usize, looped: bool| {
        let mut store = Store::default();
        let ids: Vec<_> = (0..length).map(|_| store.reserve()).collect();
        for pair in ids.windows(2) {
            store.set(pair[0], Object::from(pair[1]));
        }
        match looped {
            true => store.set(ids[length - 1], Object::from(ids[0])),
            false => store.set(
                ids[length - 1],
                dict! { "T" => Object::text("far"), "FT" => Object::name("Tx") },
            ),
        }
        let catalog = catalog_of(refs(&ids[..1]));
        let mut sink: Vec<(Place, Fault)> = Vec::new();
        let form = Form::read_with(
            &store.objects,
            &catalog,
            Rules::Pdfium,
            &mut Budget::default(),
            &mut sink,
        );
        let faults: Vec<Fault> = sink.into_iter().map(|(_, fault)| fault).collect();
        (
            form.map(|form| form.map(|form| form.fields().len())),
            faults,
        )
    };
    assert_eq!(far(HOPS, false), (Ok(Some(1)), vec![]));
    let (past, faults) = far(HOPS + 1, false);
    assert!(
        matches!(past, Err(Error::Unreadable(ref u)) if u.why == Why::Capped),
        "{past:?}"
    );
    assert_eq!(faults, vec![]);
    assert_eq!(far(3, true), (Ok(Some(0)), vec![Fault::ReferenceLoop]));
    // A loop longer than `HOPS` is a loop still, not a chain past the cap.
    let loop_past = far(HOPS + 1, true);
    assert_eq!(loop_past, (Ok(Some(0)), vec![Fault::ReferenceLoop]));
}

#[test]
fn a_value_still_encrypted_is_unreadable() {
    let mut store = Store::default();
    let locked = Object::from(Value::String(
        Str::Encrypted(b"\x01\x02".to_vec().into()),
        None,
    ));
    let field =
        store.put(dict! { "T" => Object::text("f"), "FT" => Object::name("Tx"), "V" => locked });
    let catalog = catalog_of(refs(&[field]));
    let err = Form::read(
        &store.objects,
        &catalog,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Unreadable(u) if u.why == Why::Locked));
}

#[test]
fn default_resources_fonts_are_found_by_name() {
    let mut store = Store::default();
    let helv = store
        .put(dict! { "Type" => Object::name("Font"), "BaseFont" => Object::name("Helvetica") });
    let dr = store.put(dict! {
        "Font" => dict! {
            "Helv" => helv,
            "Direct" => dict! { "Type" => Object::name("Font") },
            "Wrong" => 3,
        },
    });
    let acroform = store.put(dict! { "Fields" => Vec::<Object>::new(), "DR" => dr });
    let catalog = dict! { "AcroForm" => acroform };
    let form = read(&store, &catalog);
    assert_eq!(form.id(), Some(acroform));
    assert_eq!(form.resources().unwrap().1, Some(dr));
    assert_eq!(
        form.font_names().collect::<Vec<_>>(),
        [&b"Helv"[..], b"Direct", b"Wrong"]
    );
    let font = |name: &[u8]| form.font(&store.objects, name, Rules::Iso).unwrap();
    let (dict, id) = font(b"Helv").unwrap();
    assert_eq!(id, Some(helv));
    assert!(dict.has_type("Font"));
    assert_eq!(font(b"Direct").unwrap().1, None);
    assert!(font(b"Wrong").is_none());
    assert!(font(b"Absent").is_none());
}

/// The name a font is put under in the default resources' fonts: the one
/// wanted where it's free, `null` or the font's own, else the first number
/// after it that is, never another font's; a key written twice taken by its
/// last value, as a lookup reads it; and found within a number past every
/// key the dictionary has.
#[test]
fn a_fonts_name_in_the_default_resources_is_no_other_fonts() {
    use std::borrow::Cow;

    use crate::default_resources::font_name;

    let font = ObjectId::new(12, 0);
    let other = Object::reference(7);
    let named = |fonts: &Dict, wanted: &[u8]| font_name(Some(fonts), wanted, font).into_owned();

    // Free, or the font's own: as wanted, borrowed.
    let fonts = dict! { "Helv" => other.clone(), "Mine" => font, "Gone" => Object::null() };
    for wanted in [&b"F1"[..], b"Mine", b"Gone"] {
        assert!(matches!(
            font_name(Some(&fonts), wanted, font),
            Cow::Borrowed(name) if name == wanted
        ));
    }
    assert_eq!(font_name(None, b"Helv", font), &b"Helv"[..]);
    assert_eq!(font_name(Some(&Dict::new()), b"Helv", font), &b"Helv"[..]);

    // Another font's: the first number after it that's free, null, or the
    // font's own.
    assert_eq!(named(&fonts, b"Helv"), b"Helv1");
    let mut fonts = dict! {
        "Helv" => other.clone(),
        "Helv1" => other.clone(),
        "Helv2" => Object::null(),
        "Helv3" => font,
    };
    assert_eq!(named(&fonts, b"Helv"), b"Helv2");
    fonts.set("Helv2", other.clone());
    assert_eq!(named(&fonts, b"Helv"), b"Helv3");
    // A font held directly, the font's number at another generation,
    // anything else: another's.
    let fonts = dict! {
        "Helv" => dict! { "Type" => Object::name("Font") },
        "Helv1" => ObjectId::new(12, 1),
        "Helv2" => 4,
    };
    assert_eq!(named(&fonts, b"Helv"), b"Helv3");
    // A key written twice is its last value's.
    let mut twice = dict! { "Helv" => other.clone() };
    twice.push("Helv1", font);
    twice.push("Helv1", other.clone());
    assert_eq!(named(&twice, b"Helv"), b"Helv2");
    let mut twice = dict! { "Helv" => other.clone() };
    twice.push("Helv1", other.clone());
    twice.push("Helv1", font);
    assert_eq!(named(&twice, b"Helv"), b"Helv1");
    // An empty name, numbered as any other.
    let fonts = dict! { "" => other.clone() };
    assert_eq!(named(&fonts, b""), b"1");

    // Every number up to the dictionary's length taken: the next.
    let mut full = dict! { "F" => other.clone() };
    for n in 1..1000 {
        full.set(format!("F{n}").into_bytes(), other.clone());
    }
    assert_eq!(full.len(), 1000);
    assert_eq!(named(&full, b"F"), b"F1000");
}

/// `Debug` of a form, its fields, a field's widgets and value, and what's
/// told gives a name, a value, a tip and a state of 2,000 bytes never whole
/// (the crate's bound, `hygiene`); and a password field's value not at all,
/// as a value prints by its length.
#[test]
fn debug_gives_a_name_and_a_value_bounded() {
    let long = crate::hygiene::long();
    let at = |tag: &str| format!("{tag}{long}");
    let mut store = Store::default();
    let widget = store.reserve();
    let field = store.put(dict! {
        "T" => Object::text(&at("N")),
        "FT" => Object::name("Tx"),
        "V" => Object::text(&at("V")),
        "DV" => vec![Object::text(&at("I"))],
        "DA" => Object::text(&format!("/{} 9 Tf", at("F"))),
        "Kids" => refs(&[widget]),
    });
    store.set(
        widget,
        dict! { "Parent" => field, "Rect" => rect(), "TU" => Object::text(&at("T")) },
    );
    let state = store.put(dict! { "T" => Object::text("b"), "FT" => Object::name("Btn"), "V" => Object::name(at("S")) });
    let password = store.put(dict! {
        "T" => Object::text("p"),
        "FT" => Object::name("Tx"),
        "Ff" => 1 << 13,
        "V" => Object::text("hunter2"),
    });
    let catalog = catalog_of(refs(&[field, state, password]));
    let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
    assert!(form.fields()[2].flags().contains(FieldFlags::PASSWORD));
    for (what, shown) in [
        ("Form", format!("{form:?}")),
        ("Field", format!("{:?}", form.fields()[0])),
        ("Field", format!("{:?}", form.fields()[1])),
        ("Widgets", format!("{:?}", form.fields()[0].widgets())),
        ("Faults", format!("{faults:?}")),
        ("FieldValue", format!("{:?}", form.fields()[0].value())),
    ] {
        crate::hygiene::bounded(what, &shown);
    }
    let shown = format!("{:?} {:?}", form.fields()[2], form.fields()[2].value());
    assert!(!shown.contains("hunter2"), "{shown}");
}

#[test]
fn fields_array_children_and_mixed_kids_inherit_and_keep_every_widget() {
    // 1a: `/Fields` lists a widget kid before its root parent.
    let mut store = Store::default();
    let top = store.reserve();
    let wid = store.put(dict! {
        "Parent" => top,
        "Subtype" => Object::name("Widget"),
        "Rect" => rect(),
    });
    store.set(
        top,
        dict! {
            "T" => Object::text("top"),
            "FT" => Object::name("Tx"),
            "V" => Object::text("hi"),
            "Kids" => refs(&[wid]),
        },
    );
    let cat = catalog_of(refs(&[wid, top]));
    let form = read(&store, &cat);
    assert_eq!(form.fields().len(), 1);
    assert_eq!(form.full_name(0).as_deref(), Some("top"));
    assert_eq!(form.fields()[0].kind(), Some(FieldKind::Text));
    assert_eq!(
        form.fields()[0].value(),
        Some(&FieldValue::Text("hi".into()))
    );
    assert_eq!(form.fields()[0].widgets().len(), 1);

    // 1b: `/Fields` lists only a leaf widget whose `/Parent` chain (`mid` -> `root`)
    // is omitted from `/Fields` and lacks `/Kids`.
    let mut store = Store::default();
    let root = store.put(dict! {
        "T" => Object::text("root"),
        "FT" => Object::name("Tx"),
        "Ff" => 4096,
        "V" => Object::text("from-root"),
    });
    let mid = store.put(dict! {
        "T" => Object::text("mid"),
        "Parent" => root,
    });
    let leaf_wid = store.put(dict! {
        "Parent" => mid,
        "Subtype" => Object::name("Widget"),
        "Rect" => rect(),
    });
    let cat = catalog_of(refs(&[leaf_wid]));
    let form = read(&store, &cat);
    let terms: Vec<_> = form.terminals().collect();
    assert_eq!(terms.len(), 1);
    let (idx, term) = terms[0];
    assert_eq!(form.full_name(idx).as_deref(), Some("root.mid"));
    assert_eq!(term.kind(), Some(FieldKind::Text));
    assert_eq!(term.flags().bits(), 4096);
    assert_eq!(term.value(), Some(&FieldValue::Text("from-root".into())));
    assert_eq!(term.widgets().len(), 1);

    // `/Parent` cycle (`a <-> b`) terminates cleanly without panicking.
    let mut store = Store::default();
    let a = store.reserve();
    let b = store.reserve();
    store.set(
        a,
        dict! { "T" => Object::text("a"), "FT" => Object::name("Tx"), "Parent" => b },
    );
    store.set(
        b,
        dict! { "T" => Object::text("b"), "FT" => Object::name("Tx"), "Parent" => a },
    );
    let cat = catalog_of(refs(&[a]));
    let form = read(&store, &cat);
    assert!(!form.fields().is_empty());

    // 2: Mixed `/Kids` (named field kid alongside nameless widget kid, in both orders)
    // keeps every widget on one of `terminals`: the nameless one on its parent by
    // PDFium's rules, and on a terminal field of its own by ISO's.
    for reversed in [false, true] {
        let mut store = Store::default();
        let parent = store.reserve();
        let named = store.put(dict! {
            "T" => Object::text("sub"),
            "Parent" => parent,
            "V" => Object::text("own"),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect(),
        });
        let nameless = store.put(dict! {
            "Parent" => parent,
            "V" => Object::text("mine"),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect(),
        });
        let kids = if reversed {
            refs(&[nameless, named])
        } else {
            refs(&[named, nameless])
        };
        store.set(
            parent,
            dict! {
                "T" => Object::text("top"),
                "FT" => Object::name("Tx"),
                "V" => Object::text("inherited"),
                "Kids" => kids,
            },
        );
        let cat = catalog_of(refs(&[parent]));
        for (rules, parents, nameless_value) in
            [(Rules::Pdfium, 1, "inherited"), (Rules::Iso, 0, "mine")]
        {
            let (form, faults) = read_by(&store, &cat, rules);
            assert_eq!(faults, []);
            assert!(!form.fields()[0].is_terminal());
            assert_eq!(form.fields()[0].widgets().len(), parents);
            let mut got: Vec<_> = form
                .terminals()
                .map(|(i, f)| {
                    assert_eq!(f.widgets().len(), 1);
                    let Some(FieldValue::Text(value)) = f.value() else {
                        panic!("unexpected value {:?}", f.value());
                    };
                    (form.full_name(i).unwrap(), f.kind(), value.clone())
                })
                .collect();
            got.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(
                got,
                vec![
                    (
                        "top".into(),
                        Some(FieldKind::Text),
                        nameless_value.to_owned()
                    ),
                    ("top.sub".into(), Some(FieldKind::Text), "own".into()),
                ]
            );
        }
    }
}

/// A field's own dictionary with a `/Subtype /Widget` and a `/Kids` array is
/// one of its widgets by both rules, after its kids'; a `/Rect` alone, or a
/// `/Kids` that is no array, makes it none such.
#[test]
fn a_field_with_kids_can_be_a_widget_too() {
    let widget = || Object::name("Widget");
    for rules in [Rules::Iso, Rules::Pdfium] {
        // `/Kids`, the field's own `/Subtype`, its kids that are fields, and
        // its widgets: which are merged, and which have kids.
        let kid = (false, false);
        for (kids, subtype, fields, widgets) in [
            ("ww", true, 0, vec![kid, kid, (true, true)]),
            ("ww", false, 0, vec![kid, kid]),
            ("", true, 0, vec![(true, true)]),
            ("", false, 0, vec![]),
            ("n", true, 1, vec![(true, true)]),
            ("n", false, 1, vec![]),
            ("0", true, 0, vec![(true, false)]),
        ] {
            let mut store = Store::default();
            let top = store.reserve();
            let ids: Vec<_> = (kids.chars().filter(|&kid| kid != '0'))
                .map(|kid| {
                    let mut dict = dict! { "Parent" => top, "Subtype" => widget(), "MaxLen" => 3 };
                    if kid == 'n' {
                        dict.push("T", Object::text("n"));
                    }
                    store.put(dict)
                })
                .collect();
            let array = if kids == "0" {
                Object::from(7)
            } else {
                Object::from(refs(&ids))
            };
            let mut field = dict! {
                "T" => Object::text("top"), "FT" => Object::name("Tx"),
                "Rect" => rect(), "Kids" => array,
            };
            if subtype {
                field.push("Subtype", widget());
            }
            store.set(top, field);
            let cat = catalog_of(refs(&[top]));
            let (form, _) = read_by(&store, &cat, rules);
            let field = &form.fields()[0];
            assert_eq!(field.kids().len(), fields, "{kids} {rules:?}");
            let got: Vec<_> = (field.widgets().iter())
                .map(|widget| (widget.is_merged(), widget.has_kids()))
                .collect();
            assert_eq!(got, widgets, "{kids} {rules:?}");
            for (index, widget) in field.widgets().iter().enumerate() {
                assert_eq!(widget.index(), index);
                assert_eq!(widget.id() == Some(top), widget.is_merged());
            }
            let shown: usize = form.terminals().map(|(_, f)| f.widgets().len()).sum();
            assert_eq!(shown, widgets.len() + fields, "{kids} {rules:?}");
        }
    }
}

/// By PDFium's rules a field with no `/FT` entry of its own takes its first
/// widget's that has one, and that widget's `/Ff`, over the one it inherits
/// where its first kid is a field; by ISO's each nameless kid beside a field
/// is a field of its own, and one beside widgets alone gives its field
/// nothing.
#[test]
fn a_type_only_a_widget_has_is_its_fields_under_pdfiums_rules() {
    // The top's own entries, whether a named kid comes first, or last, or
    // isn't there, and the type and flags the middle field has by PDFium's.
    let radio = Some(FieldKind::Radio);
    let text = Some(FieldKind::Text);
    let typed = dict! { "FT" => Object::name("Tx"), "Ff" => 2 };
    let flagged = dict! { "Ff" => 2 };
    for (top, kids, pdfium, iso) in [
        (&typed, "ab", (radio, 32768), (text, 2)),
        (&typed, "ba", (text, 2), (text, 2)),
        (&typed, "b", (text, 2), (text, 2)),
        (&flagged, "ab", (radio, 32768), (None, 2)),
        (&flagged, "ba", (radio, 32768), (None, 2)),
        (&flagged, "b", (radio, 32768), (None, 2)),
        (&flagged, "cb", (radio, 32768), (None, 2)),
        (&flagged, "c", (None, 2), (None, 2)),
        (&flagged, "ac", (None, 2), (None, 2)),
    ] {
        let mut store = Store::default();
        let (root, mid) = (store.reserve(), store.reserve());
        let named = store.put(dict! {
            "T" => Object::text("a"), "Parent" => mid,
            "FT" => Object::name("Sig"), "Subtype" => Object::name("Widget"),
        });
        let button = store.put(dict! {
            "Parent" => mid, "FT" => Object::name("Btn"), "Ff" => 32768,
            "Subtype" => Object::name("Widget"),
        });
        let plain =
            store.put(dict! { "Parent" => mid, "Subtype" => Object::name("Widget"), "Ff" => 1 });
        let ids: Vec<_> = (kids.chars())
            .map(|kid| match kid {
                'a' => named,
                'b' => button,
                _ => plain,
            })
            .collect();
        store.set(
            mid,
            dict! { "T" => Object::text("m"), "Parent" => root, "Kids" => refs(&ids) },
        );
        let mut top = top.clone();
        top.push("Kids", refs(&[mid]));
        store.set(root, top);
        let cat = catalog_of(refs(&[root]));
        for (rules, (kind, flags)) in [(Rules::Pdfium, pdfium), (Rules::Iso, iso)] {
            let (form, faults) = read_by(&store, &cat, rules);
            let field = &form.fields()[1];
            assert_eq!(field.kind(), kind, "{kids} {rules:?}");
            assert_eq!(field.flags().bits(), flags, "{kids} {rules:?}");
            // A field shown with no type is told once, at one place.
            let untyped = (faults.iter()).filter(|fault| **fault == Fault::MissingFieldType);
            let shown = form.terminals().filter(|(_, f)| f.kind().is_none());
            assert_eq!(untyped.count(), shown.count(), "{kids} {rules:?}");
            let widgets: usize = form.terminals().map(|(_, f)| f.widgets().len()).sum();
            assert_eq!(widgets, kids.len(), "{kids} {rules:?}");
        }
    }
}

#[test]
fn shared_indirect_value_array_decodes_and_reports_faults_once() {
    let mut store = Store::default();
    let mut arr: Vec<Object> = (0..512)
        .map(|i| Object::text(&format!("item-{i}")))
        .collect();
    arr.push(Object::from(42));
    let shared_v = store.put(arr);
    let fields: Vec<ObjectId> = (0..256)
        .map(|i| {
            store.put(dict! {
                "T" => Object::text(&format!("f{i}")),
                "FT" => Object::name("Ch"),
                "V" => shared_v,
            })
        })
        .collect();
    let catalog = catalog_of(refs(&fields));
    let (form, faults) = read_told(&store, &catalog, &Bounds::DEFAULT);
    assert_eq!(form.fields().len(), 256);
    for f in form.fields() {
        let Some(FieldValue::Items(items)) = f.value() else {
            panic!("expected shared items");
        };
        assert_eq!(items.len(), 512);
    }
    // The one wrong-typed element in `shared_v` is reported once, not 256 times.
    assert_eq!(faults, [Fault::WrongType { key: "V" }]);
}

#[test]
fn fuzz_seeds_pass_the_checks() {
    for seed in fuzz::SEEDS {
        fuzz::check(seed);
    }
    // Each seed cut short and with a byte flipped, too.
    for seed in fuzz::SEEDS {
        for cut in (0..seed.len()).step_by(67) {
            fuzz::check(&seed[..cut]);
            let mut flipped = seed.to_vec();
            flipped[cut] ^= 0x20;
            fuzz::check(&flipped);
        }
    }
}

/// An error of `pdf-annots` of a kind this crate doesn't name is kept as it
/// is, through `Error` and the appearance makers' `Unmade`: printed once, in
/// its own words, which its chain gives too, as the error below gives them.
/// A kind this crate names keeps its name.
#[test]
fn a_lower_error_of_a_kind_not_named_is_kept_and_printed_once() {
    use pdf_objects::chain;
    use pdf_semantics::dest;

    let lower = pdf_semantics::Error::Dest(dest::Error::TooManyDests);
    let annots = pdf_annots::Error::Semantics(lower.clone());
    let error = Error::from(annots.clone());
    assert_eq!(error, Error::Annots(annots.clone()));
    let words = lower.to_string();
    assert_eq!(error.to_string(), words);
    assert_eq!(chain(&error).to_string(), words);
    assert_eq!(chain(&annots).to_string(), words);
    #[cfg(feature = "text-layout")]
    {
        use crate::appearance::Unmade;

        let unmade = Unmade::from(error.clone());
        assert_eq!(unmade, Unmade::Annots(annots));
        assert_eq!(unmade.to_string(), words);
        assert_eq!(chain(&unmade).to_string(), words);
        let fonts = Error::Fonts(pdf_fonts::Error::Budget(BudgetExhausted::Work {
            used: 1,
            requested: 2,
            limit: 2,
        }));
        let Error::Fonts(lower) = &fonts else {
            unreachable!()
        };
        let unmade = Unmade::from(fonts.clone());
        assert_eq!(unmade, Unmade::Fonts(lower.clone()));
        assert_eq!(chain(&unmade).to_string(), lower.to_string());
    }

    // Named kinds keep their names, from either crate below.
    let spent = BudgetExhausted::Work {
        used: 1,
        requested: 2,
        limit: 2,
    };
    assert_eq!(
        Error::from(pdf_annots::Error::Budget(spent)),
        Error::Budget(spent)
    );
    assert_eq!(
        Error::from(pdf_fonts::Error::Budget(spent)),
        Error::Budget(spent)
    );
    let unreadable = pdf_objects::Unreadable::new(ObjectId::new(3, 0), Why::Locked, "locked");
    let error = Error::from(pdf_annots::Error::Unreadable(unreadable.clone()));
    assert_eq!(error, Error::Unreadable(unreadable.clone()));
    // Transparent: its words are the resolver's, and its source theirs.
    assert_eq!(error.to_string(), unreadable.to_string());
    assert_eq!(chain(&error).to_string(), chain(&unreadable).to_string());
}

/// Each kind of `pdf_objects::access`' faults is told as this crate's, as the
/// crate's one mapping of them has it: a damaged object and a loop as
/// themselves, and every other kind as the reader's own fault for what it
/// reads, or not at all where it has none. A kind `access` gains fails this
/// until it's placed.
#[test]
fn every_kind_of_access_fault_is_told_as_the_crates() {
    use pdf_objects::access::{self, FaultKind};

    let id = ObjectId::new(7, 0);
    let wrong = Fault::WrongType { key: "Ff" };
    for &kind in FaultKind::ALL {
        let fault = match kind {
            FaultKind::Damaged => access::Fault::Damaged { id },
            FaultKind::Chained => access::Fault::Chained { id },
            FaultKind::Loop => access::Fault::Loop { id },
            FaultKind::WrongType => access::Fault::WrongType,
            FaultKind::OutOfRange => access::Fault::OutOfRange,
            FaultKind::StreamAsDict => access::Fault::StreamAsDict,
            _ => panic!("{kind:?}: a kind of access' faults placed nowhere"),
        };
        assert_eq!(fault.kind(), kind);
        let (with, alone) = match kind {
            FaultKind::Damaged => (Fault::DamagedObject(id), Some(Fault::DamagedObject(id))),
            FaultKind::Loop => (Fault::ReferenceLoop, Some(Fault::ReferenceLoop)),
            _ => (wrong.clone(), None),
        };
        assert_eq!(
            crate::read::told(fault, Some(&wrong)),
            Some(with),
            "{kind:?}"
        );
        assert_eq!(crate::read::told(fault, None), alone, "{kind:?}");
    }
}
