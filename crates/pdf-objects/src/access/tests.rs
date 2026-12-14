use std::collections::BTreeMap;
use std::fmt::Debug;

use super::*;
use crate::dict;
use crate::parse::Parser;

/// A store whose objects each read, or don't, as a test sets.
struct MixedStore {
    objects: BTreeMap<ObjectId, Object>,
    errors: BTreeMap<ObjectId, Why>,
}

impl<'o> Resolve<'o> for &'o MixedStore {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        if let Some(&why) = self.errors.get(&id) {
            return Err(Unreadable::new(id, why, "unreadable test object"));
        }
        Ok(self.objects.get(&id))
    }
}

/// The object that holds [`entries`]' dictionary.
const D: ObjectId = ObjectId::new(50, 0);

fn id(n: u32) -> ObjectId {
    ObjectId::new(n, 0)
}

/// A chain of `n` references from object `first` on, to the integer 9: object `first` holds
/// a reference to `first + 1`, and so on, the last the integer. A value `first 0 R` passes
/// `n` references to it.
fn chain(objects: &mut BTreeMap<ObjectId, Object>, first: u32, n: u32) {
    for i in 0..n - 1 {
        objects.insert(id(first + i), Object::reference(first + i + 1));
    }
    objects.insert(id(first + n - 1), Object::from(9));
}

/// Every class of value the accessors read, each at its own number: an integer and the
/// references to it, a real, the booleans, `null`, numbers past 32 bits and past an `f32`'s
/// exact range, a name, strings, objects that don't read, a loop, a chain past [`HOPS`] and one
/// of [`HOPS`] exactly, a stream, a dictionary and an array.
fn store() -> MixedStore {
    let mut objects = BTreeMap::from([
        (id(1), Object::from(7)),
        (id(2), Object::reference(1)),
        (id(3), Object::reference(2)),
        (id(4), Object::from(3.9_f64)),
        (id(5), Object::from(true)),
        (id(6), Object::null()),
        (id(7), Object::from(i64::from(u32::MAX))),
        (id(8), Object::name("Hi")),
        (id(9), Object::bytes(b"text".as_slice())),
        (id(13), Object::reference(14)),
        (id(14), Object::reference(13)),
        (
            id(15),
            Object::from(Stream::new(dict! { "K" => 42 }, b"payload".to_vec())),
        ),
        (id(16), Object::from(dict! { "K" => 42 })),
        (
            id(17),
            Object::from(vec![
                Object::from(1),
                Object::from(2),
                Object::from(3),
                Object::from(4),
            ]),
        ),
        (
            id(18),
            Object::new(Value::String(Str::encrypted(*b"cipher"), None)),
        ),
        (id(19), Object::from(1e10_f64)),
        (id(20), Object::from(1_i64 << 33)),
        (id(22), Object::from(16_777_217.0_f64)),
        (id(30), Object::reference(8)),
        (id(31), Object::reference(9)),
        (id(32), Object::reference(17)),
        (id(33), Object::reference(16)),
        (id(34), Object::reference(33)),
        (id(40), Object::reference(40)),
    ]);
    chain(&mut objects, 100, 41);
    chain(&mut objects, 200, HOPS as u32);
    chain(&mut objects, 300, HOPS as u32 + 1);
    MixedStore {
        objects,
        errors: BTreeMap::from([
            (id(10), Why::Damaged),
            (id(11), Why::Locked),
            (id(12), Why::Filter),
        ]),
    }
}

/// The dictionary the accessors read, object [`D`], parsed so that each value has its place.
fn entries() -> Object {
    let text = b"<< /Int 7 /OneHop 1 0 R /Chained 2 0 R /Chained2 3 0 R /Real 3.9 /RealRef 4 0 R \
        /True true /TrueRef 5 0 R /False false /Null null /NullRef 6 0 R /Wrap32 7 0 R \
        /Past32 20 0 R /PastI32Real 19 0 R /PastF32 22 0 R /Name /Hi /NameRef 8 0 R \
        /NameChained 30 0 R /String (text) /StringRef 9 0 R /StringChained 31 0 R \
        /Dangling 99 0 R /Damaged 10 0 R /Locked 11 0 R /Filtered 12 0 R /Loop 13 0 R \
        /SelfLoop 40 0 R /Long 100 0 R /Hops 200 0 R /PastHops 300 0 R /Stream 15 0 R \
        /Dict 16 0 R /DictChained 34 0 R /Array 17 0 R /ArrayChained 32 0 R \
        /Box [0 0 100 1 0 R] /BoxChain [0 0 100 2 0 R] /BoxName [0 0 /N 100] \
        /BoxNull [0 0 null 100] /BoxDangling [0 0 99 0 R 100] /BoxShort [0 0 100] \
        /BoxLong [0 0 100 100 5] /BoxRef 17 0 R /BoxF32 [0 0 16777217.0 1] \
        /Matrix [1 0 0 1 10 20] >>";
    Parser::at(text, 0).value(&mut ()).unwrap()
}

/// Reads with `read` twice, with no sink and with one: the same answer, and what the sink was
/// told.
fn both<T: PartialEq + Debug>(
    read: impl Fn(&mut dyn Sink<Fault>) -> Result<T, Unreadable>,
) -> (Result<T, Why>, Vec<(Place, Fault)>) {
    let mut faults = Vec::new();
    let told = read(&mut faults);
    let silent = read(&mut ());
    assert_eq!(told, silent, "the same answer with a sink as without");
    (told.map_err(|unreadable| unreadable.why), faults)
}

/// Each fault's kind, in order.
fn kinds(faults: &[(Place, Fault)]) -> Vec<FaultKind> {
    faults.iter().map(|(_, fault)| fault.kind()).collect()
}

use FaultKind::{Chained, Damaged, Loop, OutOfRange, StreamAsDict, WrongType};

/// Each key's answer under each rules, and the kinds of fault told.
type Row<T> = (&'static str, Result<T, Why>, &'static [FaultKind]);

