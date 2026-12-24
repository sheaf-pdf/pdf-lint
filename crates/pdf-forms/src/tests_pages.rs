//! The form read with its document's pages: where its widgets are, by both
//! rules, and what bounds it.

use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::parse::Parser;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable, Why};

use crate::{Error, Fault, FieldFlags, FieldType, FieldValue, Form, FormPage, Quadding};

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
        // More than what's kept of each listing before its field is known.
        let kept = 1000 * 2 * size_of::<crate::Placed>();
        assert!(matches!(
            read(Bounds::DEFAULT.with_memory(kept)),
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
    }
}

type Shown = (String, Option<FieldType>, Option<String>, Vec<bool>);

/// Every field as its full name, its type, its value where that's a string,
/// and whether each of its widgets is adopted.
fn fields(form: &Form<'_>) -> Vec<Shown> {
    (form.fields().iter().enumerate())
        .map(|(index, field)| {
            let value = match field.value.as_deref() {
                Some(FieldValue::Text(text)) => Some(text.clone()),
                _ => None,
            };
            let widgets = field.widgets().iter();
            (
                form.full_name(index).unwrap(),
                field.field_type,
                value,
                widgets.map(|widget| widget.is_adopted()).collect(),
            )
        })
        .collect()
}

/// By PDFium's rules a page's widget in no field `/Fields` reaches becomes
/// one of the field its name names, else of one of its own; by ISO's it's in
/// none. Either way it's told, once.
#[test]
fn a_pages_widget_is_adopted_under_pdfiums_rules_alone() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] /Q 2 >> >>"),
        (2, "<< /Annots [3 0 R 4 0 R 5 0 R 6 0 R 6 0 R] >>"),
        (3, "<< /T (a) /FT /Tx /V (tree) /Subtype /Widget >>"),
        // Of the tree's name, whatever its own entries say; of its own name,
        // one level down; and nameless under a field not in the tree.
        (
            4,
            "<< /T (a) /FT /Ch /V (four) /MaxLen 7 /Subtype /Widget >>",
        ),
        (5, "<< /T (k) /Parent 7 0 R /Subtype /Widget >>"),
        (6, "<< /Parent 8 0 R /FT /Tx /Ff 2 /Subtype /Widget >>"),
        (7, "<< /T (up) /FT /Tx /V (seven) /Kids [9 0 R 5 0 R] >>"),
        (8, "<< /T (bare) /V (eight) >>"),
        (9, "<< /T (sibling) /Parent 7 0 R /Subtype /Widget >>"),
    ]);
    let text = Some(FieldType::Text);
    let field = |name: &str, field_type, value: &str, adopted: &[bool]| {
        (name.into(), field_type, Some(value.into()), adopted.into())
    };

    let (form, told) = file.form(&[2, 2], Rules::Pdfium);
    assert_eq!(
        fields(&form),
        [
            field("a", text, "tree", &[false, true]),
            field("up", text, "seven", &[]),
            field("up.k", text, "seven", &[true]),
            field("bare", text, "eight", &[true]),
        ]
    );
    let one = |page| {
        [
            at(page, 0, "a", 0),
            at(page, 1, "a", 1),
            at(page, 2, "up.k", 0),
            at(page, 3, "bare", 0),
            at(page, 4, "bare", 0),
        ]
    };
    assert_eq!(places(&form), [one(0), one(1)].concat());
    assert_eq!(form.roots(), [0, 1, 3]);
    assert_eq!(
        (form.fields()[1].kids(), form.fields()[2].parent()),
        (&[2][..], Some(1))
    );
    // What a field of the tree inherits, one made here does; the second
    // widget's `/MaxLen` is the field's, which has none; and a nameless
    // widget's flags go with its type.
    let all = form.fields();
    assert!(
        all.iter()
            .all(|field| field.quadding == Some(Quadding::Right))
    );
    assert_eq!(
        (all[0].max_len, all[3].flags),
        (Some(7), FieldFlags::REQUIRED)
    );
    assert!(all[0].widgets()[0].is_merged() && !all[0].widgets()[1].is_merged());
    assert!(all[2].widgets()[0].is_merged() && !all[3].widgets()[0].is_merged());
    let loose = |told: &[(Place, Fault)]| -> Vec<_> {
        let of = |(place, fault): &(Place, Fault)| (place.object.unwrap().number, fault.clone());
        told.iter().map(of).collect()
    };
    let lost = [4, 5, 6].map(|number| (number, Fault::WidgetInNoField));
    assert_eq!(loose(&told), lost);

    let (form, told) = file.form(&[2, 2], Rules::Iso);
    assert_eq!(fields(&form), [field("a", text, "tree", &[false])]);
    assert_eq!(places(&form), [at(0, 0, "a", 0), at(1, 0, "a", 0)]);
    assert_eq!(loose(&told), lost);

    // Read alone, the form has the tree's by both.
    for rules in BOTH {
        let form = Form::read(&file.0, file.dict(1), rules, &mut Budget::default());
        assert_eq!(form.unwrap().unwrap().fields().len(), 1);
    }
}

