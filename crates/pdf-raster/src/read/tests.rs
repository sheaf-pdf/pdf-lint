//! The rasterizer's reads, each under both rules: what a reference, a chain,
//! an object the file damaged, a value of another type and an array of
//! another length read as.

use std::collections::BTreeMap;

use pdf_objects::{Dict, Object, ObjectId, Resolve, Rules, Unreadable, Why, dict};

use super::*;

/// Objects by number, each of `failing` not reading for its reason.
struct Objects {
    objects: BTreeMap<ObjectId, Object>,
    failing: Vec<(ObjectId, Why)>,
}

impl<'a> Resolve<'a> for &'a Objects {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'a Object>, Unreadable> {
        match self.failing.iter().find(|(failing, _)| *failing == id) {
            Some((_, why)) => Err(Unreadable::new(id, *why, "the entry")),
            None => Ok(self.objects.get(&id)),
        }
    }
}

/// Objects 1 to 5, a chain of references to a number and objects of other
/// types: 1 is `7`, 2 is `1 0 R`, 3 is `2 0 R`, 4 is `/Name`, 5 is `[1 2 3 4]`;
/// 6 is damaged, 8 holds a real, 9 `true`, 10 is `5 0 R`.
fn objects() -> Objects {
    let n = |number: u32| ObjectId::new(number, 0);
    let numbers =
        |values: &[i64]| Object::from(values.iter().map(|&v| Object::from(v)).collect::<Vec<_>>());
    let objects = BTreeMap::from([
        (n(1), Object::from(7_i64)),
        (n(2), Object::from(n(1))),
        (n(3), Object::from(n(2))),
        (n(4), Object::name("Name")),
        (n(5), numbers(&[1, 2, 3, 4])),
        (n(8), Object::from(2.5_f64)),
        (n(9), Object::from(true)),
        (n(10), Object::from(n(5))),
    ]);
    Objects {
        objects,
        failing: vec![(n(6), Why::Damaged), (n(7), Why::Locked)],
    }
}

fn reference(number: u32) -> Object {
    Object::from(ObjectId::new(number, 0))
}

fn array(values: Vec<Object>) -> Object {
    Object::from(values)
}

const BOTH: [Rules; 2] = [Rules::Pdfium, Rules::Iso];

/// One reference is followed under both rules; a chain by ISO's alone; an
/// object the file damaged is none; one behind a password is the error.
#[test]
fn a_value_is_reached_by_one_reference_by_pdfiums_rules_and_its_chain_by_isos() {
    let objects = objects();
    let one = reference(1);
    let chain = reference(3);
    for rules in BOTH {
        let read = direct(&objects, &one, rules).unwrap();
        assert_eq!(read.and_then(Object::as_integer), Some(7), "{rules:?}");
        assert_eq!(direct(&objects, &reference(6), rules).unwrap(), None);
        assert_eq!(direct(&objects, &reference(99), rules).unwrap(), None);
        assert_eq!(direct(&objects, &Object::null(), rules).unwrap(), None);
        let locked = direct(&objects, &reference(7), rules).unwrap_err();
        assert_eq!(locked.why, Why::Locked);
    }
    let pdfium = direct(&objects, &chain, Rules::Pdfium).unwrap();
    assert_eq!(pdfium, None, "a reference to a reference");
    let iso = direct(&objects, &chain, Rules::Iso).unwrap();
    assert_eq!(iso.and_then(Object::as_integer), Some(7));
}

/// An integer by PDFium's rules is `GetIntegerFor`'s: a real cut, `0` for
/// what's no number and for a reference to a reference; by ISO's an integer
/// through its chain, and none for anything else.
#[test]
fn an_integer_is_read_as_each_rules_read_one() {
    let objects = objects();
    let dict = dict! {
        "Real" => Object::from(2.7_f64),
        "Name" => Object::name("N"),
        "Ref" => reference(1),
        "Chain" => reference(3),
        "True" => Object::from(true),
    };
    let read = |key: &[u8], rules| integer(&objects, &dict, key, rules).unwrap();
    assert_eq!(read(b"Real", Rules::Pdfium), Some(2));
    assert_eq!(read(b"Name", Rules::Pdfium), Some(0));
    assert_eq!(read(b"Ref", Rules::Pdfium), Some(7));
    assert_eq!(read(b"Chain", Rules::Pdfium), Some(0));
    assert_eq!(read(b"True", Rules::Pdfium), Some(1));
    assert_eq!(read(b"Absent", Rules::Pdfium), None);
    assert_eq!(read(b"Real", Rules::Iso), None);
    assert_eq!(read(b"Name", Rules::Iso), None);
    assert_eq!(read(b"Ref", Rules::Iso), Some(7));
    assert_eq!(read(b"Chain", Rules::Iso), Some(7));
    assert_eq!(read(b"True", Rules::Iso), None);
}

