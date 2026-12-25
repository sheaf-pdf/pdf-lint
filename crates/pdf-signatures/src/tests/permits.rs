//! What a signature permits, and usage rights grant, from the revision they
//! signed.

use pdf_fixtures::signed::offset_of;

use super::*;
use crate::{Access, Lock, Names, Permits, Rights, Unproven, UsageRights};

/// A reference dictionary of `method` with `params`.
fn reference_dict(method: &str, params: Dict) -> Object {
    dict! { "TransformMethod" => Object::name(method), "TransformParams" => params }.into()
}

/// A signature dictionary of `references`, with a range and a value to be
/// found by.
fn sig(references: Vec<Object>) -> Dict {
    let mut dict = approval();
    dict.set("ByteRange", [0, 10, 20, 30].map(Object::from).to_vec());
    dict.set("Contents", Object::text("value"));
    if !references.is_empty() {
        dict.set("Reference", references);
    }
    dict
}

fn names(names: &[&str]) -> Vec<Object> {
    names.iter().map(|name| Object::text(name)).collect()
}

fn listed_names(names: &[&str]) -> Names {
    Names::new(names.iter().map(|&name| name.to_owned()))
}

/// What the last signature of `catalog` permits, the objects given the
/// revision it signed, and what reading that told.
fn permits(store: &Store, catalog: &Dict, rules: Rules) -> (Permits, Vec<Fault>) {
    let (signatures, _) = read(store, catalog, rules);
    let signature = signatures.signed().last().unwrap();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut Budget::default();
    let permits = signature.permits_in(store, &signatures, rules, budget, &mut told);
    let quiet = signature.permits_in(store, &signatures, rules, budget, &mut ());
    assert_eq!(permits, quiet);
    (
        permits.unwrap(),
        told.into_iter().map(|(_, fault)| fault).collect(),
    )
}

/// What one field permits, whose signature has `references` and whose own
/// entries are `more`.
fn of_field(references: Vec<Object>, more: Dict, rules: Rules) -> (Permits, Vec<Fault>) {
    let mut own = dict! { "V" => reference(2) };
    for (key, value) in more.iter() {
        own.set(key, value.clone());
    }
    let store = Store::new([(1, field("a", own)), (2, sig(references).into())]);
    permits(&store, &catalog(&[1], 3), rules)
}

/// A certification permits what its DocMDP reference's `/P` says, 2 where it
/// says nothing, and nothing, for want of proof, where that's no number the
/// standard has. Of more than one, the least.
#[test]
fn a_certifications_p_and_its_default() {
    let bad = Some(Fault::BadValue { key: "P" });
    let wrong = Some(Fault::WrongType { key: "P" });
    let cases = [
        (Some(Object::from(1)), Access::Nothing, None),
        (Some(Object::from(2)), Access::Fill, None),
        (Some(Object::from(3)), Access::Annotate, None),
        (Some(Object::from(2.0)), Access::Fill, None),
        (None, Access::Fill, None),
        (Some(Object::from(0)), Access::Nothing, bad.clone()),
        (Some(Object::from(7)), Access::Nothing, bad),
        (Some(Object::name("P")), Access::Nothing, wrong),
    ];
    for rules in RULES {
        for (p, access, fault) in &cases {
            let mut params = dict! { "Type" => Object::name("TransformParams") };
            if let Some(p) = p {
                params.set("P", p.clone());
            }
            let certified = vec![reference_dict("DocMDP", params)];
            let (permits, told) = of_field(certified, dict! {}, rules);
            assert_eq!(permits.access, Some(*access), "{p:?}, {rules:?}");
            assert_eq!(permits.certifies, Some(true));
            let (why, locks) = match fault {
                Some(_) => (Some(Unproven::Terms), &[Lock::All][..]),
                None => (None, &[][..]),
            };
            assert_eq!((permits.why_nothing, &permits.locks[..]), (why, locks));
            // PDFium's getter reads a real, and what it reads is told.
            let real = p.as_ref().is_some_and(|p| p.as_integer().is_none());
            if !(real && fault.is_none() && rules == Rules::Pdfium) {
                assert_eq!(told.first(), fault.as_ref(), "{p:?}, {rules:?}");
            }
        }
        let two = [3, 1].map(|p| reference_dict("DocMDP", dict! { "P" => p }));
        let (permits, _) = of_field(two.to_vec(), dict! {}, rules);
        assert_eq!(permits.access, Some(Access::Nothing));
        // No parameters at all: `/P`'s default.
        let bare: Object = dict! { "TransformMethod" => Object::name("DocMDP") }.into();
        let (permits, _) = of_field(vec![bare], dict! {}, rules);
        assert_eq!(permits.access, Some(Access::Fill));
    }
}