/// An adopted widget's `/Kids` are read with it: widgets of its field, itself
/// one more where it's a widget; fields where the first is one; and none
/// where the first is no dictionary, though its kids are on the page. A
/// widget a page lists before what makes it one has its place all the same.
#[test]
fn an_adopted_widgets_kids_are_read_with_it() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [] >> >>"),
        (2, "<< /Annots [4 0 R 3 0 R 5 0 R 6 0 R 7 0 R 9 0 R] >>"),
        (
            3,
            "<< /T (m) /FT /Tx /Subtype /Widget /Kids [4 0 R 4 0 R 12 0 R] >>",
        ),
        // No type, of its own or its parent's: only the kid of 3.
        (4, "<< /Subtype /Widget >>"),
        (
            5,
            "<< /T (g) /FT /Tx /Subtype /Widget /Kids [6 0 R 5 0 R] >>",
        ),
        (6, "<< /T (k) /Parent 5 0 R /Subtype /Widget >>"),
        (
            7,
            "<< /T (n) /FT /Tx /Subtype /Widget /Kids [null 8 0 R] >>",
        ),
        (8, "<< /Parent 7 0 R /Subtype /Widget >>"),
        (9, "<< /T (e) /FT /Tx /Subtype /Widget /Kids [] >>"),
        (12, "<< /T (deep) /Parent 3 0 R /Subtype /Widget >>"),
    ]);
    let (form, told) = file.form(&[2], Rules::Pdfium);
    // Each widget the page lists is told, one that's in a field by then too.
    let loose = told
        .iter()
        .filter(|(_, fault)| *fault == Fault::WidgetInNoField);
    let loose: Vec<_> = loose
        .map(|(place, _)| place.object.unwrap().number)
        .collect();
    assert_eq!(loose, [4, 3, 5, 6, 7, 9]);
    let names: Vec<_> = (fields(&form).into_iter())
        .map(|(name, _, _, widgets)| (name, widgets.len()))
        .collect();
    let named = |name: &str, widgets| (name.to_owned(), widgets);
    assert_eq!(
        names,
        [
            named("m", 2),
            named("m.deep", 1),
            named("g", 0),
            named("g.k", 1)
        ]
    );
    let own = &form.fields()[0].widgets()[1];
    assert!(own.is_merged() && own.has_kids());
    let kid = at(0, 3, "g.k", 0);
    assert_eq!(places(&form), [at(0, 0, "m", 0), at(0, 1, "m", 1), kid]);

    let (form, _) = file.form(&[2], Rules::Iso);
    assert!(form.fields().is_empty());
}

/// Two adopted widgets of one name are one field's, as a second of a name
/// the tree has is the first's; but a field of the tree that is none to
/// PDFium, with no type, doesn't take one.
#[test]
fn widgets_of_one_name_are_adopted_into_one_field() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (2, "<< /Annots [4 0 R 5 0 R] >>"),
        (3, "<< /T (a) /V (tree) /Subtype /Widget >>"),
        (4, "<< /T (a) /FT /Tx /V (four) /Subtype /Widget >>"),
        (5, "<< /T (a) /FT /Tx /V (five) /Subtype /Widget >>"),
    ]);
    let (form, _) = file.form(&[2], Rules::Pdfium);
    assert_eq!(
        fields(&form),
        [
            ("a".into(), None, Some("tree".into()), vec![false]),
            (
                "a".into(),
                Some(FieldType::Text),
                Some("four".into()),
                vec![true, true]
            ),
        ]
    );
}