fn check<T: PartialEq + Debug>(
    rules: Rules,
    rows: &[Row<T>],
    read: impl Fn(&[u8], &mut dyn Sink<Fault>) -> Result<T, Unreadable>,
) {
    for (key, answer, told) in rows {
        let (got, faults) = both(|sink| read(key.as_bytes(), sink));
        assert_eq!(&got, answer, "{key} under {rules:?}");
        assert_eq!(kinds(&faults), *told, "{key} under {rules:?}: {faults:?}");
    }
}

#[test]
fn integer_for_reads_each_class_by_each_rules() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let read = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            integer_for_with(store, d, Some(D), key, -1, rules, sink)
        }
    };
    let iso: &[Row<i32>] = &[
        ("Int", Ok(7), &[]),
        ("OneHop", Ok(7), &[]),
        ("Chained", Ok(7), &[]),
        ("Chained2", Ok(7), &[]),
        ("Hops", Ok(9), &[]),
        ("PastHops", Err(Why::Capped), &[]),
        ("Long", Err(Why::Capped), &[]),
        ("Loop", Ok(-1), &[Loop]),
        ("SelfLoop", Ok(-1), &[Loop]),
        ("Real", Ok(-1), &[WrongType]),
        ("RealRef", Ok(-1), &[WrongType]),
        ("True", Ok(-1), &[WrongType]),
        ("False", Ok(-1), &[WrongType]),
        ("Null", Ok(-1), &[]),
        ("NullRef", Ok(-1), &[]),
        ("Wrap32", Ok(-1), &[OutOfRange]),
        ("Past32", Ok(-1), &[OutOfRange]),
        ("Name", Ok(-1), &[WrongType]),
        ("String", Ok(-1), &[WrongType]),
        ("Dangling", Ok(-1), &[]),
        ("Damaged", Ok(-1), &[Damaged]),
        ("Locked", Err(Why::Locked), &[]),
        ("Filtered", Err(Why::Filter), &[]),
        ("Missing", Ok(-1), &[]),
    ];
    check(Rules::Iso, iso, read(Rules::Iso));
    let pdfium: &[Row<i32>] = &[
        ("Int", Ok(7), &[]),
        ("OneHop", Ok(7), &[]),
        ("Chained", Ok(0), &[Chained]),
        ("Chained2", Ok(0), &[Chained]),
        ("Hops", Ok(0), &[Chained]),
        ("Long", Ok(0), &[Chained]),
        ("Loop", Ok(0), &[Chained]),
        ("SelfLoop", Ok(0), &[Chained]),
        ("Real", Ok(3), &[WrongType]),
        ("RealRef", Ok(3), &[WrongType]),
        ("True", Ok(1), &[WrongType]),
        ("TrueRef", Ok(1), &[WrongType]),
        ("False", Ok(0), &[WrongType]),
        // A `null`, held or reached, is no value, as a reference to nothing is: untold.
        ("Null", Ok(0), &[]),
        ("NullRef", Ok(0), &[]),
        ("Wrap32", Ok(-1), &[OutOfRange]),
        ("Past32", Ok(0), &[OutOfRange]),
        ("PastI32Real", Ok(i32::MAX), &[WrongType]),
        ("PastF32", Ok(16_777_216), &[WrongType]),
        ("Name", Ok(0), &[WrongType]),
        ("String", Ok(0), &[WrongType]),
        ("Dangling", Ok(0), &[]),
        ("Damaged", Ok(0), &[Damaged]),
        ("Locked", Err(Why::Locked), &[]),
        ("Filtered", Err(Why::Filter), &[]),
        ("Missing", Ok(-1), &[]),
    ];
    check(Rules::Pdfium, pdfium, read(Rules::Pdfium));
}

#[test]
fn the_other_numbers_read_each_class_by_each_rules() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let i64s = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            i64_for_with(store, d, Some(D), key, rules, sink)
        }
    };
    check(
        Rules::Iso,
        &[
            ("Past32", Ok(Some(1 << 33)), &[]),
            ("Wrap32", Ok(Some(i64::from(u32::MAX))), &[]),
            ("Chained2", Ok(Some(7)), &[]),
            ("Real", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Loop", Ok(None), &[Loop]),
            ("Long", Err(Why::Capped), &[]),
            ("Missing", Ok(None), &[]),
        ],
        i64s(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Past32", Ok(Some(0)), &[OutOfRange]),
            ("Wrap32", Ok(Some(-1)), &[OutOfRange]),
            ("Chained", Ok(Some(0)), &[Chained]),
            ("Real", Ok(Some(3)), &[WrongType]),
            ("Null", Ok(Some(0)), &[]),
            ("Missing", Ok(None), &[]),
        ],
        i64s(Rules::Pdfium),
    );

    let numbers = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            number_for_with(store, d, Some(D), key, rules, sink)
        }
    };
    check(
        Rules::Iso,
        &[
            ("Int", Ok(Some(7.0)), &[]),
            ("Chained2", Ok(Some(7.0)), &[]),
            ("Real", Ok(Some(3.9)), &[]),
            ("PastF32", Ok(Some(16_777_217.0)), &[]),
            ("Past32", Ok(Some(8_589_934_592.0)), &[]),
            ("True", Ok(None), &[WrongType]),
            ("Name", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Dangling", Ok(None), &[]),
            ("Damaged", Ok(None), &[Damaged]),
            ("Loop", Ok(None), &[Loop]),
            ("PastHops", Err(Why::Capped), &[]),
        ],
        numbers(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Int", Ok(Some(7.0)), &[]),
            ("OneHop", Ok(Some(7.0)), &[]),
            ("Chained", Ok(None), &[Chained]),
            ("Real", Ok(Some(f64::from(3.9_f32))), &[]),
            ("PastF32", Ok(Some(16_777_216.0)), &[]),
            ("Wrap32", Ok(Some(f64::from(u32::MAX as f32))), &[]),
            ("Past32", Ok(Some(0.0)), &[]),
            ("True", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Dangling", Ok(None), &[]),
        ],
        numbers(Rules::Pdfium),
    );

    let floats = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            f32_for_with(store, d, Some(D), key, -2.0, rules, sink)
        }
    };
    check(
        Rules::Iso,
        &[
            ("Real", Ok(3.9), &[]),
            ("Chained", Ok(7.0), &[]),
            ("Null", Ok(-2.0), &[]),
            ("Name", Ok(-2.0), &[WrongType]),
            ("Missing", Ok(-2.0), &[]),
        ],
        floats(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Real", Ok(3.9), &[]),
            ("Chained", Ok(0.0), &[Chained]),
            ("Null", Ok(0.0), &[]),
            ("Name", Ok(0.0), &[WrongType]),
            ("True", Ok(0.0), &[WrongType]),
            ("Dangling", Ok(0.0), &[]),
            ("Damaged", Ok(0.0), &[Damaged]),
            ("Missing", Ok(-2.0), &[]),
        ],
        floats(Rules::Pdfium),
    );
}

