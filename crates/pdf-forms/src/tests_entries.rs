//! What's read of a form when it's asked for: the order its fields are
//! calculated in, and a field's alternate name, its additional actions and their
//! scripts.

use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::parse::Parser;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, WithStreams, dict};

use pdf_semantics::script::Trigger;

use crate::{Cap, Error, Fault, Form, FormPage};

const BOTH: [Rules; 2] = [Rules::Iso, Rules::Pdfium];

type Objects = BTreeMap<ObjectId, Object>;

fn id(number: u32) -> ObjectId {
    ObjectId::new(number, 0)
}

/// Objects by number, each parsed from how a file writes it: the catalog is
/// object 1.
fn file(objects: &[(u32, &str)]) -> Objects {
    let parsed = objects.iter().map(|&(number, written)| {
        let object = Parser::at(written.as_bytes(), 0).value(&mut ()).unwrap();
        (id(number), object)
    });
    parsed.collect()
}

fn read(objects: &Objects, rules: Rules) -> Form<'_> {
    let catalog = objects[&id(1)].as_dict().unwrap();
    let form = Form::read(objects, catalog, rules, &mut Budget::default());
    form.unwrap().expect("a form")
}

/// The full names of the fields `/CO` lists, and what's told of it.
fn order(objects: &Objects, form: &Form<'_>, rules: Rules) -> (Vec<String>, Vec<(Place, Fault)>) {
    let mut told = Vec::new();
    let order = form
        .calculation_order(objects, rules, &mut Budget::default(), &mut told)
        .unwrap();
    let names = order.into_iter().map(|index| form.full_name(index));
    (names.map(Option::unwrap).collect(), told)
}

/// `/CO` gives its fields in its own order, one listed twice at each place,
/// and a widget's field for the widget; an element that names no field is left
/// out and told, each where it's written.
#[test]
fn the_calculation_order_is_the_fields_of_co() {
    let objects = file(&[
        (1, "<< /AcroForm 2 0 R >>"),
        (
            2,
            "<< /Fields [3 0 R 4 0 R 6 0 R] /CO [6 0 R 3 0 R 5 0 R 9 0 R 7 (x) << /T (a) >> 99 0 R null 3 0 R] >>",
        ),
        (3, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (4, "<< /T (b) /FT /Tx /Kids [5 0 R] >>"),
        (5, "<< /Parent 4 0 R /Subtype /Widget >>"),
        (6, "<< /T (c) /FT /Tx /Kids [7 0 R] >>"),
        (7, "<< /T (d) /Parent 6 0 R >>"),
        (9, "<< /T (loose) /FT /Tx >>"),
    ]);
    for rules in BOTH {
        let form = read(&objects, rules);
        let (names, told) = order(&objects, &form, rules);
        assert_eq!(names, ["c", "a", "b", "a"], "{rules:?}");
        assert_eq!(told.len(), 6, "{told:?}");
        for (place, fault) in &told {
            assert_eq!(
                (place.object, fault),
                (Some(id(2)), &Fault::CalculationNoField)
            );
        }
        let places: Vec<_> = told.iter().map(|(place, _)| *place).collect();
        assert!(places.windows(2).all(|at| at[0] != at[1]), "{told:?}");
    }
}

/// An element is followed as the rules follow an array's: by PDFium's through
/// one reference, by ISO's through the chain.
#[test]
fn an_element_of_co_is_followed_as_the_rules_have_it() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [3 0 R] /CO [4 0 R 3 0 R] >> >>"),
        (3, "<< /T (a) /FT /Tx >>"),
        (4, "3 0 R"),
    ]);
    for (rules, names) in [(Rules::Iso, vec!["a", "a"]), (Rules::Pdfium, vec!["a"])] {
        let form = read(&objects, rules);
        let (order, told) = order(&objects, &form, rules);
        assert_eq!(told.len(), 2 - names.len());
        assert_eq!(order, names);
    }
}