/// A number by PDFium's rules is `GetFloatFor`'s, `0` for what's no number;
/// by ISO's a number through its chain; one past `f32`'s range is none.
#[test]
fn a_number_is_read_as_each_rules_read_one() {
    let objects = objects();
    let dict = dict! {
        "Real" => reference(8),
        "Name" => Object::name("N"),
        "Chain" => reference(3),
        "Huge" => Object::from(1e300_f64),
    };
    let read = |key: &[u8], rules| number(&objects, &dict, key, rules).unwrap();
    assert_eq!(read(b"Real", Rules::Pdfium), Some(2.5));
    assert_eq!(read(b"Name", Rules::Pdfium), Some(0.0));
    assert_eq!(read(b"Chain", Rules::Pdfium), Some(0.0));
    assert_eq!(read(b"Huge", Rules::Pdfium), None);
    assert_eq!(read(b"Real", Rules::Iso), Some(2.5));
    assert_eq!(read(b"Name", Rules::Iso), None);
    assert_eq!(read(b"Chain", Rules::Iso), Some(7.0));
    assert_eq!(read(b"Huge", Rules::Iso), None);
}

/// A box or a matrix is exactly its numbers under both rules, where the
/// rasterizer took the first of a longer array; by PDFium's rules an
/// element that's no number is `0`, by ISO's the array is none; the array
/// through a chain is read by ISO's rules alone.
#[test]
fn a_box_or_a_matrix_is_exactly_its_numbers() {
    let objects = objects();
    let n = |v: i64| Object::from(v);
    let dict = dict! {
        "Four" => array(vec![n(0), n(1), n(2), n(3)]),
        "Five" => array(vec![n(0), n(1), n(2), n(3), n(4)]),
        "Three" => array(vec![n(0), n(1), n(2)]),
        "Named" => array(vec![n(0), Object::name("x"), n(2), n(3)]),
        "ByRef" => reference(5),
        "Chained" => reference(10),
        "ElementRef" => array(vec![n(0), reference(1), n(2), n(3)]),
    };
    for rules in BOTH {
        let read = |key: &[u8]| numbers::<4, _>(&objects, &dict, key, rules).unwrap();
        assert_eq!(read(b"Four"), Some([0.0, 1.0, 2.0, 3.0]), "{rules:?}");
        assert_eq!(read(b"Five"), None, "{rules:?}");
        assert_eq!(read(b"Three"), None, "{rules:?}");
        assert_eq!(read(b"ByRef"), Some([1.0, 2.0, 3.0, 4.0]), "{rules:?}");
        assert_eq!(read(b"ElementRef"), Some([0.0, 7.0, 2.0, 3.0]));
        assert_eq!(
            numbers::<6, _>(&objects, &dict, b"Four", rules).unwrap(),
            None
        );
    }
    let named = numbers::<4, _>(&objects, &dict, b"Named", Rules::Pdfium).unwrap();
    assert_eq!(named, Some([0.0, 0.0, 2.0, 3.0]));
    assert_eq!(
        numbers::<4, _>(&objects, &dict, b"Named", Rules::Iso).unwrap(),
        None
    );
    let chained = |rules| numbers::<4, _>(&objects, &dict, b"Chained", rules).unwrap();
    assert_eq!(chained(Rules::Pdfium), None);
    assert_eq!(chained(Rules::Iso), Some([1.0, 2.0, 3.0, 4.0]));
}