#[test]
fn a_boolean_and_a_name_are_read_in_place_by_pdfiums_rules() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let bools = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            bool_for_with(store, d, Some(D), key, rules, sink)
        }
    };
    check(
        Rules::Iso,
        &[
            ("True", Ok(Some(true)), &[]),
            ("False", Ok(Some(false)), &[]),
            ("TrueRef", Ok(Some(true)), &[]),
            ("Int", Ok(None), &[WrongType]),
            ("NullRef", Ok(None), &[]),
            ("Dangling", Ok(None), &[]),
            ("Loop", Ok(None), &[Loop]),
            ("Missing", Ok(None), &[]),
        ],
        bools(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("True", Ok(Some(true)), &[]),
            ("False", Ok(Some(false)), &[]),
            ("TrueRef", Ok(None), &[WrongType]),
            ("Int", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("NullRef", Ok(None), &[WrongType]),
            ("Dangling", Ok(None), &[WrongType]),
            ("Damaged", Ok(None), &[WrongType]),
            ("Missing", Ok(None), &[]),
        ],
        bools(Rules::Pdfium),
    );

    let names = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            name_for_with(store, d, Some(D), key, rules, sink)
        }
    };
    let hi: Result<Option<&[u8]>, Why> = Ok(Some(b"Hi"));
    check(
        Rules::Iso,
        &[
            ("Name", hi, &[]),
            ("NameRef", hi, &[]),
            ("NameChained", hi, &[]),
            ("String", Ok(None), &[WrongType]),
            ("Int", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Loop", Ok(None), &[Loop]),
            ("Missing", Ok(None), &[]),
        ],
        names(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Name", hi, &[]),
            ("NameRef", Ok(None), &[WrongType]),
            ("NameChained", Ok(None), &[WrongType]),
            ("String", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Missing", Ok(None), &[]),
        ],
        names(Rules::Pdfium),
    );
}

#[test]
fn a_byte_string_is_a_numbers_text_by_pdfiums_rules() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let strings = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            byte_string_for_with(store, d, Some(D), key, rules, sink)
        }
    };
    let made = |text: &str| -> Result<Option<Cow<'static, [u8]>>, Why> {
        Ok(Some(Cow::Owned(text.as_bytes().to_vec())))
    };
    check(
        Rules::Iso,
        &[
            ("Name", made("Hi"), &[]),
            ("NameChained", made("Hi"), &[]),
            ("String", made("text"), &[]),
            ("StringChained", made("text"), &[]),
            ("Int", Ok(None), &[WrongType]),
            ("True", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Locked", Err(Why::Locked), &[]),
            ("Missing", Ok(None), &[]),
        ],
        strings(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Name", made("Hi"), &[]),
            ("NameRef", made("Hi"), &[]),
            ("NameChained", Ok(None), &[Chained]),
            ("String", made("text"), &[]),
            ("StringRef", made("text"), &[]),
            ("Int", made("7"), &[WrongType]),
            ("Wrap32", made("-1"), &[WrongType]),
            ("Past32", made("0"), &[WrongType]),
            ("Real", made("3.9"), &[WrongType]),
            ("True", made("true"), &[WrongType]),
            ("False", made("false"), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Dict", Ok(None), &[WrongType]),
            ("Missing", Ok(None), &[]),
        ],
        strings(Rules::Pdfium),
    );
    // What's written is borrowed; what's made is owned.
    let name = byte_string_for_with(store, d, None, b"Name", Rules::Pdfium, &mut ()).unwrap();
    assert!(matches!(name, Some(Cow::Borrowed(b"Hi"))));
    let real = byte_string_for_with(store, d, None, b"Real", Rules::Pdfium, &mut ()).unwrap();
    assert!(matches!(real, Some(Cow::Owned(_))));
}

#[test]
fn a_text_string_is_a_string_by_isos_rules_and_a_name_too_by_pdfiums() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let texts = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            string_for_with(store, d, Some(D), key, rules, sink)
        }
    };
    let text: Result<Option<&[u8]>, Why> = Ok(Some(b"text"));
    check(
        Rules::Iso,
        &[
            ("String", text, &[]),
            ("StringRef", text, &[]),
            ("StringChained", text, &[]),
            ("Name", Ok(None), &[WrongType]),
            ("Int", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Damaged", Ok(None), &[Damaged]),
            ("Loop", Ok(None), &[Loop]),
            ("Locked", Err(Why::Locked), &[]),
            ("Missing", Ok(None), &[]),
        ],
        texts(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("String", text, &[]),
            ("StringRef", text, &[]),
            ("StringChained", Ok(None), &[Chained]),
            ("Name", Ok(Some(b"Hi")), &[]),
            ("NameRef", Ok(Some(b"Hi")), &[]),
            ("Int", Ok(None), &[WrongType]),
            ("Real", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Dangling", Ok(None), &[]),
            ("Missing", Ok(None), &[]),
        ],
        texts(Rules::Pdfium),
    );
}

/// A read of a dictionary's entry that gives what doesn't read.
type Locked = fn(&MixedStore, &Dict, &[u8], Rules) -> Option<Unreadable>;

#[test]
fn an_encrypted_string_is_locked_and_its_error_names_its_key() {
    let store = &store();
    let entries = dict! {
        "Secret" => Object::new(Value::String(Str::encrypted(*b"cipher"), None)),
        "SecretRef" => Object::reference(18),
    };
    for rules in [Rules::Iso, Rules::Pdfium] {
        let reads: [Locked; 2] = [
            |s, d, key, rules| byte_string_for_with(s, d, Some(D), key, rules, &mut ()).err(),
            |s, d, key, rules| string_for_with(s, d, Some(D), key, rules, &mut ()).err(),
        ];
        for read in reads {
            let direct = read(store, &entries, b"Secret", rules).unwrap();
            assert_eq!(direct.why, Why::Locked);
            assert_eq!(direct.id, D);
            assert_eq!(
                &*direct.message,
                "50 0 R holds /Secret as ciphertext: it takes a password"
            );
            let held = read(store, &entries, b"SecretRef", rules).unwrap();
            assert_eq!(held.id, id(18));
            assert_eq!(
                &*held.message,
                "18 0 R holds /SecretRef as ciphertext: it takes a password"
            );
        }
        // A string written in a dictionary whose object isn't named names no object.
        let unnamed = byte_string_for_with(store, &entries, None, b"Secret", rules, &mut ());
        let unnamed = unnamed.unwrap_err();
        assert_eq!(
            (unnamed.why, unnamed.id),
            (Why::Locked, ObjectId::new(0, 0))
        );
        assert_eq!(
            &*unnamed.message,
            "an object not named holds /Secret as ciphertext: it takes a password"
        );
        let value = Object::reference(18);
        let of = string_of_with(store, &value, None, rules, &mut ()).unwrap_err();
        assert_eq!(
            &*of.message,
            "18 0 R holds a string as ciphertext: it takes a password"
        );
        let unowned = Object::new(Value::String(Str::encrypted(*b"cipher"), None));
        let of = byte_string_of_with(store, &unowned, None, rules, &mut ()).unwrap_err();
        assert_eq!(of.id, ObjectId::new(0, 0));
    }
}

#[test]
fn dictionaries_arrays_and_streams_read_each_class_by_each_rules() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let k42 = Some(Value::Integer(42));
    let dicts = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            Ok(dict_for_with(store, d, Some(D), key, rules, sink)?
                .map(|(dict, owner)| (dict.get(b"K").map(Object::value).cloned(), owner)))
        }
    };
    check(
        Rules::Iso,
        &[
            ("Dict", Ok(Some((k42.clone(), Some(id(16))))), &[]),
            ("DictChained", Ok(Some((k42.clone(), Some(id(16))))), &[]),
            ("Stream", Ok(None), &[WrongType]),
            ("Int", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Loop", Ok(None), &[Loop]),
            ("Long", Err(Why::Capped), &[]),
        ],
        dicts(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Dict", Ok(Some((k42.clone(), Some(id(16))))), &[]),
            // Two references, as `GetDictFor` follows them, untold; a third is refused, told.
            ("DictChained", Ok(None), &[Chained]),
            (
                "Stream",
                Ok(Some((k42.clone(), Some(id(15))))),
                &[StreamAsDict],
            ),
            ("Int", Ok(None), &[WrongType]),
            ("Null", Ok(None), &[]),
            ("Loop", Ok(None), &[Chained]),
        ],
        dicts(Rules::Pdfium),
    );
    // Two references: `GetDictFor` follows both.
    let two = Object::reference(33);
    let got = dict_of_with(store, &two, None, Rules::Pdfium, &mut ()).unwrap();
    assert_eq!(got, Some((&dict! { "K" => 42 }, Some(id(16)))));

    let arrays = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            Ok(array_for_with(store, d, Some(D), key, rules, sink)?
                .map(|(items, owner, _)| (items.len(), owner)))
        }
    };
    check(
        Rules::Iso,
        &[
            ("Array", Ok(Some((4, Some(id(17))))), &[]),
            ("ArrayChained", Ok(Some((4, Some(id(17))))), &[]),
            ("Box", Ok(Some((4, Some(D)))), &[]),
            ("Dict", Ok(None), &[WrongType]),
            ("SelfLoop", Ok(None), &[Loop]),
        ],
        arrays(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Array", Ok(Some((4, Some(id(17))))), &[]),
            ("ArrayChained", Ok(None), &[Chained]),
            ("Dict", Ok(None), &[WrongType]),
        ],
        arrays(Rules::Pdfium),
    );

    for rules in [Rules::Iso, Rules::Pdfium] {
        let stream = Object::reference(15);
        let (got, faults) =
            both(|sink| Ok(stream_of_with(store, &stream, None, rules, sink)?.map(|(at, _)| at)));
        assert_eq!((got, kinds(&faults)), (Ok(Some(id(15))), vec![]));
        let direct = d.get(b"Int").unwrap();
        let (got, faults) =
            both(|sink| Ok(stream_of_with(store, direct, Some(D), rules, sink)?.map(|(at, _)| at)));
        assert_eq!((got, kinds(&faults)), (Ok(None), vec![WrongType]));
    }
}