/// An approval signature that sets nothing has no rule of the standard's: no
/// access said, and no field locked.
#[test]
fn an_approval_signature_says_nothing_of_what_it_permits() {
    for rules in RULES {
        for references in [vec![], vec![reference_dict("Identity", dict! {})]] {
            let (permits, told) = of_field(references, dict! {}, rules);
            assert_eq!((permits.access, permits.why_nothing), (None, None));
            assert!(permits.locks.is_empty());
            assert_eq!(permits.certifies, Some(false));
            assert!(!permits.locks("a"));
            assert_eq!(told, []);
        }
    }
}

/// FieldMDP's fields, and a field's `/Lock` beside them, whose `/P` only
/// lowers what's permitted.
#[test]
fn field_mdp_and_a_fields_lock_both_hold() {
    let list = |action: &str| dict! { "Action" => Object::name(action), "Fields" => names(&["a"]) };
    for rules in RULES {
        let field_mdp = vec![reference_dict("FieldMDP", list("Include"))];
        let mut lock = list("Exclude");
        lock.set("P", 1);
        let (permits, _) = of_field(field_mdp, dict! { "Lock" => lock }, rules);
        let expected = [
            Lock::Include(listed_names(&["a"])),
            Lock::Exclude(listed_names(&["a"])),
        ];
        assert_eq!(permits.locks, expected);
        assert_eq!(permits.access, Some(Access::Nothing));
        assert_eq!(permits.certifies, Some(false));
        assert!(permits.locks("a") && permits.locks("b"));

        // A looser `/P` raises nothing.
        let certified = vec![reference_dict("DocMDP", dict! { "P" => 2 })];
        for (p, access) in [
            (Object::from(1), Access::Nothing),
            (2.into(), Access::Fill),
            (2.0.into(), Access::Fill),
            (3.into(), Access::Fill),
        ] {
            let lock = dict! { "Action" => Object::name("All"), "P" => p };
            let (permits, _) = of_field(certified.clone(), dict! { "Lock" => lock }, rules);
            assert_eq!(permits.access, Some(access));
            assert_eq!(permits.locks, [Lock::All]);
            assert_eq!(permits.why_nothing, None);
        }
        // One that's no number the standard has isn't known, whatever it is.
        for p in [Object::from(9), 2.5.into(), Object::name("P")] {
            let lock = dict! { "Action" => Object::name("All"), "P" => p };
            let (permits, _) = of_field(certified.clone(), dict! { "Lock" => lock }, rules);
            assert_eq!(permits.access, Some(Access::Nothing));
            assert_eq!(permits.why_nothing, Some(Unproven::Terms));
        }

        // What locks every field: `/All`, an action that's none of them, and
        // a list that isn't there or doesn't read.
        let unread = dict! { "Action" => Object::name("Include"), "Fields" => vec![7.into()] };
        for params in [
            dict! { "Action" => Object::name("All") },
            dict! { "Action" => Object::name("Some"), "Fields" => names(&["a"]) },
            dict! { "Fields" => names(&["a"]) },
            dict! { "Action" => Object::name("Include") },
            dict! { "Action" => Object::name("Exclude"), "Fields" => 7 },
            unread,
        ] {
            let field_mdp = vec![reference_dict("FieldMDP", params.clone())];
            let (permits, told) = of_field(field_mdp, dict! {}, rules);
            assert_eq!(permits.locks, [Lock::All], "{params:?}");
            assert_eq!(permits.access, None);
            let all = params.get("Action").and_then(Object::as_name) == Some(b"All");
            assert_eq!(told.is_empty(), all, "{told:?}");
        }
        // A name left out of what's excluded stays locked.
        let mut list = names(&["a"]);
        list.push(7.into());
        let params = dict! { "Action" => Object::name("Exclude"), "Fields" => list };
        let (permits, _) = of_field(vec![reference_dict("FieldMDP", params)], dict! {}, rules);
        assert_eq!(permits.locks, [Lock::Exclude(listed_names(&["a"]))]);
    }
}