/// A form with no `/CO`, and one with no dictionary, have no order, and one
/// whose `/CO` is no array is told of it.
#[test]
fn a_form_with_no_order_has_none() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (3, "<< /T (a) /FT /Tx >>"),
    ]);
    let form = read(&objects, Rules::Iso);
    assert_eq!(order(&objects, &form, Rules::Iso), (vec![], vec![]));

    let objects = file(&[
        (1, "<< /AcroForm << /Fields [3 0 R] /CO 3 0 R >> >>"),
        (3, "<< /T (a) /FT /Tx >>"),
    ]);
    let form = read(&objects, Rules::Iso);
    let (names, told) = order(&objects, &form, Rules::Iso);
    let faults: Vec<_> = told.into_iter().map(|(_, fault)| fault).collect();
    assert_eq!(
        (names, faults),
        (vec![], vec![Fault::WrongType { key: "CO" }])
    );

    let objects = file(&[(1, "<< >>"), (2, "<< /Annots [3 0 R] >>"), (3, LOOSE)]);
    let [catalog, page] = [1, 2].map(|number| objects[&id(number)].as_dict().unwrap());
    let pages = [FormPage::new(0, page, Some(id(2)))];
    let rules = Rules::Pdfium;
    let form = Form::read_on(
        &objects,
        catalog,
        pages,
        rules,
        &mut Budget::default(),
        &mut (),
    );
    let form = form.unwrap().unwrap();
    assert!(form.dict().is_none() && form.fields().len() == 1);
    assert_eq!(order(&objects, &form, rules), (vec![], vec![]));
}

/// A field made of a page's widget.
const LOOSE: &str = "<< /T (loose) /FT /Tx /Subtype /Widget >>";

/// A field made of a page's widget is one `/CO` may list, where the form was
/// read with the page.
#[test]
fn an_adopted_field_is_one_co_may_list() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [] /CO [3 0 R] >> >>"),
        (2, "<< /Annots [3 0 R] >>"),
        (3, LOOSE),
    ]);
    let rules = Rules::Pdfium;
    let form = read(&objects, rules);
    assert_eq!(order(&objects, &form, rules).1.len(), 1);
    let [catalog, page] = [1, 2].map(|number| objects[&id(number)].as_dict().unwrap());
    let pages = [FormPage::new(0, page, Some(id(2)))];
    let form = Form::read_on(
        &objects,
        catalog,
        pages,
        rules,
        &mut Budget::default(),
        &mut (),
    );
    let form = form.unwrap().unwrap();
    assert_eq!(
        order(&objects, &form, rules),
        (vec!["loose".into()], vec![])
    );
}

/// Each element of `/CO` is a unit of work, and what's kept of them all is
/// charged before any is read.
#[test]
fn the_calculation_order_is_within_the_budget() {
    let co = "3 0 R ".repeat(10);
    let acroform = format!("<< /AcroForm << /Fields [3 0 R] /CO [{co}] >> >>");
    let objects = file(&[(1, &acroform), (3, "<< /T (a) /FT /Tx >>")]);
    let form = read(&objects, Rules::Iso);
    let within = |bounds: Bounds| {
        let mut budget = bounds.budget();
        let read = form.calculation_order(&objects, Rules::Iso, &mut budget, &mut ());
        read.map(|order| (order.len(), budget.memory_used()))
    };
    let (len, used) = within(Bounds::DEFAULT.with_work(10)).unwrap();
    assert!(len == 10 && used >= 10 * size_of::<usize>());
    assert!(matches!(
        within(Bounds::DEFAULT.with_work(9)),
        Err(Error::Budget(BudgetExhausted::Work { .. }))
    ));
    assert_eq!(within(Bounds::DEFAULT.with_memory(used)), Ok((len, used)));
    assert!(matches!(
        within(Bounds::DEFAULT.with_memory(used - 1)),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));
}

/// The alternate name of the field `name`, and what's told of it.
fn alternate(objects: &Objects, name: &str, rules: Rules) -> (Option<String>, Vec<Fault>) {
    let form = read(objects, rules);
    let index = form.find(name).unwrap();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let read = form.alternate_name(objects, index, rules, &mut Budget::default(), &mut told);
    (
        read.unwrap(),
        told.into_iter().map(|(_, fault)| fault).collect(),
    )
}