/// With no `/AcroForm`, PDFium's rules make a form of the widgets adopted,
/// with no dictionary; and none where none is, or by ISO's.
#[test]
fn a_file_with_no_form_has_one_of_its_pages_widgets() {
    let file = File::of(&[
        (1, "<< >>"),
        (2, "<< /Annots [3 0 R 4 0 R] >>"),
        (3, "<< /T (a) /FT /Tx /V (v) /Subtype /Widget >>"),
        (4, "<< /T (untyped) /Subtype /Widget >>"),
        (5, "<< /Annots [4 0 R] >>"),
    ]);
    let (form, told) = file.form(&[2], Rules::Pdfium);
    assert_eq!((form.dict(), form.id()), (None, None));
    assert_eq!(places(&form), [at(0, 0, "a", 0)]);
    assert_eq!(told.len(), 2);
    for (page, rules) in [(5, Rules::Pdfium), (2, Rules::Iso), (5, Rules::Iso)] {
        let (form, told) = file.read(&[page], rules, Bounds::DEFAULT).unwrap();
        assert!(form.is_none());
        assert!(
            told.iter()
                .all(|(_, fault)| *fault == Fault::WidgetInNoField)
        );
        assert_eq!(told.len(), if page == 2 { 2 } else { 1 });
    }
}

/// A loop of `/Parent`s ends the climb where it closes, a chain as deep as a
/// field is read is read, and one deeper adopts nothing and is told.
#[test]
fn a_climb_ends_in_a_loop_and_at_its_depth() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [] >> >>"),
        (2, "<< /Annots [3 0 R 5 0 R] >>"),
        (3, "<< /T (a) /FT /Tx /Parent 4 0 R /Subtype /Widget >>"),
        (4, "<< /T (b) /Parent 3 0 R >>"),
        (5, "<< /T (c) /FT /Tx /Parent 5 0 R /Subtype /Widget >>"),
    ]);
    let (form, _) = file.form(&[2], Rules::Pdfium);
    assert_eq!(places(&form), [at(0, 0, "b.a", 0), at(0, 1, "c", 0)]);

    let chain = |widget: &str, above: usize| -> (usize, Vec<Fault>) {
        let written: Vec<String> = (0..=above)
            .map(|level| match level {
                0 => format!("<< {widget} /FT /Tx /Parent 4 0 R /Subtype /Widget >>"),
                _ if level == above => "<< /T (top) >>".into(),
                _ => format!("<< /T (n) /Parent {} 0 R >>", level + 4),
            })
            .collect();
        let mut objects = vec![(1, "<< >>"), (2, "<< /Annots [3 0 R] >>")];
        objects.extend((3..).zip(written.iter().map(String::as_str)));
        let file = File::of(&objects);
        let (form, told) = file.read(&[2], Rules::Pdfium, Bounds::DEFAULT).unwrap();
        let read = form.map_or(0, |form| form.fields().len());
        (read, told.into_iter().map(|(_, fault)| fault).collect())
    };
    let depth = crate::FIELD_DEPTH;
    let refused = vec![Fault::WidgetInNoField, Fault::TooDeep];
    let named = |above| chain("/T (w)", above);
    assert_eq!(named(depth - 1), (depth, vec![Fault::WidgetInNoField]));
    assert_eq!(named(depth), (0, refused.clone()));
    assert_eq!(named(depth + 1), (0, refused.clone()));
    // A nameless one is its parent's widget, a level less.
    let nameless = |above| chain("", above);
    assert_eq!(nameless(depth), (depth, vec![Fault::WidgetInNoField]));
    assert_eq!(nameless(depth + 1), (0, refused));
}