/// Where what it says doesn't read it permits nothing, and says why.
#[test]
fn terms_that_do_not_read_permit_nothing() {
    let cases: [(&str, Dict, Dict); 6] = [
        (
            "a reference that's no dictionary",
            sig(vec![7.into()]),
            dict! {},
        ),
        (
            "a reference of no method",
            sig(vec![dict! {}.into()]),
            dict! {},
        ),
        (
            "references that are no array",
            {
                let mut sig = sig(vec![]);
                sig.set("Reference", 7);
                sig
            },
            dict! {},
        ),
        (
            "parameters that are no dictionary",
            sig(vec![
                dict! { "TransformMethod" => Object::name("DocMDP"), "TransformParams" => 7 }
                    .into(),
            ]),
            dict! {},
        ),
        (
            "a lock that's no dictionary",
            sig(vec![]),
            dict! { "Lock" => 7 },
        ),
        (
            "a lock that's damaged",
            sig(vec![]),
            dict! { "Lock" => reference(3) },
        ),
    ];
    let nothing = |permits: &Permits, why: Unproven, what: &str| {
        assert_eq!(permits.access, Some(Access::Nothing), "{what}");
        assert!(permits.locks.contains(&Lock::All), "{what}");
        assert_eq!(permits.why_nothing, Some(why), "{what}");
    };
    for rules in RULES {
        for (what, sig, more) in &cases {
            let mut own = more.clone();
            own.set("V", reference(2));
            let mut store = Store::new([(1, field("a", own)), (2, sig.clone().into())]);
            store.unread.insert(3, Why::Damaged);
            let (permits, _) = permits(&store, &catalog(&[1], 3), rules);
            nothing(&permits, Unproven::Terms, what);
            // A reference that doesn't read may be one that certifies.
            let certifies = match *what {
                "parameters that are no dictionary" => Some(true),
                _ if what.contains("reference") => None,
                _ => Some(false),
            };
            assert_eq!(permits.certifies, certifies, "{what}");
        }

        // A certification that doesn't say what it permits.
        let store = Store::new([(2, sig(vec![]).into())]);
        let perms = dict! { "Perms" => dict! { "DocMDP" => reference(2) } };
        let (certified, _) = permits(&store, &perms, rules);
        nothing(&certified, Unproven::Terms, "a certification of no DocMDP");
        assert_eq!(certified.certifies, Some(true));

        // One that doesn't read, and one with nothing to be found by.
        for (value, why) in [
            (Object::from(7), Unproven::Unreadable),
            (approval().into(), Unproven::NoRange),
            (
                {
                    let mut sig = sig(vec![]);
                    sig.set("ByteRange", vec![Object::from(0), reference(5)]);
                    sig.into()
                },
                Unproven::NoRange,
            ),
        ] {
            let store = Store::new([(1, field("a", dict! { "V" => value })), (5, 10.into())]);
            let (permits, _) = permits(&store, &catalog(&[1], 3), rules);
            nothing(&permits, why, "nothing to be found by");
            assert_eq!(permits, Permits::nothing(why));
        }
    }
}