/// `/TU` is the field's own by ISO's rules, and its nearest ancestor's where
/// it has none by PDFium's, a text string by both.
#[test]
fn an_alternate_name_is_inherited_by_pdfiums_rules_alone() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (2, "<< /T (top) /TU (Your address) /Kids [3 0 R 6 0 R] >>"),
        (3, "<< /T (mid) /Parent 2 0 R /Kids [4 0 R 5 0 R] >>"),
        (4, "<< /T (own) /Parent 3 0 R /FT /Tx /TU 7 0 R >>"),
        (5, "<< /T (none) /Parent 3 0 R /FT /Tx >>"),
        (6, "<< /T (gone) /Parent 2 0 R /FT /Tx /TU 99 0 R >>"),
        (7, "<FEFF00C9007400E90020>"),
    ]);
    let top = || Some("Your address".to_owned());
    let own = || Some("\u{c9}t\u{e9} ".to_owned());
    for (name, iso, pdfium) in [
        ("top", top(), top()),
        ("top.mid", None, top()),
        ("top.mid.own", own(), own()),
        ("top.mid.none", None, top()),
        // A reference to no object isn't there to stop the inheritance.
        ("top.gone", None, top()),
    ] {
        assert_eq!(alternate(&objects, name, Rules::Iso), (iso, vec![]));
        assert_eq!(alternate(&objects, name, Rules::Pdfium), (pdfium, vec![]));
    }

    let form = read(&objects, Rules::Pdfium);
    let mut budget = Budget::default();
    let past = form.alternate_name(
        &objects,
        form.fields().len(),
        Rules::Pdfium,
        &mut budget,
        &mut (),
    );
    assert_eq!(past, Ok(None));
}

/// By PDFium's rules an entry that's there stops the inheritance whatever it
/// holds; a name's is text there, and a reference that leads to another none.
#[test]
fn an_alternate_name_of_no_text_is_none() {
    let mut objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (
            2,
            "<< /T (top) /TU (up) /Kids [3 0 R 4 0 R 5 0 R 6 0 R 10 0 R] >>",
        ),
        (3, "<< /T (null) /Parent 2 0 R /TU 7 0 R >>"),
        (4, "<< /T (name) /Parent 2 0 R /TU /Word >>"),
        (5, "<< /T (number) /Parent 2 0 R /TU 5 >>"),
        (6, "<< /T (chained) /Parent 2 0 R /TU 8 0 R >>"),
        (7, "null"),
        (8, "9 0 R"),
        (9, "(far)"),
        (10, "<< /T (stream) /Parent 2 0 R /TU 11 0 R >>"),
    ]);
    objects.insert(id(11), Object::stream(dict! {}));
    let wrong = || vec![Fault::WrongType { key: "TU" }];
    let word = || Some("Word".to_owned());
    for (name, iso, pdfium) in [
        ("top.name", (None, wrong()), (word(), vec![])),
        ("top.number", (None, wrong()), (None, wrong())),
        ("top.stream", (None, wrong()), (None, wrong())),
        (
            "top.chained",
            (Some("far".to_owned()), vec![]),
            (None, wrong()),
        ),
    ] {
        assert_eq!(alternate(&objects, name, Rules::Iso), iso, "{name}");
        assert_eq!(alternate(&objects, name, Rules::Pdfium), pdfium, "{name}");
    }
    for rules in BOTH {
        assert_eq!(alternate(&objects, "top.null", rules).0, None, "{rules:?}");
    }
}

/// Each field gone through is a unit of work, and the name's text memory.
#[test]
fn an_alternate_name_is_within_the_budget() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (2, "<< /T (a) /TU (ten bytes!) /Kids [3 0 R] >>"),
        (3, "<< /T (b) /Parent 2 0 R /Kids [4 0 R] >>"),
        (4, "<< /T (c) /Parent 3 0 R >>"),
    ]);
    let form = read(&objects, Rules::Pdfium);
    let index = form.find("a.b.c").unwrap();
    let within = |bounds: Bounds| {
        let budget = &mut bounds.budget();
        form.alternate_name(&objects, index, Rules::Pdfium, budget, &mut ())
    };
    let enough = Bounds::DEFAULT.with_work(3).with_memory(10);
    assert_eq!(within(enough), Ok(Some("ten bytes!".into())));
    assert!(matches!(
        within(enough.with_work(2)),
        Err(Error::Budget(BudgetExhausted::Work { .. }))
    ));
    assert!(matches!(
        within(enough.with_memory(9)),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));
}

/// The scripts `trigger` runs of the field `name`, each a string written in
/// place, and what's told of them.
fn scripts(
    objects: &Objects,
    name: &str,
    trigger: Trigger,
    rules: Rules,
) -> (Vec<String>, Vec<Fault>) {
    let form = read(objects, rules);
    let index = form.find(name).unwrap();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut Budget::default();
    let found = form.scripts(objects, index, trigger, rules, budget, &mut told);
    let streams = WithStreams::new(objects, |_: ObjectId, _: usize| Ok(b"a stream".to_vec()));
    let mut texts = Vec::new();
    for script in found.unwrap() {
        let text = script.text(streams, rules, budget, &mut ()).unwrap();
        texts.push(text.unwrap());
    }
    (texts, told.into_iter().map(|(_, fault)| fault).collect())
}