/// What adopting reads and keeps is the budget's: a unit of work for each
/// ancestor of each widget, and the names it looks among by their bytes.
#[test]
fn hostile_adoptions_run_the_budget_out() {
    // Fifty widgets, each under one long chain that gives it no name, so
    // that none is a field and the chain is climbed for each.
    let chain: Vec<String> = (0..20)
        .map(|level| format!("<< /Parent {} 0 R >>", level + 101))
        .collect();
    let kid = "<< /FT /Tx /Parent 100 0 R /Subtype /Widget >>";
    let listed: String = (10..60).map(|number| format!("{number} 0 R ")).collect();
    let annots = format!("<< /Annots [{listed}] >>");
    let mut objects = vec![(1, "<< >>"), (2, annots.as_str())];
    objects.extend((10..60).map(|number| (number, kid)));
    objects.extend((100..).zip(chain.iter().map(String::as_str)));
    let file = File::of(&objects);
    let read = |bounds: Bounds| file.read(&[2], Rules::Pdfium, bounds).map(|_| ());
    assert_eq!(read(Bounds::DEFAULT), Ok(()));
    assert!(matches!(
        read(Bounds::DEFAULT.with_work(50 * 20)),
        Err(Error::Budget(BudgetExhausted::Work { .. }))
    ));

    // A widget whose field kids are each listed twice, twenty levels down:
    // each is read once, not 2^20 times.
    let twice: Vec<String> = (3..23)
        .map(|number| {
            let kid = number + 1;
            format!("<< /T (n) /Subtype /Widget /Kids [{kid} 0 R {kid} 0 R] >>")
        })
        .collect();
    let mut objects = vec![(1, "<< >>"), (2, "<< /Annots [3 0 R] >>")];
    objects.extend((3..).zip(twice.iter().map(String::as_str)));
    objects.push((23, "<< /T (n) /FT /Tx /Subtype /Widget >>"));
    let file = File::of(&objects);
    let read = file.read(&[2], Rules::Pdfium, Bounds::DEFAULT.with_work(200));
    assert_eq!(read.unwrap().0.unwrap().fields().len(), 1);

    // One widget, and a field of a long name with many kids of none.
    let long = "n".repeat(1 << 16);
    let root = format!(
        "<< /T ({long}) /FT /Tx /Kids [{}] >>",
        "<< /T (k) >>".repeat(64)
    );
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R] >> >>"),
        (2, "<< /Annots [4 0 R] >>"),
        (3, &root),
        (4, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
    ]);
    let read = |rules, memory| {
        let read = file.read(&[2], rules, Bounds::DEFAULT.with_memory(memory));
        read.map(|_| ())
    };
    assert_eq!(read(Rules::Iso, 1 << 20), Ok(()));
    assert!(matches!(
        read(Rules::Pdfium, 1 << 20),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));
}

/// A field `/Fields` lists whose parent it doesn't is read under its parent:
/// by PDFium's rules with none of the parent's other kids, which it has once
/// a page lists one, and by ISO's with them all, as they're its fields.
#[test]
fn a_listed_kids_parent_is_read_without_its_other_kids_under_pdfiums_rules() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [4 0 R] >> >>"),
        (2, "<< /Annots [5 0 R 4 0 R] >>"),
        (
            3,
            "<< /T (p) /FT /Tx /V (up) /Parent 6 0 R /Kids [4 0 R 5 0 R] >>",
        ),
        (4, "<< /T (a) /Parent 3 0 R /Subtype /Widget >>"),
        (5, "<< /T (b) /Parent 3 0 R /Subtype /Widget >>"),
        (6, "<< /T (top) /Kids [3 0 R 7 0 R] >>"),
        (7, "<< /T (c) /FT /Tx /Parent 6 0 R >>"),
    ]);
    let named = |pages: &[u32], rules| -> Vec<String> {
        let (form, _) = file.form(pages, rules);
        assert_eq!(form.roots(), [0]);
        assert!(
            form.fields()
                .iter()
                .skip(3)
                .all(|field| field.parent().is_some())
        );
        fields(&form).into_iter().map(|(name, ..)| name).collect()
    };
    let climbed = ["top", "top.p", "top.p.a"];
    assert_eq!(named(&[], Rules::Pdfium), climbed);
    assert_eq!(
        named(&[2], Rules::Pdfium),
        [&climbed[..], &["top.p.b"]].concat()
    );
    let all = [&climbed[..], &["top.p.b", "top.c"]].concat();
    assert_eq!(named(&[], Rules::Iso), all);
    assert_eq!(named(&[2], Rules::Iso), all);
}