/// An entry that says what's permitted, there twice: another reader may take
/// the other, so whichever is last, and whatever both say, it permits nothing,
/// and it's told.
#[test]
fn terms_written_twice_permit_nothing() {
    let twice = |dict: &Dict, key: &str, other: Object| {
        let mut both = dict.clone();
        both.push(key, other);
        both
    };
    let list = |action: &str| dict! { "Action" => Object::name(action), "Fields" => names(&["a"]) };
    let params = |params: Dict| reference_dict("DocMDP", params);
    let field_mdp = |lock: Dict| vec![reference_dict("FieldMDP", lock)];
    let bare = |references: Vec<Object>| (sig(references), dict! {});
    let locked = |lock: Dict| (sig(vec![]), dict! { "Lock" => lock });
    let whole = params(dict! { "P" => 3 });
    let whole = whole.as_dict().unwrap();
    let certifies = sig(vec![params(dict! { "P" => 3 })]);
    let mut lock = list("Include");
    lock.set("P", 3);

    let cases: [(&str, (Dict, Dict)); 11] = [
        (
            "P",
            bare(vec![params(twice(&dict! { "P" => 1 }, "P", 3.into()))]),
        ),
        (
            "P",
            bare(vec![params(twice(&dict! { "P" => 3 }, "P", 1.into()))]),
        ),
        (
            "TransformParams",
            bare(vec![
                twice(whole, "TransformParams", dict! { "P" => 3 }.into()).into(),
            ]),
        ),
        (
            "TransformMethod",
            bare(vec![
                twice(whole, "TransformMethod", Object::name("Identity")).into(),
            ]),
        ),
        (
            "Reference",
            (twice(&certifies, "Reference", vec![].into()), dict! {}),
        ),
        (
            "Action",
            bare(field_mdp(twice(
                &list("All"),
                "Action",
                Object::name("Include"),
            ))),
        ),
        (
            "Fields",
            bare(field_mdp(twice(
                &list("Include"),
                "Fields",
                names(&["b"]).into(),
            ))),
        ),
        (
            "Action",
            locked(twice(&lock, "Action", Object::name("Exclude"))),
        ),
        (
            "Fields",
            locked(twice(&lock, "Fields", names(&["b"]).into())),
        ),
        ("P", locked(twice(&lock, "P", 3.into()))),
        ("Lock", (sig(vec![]), dict! { "Lock" => lock.clone() })),
    ];
    for rules in RULES {
        for (key, (sig, more)) in &cases {
            let mut own = field("a", dict! { "V" => reference(2) });
            let dict = own.as_dict_mut().unwrap();
            if let Some(lock) = more.get("Lock") {
                dict.set("Lock", lock.clone());
            }
            if *key == "Lock" {
                dict.push("Lock", lock.clone());
            }
            let store = Store::new([(1, own), (2, sig.clone().into())]);
            let root = catalog(&[1], 3);
            let (permits, told) = permits(&store, &root, rules);
            assert_eq!(permits.access, Some(Access::Nothing), "{key}, {rules:?}");
            assert!(permits.locks.contains(&Lock::All), "{key}, {rules:?}");
            assert_eq!(permits.why_nothing, Some(Unproven::Terms), "{key}");
            let is_told = told
                .iter()
                .any(|fault| matches!(fault, Fault::Twice { key: twice } if twice == key));
            assert!(is_told, "{key}: {told:?}");

            // And so what signing the field would lock.
            let form = Form::read(&store, &root, rules, &mut Budget::default());
            let form = form.unwrap().unwrap();
            let budget = &mut Budget::default();
            let asked = Lock::read(&store, &form.fields()[0], rules, budget, &mut ());
            if let Some(asked) = asked.unwrap() {
                assert_eq!(
                    (asked.lock, asked.access),
                    (Lock::All, Some(Access::Nothing))
                );
            } else {
                assert!(more.is_empty(), "{key}");
            }
        }
    }
}

/// The catalog and the signatures of `reading`.
fn signatures_of<'o, R: Resolve<'o> + Copy>(objects: R) -> Signatures<'o> {
    let catalog = objects.resolve(id(1)).unwrap().unwrap().as_dict().unwrap();
    read(objects, catalog, Rules::Iso).0
}

/// What `latest`'s first signature permits, by its own revision, the first
/// `end` bytes; and what it would by the latest.
fn as_signed(latest: &[u8], end: usize) -> (Permits, Permits) {
    let reading = Reading::open(latest, &Options::DEFAULT).unwrap();
    let before = reading.prefix(end, reading.bounds()).unwrap();
    let (now, then) = (signatures_of(&reading), signatures_of(&before));
    let signature = &now.signed()[0];
    let budget = &mut Budget::default();
    let then = signature.permits_in(&before, &then, Rules::Iso, budget, &mut ());
    let now = signature.permits_in(&reading, &now, Rules::Iso, budget, &mut ());
    (then.unwrap(), now.unwrap())
}

