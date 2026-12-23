//! The form read with its document's pages: where its widgets are, by both
//! rules, and what bounds it.

use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::parse::Parser;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId};

use crate::{Error, Fault, Form, FormPage};

const BOTH: [Rules; 2] = [Rules::Iso, Rules::Pdfium];

/// Objects by number, each parsed from how a file writes it: the catalog is
/// object 1, and each page one the test names.
struct File(BTreeMap<ObjectId, Object>);

fn id(number: u32) -> ObjectId {
    ObjectId::new(number, 0)
}

impl File {
    fn of(objects: &[(u32, &str)]) -> Self {
        let parsed = objects.iter().map(|&(number, written)| {
            let object = Parser::at(written.as_bytes(), 0).value(&mut ()).unwrap();
            (id(number), object)
        });
        Self(parsed.collect())
    }

    fn dict(&self, number: u32) -> &Dict {
        self.0[&id(number)].as_dict().unwrap()
    }

    /// The form read with the pages `pages` gives, each at its place there.
    fn read(&self, pages: &[u32], rules: Rules, bounds: Bounds) -> Read<'_> {
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let on = (pages.iter().enumerate())
            .map(|(index, &page)| FormPage::new(index, self.dict(page), Some(id(page))));
        let budget = &mut bounds.budget();
        let form = Form::read_on(&self.0, self.dict(1), on, rules, budget, &mut told)?;
        Ok((form, told))
    }

    fn form(&self, pages: &[u32], rules: Rules) -> (Form<'_>, Vec<(Place, Fault)>) {
        let (form, told) = self.read(pages, rules, Bounds::DEFAULT).unwrap();
        (form.expect("a form"), told)
    }
}

type Read<'o> = Result<(Option<Form<'o>>, Vec<(Place, Fault)>), Error>;

/// Where each widget is, as `(page, slot, full name, the widget's index)`.
fn places(form: &Form<'_>) -> Vec<(usize, usize, String, usize)> {
    (form.placed().iter())
        .map(|at| {
            let widget = &form.fields()[at.field].widgets()[at.widget];
            assert!(widget.is_placed() && widget.index() == at.widget);
            let name = form.full_name(at.field).unwrap();
            (at.page, at.slot, name, at.widget)
        })
        .collect()
}

fn at(page: usize, slot: usize, name: &str, widget: usize) -> (usize, usize, String, usize) {
    (page, slot, name.into(), widget)
}

/// A page listed twice and two that share an `/Annots` array give their
/// widgets' places at each, by the slot the array has them at; a widget on
/// no page is told by `is_placed`; and a form read with no pages has no
/// places, and says so of each widget.
#[test]
fn each_page_gives_its_widgets_places() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [5 0 R 9 0 R] >> >>"),
        (2, "<< /Type /Page /Annots 4 0 R >>"),
        (3, "<< /Type /Page /Annots 4 0 R >>"),
        // A slot that's no annotation, one that's no widget, and a widget
        // listed twice.
        (4, "[null 8 0 R 7 0 R 9 0 R 7 0 R]"),
        (
            5,
            "<< /T (a) /FT /Tx /Kids [6 0 R 7 0 R << /Parent 5 0 R /Subtype /Widget >>] >>",
        ),
        (6, "<< /Parent 5 0 R /Subtype /Widget >>"),
        (7, "<< /Parent 5 0 R /Subtype /Widget >>"),
        (8, "<< /Subtype /Text >>"),
        (9, "<< /T (b) /FT /Tx /Subtype /Widget >>"),
        (10, "<< /Type /Page >>"),
    ]);
    for rules in BOTH {
        let (form, told) = file.form(&[2, 10, 3, 2], rules);
        let one = |page| {
            [
                at(page, 2, "a", 1),
                at(page, 3, "b", 0),
                at(page, 4, "a", 1),
            ]
        };
        assert_eq!(places(&form), [one(0), one(2), one(3)].concat());
        let on = |field: usize| -> Vec<bool> {
            let widgets = form.fields()[field].widgets();
            widgets.iter().map(|widget| widget.is_placed()).collect()
        };
        assert_eq!((on(0), on(1)), (vec![false, true, false], vec![true]));
        // The direct kid, told by the walk, and nothing of the pages.
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].1, Fault::DirectField);

        let (form, _) = file.form(&[], rules);
        assert!(form.placed().is_empty());
        let budget = &mut Budget::default();
        let alone = Form::read(&file.0, file.dict(1), rules, budget);
        assert_eq!(
            format!("{form:?}"),
            format!("{:?}", alone.unwrap().unwrap())
        );
        for field in form.fields() {
            assert!(field.widgets().iter().all(|widget| !widget.is_placed()));
        }
    }
}