/// An ancestor listed too, after its kid or before, is read with its kids; a
/// loop of listed `/Parent`s ends; an entry through a chain of references is
/// read; and one deeper than a field is read is read under what's nearest.
#[test]
fn listed_kids_are_each_read_once() {
    let read = |objects: &[(u32, &str)]| {
        let file = File::of(objects);
        let (form, told) = file.form(&[], Rules::Pdfium);
        let names: Vec<_> = fields(&form).into_iter().map(|(name, ..)| name).collect();
        (
            names,
            told.into_iter().map(|(_, fault)| fault).collect::<Vec<_>>(),
        )
    };
    let kids = [
        (3, "<< /T (p) /FT /Tx /Parent 6 0 R /Kids [4 0 R 5 0 R] >>"),
        (4, "<< /T (a) /Parent 3 0 R >>"),
        (5, "<< /T (b) /Parent 3 0 R >>"),
        (6, "<< /T (top) /Kids [] >>"),
        (7, "8 0 R"),
        (8, "4 0 R"),
    ];
    for listed in ["4 0 R 3 0 R", "3 0 R 4 0 R", "7 0 R 5 0 R 3 0 R 3 0 R"] {
        let form = format!("<< /AcroForm << /Fields [{listed}] >> >>");
        let mut objects = vec![(1, form.as_str())];
        objects.extend(kids);
        let names = ["top", "top.p", "top.p.a", "top.p.b"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(read(&objects), (names, vec![]), "{listed}");
    }

    // Through the chain alone, no other entry reaching it.
    let mut objects = vec![(1, "<< /AcroForm << /Fields [7 0 R] >> >>")];
    objects.extend(kids);
    let names = ["top", "top.p", "top.p.a"].map(str::to_owned).to_vec();
    assert_eq!(read(&objects), (names, vec![]));

    let (names, _) = read(&[
        (1, "<< /AcroForm << /Fields [3 0 R 4 0 R] >> >>"),
        (3, "<< /T (x) /FT /Tx /Parent 4 0 R >>"),
        (4, "<< /T (y) /FT /Tx /Parent 3 0 R >>"),
    ]);
    assert_eq!(names, ["x", "x.y"].map(str::to_owned));

    let depth = crate::FIELD_DEPTH as u32;
    let chain: Vec<String> = (3..3 + depth + 5)
        .map(|number| format!("<< /T (n{number}) /FT /Tx /Parent {} 0 R >>", number + 1))
        .collect();
    let mut objects = vec![(1, "<< /AcroForm << /Fields [3 0 R] >> >>")];
    objects.extend((3..).zip(chain.iter().map(String::as_str)));
    let (names, told) = read(&objects);
    assert_eq!((names.len(), told), (depth as usize, vec![]));
    assert!(names.last().unwrap().ends_with("n4.n3"));
}

/// A nameless widget `/Fields` lists is its parent's by PDFium's rules,
/// whatever kids are listed beside it, and the first that has a type gives it
/// to a parent with none; by ISO's one beside a named kid is a field.
#[test]
fn a_listed_nameless_widget_is_its_parents_under_pdfiums_rules() {
    for (listed, first) in [
        ("4 0 R 5 0 R 6 0 R 7 0 R", 1),
        ("6 0 R 7 0 R 5 0 R 4 0 R", 0),
    ] {
        let form = format!("<< /AcroForm << /Fields [{listed}] >> >>");
        let file = File::of(&[
            (1, &form),
            (3, "<< /T (p) /V (up) >>"),
            (4, "<< /T (a) /FT /Tx /Parent 3 0 R >>"),
            (5, "<< /Parent 3 0 R /Subtype /Widget >>"),
            (6, "<< /Parent 3 0 R /FT /Ch /Ff 131072 /Subtype /Widget >>"),
            (7, "<< /Parent 3 0 R /FT /Tx /Subtype /Widget >>"),
        ]);
        let (form, _) = file.form(&[], Rules::Pdfium);
        let names: Vec<_> = fields(&form).into_iter().map(|(name, ..)| name).collect();
        assert_eq!(names, ["p", "p.a"].map(str::to_owned));
        let parent = &form.fields()[0];
        assert_eq!(parent.field_type, Some(FieldType::Choice));
        assert_eq!(parent.flags, FieldFlags::COMBO);
        assert_eq!(parent.widgets().len(), 3);
        assert_eq!(parent.widgets()[first].id(), Some(id(6)));

        let (form, _) = file.form(&[], Rules::Iso);
        assert_eq!(form.fields().len(), 5);
        assert_eq!(form.fields()[0].field_type, None);
    }

    // The first gives it though it's no type there is.
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [4 0 R 5 0 R] >> >>"),
        (3, "<< /T (p) >>"),
        (4, "<< /Parent 3 0 R /FT /Zz /Subtype /Widget >>"),
        (5, "<< /Parent 3 0 R /FT /Tx /Subtype /Widget >>"),
    ]);
    let (form, _) = file.form(&[], Rules::Pdfium);
    assert_eq!(form.fields()[0].field_type, None);
}