/// A later update changes what the signature's dictionary, its field and
/// what they name say, and leaves the signed bytes as they were: what's
/// permitted is what was signed, and the latest revision would have said
/// another thing.
#[test]
fn what_was_signed_is_permitted_whatever_an_update_writes() {
    // The first revision has a lock of nothing much, and no signature; the
    // second puts a strict one at its number, and signs.
    let lock =
        |fields: &[&str]| dict! { "Action" => Object::name("Include"), "Fields" => names(fields) };
    let strict = || vec![reference_dict("DocMDP", dict! { "P" => reference(8) })];
    let signs = |n: u32| dict! { "V" => reference(4), "Lock" => reference(n) };
    let root = |fields: &[u32], perms: bool| {
        let mut root = catalog(fields, 3);
        if perms {
            root.set("Perms", dict! { "DocMDP" => reference(4) });
        }
        root
    };
    let first: [(u32, Body); 4] = [
        (1, root(&[5], false).into()),
        (4, dict! { "Type" => Object::name("Sig") }.into()),
        (5, field("a", dict! {}).into()),
        (6, lock(&["nothing"]).into()),
    ];
    let first = fixture::file("1.7", &first, trailer(), fixture::Xref::Table);
    let mut entries = approval();
    entries.set("Reference", strict());
    let second: [(u32, Body); 4] = [
        (4, entries.into()),
        (5, field("a", signs(6)).into()),
        (6, lock(&["total"]).into()),
        (8, Object::from(1).into()),
    ];
    let signed = signed_update(&first, &second, trailer(), SLOT, cms);
    let end = signed.len();

    let expected = as_signed(&signed, end).0;
    assert_eq!(expected.access, Some(Access::Nothing));
    assert_eq!(expected.locks, [Lock::Include(listed_names(&["total"]))]);
    assert_eq!(expected.certifies, Some(true));
    assert_eq!(expected.why_nothing, None);

    // The signature's dictionary as it stands, its reference loosened.
    let rewritten = {
        let reading = Reading::open(&signed[..], &Options::DEFAULT).unwrap();
        let mut dict = reading.get(id(4)).unwrap().as_dict().unwrap().clone();
        dict.set(
            "Reference",
            vec![reference_dict("DocMDP", dict! { "P" => 3 })],
        );
        dict
    };
    type Update<'a> = (&'a str, Vec<(u32, Body)>, Vec<(u32, usize)>);
    let back = |n: u32| (n, offset_of(&first, n));
    let updates: [Update<'_>; 6] = [
        (
            "the objects it names, replaced",
            vec![(6, lock(&["b"]).into()), (8, Object::from(3).into())],
            vec![],
        ),
        ("its own object, again", vec![(4, rewritten.into())], vec![]),
        (
            "the lock's number, back at the first",
            vec![],
            vec![back(6)],
        ),
        (
            "another field, with no lock",
            vec![
                (1, root(&[9], false).into()),
                (9, field("z", dict! { "V" => reference(4) }).into()),
            ],
            vec![],
        ),
        (
            "no field, `/Perms` alone",
            vec![(1, root(&[], true).into())],
            vec![],
        ),
        (
            "its field's lock, dropped",
            vec![(5, field("a", dict! { "V" => reference(4) }).into())],
            vec![],
        ),
    ];
    for (what, objects, moved) in updates {
        let latest = updated(&signed, &objects, &moved, trailer());
        assert!(latest.starts_with(&signed));
        let (then, now) = as_signed(&latest, end);
        assert_eq!(then, expected, "{what}");
        assert_ne!(now, expected, "{what}: the latest says otherwise");
        // The first revision hasn't the signature.
        let (never, _) = as_signed(&latest, first.len());
        assert_eq!(never, Permits::nothing(Unproven::NotInRevision), "{what}");
    }

    // Its number pointed back at the first's, which signs nothing: it's not
    // the signature, and permits nothing.
    let latest = updated(&signed, &[], &[back(4)], trailer());
    let (then, _) = as_signed(&latest, end);
    assert_eq!(then, Permits::nothing(Unproven::NoRange));
}