#[test]
fn an_array_is_placed_where_it_was_reached() {
    // `/A 17 0 R` written at 30..36 in object 50; object 17 the array, written at 80..87.
    let (written, held) = (Span::new(None, 30, 36), Span::new(None, 80, 87));
    let array = Object::from(vec![Object::from(1), Object::from(0)]).with_span(held);
    let store = MixedStore {
        objects: BTreeMap::from([(id(17), array)]),
        errors: BTreeMap::new(),
    };
    let store = &store;
    let direct = Object::from(vec![Object::from(1)]).with_span(written);
    let d = dict! { "A" => Object::reference(17).with_span(written), "B" => direct };
    for rules in [Rules::Iso, Rules::Pdfium] {
        let (got, _) = both(|sink| {
            Ok(array_for_with(store, &d, Some(D), b"A", rules, sink)?
                .map(|(items, owner, at)| (items.len(), owner, at)))
        });
        assert_eq!(got, Ok(Some((2, Some(id(17)), Some(held)))), "{rules:?}");
        let (got, _) = both(|sink| {
            Ok(array_for_with(store, &d, Some(D), b"B", rules, sink)?
                .map(|(items, owner, at)| (items.len(), owner, at)))
        });
        assert_eq!(got, Ok(Some((1, Some(D), Some(written)))), "{rules:?}");
    }
}