/// How many actions the field `name`'s `/AA` has for a format and for a
/// calculation, where it has one, and what's told of it.
fn acts(objects: &Objects, name: &str, rules: Rules) -> (Option<[usize; 2]>, Vec<Fault>) {
    let form = read(objects, rules);
    let index = form.find(name).unwrap();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let read = form.additional_actions(objects, index, rules, &mut Budget::default(), &mut told);
    let counts = (read.unwrap()).map(|acts| [acts.format.len(), acts.calculate.len()]);
    (counts, told.into_iter().map(|(_, fault)| fault).collect())
}

/// `/AA` is the field's own by ISO's rules, and its nearest ancestor's where
/// it has none by PDFium's; one that's there is the field's whole `/AA`,
/// nothing of its parent's added to it.
#[test]
fn a_fields_actions_are_inherited_by_pdfiums_rules_alone() {
    let mut objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (
            2,
            "<< /T (top) /AA << /F 9 0 R /C << /S /JavaScript /JS (up) /Next 10 0 R >> >> \
             /Kids [3 0 R 6 0 R] >>",
        ),
        (3, "<< /T (mid) /Parent 2 0 R /Kids [4 0 R 5 0 R] >>"),
        (4, "<< /T (own) /Parent 3 0 R /FT /Tx /AA 7 0 R >>"),
        (5, "<< /T (none) /Parent 3 0 R /FT /Tx >>"),
        (6, "<< /T (gone) /Parent 2 0 R /FT /Tx /AA 99 0 R >>"),
        (7, "<< /F << /S /JavaScript /JS (mine) >> >>"),
        (9, "<< /S /URI /URI (https://a.example) >>"),
        (10, "<< /S /JavaScript /JS 11 0 R >>"),
    ]);
    objects.insert(id(11), Object::stream(dict! {}));
    let up = || vec!["up".to_owned(), "a stream".to_owned()];
    for (name, iso, pdfium) in [
        ("top", Some([1, 2]), Some([1, 2])),
        ("top.mid", None, Some([1, 2])),
        ("top.mid.own", Some([1, 0]), Some([1, 0])),
        ("top.mid.none", None, Some([1, 2])),
        ("top.gone", None, Some([1, 2])),
    ] {
        for (rules, counts) in [(Rules::Iso, iso), (Rules::Pdfium, pdfium)] {
            assert_eq!(acts(&objects, name, rules), (counts, vec![]), "{name}");
            let calculated = scripts(&objects, name, Trigger::Calculate, rules);
            let up = if counts == Some([1, 2]) { up() } else { vec![] };
            assert_eq!(calculated, (up, vec![]), "{name}");
            let formats = scripts(&objects, name, Trigger::Format, rules).0;
            let own = if name.ends_with("own") {
                &["mine"][..]
            } else {
                &[]
            };
            assert_eq!(formats, own, "{name}");
        }
    }

    let form = read(&objects, Rules::Pdfium);
    let (past, budget) = (form.fields().len(), &mut Budget::default());
    for rules in BOTH {
        let actions = form.additional_actions(&objects, past, rules, budget, &mut ());
        assert_eq!(actions, Ok(None));
        for trigger in [Trigger::Activate, Trigger::Calculate] {
            let found = form.scripts(&objects, past, trigger, rules, budget, &mut ());
            assert_eq!(found, Ok(vec![]));
        }
    }
}