/// Where the signed revision has more than one of the same range and value,
/// each counts, and every field that holds one.
#[test]
fn the_strictest_of_those_that_match_holds() {
    let lock = |name: &str| {
        dict! { "Action" => Object::name("Include"), "Fields" => names(&[name]) }
    };
    let other = {
        let mut other = sig(vec![reference_dict("DocMDP", dict! { "P" => 1 })]);
        other.set("Contents", Object::text("other"));
        other
    };
    let holds = |n: u32, name: &str| dict! { "V" => reference(n), "Lock" => lock(name) };
    let store = Store::new([
        (1, field("a", holds(11, "x"))),
        (2, field("b", holds(11, "y"))),
        (3, field("c", holds(12, "z"))),
        (4, field("d", holds(13, "w"))),
        (
            11,
            sig(vec![reference_dict("DocMDP", dict! { "P" => 3 })]).into(),
        ),
        (
            12,
            sig(vec![reference_dict("DocMDP", dict! { "P" => 2 })]).into(),
        ),
        (13, other.into()),
    ]);
    let catalog = catalog(&[1, 2, 3, 4], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    let budget = &mut Budget::default();
    for signature in &signatures.signed()[..3] {
        let permits = signature
            .permits_in(&store, &signatures, Rules::Iso, budget, &mut ())
            .unwrap();
        assert_eq!(permits.access, Some(Access::Fill));
        let locks = ["x", "y", "z"].map(|name| Lock::Include(listed_names(&[name])));
        assert_eq!(permits.locks, locks);
    }
    let permits = signatures.signed()[3]
        .permits_in(&store, &signatures, Rules::Iso, budget, &mut ())
        .unwrap();
    assert_eq!(permits.access, Some(Access::Nothing));
    assert_eq!(permits.locks.len(), 1);
}

/// The lock of a field a value is inherited from holds too: that field is
/// signed with it.
#[test]
fn the_lock_beside_an_inherited_value_holds() {
    let lock = |name: &str| {
        dict! { "Action" => Object::name("Include"), "Fields" => names(&[name]) }
    };
    let over = dict! {
        "T" => Object::text("over"),
        "V" => reference(3),
        "Lock" => lock("over"),
        "Kids" => vec![reference(2)],
    };
    let under = dict! { "Parent" => reference(1), "Lock" => lock("under") };
    let store = Store::new([
        (1, over.into()),
        (2, field("a", under)),
        (3, sig(vec![]).into()),
    ]);
    let (permits, _) = permits(&store, &catalog(&[1], 3), Rules::Iso);
    let expected = ["under", "over"].map(|name| Lock::Include(listed_names(&[name])));
    assert_eq!(permits.locks, expected);
}

/// A name is looked up among those a lock lists as it would be held to each.
#[test]
fn a_lock_answers_as_each_of_its_names_would() {
    // Every name of up to three parts, of parts that sort about the `.`.
    let parts = ["", "a", "ab", "a-b", "b", "\u{e9}"];
    let mut all: Vec<String> = parts.iter().map(|&part| part.to_owned()).collect();
    for a in parts {
        for b in parts {
            all.push(format!("{a}.{b}"));
            all.push(format!("{a}.{b}.a"));
        }
    }
    let within = |name: &str, of: &str| {
        name == of || (name.starts_with(of) && name[of.len()..].starts_with('.'))
    };
    let mut state = 7_u64;
    for count in 0..60 {
        let listed: Vec<String> = (0..count % 6)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                all[(state >> 33) as usize % all.len()].clone()
            })
            .collect();
        let names = Names::new(listed.clone());
        assert!(names.iter().all(|name| listed.iter().any(|l| l == name)));
        assert!(listed.iter().all(|name| names.iter().any(|n| n == name)));
        let (include, exclude) = (Lock::Include(names.clone()), Lock::Exclude(names));
        for name in &all {
            let held = listed.iter().any(|of| within(name, of));
            let under = listed.iter().any(|of| within(of, name));
            assert_eq!(include.locks(name), held || under, "{name:?}, {listed:?}");
            assert_eq!(exclude.locks(name), !held, "{name:?}, {listed:?}");
            assert!(Lock::All.locks(name));
        }
    }
}