/// Objects, some of which don't read, each for the reason beside it.
#[derive(Clone, Copy)]
struct Unreads<'m>(&'m File, &'m [(u32, Why)]);

impl<'m> Resolve<'m> for Unreads<'m> {
    fn resolve(&self, at: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
        match self.1.iter().find(|(number, _)| id(*number) == at) {
            Some(&(_, why)) => Err(Unreadable::new(at, why, format!("{at} R doesn't read"))),
            None => Ok(self.0.0.get(&at)),
        }
    }
}

/// An annotation that doesn't read, a page's whole `/Annots`, or what makes a
/// widget a field's, leaves the form, the other annotations and the other
/// pages as they are, and is told where the page names it; but behind a
/// password, or where the source gives no bytes, it's the call's error.
#[test]
fn an_annotation_that_doesnt_read_leaves_the_form() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [5 0 R] >> >>"),
        (2, "<< /Annots [7 0 R 5 0 R 8 0 R 6 0 R] >>"),
        (3, "<< /Annots 10 0 R >>"),
        (4, "<< /Annots [5 0 R] >>"),
        (5, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (6, "<< /T (b) /FT /Tx /Subtype /Widget >>"),
        (7, "<< /Subtype /Text >>"),
        (8, "<< /T (c) /FT /Tx /Subtype /Widget /Parent 9 0 R >>"),
        (9, "<< /T (up) >>"),
        (10, "[6 0 R]"),
    ]);
    let read = |unread: &[(u32, Why)], rules| {
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let pages = [2, 3, 4].into_iter().enumerate();
        let on = pages.map(|(index, page)| FormPage::new(index, file.dict(page), Some(id(page))));
        let budget = &mut Budget::default();
        let form = Form::read_on(
            Unreads(&file, unread),
            file.dict(1),
            on,
            rules,
            budget,
            &mut told,
        )?;
        let form = form.expect("a form");
        told.retain(|(_, fault)| *fault != Fault::WidgetInNoField);
        let told: Vec<_> = (told.into_iter())
            .map(|(place, fault)| match fault {
                Fault::AnnotUnread(unread) => (place.object, unread.id, unread.why),
                other => panic!("{other:?}"),
            })
            .collect();
        Ok::<_, Error>((places(&form), told))
    };
    for why in [
        Why::Damaged,
        Why::Limit,
        Why::Bounds,
        Why::Capped,
        Why::Filter,
        Why::Detached,
    ] {
        let unread = [(7, why), (9, why), (10, why)];
        let (iso, told) = read(&unread, Rules::Iso).unwrap();
        assert_eq!(iso, [at(0, 1, "a", 0), at(2, 0, "a", 0)], "{why:?}");
        // What's damaged is no object, by the read triage, and is told where
        // the page's annotations are read.
        let of = |page: u32, number: u32| (Some(id(page)), id(number), why);
        if why == Why::Damaged {
            assert_eq!(told, []);
        } else {
            assert_eq!(told, [of(2, 7), of(3, 10)], "{why:?}");
        }

        let (pdfium, told) = read(&unread, Rules::Pdfium).unwrap();
        let adopted = |name: &str| pdfium.iter().any(|(_, _, held, _)| held == name);
        assert!(adopted("a") && adopted("b"), "{why:?}: {pdfium:?}");
        if why != Why::Damaged {
            assert_eq!(told, [of(2, 7), of(2, 9), of(3, 10)], "{why:?}");
            assert!(!adopted("up.c") && !adopted("c"), "{why:?}: {pdfium:?}");
        }
    }
    for why in [Why::Locked, Why::Source] {
        for number in [7, 10] {
            for rules in BOTH {
                let Err(Error::Unreadable(unread)) = read(&[(number, why)], rules) else {
                    panic!("{why:?} is the call's");
                };
                assert_eq!((unread.id, unread.why), (id(number), why));
            }
        }
    }
}