#[test]
fn an_array_of_n_numbers_is_exactly_n_by_each_rules() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let boxes = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            numbers_for_with::<4, _, _>(store, d, Some(D), key, rules, sink)
        }
    };
    check(
        Rules::Iso,
        &[
            ("Box", Ok(Some([0.0, 0.0, 100.0, 7.0])), &[]),
            ("BoxChain", Ok(Some([0.0, 0.0, 100.0, 7.0])), &[]),
            ("BoxRef", Ok(Some([1.0, 2.0, 3.0, 4.0])), &[]),
            ("BoxF32", Ok(Some([0.0, 0.0, 16_777_217.0, 1.0])), &[]),
            ("BoxName", Ok(None), &[WrongType]),
            ("BoxNull", Ok(None), &[WrongType]),
            ("BoxDangling", Ok(None), &[WrongType]),
            ("BoxShort", Ok(None), &[WrongType]),
            ("BoxLong", Ok(None), &[WrongType]),
            ("Int", Ok(None), &[WrongType]),
            ("Missing", Ok(None), &[]),
        ],
        boxes(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Box", Ok(Some([0.0, 0.0, 100.0, 7.0])), &[]),
            ("BoxChain", Ok(Some([0.0, 0.0, 100.0, 0.0])), &[Chained]),
            ("BoxRef", Ok(Some([1.0, 2.0, 3.0, 4.0])), &[]),
            ("BoxF32", Ok(Some([0.0, 0.0, 16_777_216.0, 1.0])), &[]),
            ("BoxName", Ok(Some([0.0, 0.0, 0.0, 100.0])), &[WrongType]),
            ("BoxNull", Ok(Some([0.0, 0.0, 0.0, 100.0])), &[]),
            ("BoxDangling", Ok(Some([0.0, 0.0, 0.0, 100.0])), &[]),
            ("BoxShort", Ok(None), &[WrongType]),
            ("BoxLong", Ok(None), &[WrongType]),
            ("Missing", Ok(None), &[]),
        ],
        boxes(Rules::Pdfium),
    );
    for rules in [Rules::Iso, Rules::Pdfium] {
        let matrix = numbers_for_with::<6, _, _>(store, d, None, b"Matrix", rules, &mut ());
        assert_eq!(matrix, Ok(Some([1.0, 0.0, 0.0, 1.0, 10.0, 20.0])));
        let four = numbers_for_with::<4, _, _>(store, d, None, b"Matrix", rules, &mut ());
        assert_eq!(four, Ok(None));
    }
    // A wrong length is told at the array; a wrong element at the element.
    let mut faults = Vec::new();
    let short = d.get(b"BoxShort").unwrap();
    let _ = numbers_of_with::<4, _, _>(store, short, Some(D), Rules::Iso, &mut faults);
    assert_eq!(
        faults,
        [(Place::new(Some(D), short.at()), Fault::WrongType)]
    );
    let mut faults = Vec::new();
    let named = d.get(b"BoxName").unwrap();
    let _ = numbers_of_with::<4, _, _>(store, named, Some(D), Rules::Iso, &mut faults);
    let element = named.as_array().unwrap()[2].at();
    assert_eq!(faults, [(Place::new(Some(D), element), Fault::WrongType)]);
}

#[test]
fn an_entry_is_given_as_reached_its_null_kept() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let entry = |rules| {
        move |key: &[u8], sink: &mut dyn Sink<Fault>| {
            Ok(entry_for_with(store, d, Some(D), key, rules, sink)?
                .map(|reached| (reached.object.value().clone(), reached.owner, reached.hops)))
        }
    };
    check(
        Rules::Iso,
        &[
            ("Null", Ok(Some((Value::Null, Some(D), 0))), &[]),
            ("NullRef", Ok(Some((Value::Null, Some(id(6)), 1))), &[]),
            (
                "Chained2",
                Ok(Some((Value::Integer(7), Some(id(1)), 3))),
                &[],
            ),
            (
                "Hops",
                Ok(Some((Value::Integer(9), Some(id(231)), HOPS))),
                &[],
            ),
            ("Dangling", Ok(None), &[]),
            ("Damaged", Ok(None), &[Damaged]),
            ("Loop", Ok(None), &[Loop]),
            ("PastHops", Err(Why::Capped), &[]),
            ("Missing", Ok(None), &[]),
        ],
        entry(Rules::Iso),
    );
    check(
        Rules::Pdfium,
        &[
            ("Null", Ok(Some((Value::Null, Some(D), 0))), &[]),
            ("NullRef", Ok(Some((Value::Null, Some(id(6)), 1))), &[]),
            // `GetDirectObjectFor` holds the second reference: the entry is there.
            (
                "Chained2",
                Ok(Some((Value::Ref(id(2)), Some(id(3)), 1))),
                &[Chained],
            ),
            (
                "Long",
                Ok(Some((Value::Ref(id(101)), Some(id(100)), 1))),
                &[Chained],
            ),
            ("Dangling", Ok(None), &[]),
            ("Damaged", Ok(None), &[Damaged]),
            ("Missing", Ok(None), &[]),
        ],
        entry(Rules::Pdfium),
    );
}

#[test]
fn one_reference_is_resolved_by_the_triage() {
    let store = &store();
    let at = Some(Span::new(None, 3, 9));
    let (got, faults) = both(|sink| resolve_with(&store, id(10), Some(D), at, sink));
    assert_eq!(got, Ok(None));
    assert_eq!(
        faults,
        [(Place::new(Some(D), at), Fault::Damaged { id: id(10) })]
    );
    let (got, faults) = both(|sink| resolve_with(&store, id(99), Some(D), at, sink));
    assert_eq!((got, faults), (Ok(None), vec![]));
    let (got, _) = both(|sink| resolve_with(&store, id(2), Some(D), at, sink));
    assert_eq!(got, Ok(Some(&Object::reference(1))));
    for (number, why) in [(11, Why::Locked), (12, Why::Filter)] {
        let (got, _) = both(|sink| resolve_with(&store, id(number), Some(D), at, sink));
        assert_eq!(got, Err(why));
    }
}

