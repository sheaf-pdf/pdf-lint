//! What's read of a form when it's asked for: the order its fields are
//! calculated in.

use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::parse::Parser;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId};

use crate::{Error, Fault, Form, FormPage};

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