/// A widget adopted into a field of the tree is told from one whose field a
/// page made: `/Fields` reaches the first's field, and neither the second's
/// nor a `/Parent` above it that only it led to.
#[test]
fn a_field_a_page_made_is_told_from_the_trees() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [6 0 R 10 0 R] >> >>"),
        (2, "<< /Annots [6 0 R 8 0 R 9 0 R 11 0 R 12 0 R] >>"),
        (6, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (8, "<< /T (a) /FT /Tx /Subtype /Widget >>"),
        (9, "<< /T (b) /FT /Tx /Subtype /Widget >>"),
        (
            10,
            "<< /T (up) /FT /Tx /Kids [<< /T (kid) /Subtype /Widget >>] >>",
        ),
        (11, "<< /T (own) /Subtype /Widget /Parent 10 0 R >>"),
        (12, "<< /T (d) /FT /Tx /Subtype /Widget /Parent 13 0 R >>"),
        (13, "<< /T (new) >>"),
    ]);
    let (form, _) = file.form(&[2], Rules::Pdfium);
    let mut said: Vec<_> = (0..form.fields().len())
        .map(|index| {
            let field = &form.fields()[index];
            let widgets = field.widgets().iter().map(|widget| widget.is_adopted());
            (
                form.full_name(index).unwrap(),
                field.is_adopted(),
                widgets.collect::<Vec<_>>(),
            )
        })
        .collect();
    said.sort();
    let of = |name: &str, field, widgets: &[bool]| (name.to_owned(), field, widgets.to_vec());
    assert_eq!(
        said,
        [
            of("a", false, &[false, true]),
            of("b", true, &[true]),
            of("new", true, &[]),
            of("new.d", true, &[true]),
            of("up", false, &[]),
            of("up.kid", false, &[false]),
            of("up.own", true, &[true]),
        ]
    );
    let (form, _) = file.form(&[2], Rules::Iso);
    assert!(form.fields().iter().all(|field| !field.is_adopted()));
}