/// By PDFium's rules an `/AA` that's there stops the inheritance whatever it
/// holds, and one that leads to no dictionary, a third reference among it, is
/// no actions.
#[test]
fn an_entry_of_no_actions_stops_the_inheritance() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (
            2,
            "<< /T (top) /AA << /C << /S /JavaScript /JS (up) >> >> \
             /Kids [3 0 R 4 0 R 5 0 R] >>",
        ),
        (3, "<< /T (number) /Parent 2 0 R /AA 7 >>"),
        (4, "<< /T (null) /Parent 2 0 R /AA 6 0 R >>"),
        (5, "<< /T (third) /Parent 2 0 R /AA 7 0 R >>"),
        (6, "null"),
        (7, "8 0 R"),
        (8, "9 0 R"),
        (9, "<< /C << /S /JavaScript /JS (far) >> >>"),
    ]);
    let told_of = |told: &[Fault]| match told {
        [] => false,
        [Fault::Annot(_)] => true,
        _ => panic!("{told:?}"),
    };
    // `null` is no wrong type, by either rules.
    for (name, wrong) in [
        ("top.number", true),
        ("top.null", false),
        ("top.third", true),
    ] {
        let (acts, told) = acts(&objects, name, Rules::Pdfium);
        assert_eq!((acts, told_of(&told)), (None, wrong), "{name}");
        let (found, told) = scripts(&objects, name, Trigger::Calculate, Rules::Pdfium);
        assert_eq!((found, told_of(&told)), (vec![], wrong), "{name}");
    }
    let (none, told) = acts(&objects, "top.number", Rules::Iso);
    assert!(none.is_none() && told_of(&told), "{told:?}");
    let far = scripts(&objects, "top.third", Trigger::Calculate, Rules::Iso);
    assert_eq!(far, (vec!["far".to_owned()], vec![]));
}

/// By PDFium's rules an `/AA` is read as its `GetDict` reads what's held (as
/// of chromium/8152): a stream's own dictionary, told, and one through a
/// second reference. By ISO's a stream is no dictionary.
#[test]
fn a_streams_dictionary_and_a_second_references_are_a_fields_actions() {
    let mut objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (
            2,
            "<< /T (top) /AA << /C << /S /JavaScript /JS (up) >> >> \
             /Kids [3 0 R 4 0 R] >>",
        ),
        (3, "<< /T (stream) /Parent 2 0 R /AA 5 0 R >>"),
        (4, "<< /T (second) /Parent 2 0 R /AA 6 0 R >>"),
        (6, "7 0 R"),
        (7, "<< /C << /S /JavaScript /JS (second) >> >>"),
    ]);
    let script = dict! { "S" => Object::name("JavaScript"), "JS" => Object::text("stream") };
    objects.insert(id(5), Object::stream(dict! { "C" => script }));
    for (name, rules, script, faults) in [
        ("top.stream", Rules::Pdfium, Some("stream"), 1),
        ("top.stream", Rules::Iso, None, 1),
        ("top.second", Rules::Pdfium, Some("second"), 0),
        ("top.second", Rules::Iso, Some("second"), 0),
    ] {
        let (acts, told) = acts(&objects, name, rules);
        let counts = script.map(|_| [0, 1]);
        assert_eq!((acts, told.len()), (counts, faults), "{name} {rules:?}");
        let (found, told) = scripts(&objects, name, Trigger::Calculate, rules);
        let found = found.first().map(String::as_str);
        assert_eq!((found, told.len()), (script, faults), "{name} {rules:?}");
    }
}

/// A widget's events are its own dictionary's: a field that's its own widget
/// gives them, and takes none of its parent's by either rules.
#[test]
fn a_widgets_events_are_not_inherited() {
    let objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R] >> >>"),
        (
            2,
            "<< /T (top) /A 5 0 R /AA << /E 5 0 R /K 5 0 R >> /Kids [3 0 R 4 0 R] >>",
        ),
        (3, "<< /T (none) /Parent 2 0 R /FT /Tx /Subtype /Widget >>"),
        (
            4,
            "<< /T (own) /Parent 2 0 R /FT /Btn /Subtype /Widget /A 6 0 R /AA << /E 6 0 R >> >>",
        ),
        (5, "<< /S /JavaScript /JS (up) >>"),
        (6, "<< /S /JavaScript /JS (mine) >>"),
    ]);
    for rules in BOTH {
        for trigger in [Trigger::Activate, Trigger::Enter] {
            assert!(scripts(&objects, "top.none", trigger, rules).0.is_empty());
            assert_eq!(scripts(&objects, "top.own", trigger, rules).0, ["mine"]);
        }
    }
    let keystroke = |name| scripts(&objects, name, Trigger::Keystroke, Rules::Pdfium).0;
    assert_eq!(keystroke("top.none"), ["up"]);
    assert!(keystroke("top.own").is_empty());
}

