//! What a signature field asks of a signature made in it, signed or not.

use super::*;
use crate::{
    Access, CertFlags, FieldLock, Lock, LockDocument, Names, SeedFlags, SeedKind, SeedValue,
};

/// The first field of `store`'s object 1, a signature field of `own`
/// entries, handed to `read`, and what that told.
fn of_field<T>(
    store: &Store,
    rules: Rules,
    read: impl Fn(&Store, &Field<'_>, &mut Budget, &mut Vec<(Place, Fault)>) -> T,
) -> (T, Vec<Fault>) {
    let catalog = catalog(&[1], 0);
    let budget = &mut Budget::default();
    let form = Form::read(store, &catalog, rules, budget).unwrap().unwrap();
    let mut told = Vec::new();
    let value = read(store, &form.fields()[0], budget, &mut told);
    (value, told.into_iter().map(|(_, fault)| fault).collect())
}

fn seed_of(store: &Store, rules: Rules) -> (Option<SeedValue>, Vec<Fault>) {
    of_field(store, rules, |_, field, budget, told| {
        let read = SeedValue::read(store, field, rules, budget, told);
        let quiet = SeedValue::read(store, field, rules, budget, &mut ());
        assert_eq!(read, quiet);
        read.unwrap()
    })
}

fn lock_of(store: &Store, rules: Rules) -> (Option<FieldLock>, Vec<Fault>) {
    of_field(store, rules, |_, field, budget, told| {
        let read = Lock::read(store, field, rules, budget, told);
        let quiet = Lock::read(store, field, rules, budget, &mut ());
        assert_eq!(read, quiet);
        read.unwrap()
    })
}

/// An unsigned field's seed value dictionary, `sv`.
fn seed(sv: impl Into<Object>, rules: Rules) -> (SeedValue, Vec<Fault>) {
    let own = dict! { "SV" => reference(2) };
    let store = Store::new([(1, field("sig", own)), (2, sv.into())]);
    let (seed, told) = seed_of(&store, rules);
    (seed.unwrap(), told)
}

fn texts(texts: &[&str]) -> Vec<Object> {
    texts.iter().map(|text| Object::text(text)).collect()
}

fn names(names: &[&str]) -> Vec<Object> {
    names.iter().map(|&name| Object::name(name)).collect()
}

/// Every entry of the seed value dictionary and of what it holds, of a field
/// with no signature.
#[test]
fn an_unsigned_fields_seed_values_are_all_read() {
    let cert = dict! {
        "Type" => Object::name("SVCert"),
        "Ff" => 0b110_1111,
        "Subject" => vec![Object::text("a certificate")],
        "Issuer" => vec![Object::text("an issuer")],
        "OID" => texts(&["2.16.840"]),
        "SubjectDN" => vec![Object::from(dict! { "CN" => Object::text("Ada"), "O" => Object::text("Acme") })],
        "KeyUsage" => texts(&["1X0"]),
        "URL" => Object::text("https://example.com/enroll"),
        "URLType" => Object::name("Browser"),
        "SignaturePolicyOID" => Object::text("1.2.3"),
        "SignaturePolicyHashValue" => Object::text("digest"),
        "SignaturePolicyHashAlgorithm" => Object::name("SHA256"),
        "SignaturePolicyCommitmentType" => texts(&["", "approval"]),
    };
    let sv = dict! {
        "Type" => Object::name("SV"),
        "Ff" => 0b1_0101_0101,
        "Filter" => Object::name("Adobe.PPKLite"),
        "SubFilter" => names(&["ETSI.CAdES.detached", "adbe.pkcs7.detached"]),
        "DigestMethod" => names(&["SHA256", "SHA512"]),
        "V" => 3,
        "Cert" => cert,
        "Reasons" => texts(&["I approve", "I read it"]),
        "MDP" => dict! { "P" => 2 },
        "TimeStamp" => dict! { "URL" => Object::text("https://example.com/tsa"), "Ff" => 1 },
        "LegalAttestation" => texts(&["Nothing changes"]),
        "AddRevInfo" => true,
        "LockDocument" => Object::name("true"),
        "AppearanceFilter" => Object::text("Plain"),
    };
    for rules in RULES {
        let (seed, told) = seed(sv.clone(), rules);
        assert_eq!(told, []);
        assert!(!seed.unread);
        let required = SeedFlags::FILTER
            | SeedFlags::VERSION
            | SeedFlags::LEGAL_ATTESTATION
            | SeedFlags::DIGEST_METHOD
            | SeedFlags::APPEARANCE;
        assert_eq!(seed.required, required);
        assert!(!seed.required.contains(SeedFlags::REASONS));
        assert_eq!(seed.handler.as_deref(), Some(&b"Adobe.PPKLite"[..]));
        let listed = seed.sub_filters.unwrap();
        assert_eq!(
            listed.iter().map(|name| &name[..]).collect::<Vec<_>>(),
            [&b"ETSI.CAdES.detached"[..], b"adbe.pkcs7.detached"]
        );
        assert_eq!(seed.digests.unwrap().len(), 2);
        assert_eq!(seed.version, Some(3));
        assert_eq!(seed.reasons.unwrap(), ["I approve", "I read it"]);
        assert_eq!(seed.kind, Some(SeedKind::Certification(Access::Fill)));
        let stamp = seed.time_stamp.unwrap();
        assert_eq!(stamp.url.as_deref(), Some("https://example.com/tsa"));
        assert!(stamp.required);
        assert_eq!(seed.legal_attestations.unwrap(), ["Nothing changes"]);
        assert_eq!(seed.revocation_info, Some(true));
        assert_eq!(seed.lock_document, Some(LockDocument::Lock));
        assert_eq!(seed.appearance.as_deref(), Some("Plain"));

        let cert = seed.cert.unwrap();
        let required = CertFlags::SUBJECT
            | CertFlags::ISSUER
            | CertFlags::POLICY
            | CertFlags::SUBJECT_NAME
            | CertFlags::KEY_USAGE
            | CertFlags::URL;
        assert_eq!(cert.required, required);
        assert_eq!(cert.subjects.unwrap(), [b"a certificate"]);
        assert_eq!(cert.issuers.unwrap(), [b"an issuer"]);
        assert_eq!(cert.policies.unwrap(), ["2.16.840"]);
        let subjects = cert.subject_names.unwrap();
        let subject: Vec<_> = (subjects[0].iter())
            .map(|(key, value)| (&key[..], value.as_str()))
            .collect();
        assert_eq!(subject, [(&b"CN"[..], "Ada"), (b"O", "Acme")]);
        assert_eq!(cert.key_usages.unwrap(), ["1X0"]);
        assert_eq!(cert.url.as_deref(), Some("https://example.com/enroll"));
        assert_eq!(cert.url_type.as_deref(), Some(&b"Browser"[..]));
        let policy = cert.signature_policy.unwrap();
        assert_eq!(policy.oid, "1.2.3");
        assert_eq!(policy.hash.as_deref(), Some(&b"digest"[..]));
        assert_eq!(policy.hash_algorithm.as_deref(), Some(&b"SHA256"[..]));
        assert_eq!(policy.commitments.unwrap(), ["", "approval"]);
    }
}

/// An entry that isn't there asks nothing, and a list that's empty isn't one
/// that's absent.
#[test]
fn what_is_not_there_asks_nothing() {
    for rules in RULES {
        let (none, told) = seed(dict! {}, rules);
        assert_eq!((none, told), (SeedValue::default(), vec![]));
        let (empty, _) = seed(dict! { "Reasons" => vec![], "MDP" => dict! {} }, rules);
        assert_eq!(empty.reasons, Some(vec![]));
        assert_eq!((empty.kind, empty.unread), (None, false));

        for (p, kind) in [
            (0, SeedKind::Approval),
            (1, SeedKind::Certification(Access::Nothing)),
            (3, SeedKind::Certification(Access::Annotate)),
        ] {
            let (seed, _) = seed(dict! { "MDP" => dict! { "P" => p } }, rules);
            assert_eq!(seed.kind, Some(kind));
        }
        for (name, lock) in [("false", LockDocument::Leave), ("auto", LockDocument::Auto)] {
            let (seed, _) = seed(dict! { "LockDocument" => Object::name(name) }, rules);
            assert_eq!(seed.lock_document, Some(lock));
        }

        // A field with neither, and one of another type with both.
        let bare = Store::new([(1, field("sig", dict! {}))]);
        assert_eq!(seed_of(&bare, rules), (None, vec![]));
        assert_eq!(lock_of(&bare, rules), (None, vec![]));
        let text = dict! {
            "FT" => Object::name("Tx"),
            "SV" => dict! {},
            "Lock" => dict! { "Action" => Object::name("All") },
        };
        let text = Store::new([(1, field("text", text))]);
        assert_eq!(seed_of(&text, rules), (None, vec![]));
        assert_eq!(lock_of(&text, rules), (None, vec![]));
    }
}

/// What's there and doesn't read is left out, told, and noted, so that a
/// signer doesn't take it for not asked.
#[test]
fn seed_values_that_do_not_read_are_noted() {
    let in_cert = |key: &str, value: Object| {
        let mut cert = dict! {};
        cert.set(key, value);
        dict! { "Cert" => cert }
    };
    let bad = [
        (Object::from(7), "SV"),
        (dict! { "Ff" => Object::name("x") }.into(), "Ff"),
        (dict! { "Ff" => 1.5 }.into(), "Ff"),
        (dict! { "Filter" => 7 }.into(), "Filter"),
        (
            dict! { "SubFilter" => Object::name("x") }.into(),
            "SubFilter",
        ),
        (dict! { "SubFilter" => vec![7.into()] }.into(), "SubFilter"),
        (dict! { "Reasons" => vec![7.into()] }.into(), "Reasons"),
        (
            dict! { "Reasons" => vec![Object::from(Value::Null)] }.into(),
            "Reasons",
        ),
        (dict! { "MDP" => 7 }.into(), "MDP"),
        (dict! { "MDP" => dict! { "P" => 4 } }.into(), "P"),
        (dict! { "TimeStamp" => dict! { "URL" => 7 } }.into(), "URL"),
        (dict! { "TimeStamp" => dict! { "Ff" => 2 } }.into(), "Ff"),
        (dict! { "AddRevInfo" => 1 }.into(), "AddRevInfo"),
        (dict! { "LockDocument" => true }.into(), "LockDocument"),
        (
            dict! { "LockDocument" => Object::name("no") }.into(),
            "LockDocument",
        ),
        (dict! { "AppearanceFilter" => 7 }.into(), "AppearanceFilter"),
        (in_cert("Subject", 7.into()).into(), "Subject"),
        (
            in_cert("Issuer", vec![Object::from(7)].into()).into(),
            "Issuer",
        ),
        (
            in_cert("SubjectDN", vec![Object::from(dict! { "CN" => 7 })].into()).into(),
            "SubjectDN",
        ),
    ];
    for rules in RULES {
        for (sv, key) in &bad {
            let (seed, told) = seed(sv.clone(), rules);
            assert!(seed.unread, "{sv:?}");
            let wrong = [Fault::WrongType { key }, Fault::BadValue { key }];
            assert_eq!(told.len(), 1, "{sv:?}: {told:?}");
            assert!(wrong.contains(&told[0]), "{sv:?}: {told:?}");
        }
        // The elements that read are kept.
        let mut reasons = texts(&["I approve"]);
        reasons.push(7.into());
        let (some, _) = seed(dict! { "Reasons" => reasons }, rules);
        assert_eq!(some.reasons.unwrap(), ["I approve"]);

        // Damaged, and in no file at all: something, and nothing.
        let own = dict! { "SV" => reference(2), "Lock" => reference(2) };
        let mut store = Store::new([(1, field("sig", own))]);
        assert_eq!(seed_of(&store, rules).0, None);
        assert_eq!(lock_of(&store, rules).0, None);
        store.unread.insert(2, Why::Damaged);
        let (seed, told) = seed_of(&store, rules);
        assert!(seed.unwrap().unread);
        assert_eq!(told, [Fault::DamagedObject(id(2))]);
        let (lock, told) = lock_of(&store, rules);
        let lock = lock.unwrap();
        assert_eq!((lock.lock, lock.access), (Lock::All, Some(Access::Nothing)));
        assert_eq!(told, [Fault::DamagedObject(id(2))]);
    }
}

/// An unsigned field's `/Lock`, with the `/P` it may have.
#[test]
fn an_unsigned_fields_lock_is_read() {
    for rules in RULES {
        for (p, access) in [
            (None, None),
            (Some(1), Some(Access::Nothing)),
            (Some(3), Some(Access::Annotate)),
            (Some(4), Some(Access::Nothing)),
        ] {
            let mut lock = dict! {
                "Type" => Object::name("SigFieldLock"),
                "Action" => Object::name("Exclude"),
                "Fields" => texts(&["b", "a"]),
            };
            if let Some(p) = p {
                lock.set("P", p);
            }
            let own = dict! { "Lock" => reference(2) };
            let store = Store::new([(1, field("sig", own)), (2, lock.into())]);
            let (read, _) = lock_of(&store, rules);
            let read = read.unwrap();
            assert_eq!(read.access, access);
            let names = ["a", "b"].map(str::to_owned);
            assert_eq!(read.lock, Lock::Exclude(Names::new(names)));
        }
    }
}

/// A long list is charged by what's kept of it, and one past the budget is
/// an error; one that's locked is too.
#[test]
fn seed_values_are_read_within_the_budget() {
    let reasons: Vec<Object> = (0..1_000).map(|_| Object::text("because")).collect();
    let sv = dict! { "Reasons" => reasons };
    let store = Store::new([(1, field("sig", dict! { "SV" => sv }))]);
    let read = |bounds: Bounds| {
        of_field(&store, Rules::Iso, |_, field, _, told| {
            let budget = &mut bounds.budget();
            let read = SeedValue::read(&store, field, Rules::Iso, budget, told);
            (read, budget.memory_used())
        })
        .0
    };
    let (seed, memory) = read(Bounds::DEFAULT);
    assert_eq!(seed.unwrap().unwrap().reasons.unwrap().len(), 1_000);
    assert_eq!(memory, 1_000 * (size_of::<String>() + "because".len()));
    for short in [
        Bounds::DEFAULT.with_memory(memory - 1),
        Bounds::DEFAULT.with_work(900),
    ] {
        assert!(matches!(read(short).0, Err(Error::Budget(_))));
    }

    let own = dict! { "SV" => reference(2), "Lock" => reference(2) };
    let mut store = Store::new([(1, field("sig", own))]);
    store.unread.insert(2, Why::Locked);
    let (locked, _) = of_field(&store, Rules::Iso, |_, field, budget, _| {
        (
            SeedValue::read(&store, field, Rules::Iso, budget, &mut ()).unwrap_err(),
            Lock::read(&store, field, Rules::Iso, budget, &mut ()).unwrap_err(),
        )
    });
    assert!(matches!(locked.0, Error::Unreadable(ref u) if u.why == Why::Locked));
    assert_eq!(locked.0, locked.1);
}