/// A widget written as a direct dictionary is found where a page's
/// `/Annots` and a field's `/Kids` are one array.
#[test]
fn a_direct_widget_is_placed() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (2, "<< /Annots 4 0 R >>"),
        (3, "<< /T (a) /FT /Tx /Kids 4 0 R >>"),
        (4, "[<< /Subtype /Widget >> << /Subtype /Widget >>]"),
    ]);
    for rules in BOTH {
        let (form, _) = file.form(&[2], rules);
        assert_eq!(places(&form), [at(0, 0, "a", 0), at(0, 1, "a", 1)]);
    }
}

/// An element of `/Annots` that's a reference to a reference is its widget
/// by ISO 32000-2's rules (7.3.10), and names nothing by PDFium's.
#[test]
fn an_annotation_is_reached_as_the_rules_reach_it() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (2, "<< /Annots [4 0 R] >>"),
        (3, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (4, "3 0 R"),
    ]);
    assert_eq!(
        places(&file.form(&[2], Rules::Iso).0),
        [at(0, 0, "a", 0)],
        "through the chain"
    );
    assert_eq!(places(&file.form(&[2], Rules::Pdfium).0), []);
}

/// A widget of a page in no field `/Fields` reaches is told once, at its
/// object, or at its place in the array where it's a direct dictionary.
#[test]
fn a_widget_in_no_field_is_told_once() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (
            2,
            "<< /Annots [4 0 R 3 0 R << /Subtype /Widget >> 4 0 R 5 0 R] >>",
        ),
        (3, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (4, "<< /Subtype /Widget >>"),
        (5, "<< /Subtype /Link >>"),
    ]);
    for rules in BOTH {
        let (form, told) = file.form(&[2, 2], rules);
        assert_eq!(places(&form), [at(0, 1, "a", 0), at(1, 1, "a", 0)]);
        let [(loose, first), (direct, second)] = &told[..] else {
            panic!("{told:?}");
        };
        assert_eq!(
            (first, second),
            (&Fault::WidgetInNoField, &Fault::WidgetInNoField)
        );
        assert_eq!((loose.object, loose.at()), (Some(id(4)), None));
        assert_eq!(direct.object, Some(id(2)));
        assert!(direct.at().is_some());
    }
}

/// Each page and each element of its `/Annots` is a unit of work, and each
/// place is kept in the budget's memory: a file that lists one long array
/// from many pages ends with [`Error::Budget`].
#[test]
fn hostile_pages_run_the_budget_out() {
    let annots = format!("[{}]", "3 0 R ".repeat(100));
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (2, "<< /Annots 4 0 R >>"),
        (3, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (4, &annots),
    ]);
    // The field, and a page and its 100 elements ten times.
    let work = 1 + 10 * 101;
    for rules in BOTH {
        let read = |bounds: Bounds| {
            let read = file.read(&[2; 10], rules, bounds);
            read.map(|(form, _)| form.unwrap().placed().len())
        };
        assert_eq!(read(Bounds::DEFAULT.with_work(work)), Ok(1000));
        assert!(matches!(
            read(Bounds::DEFAULT.with_work(work - 1)),
            Err(Error::Budget(BudgetExhausted::Work { .. }))
        ));
        let kept = 1000 * size_of::<crate::Placed>();
        assert!(matches!(
            read(Bounds::DEFAULT.with_memory(kept)),
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
    }
}