#[test]
fn a_loop_is_told_apart_from_a_chain_past_the_cap() {
    let store = &store();
    // A chain of exactly `HOPS` references is followed; one more is past the cap.
    let hops = Object::reference(200);
    let (got, _) = both(|sink| Ok(follow_with(store, &hops, None, sink)?.map(|r| r.hops)));
    assert_eq!(got, Ok(Some(HOPS)));
    let past = Object::reference(300);
    let error = follow_with(store, &past, None, &mut ()).unwrap_err();
    assert_eq!((error.why, error.id), (Why::Capped, id(332)));
    assert_eq!(&*error.message, "332 0 R is past a chain of 32 references");
    let error = follow_id_with(store, id(300), &mut ()).unwrap_err();
    assert_eq!((error.why, error.id), (Why::Capped, id(332)));
    // A value that is no reference is reached through none.
    let direct = Object::from(1);
    let reached = follow_with(store, &direct, None, &mut ()).unwrap();
    assert_eq!(reached.map(|r| r.hops), Some(0));

    // A loop is told where the reference met again is, in the object that holds it.
    let looped = Object::reference(13);
    let (got, faults) = both(|sink| follow_with(store, &looped, Some(D), sink));
    assert_eq!(got, Ok(None));
    assert_eq!(
        faults,
        [(Place::new(Some(id(14)), None), Fault::Loop { id: id(13) })]
    );
    let (got, faults) = both(|sink| follow_id_with(store, id(40), sink));
    assert_eq!(got, Ok(None));
    assert_eq!(
        faults,
        [(Place::new(Some(id(40)), None), Fault::Loop { id: id(40) })]
    );
    // A loop within the cap is met again, and is a loop.
    let start = Object::reference(500);
    let ring = |len: u32, into: u32| -> BTreeMap<ObjectId, Object> {
        let mut objects = BTreeMap::new();
        for n in 0..len {
            let next = if n + 1 < len { n + 1 } else { into };
            objects.insert(id(500 + n), Object::reference(500 + next));
        }
        objects
    };
    let objects = ring(20, 0);
    let (got, faults) = both(|sink| follow_with(&objects, &start, Some(D), sink));
    assert_eq!(got, Ok(None));
    assert_eq!(
        faults,
        [(Place::new(Some(id(519)), None), Fault::Loop { id: id(500) })]
    );
    // So is one longer than the cap, read on past it only to tell which it is, as far as
    // `LOOP_HOPS`, wherever on the chain it closes: the reference met again is told.
    for (len, into) in [(HOPS as u32 + 1, 0), (40, 0), (40, 5), (200, 150)] {
        let objects = ring(len, into);
        let (got, faults) = both(|sink| follow_with(&objects, &start, Some(D), sink));
        assert_eq!(got, Ok(None), "{len} into {into}");
        let met = (
            Place::new(Some(id(500 + len - 1)), None),
            Fault::Loop { id: id(500 + into) },
        );
        assert_eq!(faults, [met], "{len} into {into}");
    }
    let last = LOOP_HOPS as u32;
    let objects = ring(last, 0);
    let (got, _) = both(|sink| follow_with(&objects, &start, None, sink));
    assert_eq!(got, Ok(None));
    // A chain past the cap that ends, doesn't read, or meets nothing again within `LOOP_HOPS`
    // is the cap's, named at the first reference past it.
    let mut ends = ring(40, 0);
    ends.insert(id(539), Object::from(1));
    let mut dangles = ring(40, 0);
    dangles.insert(id(539), Object::reference(999));
    for objects in [ends, dangles, ring(last + 1, 0)] {
        let error = follow_with(&objects, &start, None, &mut ()).unwrap_err();
        assert_eq!((error.why, error.id), (Why::Capped, id(532)));
    }
}

#[test]
fn a_damaged_object_is_told_where_the_reference_to_it_is() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let at = d.get(b"Damaged").unwrap().at();
    assert!(at.is_some());
    for rules in [Rules::Iso, Rules::Pdfium] {
        let (_, faults) =
            both(|sink| integer_for_with(store, d, Some(D), b"Damaged", 0, rules, sink));
        assert_eq!(
            faults,
            [(Place::new(Some(D), at), Fault::Damaged { id: id(10) })]
        );
    }
    // Chained by PDFium's rules: told in the object that holds the second reference.
    let (_, faults) =
        both(|sink| integer_for_with(store, d, Some(D), b"Chained", 0, Rules::Pdfium, sink));
    assert_eq!(
        faults,
        [(Place::new(Some(id(2)), None), Fault::Chained { id: id(1) })]
    );
    // A wrong type is told where the value is.
    let at = d.get(b"Real").unwrap().at();
    let (_, faults) =
        both(|sink| integer_for_with(store, d, Some(D), b"Real", 0, Rules::Iso, sink));
    assert_eq!(faults, [(Place::new(Some(D), at), Fault::WrongType)]);
}

#[test]
fn a_value_reads_as_its_entry_does() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    for rules in [Rules::Iso, Rules::Pdfium] {
        for (key, value) in d.iter() {
            let of = integer_of_with(store, value, Some(D), rules, &mut ());
            let for_ = integer_for_with(store, d, Some(D), key, i32::MIN, rules, &mut ());
            assert_eq!(of.map(|v| v.unwrap_or(i32::MIN)), for_, "{key:?}");
            assert_eq!(
                f32_of_with(store, value, Some(D), rules, &mut ()).map(|v| v.unwrap_or(-9.0)),
                f32_for_with(store, d, Some(D), key, -9.0, rules, &mut ()),
            );
            assert_eq!(
                number_of_with(store, value, Some(D), rules, &mut ()),
                number_for_with(store, d, Some(D), key, rules, &mut ()),
            );
            assert_eq!(
                i64_of_with(store, value, Some(D), rules, &mut ()),
                i64_for_with(store, d, Some(D), key, rules, &mut ()),
            );
            assert_eq!(
                bool_of_with(store, value, Some(D), rules, &mut ()),
                bool_for_with(store, d, Some(D), key, rules, &mut ()),
            );
            assert_eq!(
                name_of_with(store, value, Some(D), rules, &mut ()),
                name_for_with(store, d, Some(D), key, rules, &mut ()),
            );
            assert_eq!(
                numbers_of_with::<4, _, _>(store, value, Some(D), rules, &mut ()),
                numbers_for_with::<4, _, _>(store, d, Some(D), key, rules, &mut ()),
            );
        }
    }
    // An array's elements, each by the value forms.
    let array = d.get(b"Box").unwrap().as_array().unwrap();
    let read: Vec<_> = (array.iter())
        .map(|item| integer_of_with(store, item, Some(D), Rules::Iso, &mut ()))
        .collect();
    assert_eq!(read, [Ok(Some(0)), Ok(Some(0)), Ok(Some(100)), Ok(Some(7))]);
}