/// Fields that share one `/Kids` array: its kids are the first's, as each is
/// read once, but one written in place is each field's; the others are told
/// once each, not for every kid; and the array is read once however many
/// have it, in the tree and among a page's widgets.
#[test]
fn a_kids_array_many_fields_share_is_read_once() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [3 0 R 4 0 R] >> >>"),
        (2, "<< /Annots [6 0 R] >>"),
        (3, "<< /T (a) /FT /Tx /Kids 5 0 R >>"),
        (4, "<< /T (b) /FT /Tx /Kids 5 0 R >>"),
        (5, "[6 0 R << /Subtype /Widget >> 7 0 R null 9 0 R]"),
        (6, "<< /Subtype /Widget >>"),
        (7, "<< /Subtype /Widget >>"),
    ]);
    for rules in BOTH {
        let (form, told) = file.form(&[2], rules);
        let widgets = |field: usize| form.fields()[field].widgets().len();
        assert_eq!((widgets(0), widgets(1)), (3, 1));
        assert_eq!(places(&form), [at(0, 0, "a", 0)]);
        let shared = told.iter().filter(|(_, fault)| *fault == Fault::KidsShared);
        let shared: Vec<_> = shared.map(|(place, _)| place.object).collect();
        assert_eq!(shared, [Some(id(4))]);
        assert!(!told.iter().any(|(_, f)| matches!(f, Fault::FieldLoop(_))));
    }

    // Three hundred fields over one array of as many kids, which `/Fields`
    // lists or a page does.
    const MANY: u32 = 300;
    let refs = |from: u32| -> String { (from..from + MANY).map(|n| format!("{n} 0 R ")).collect() };
    let kids = format!("[{}]", refs(1000));
    let (listed, paged) = (
        format!("<< /AcroForm << /Fields [{}] >> >>", refs(10)),
        format!("<< /Annots [{}] >>", refs(10)),
    );
    for kid in [
        "<< /Subtype /Widget >>",
        "<< /T (k) /FT /Tx /Subtype /Widget >>",
    ] {
        let fields: Vec<_> = (0..MANY)
            .map(|n| format!("<< /T (f{n}) /FT /Tx /Subtype /Widget /Kids 3 0 R >>"))
            .collect();
        for (catalog, page) in [(listed.as_str(), "<< >>"), ("<< >>", paged.as_str())] {
            let mut objects = vec![(1, catalog), (2, page), (3, kids.as_str())];
            objects.extend((10..).zip(fields.iter().map(String::as_str)));
            objects.extend((1000..1000 + MANY).map(|n| (n, kid)));
            let file = File::of(&objects);
            let work = u64::from(MANY) * 20;
            for rules in BOTH {
                let read = file.read(&[2], rules, Bounds::DEFAULT.with_work(work));
                let (form, told) = read.unwrap();
                if page == "<< >>" {
                    let shared = told.iter().filter(|(_, fault)| *fault == Fault::KidsShared);
                    assert_eq!(shared.count(), MANY as usize - 1);
                    assert!(form.unwrap().fields().len() >= MANY as usize);
                }
            }
        }
    }
}

/// A form read with one page finds what one read with more does of that page,
/// though it looks for that page's widgets alone.
#[test]
fn one_page_alone_has_the_places_it_has_among_others() {
    let file = File::of(&[
        (1, "<< /AcroForm << /Fields [5 0 R 9 0 R] >> >>"),
        (2, "<< /Annots [7 0 R 8 0 R 9 0 R 7 0 R] >>"),
        (3, "<< /Annots [7 0 R 10 0 R 11 0 R 6 0 R] >>"),
        (4, "<< >>"),
        (5, "<< /T (a) /FT /Tx /Kids [6 0 R 7 0 R] >>"),
        (6, "<< /Parent 5 0 R /Subtype /Widget >>"),
        (7, "<< /Parent 5 0 R /Subtype /Widget >>"),
        (8, "<< /Subtype /Text >>"),
        (9, "<< /T (b) /FT /Tx /Subtype /Widget >>"),
        // In no field: one of its own, and one that joins `a`, with a widget
        // of `a`'s among its kids.
        (10, "<< /T (c) /FT /Tx /Subtype /Widget >>"),
        (11, "<< /T (a) /FT /Tx /Kids [6 0 R 12 0 R] >>"),
        (12, "<< /Subtype /Widget >>"),
        (13, "<< /Annots [11 0 R 12 0 R 6 0 R] >>"),
        (
            14,
            "<< /T (a) /FT /Tx /Subtype /Widget /Kids [6 0 R 12 0 R] >>",
        ),
        (15, "<< /Annots [14 0 R 12 0 R 6 0 R] >>"),
    ]);
    for rules in BOTH {
        for page in [2, 3, 13, 15] {
            let (alone, told) = file.form(&[page], rules);
            let (among, told_among) = file.form(&[page, 4], rules);
            assert_eq!(places(&alone), places(&among), "{page}");
            assert_eq!(fields(&alone), fields(&among), "{page}");
            assert_eq!(told, told_among, "{page}");
            assert!(!places(&alone).is_empty());
        }
    }
}