/// Each field and action gone through is a unit of work, what's kept memory,
/// and a chain of too many actions is this crate's limit.
#[test]
fn a_fields_actions_are_within_the_budget_and_the_cap() {
    let mut objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R 4 0 R] >> >>"),
        (
            2,
            "<< /T (a) /AA << /C << /S /JavaScript /JS (up) >> >> /Kids [3 0 R] >>",
        ),
        (3, "<< /T (b) /Parent 2 0 R /FT /Tx >>"),
        (4, "<< /T (long) /FT /Tx /AA << /C 100 0 R >> >>"),
    ]);
    let last = 100 + pdf_semantics::ACTION_CHAIN as u32;
    for number in 100..=last {
        let mut action = dict! { "S" => Object::name("JavaScript"), "JS" => Object::text("x") };
        if number < last {
            action.set("Next", Object::reference(number + 1));
        }
        objects.insert(id(number), Object::from(action));
    }
    let form = read(&objects, Rules::Pdfium);
    let (index, long) = (form.find("a.b").unwrap(), form.find("long").unwrap());
    let rules = Rules::Pdfium;
    let of = |bounds: Bounds, index: usize| {
        let budget = &mut bounds.budget();
        let found = form.scripts(&objects, index, Trigger::Calculate, rules, budget, &mut ());
        let budget = &mut bounds.budget();
        let read = form.additional_actions(&objects, index, rules, budget, &mut ());
        [
            found.map(|found| found.len()),
            read.map(|acts| acts.unwrap().calculate.len()),
        ]
    };
    let three = Bounds::DEFAULT.with_work(3);
    assert_eq!(of(three, index), [Ok(1), Ok(1)]);
    for spent in of(three.with_work(2), index) {
        assert!(matches!(
            spent,
            Err(Error::Budget(BudgetExhausted::Work { .. }))
        ));
    }
    for spent in of(three.with_memory(1), index) {
        assert!(matches!(
            spent,
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
    }
    let cap = Error::Limit(Cap::Annots(pdf_annots::Cap::ActionChain));
    assert_eq!(of(Bounds::DEFAULT, long), [Err(cap.clone()), Err(cap)]);
}

/// Fields that share an `/AA` whose entries all start one long chain spend
/// the call's work and memory by each action walked and kept, though the file
/// holds the chain once.
#[test]
fn a_chain_many_fields_share_runs_the_budget_out() {
    let mut objects = file(&[
        (1, "<< /AcroForm << /Fields [2 0 R 3 0 R] >> >>"),
        (2, "<< /T (a) /FT /Tx /AA 4 0 R >>"),
        (3, "<< /T (b) /FT /Tx /AA 4 0 R >>"),
        (4, "<< /K 100 0 R /F 100 0 R /V 100 0 R /C 100 0 R >>"),
    ]);
    let end = 100 + pdf_semantics::ACTION_CHAIN as u32;
    for number in 100..end {
        let mut action = dict! { "S" => Object::name("JavaScript"), "JS" => Object::text("x") };
        if number + 1 < end {
            action.set("Next", Object::reference(number + 1));
        }
        objects.insert(id(number), Object::from(action));
    }
    let form = read(&objects, Rules::Iso);
    let actions = 4 * pdf_semantics::ACTION_CHAIN;
    for rules in BOTH {
        let both = |bounds: Bounds| {
            let mut budget = bounds.budget();
            for index in 0..2 {
                form.additional_actions(&objects, index, rules, &mut budget, &mut ())?;
            }
            Ok((budget.work_used(), budget.memory_used()))
        };
        // Each field a unit, and each action of its four chains.
        let (work, memory) = both(Bounds::DEFAULT).unwrap();
        assert_eq!(work, 2 * (1 + actions as u64));
        assert!(memory > 2 * actions * size_of::<pdf_semantics::action::Action>());
        for less in [
            Bounds::DEFAULT.with_work(work - 1),
            Bounds::DEFAULT.with_memory(memory - 1),
        ] {
            assert!(matches!(both(less), Err(Error::Budget(_))), "{rules:?}");
        }

        // One event's scripts, of its one chain.
        let (mut budget, calculate) = (Budget::default(), Trigger::Calculate);
        let found = form.scripts(&objects, 0, calculate, rules, &mut budget, &mut ());
        assert_eq!(found.unwrap().len(), pdf_semantics::ACTION_CHAIN);
        assert_eq!(budget.work_used(), 1 + pdf_semantics::ACTION_CHAIN as u64);
    }
}