/// A dictionary that lives less long than the resolver's objects is read by the accessors that
/// give no borrow of it.
#[test]
fn a_dictionary_made_in_place_is_read() {
    fn copies<'o>(objects: &dyn Resolve<'o>) -> (i32, Option<[f64; 4]>, Option<bool>) {
        let made = dict! {
            "N" => Object::reference(1),
            "B" => vec![Object::from(0), Object::from(0), Object::reference(1), Object::from(1)],
            "T" => true,
        };
        let n = integer_for_with(objects, &made, None, b"N", 0, Rules::Iso, &mut ());
        let b = numbers_for_with::<4, _, _>(objects, &made, None, b"B", Rules::Iso, &mut ());
        let t = bool_for_with(objects, &made, None, b"T", Rules::Pdfium, &mut ());
        (n.unwrap(), b.unwrap(), t.unwrap())
    }
    let store = &store();
    let objects: &dyn Resolve<'_> = &store;
    assert_eq!(copies(objects), (7, Some([0.0, 0.0, 7.0, 1.0]), Some(true)));
}

#[test]
fn each_kind_is_named_as_its_variant() {
    crate::kinds::assert_named(FaultKind::ALL, FaultKind::name);
    assert_eq!(FaultKind::ALL.len(), 6);
    assert_eq!(Fault::Loop { id: id(1) }.kind(), FaultKind::Loop);
    assert_eq!(Fault::Loop { id: id(1) }.kind().name(), "loop");
    assert_eq!(
        Fault::Damaged { id: id(1) }.kind(),
        Fault::Damaged { id: id(2) }.kind()
    );
}

#[test]
fn pdfium_numeric_coercions_and_real_text_match_spec() {
    assert_eq!(pdfium_i32(0), 0);
    assert_eq!(pdfium_i32(i64::from(i32::MAX)), i32::MAX);
    assert_eq!(pdfium_i32(i64::from(i32::MAX) + 1), i32::MIN);
    assert_eq!(pdfium_i32(i64::from(u32::MAX)), -1);
    assert_eq!(pdfium_i32(i64::from(u32::MAX) + 1), 0);
    assert_eq!(pdfium_i32(i64::from(i32::MIN)), i32::MIN);
    assert_eq!(pdfium_i32(i64::from(i32::MIN) - 1), 0);

    assert_eq!(pdfium_integer_of(&Object::from(true)), 1);
    assert_eq!(pdfium_integer_of(&Object::from(false)), 0);
    assert_eq!(pdfium_integer_of(&Object::from(7.9_f64)), 7);
    assert_eq!(pdfium_integer_of(&Object::from(-7.9_f64)), -7);
    assert_eq!(pdfium_integer_of(&Object::name("Seven")), 0);

    assert_eq!(pdfium_float_of(&Object::from(true)), 0.0);
    assert_eq!(pdfium_float_of(&Object::from(12)), 12.0);
    assert_eq!(pdfium_float_of(&Object::from(0.5_f64)), 0.5);

    assert_eq!(pdfium_real_text(0.0), "0");
    assert_eq!(pdfium_real_text(-0.0), "0");
    assert_eq!(pdfium_real_text(f32::NAN), "0");
    assert_eq!(pdfium_real_text(0.5), ".5");
    assert_eq!(pdfium_real_text(-0.5), "-.5");
    assert_eq!(pdfium_real_text(12.25), "12.25");
    assert!(!pdfium_real_text(f32::INFINITY).starts_with('-'));
    assert!(pdfium_real_text(f32::NEG_INFINITY).starts_with('-'));
}

#[test]
fn readers_tell_one_sink_what_each_met() {
    let store = &store();
    let entries = entries();
    let d = entries.as_dict().unwrap();
    let mut sink = Vec::new();
    assert_eq!(
        byte_string_for_with(store, d, None, b"String", Rules::Iso, &mut sink),
        Ok(Some(Cow::Borrowed(&b"text"[..])))
    );
    assert_eq!(
        integer_for_with(store, d, Some(D), b"Chained2", 0, Rules::Iso, &mut sink),
        Ok(7)
    );
    assert_eq!(follow_id_with(store, id(13), &mut sink), Ok(None));
    assert_eq!(kinds(&sink), [Loop]);
}