/// A usage rights signature grants what its parameters name, by the revision
/// it signed.
#[test]
fn usage_rights_grant_what_they_name() {
    let array =
        |names: &[&str]| -> Vec<Object> { names.iter().map(|&name| Object::name(name)).collect() };
    let grants = |rules: Rules, references: Vec<Object>| {
        let store = Store::new([(1, sig(references).into())]);
        let catalog = dict! { "Perms" => dict! { "UR3" => reference(1) } };
        let (signatures, _) = read(&store, &catalog, rules);
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let rights = signatures.usage_rights().unwrap().rights_in(
            &store,
            &signatures,
            rules,
            &mut Budget::default(),
            &mut told,
        );
        (
            rights.unwrap(),
            told.into_iter().map(|(_, f)| f).collect::<Vec<_>>(),
        )
    };
    let granted = |granted: Rights| UsageRights {
        granted,
        why_none: None,
    };
    for rules in RULES {
        for method in ["UR3", "UR"] {
            let params = dict! {
                "V" => Object::name("2.2"),
                "Document" => array(&["FullSave"]),
                "Annots" => array(&["Create", "Delete", "Copy"]),
                "Form" => array(&["FillIn", "Import"]),
                "Signature" => array(&["Modify"]),
                "EF" => array(&["Import"]),
            };
            let (rights, told) = grants(rules, vec![reference_dict(method, params)]);
            let expected = Rights::SAVE
                | Rights::ANNOTS_CREATE
                | Rights::ANNOTS_DELETE
                | Rights::ANNOTS_COPY
                | Rights::FORM_FILL_IN
                | Rights::FORM_IMPORT
                | Rights::SIGNATURE_MODIFY
                | Rights::FILES_IMPORT;
            assert_eq!(rights, granted(expected));
            assert_eq!(told, []);
            assert!(!rights.granted.contains(Rights::ANNOTS_MODIFY));
        }
        // A name of another entry's, or no right's, is told and grants none.
        let params = dict! { "Form" => array(&["FillIn", "Create", "Sing"]) };
        let (rights, told) = grants(rules, vec![reference_dict("UR3", params)]);
        assert_eq!(rights, granted(Rights::FORM_FILL_IN));
        assert_eq!(told, vec![Fault::BadValue { key: "Form" }; 2]);
        // Of two references, what both grant.
        let two = [&["FillIn", "Add"][..], &["FillIn", "Export"]]
            .map(|names| reference_dict("UR3", dict! { "Form" => array(names) }));
        let (rights, _) = grants(rules, two.to_vec());
        assert_eq!(rights, granted(Rights::FORM_FILL_IN));
        // Another version's, one that doesn't read beside one that does, and
        // none.
        let fill = || dict! { "Form" => array(&["FillIn"]) };
        let mut later = fill();
        later.set("V", Object::name("3.0"));
        // Any of the entries, there twice.
        let twice = |key: &str, one: Object, other: Object| {
            let mut params = fill();
            params.set(key, one);
            params.push(key, other);
            vec![reference_dict("UR3", params)]
        };
        for references in [
            vec![reference_dict("UR3", later)],
            twice("Form", array(&["FillIn"]).into(), array(&["Add"]).into()),
            twice("V", Object::name("3.0"), Object::name("2.2")),
            twice("EF", array(&[]).into(), array(&["Create"]).into()),
            vec![reference_dict("UR3", fill()), 7.into()],
            vec![reference_dict("DocMDP", dict! {})],
            vec![],
        ] {
            let (rights, _) = grants(rules, references);
            assert_eq!(rights, UsageRights::none(Unproven::Terms));
        }
    }

    // A later update grants nothing more, and without the signed revision
    // there's nothing to grant.
    let granting = |names: &[&str]| {
        sig(vec![reference_dict(
            "UR3",
            dict! { "Form" => array(names) },
        )])
    };
    let then = Store::new([(1, granting(&["FillIn"]).into())]);
    let now = Store::new([(1, granting(&["FillIn", "Add"]).into())]);
    let (perms, none) = (
        dict! { "Perms" => dict! { "UR3" => reference(1) } },
        dict! {},
    );
    let (latest, signed) = (
        read(&now, &perms, Rules::Iso).0,
        read(&then, &perms, Rules::Iso).0,
    );
    let rights = latest.usage_rights().unwrap();
    let budget = &mut Budget::default();
    let read_in = rights.rights_in(&then, &signed, Rules::Iso, budget, &mut ());
    assert_eq!(read_in.unwrap(), granted(Rights::FORM_FILL_IN));
    let gone = read(&then, &none, Rules::Iso).0;
    let read_in = rights.rights_in(&then, &gone, Rules::Iso, budget, &mut ());
    assert_eq!(read_in.unwrap(), UsageRights::none(Unproven::NotInRevision));
}