/// An array of any length by PDFium's rules is read as `GetFloatAt` reads
/// each element, and `N` of them read off it `0` past its end; by ISO's every
/// element is a number, and `N` of them are exactly `N`.
#[test]
fn an_arrays_numbers_are_read_as_each_rules_read_them() {
    let objects = objects();
    let n = |v: i64| Object::from(v);
    let dict = dict! {
        "Three" => array(vec![n(0), n(1), n(2)]),
        "Five" => array(vec![n(0), n(1), n(2), n(3), n(4)]),
        "Named" => array(vec![n(0), Object::name("x")]),
    };
    let floats_of = |key: &[u8], rules| floats(&objects, &dict, key, rules).unwrap();
    assert_eq!(floats_of(b"Named", Rules::Pdfium), Some(vec![0.0, 0.0]));
    assert_eq!(floats_of(b"Named", Rules::Iso), None);
    assert_eq!(floats_of(b"Three", Rules::Iso), Some(vec![0.0, 1.0, 2.0]));
    let four = |key: &[u8], rules| floats_at::<4, _>(&objects, &dict, key, rules).unwrap();
    assert_eq!(four(b"Three", Rules::Pdfium), Some([0.0, 1.0, 2.0, 0.0]));
    assert_eq!(four(b"Five", Rules::Pdfium), Some([0.0, 1.0, 2.0, 3.0]));
    assert_eq!(four(b"Three", Rules::Iso), None);
    assert_eq!(four(b"Five", Rules::Iso), None);
    assert_eq!(four(b"Absent", Rules::Pdfium), None);
}

/// Two booleans by PDFium's rules are each `GetBooleanAt`'s, one written in
/// place, `false` for anything else; by ISO's an array of exactly two
/// booleans through their chains, both `false` where it isn't one.
#[test]
fn two_booleans_are_read_as_each_rules_read_them() {
    let objects = objects();
    let t = Object::from(true);
    let dict = dict! {
        "Both" => array(vec![t.clone(), t.clone()]),
        "ByRef" => array(vec![reference(9), t.clone()]),
        "One" => array(vec![t.clone()]),
        "Three" => array(vec![t.clone(), t.clone(), t.clone()]),
        "Name" => array(vec![Object::name("x"), t.clone()]),
    };
    let read = |key: &[u8], rules| booleans(&objects, &dict, key, rules).unwrap();
    assert_eq!(read(b"Both", Rules::Pdfium), [true, true]);
    assert_eq!(read(b"ByRef", Rules::Pdfium), [false, true]);
    assert_eq!(read(b"One", Rules::Pdfium), [true, false]);
    assert_eq!(read(b"Three", Rules::Pdfium), [true, true]);
    assert_eq!(read(b"Name", Rules::Pdfium), [false, true]);
    assert_eq!(read(b"Absent", Rules::Pdfium), [false, false]);
    assert_eq!(read(b"Both", Rules::Iso), [true, true]);
    assert_eq!(read(b"ByRef", Rules::Iso), [true, true]);
    assert_eq!(read(b"One", Rules::Iso), [false, false]);
    assert_eq!(read(b"Three", Rules::Iso), [false, false]);
    assert_eq!(read(b"Name", Rules::Iso), [false, false]);
}

/// A dictionary by PDFium's rules is `GetDict`'s, through two references and
/// a stream's among them; by ISO's a dictionary through its chain alone.
#[test]
fn a_dictionary_is_read_as_each_rules_read_one() {
    let n = |number: u32| ObjectId::new(number, 0);
    let stream = Object::from(pdf_objects::Stream::new(dict! {}, Vec::new()));
    let objects = Objects {
        objects: BTreeMap::from([
            (n(1), Object::from(dict! { "K" => Object::from(1_i64) })),
            (n(2), Object::from(n(1))),
            (n(3), Object::from(n(2))),
            (n(4), stream),
        ]),
        failing: Vec::new(),
    };
    let holder: Dict = dict! {
        "Two" => reference(2),
        "Three" => reference(3),
        "Stream" => reference(4),
    };
    // Each read as an entry (`dict_for`) and as a value (`dict`) alike.
    let read = |key: &[u8], rules| {
        let entry = dict_for(&objects, &holder, key, rules).unwrap().is_some();
        let value = dict(&objects, holder.get(key).unwrap(), rules)
            .unwrap()
            .is_some();
        assert_eq!(entry, value, "{rules:?}");
        entry
    };
    assert!(read(b"Two", Rules::Pdfium));
    assert!(!read(b"Three", Rules::Pdfium));
    assert!(read(b"Stream", Rules::Pdfium));
    assert!(read(b"Two", Rules::Iso));
    assert!(read(b"Three", Rules::Iso));
    assert!(!read(b"Stream", Rules::Iso));
}