#[test]
fn integer_for_differs_honestly_between_iso_and_pdfium() {
    let store = MixedStore {
        objects: BTreeMap::from([
            (ObjectId::new(1, 0), Object::from(7)),
            (ObjectId::new(2, 0), Object::reference(1)),
            (ObjectId::new(3, 0), Object::from(3.9_f64)),
            (ObjectId::new(4, 0), Object::from(true)),
            (ObjectId::new(5, 0), Object::null()),
            (ObjectId::new(6, 0), Object::from(i64::from(u32::MAX))),
        ]),
        errors: BTreeMap::from([
            (ObjectId::new(10, 0), Why::Damaged),
            (ObjectId::new(11, 0), Why::Locked),
            (ObjectId::new(12, 0), Why::Filter),
        ]),
    };

    let d = dict! {
        "OneHop" => Object::reference(1),
        "Chained" => Object::reference(2),
        "Real" => Object::reference(3),
        "Bool" => Object::reference(4),
        "Null" => Object::reference(5),
        "Wrap32" => Object::reference(6),
        "Dangling" => Object::reference(99),
        "Damaged" => Object::reference(10),
        "Locked" => Object::reference(11),
        "Filtered" => Object::reference(12),
        "Name" => Object::name("Hi"),
    };

    // Absent key returns `absent` in both modes with zero faults.
    assert_eq!(
        integer_for_with(&store, &d, None, b"Missing", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Missing", 1728, Rules::Pdfium, &mut ()),
        Ok(1728)
    );

    // Chained reference: ISO follows to 7; PDFium stops after 1 hop -> 0 + Fault::Chained.
    let mut iso_faults = Vec::new();
    assert_eq!(
        integer_for_with(
            &store,
            &d,
            None,
            b"Chained",
            1728,
            Rules::Iso,
            &mut iso_faults
        ),
        Ok(7)
    );
    assert!(iso_faults.is_empty());

    let mut pdfium_faults = Vec::new();
    assert_eq!(
        integer_for_with(
            &store,
            &d,
            None,
            b"Chained",
            1728,
            Rules::Pdfium,
            &mut pdfium_faults
        ),
        Ok(0)
    );
    assert_eq!(pdfium_faults.len(), 1);
    assert_eq!(
        pdfium_faults[0].1,
        Fault::Chained {
            id: ObjectId::new(1, 0)
        }
    );

    // Real / Bool / Null / Name / Wrap32 / Dangling.
    assert_eq!(
        integer_for_with(&store, &d, None, b"Real", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Real", 1728, Rules::Pdfium, &mut ()),
        Ok(3)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Bool", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Bool", 1728, Rules::Pdfium, &mut ()),
        Ok(1)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Null", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Null", 1728, Rules::Pdfium, &mut ()),
        Ok(0)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Name", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Name", 1728, Rules::Pdfium, &mut ()),
        Ok(0)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Wrap32", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Wrap32", 1728, Rules::Pdfium, &mut ()),
        Ok(-1)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Dangling", 1728, Rules::Iso, &mut ()),
        Ok(1728)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Dangling", 1728, Rules::Pdfium, &mut ()),
        Ok(0)
    );

    // Damaged is recoverable; Locked and Filter propagate!
    let mut damaged_faults = Vec::new();
    assert_eq!(
        integer_for_with(
            &store,
            &d,
            None,
            b"Damaged",
            1728,
            Rules::Iso,
            &mut damaged_faults
        ),
        Ok(1728)
    );
    assert_eq!(
        damaged_faults[0].1,
        Fault::Damaged {
            id: ObjectId::new(10, 0)
        }
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Damaged", 1728, Rules::Pdfium, &mut ()),
        Ok(0)
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Locked", 1728, Rules::Iso, &mut ())
            .unwrap_err()
            .why,
        Why::Locked
    );
    assert_eq!(
        integer_for_with(&store, &d, None, b"Filtered", 1728, Rules::Pdfium, &mut ())
            .unwrap_err()
            .why,
        Why::Filter
    );
}

#[test]
fn dict_of_implements_iso_vs_pdfium_get_dict() {
    let inner = dict! { "K" => 42 };
    let stream = Stream::new(inner.clone(), b"payload".to_vec());
    let store = BTreeMap::from([
        (ObjectId::new(1, 0), Object::from(inner.clone())),
        (ObjectId::new(2, 0), Object::reference(1)),
        (ObjectId::new(3, 0), Object::reference(2)),
        (ObjectId::new(4, 0), Object::from(stream)),
    ]);

    // Plain dict at 2 hops: both ISO and PDFium GetDict accept it, and nothing is told: a
    // reference followed is no fault.
    let mut faults = Vec::new();
    let ref2 = Object::reference(2);
    let got = dict_of_with(&store, &ref2, None, Rules::Pdfium, &mut faults)
        .unwrap()
        .unwrap();
    assert_eq!(got.0, &inner);
    assert_eq!(got.1, Some(ObjectId::new(1, 0)));
    assert_eq!(faults, vec![]);

    // 3 hops: ISO follows it, PDFium GetDict stops at 2 hops.
    let ref3 = Object::reference(3);
    assert!(
        dict_of_with(&store, &ref3, None, Rules::Iso, &mut ())
            .unwrap()
            .is_some()
    );
    assert!(
        dict_of_with(&store, &ref3, None, Rules::Pdfium, &mut ())
            .unwrap()
            .is_none()
    );

    // Stream dictionary: ISO rejects (WrongType), PDFium accepts (StreamAsDict).
    let ref4 = Object::reference(4);
    let mut iso_f = Vec::new();
    assert!(
        dict_of_with(&store, &ref4, None, Rules::Iso, &mut iso_f)
            .unwrap()
            .is_none()
    );
    assert_eq!(iso_f[0].1, Fault::WrongType);

    let mut pdf_f = Vec::new();
    let got = dict_of_with(&store, &ref4, None, Rules::Pdfium, &mut pdf_f)
        .unwrap()
        .unwrap();
    assert_eq!(got.0.get("K").and_then(Object::as_integer), Some(42));
    assert_eq!(pdf_f[0].1, Fault::StreamAsDict);
}

#[test]
fn follow_tells_a_loop_and_byte_string_rejects_encrypted() {
    let store = BTreeMap::from([
        (ObjectId::new(1, 0), Object::reference(2)),
        (ObjectId::new(2, 0), Object::reference(1)),
    ]);
    let mut faults = Vec::new();
    assert_eq!(
        follow_id_with(&store, ObjectId::new(1, 0), &mut faults),
        Ok(None)
    );
    assert_eq!(faults.len(), 1);
    assert_eq!(
        faults[0].1,
        Fault::Loop {
            id: ObjectId::new(1, 0)
        }
    );

    let enc_dict = dict! {
        "Plain" => Object::bytes(b"ok".as_slice()),
        "Named" => Object::name("Foo"),
        "Secret" => Object::new(Value::String(Str::encrypted(*b"cipher"), None)),
    };
    let read = |key: &[u8], within| {
        byte_string_for_with(&store, &enc_dict, within, key, Rules::Iso, &mut Vec::new())
    };
    assert_eq!(read(b"Plain", None), Ok(Some(Cow::Borrowed(&b"ok"[..]))));
    assert_eq!(read(b"Named", None), Ok(Some(Cow::Borrowed(&b"Foo"[..]))));
    let secret = read(b"Secret", Some(ObjectId::new(5, 0)));
    assert_eq!(secret.unwrap_err().why, Why::Locked);
}