/// What finding a signature and reading its locks costs is charged: a value
/// compared by its bytes, once the range matches; a lock many fields share
/// read once; and past the budget is an error.
#[test]
fn what_permits_cost_is_bounded() {
    // Fields that share one signature and one long lock.
    let long: Vec<String> = (0..500).map(|n| format!("field.{n}")).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    let lock = dict! { "Action" => Object::name("Include"), "Fields" => names(&long) };
    let mut store = Store::new([(1, sig(vec![]).into()), (2, lock.into())]);
    let fields: Vec<u32> = (10..60).collect();
    for &n in &fields {
        let own = dict! { "V" => reference(1), "Lock" => reference(2) };
        store.objects.insert(n, field(&format!("f{n}"), own));
    }
    let root = catalog(&fields, 3);
    let (signatures, _) = read(&store, &root, Rules::Iso);
    let mut budget = Budget::default();
    let permits =
        signatures.signed()[0].permits_in(&store, &signatures, Rules::Iso, &mut budget, &mut ());
    assert_eq!(permits.unwrap().locks.len(), 1);
    assert!(budget.work_used() < 10_000, "{}", budget.work_used());

    // Values of 64 KiB, of the same range or another.
    let spent = |range: i64| {
        let value = |last: char| {
            let mut sig = sig(vec![]);
            sig.set(
                "Contents",
                Object::text(&format!("{}{last}", "x".repeat(65_535))),
            );
            sig
        };
        let mut other = value('b');
        other.set("ByteRange", [0, 10, 20, range].map(Object::from).to_vec());
        let store = Store::new([
            (1, field("a", dict! { "V" => value('a') })),
            (2, field("b", dict! { "V" => other })),
        ]);
        let catalog = catalog(&[1, 2], 3);
        let (signatures, _) = read(&store, &catalog, Rules::Iso);
        let signature = &signatures.signed()[0];
        let mut budget = Budget::default();
        let permits = signature.permits_in(&store, &signatures, Rules::Iso, &mut budget, &mut ());
        assert_eq!(permits.unwrap().why_nothing, None);
        let mut short = Bounds::DEFAULT.with_work(1_000).budget();
        let read = signature.permits_in(&store, &signatures, Rules::Iso, &mut short, &mut ());
        assert!(matches!(read, Err(Error::Budget(_))));
        budget.work_used()
    };
    assert_eq!(spent(30) - spent(31), 1_024);
}

/// What PDFium never reads, `/Lock`, a FieldMDP reference's parameters and
/// `/Perms`, is read as ISO 32000-2 has it by either rules, through a chain
/// of references; and a DocMDP reference's `/P` as PDFium's getter reads it
/// by PDFium's.
#[test]
fn what_pdfium_never_reads_is_read_as_the_standard_has_it() {
    let lock = dict! { "Action" => reference(8), "Fields" => names(&["a"]), "P" => 2.5 };
    let parts = [
        (4, reference(5)),
        (5, lock.into()),
        (6, reference(2)),
        (8, reference(9)),
        (9, Object::name("Include")),
    ];
    for rules in RULES {
        let certified = reference_dict("DocMDP", dict! { "P" => 3.5 });
        let own = dict! { "V" => reference(2), "Lock" => reference(4) };
        let mut store = Store::new([
            (1, field("a", own)),
            (
                2,
                sig(vec![reference_dict(
                    "FieldMDP",
                    dict! { "Action" => reference(8) },
                )])
                .into(),
            ),
            (3, sig(vec![certified]).into()),
            (7, field("b", dict! { "V" => reference(3) })),
        ]);
        store.objects.extend(parts.clone());
        let mut root = catalog(&[1], 3);
        root.set("Perms", dict! { "DocMDP" => reference(6) });
        let (first, _) = permits(&store, &root, rules);
        assert_eq!(first.certifies, Some(true));
        // Its `/P` is no number the standard has; its names are read, and
        // FieldMDP's aren't there.
        assert_eq!(first.access, Some(Access::Nothing));
        let included = Lock::Include(listed_names(&["a"]));
        let expected = [Lock::All, Lock::All, included, Lock::All];
        assert_eq!(first.locks, expected);

        let (second, _) = permits(&store, &catalog(&[7], 3), rules);
        let access = match rules {
            Rules::Pdfium => Access::Annotate,
            _ => Access::Nothing,
        };
        assert_eq!(second.access, Some(access));
    }
}
