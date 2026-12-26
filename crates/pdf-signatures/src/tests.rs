//! Which signatures are found, and what each says, over objects made here
//! and files pdf-fixtures writes.

use std::collections::BTreeMap;

use pdf_fixtures::fixture::{self, Body};
use pdf_fixtures::signed::{Slot, detached_cms, reference, signed, signed_update, updated};
use pdf_forms::{Field, Form, FormPage};
use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Stream, Unreadable, Value, Why, dict};
use pdf_structure::read::{Options, Reading};
use sha2::Digest as _;

use crate::{Error, Fault, Signature, SignatureKind, Signatures, SubFilter};

mod file;
mod impact;
pub(crate) mod integrity;
mod openssl;
mod permits;
mod seed;
pub(crate) mod shape;

const RULES: [Rules; 2] = [Rules::Iso, Rules::Pdfium];

/// Objects by number, those that don't read among them.
#[derive(Default)]
struct Store {
    objects: BTreeMap<u32, Object>,
    unread: BTreeMap<u32, Why>,
}

impl<'a> Resolve<'a> for &'a Store {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'a Object>, Unreadable> {
        match self.unread.get(&id.number) {
            Some(&why) => Err(Unreadable::new(id, why, format!("{id} R doesn't read"))),
            None => Ok(self.objects.get(&id.number)),
        }
    }
}

impl Store {
    fn new<const N: usize>(objects: [(u32, Object); N]) -> Store {
        Store {
            objects: objects.into(),
            unread: BTreeMap::new(),
        }
    }
}

fn id(number: u32) -> ObjectId {
    ObjectId::new(number, 0)
}

/// A signature field named `name` with `more` entries.
fn field(name: &str, more: Dict) -> Object {
    let mut field = dict! { "T" => Object::text(name), "FT" => Object::name("Sig") };
    for (key, value) in more.iter() {
        field.set(key, value.clone());
    }
    field.into()
}

/// A catalog of a form of the fields numbered `fields`.
fn catalog(fields: &[u32], flags: i64) -> Dict {
    let fields: Vec<Object> = fields.iter().map(|&n| reference(n)).collect();
    dict! { "AcroForm" => dict! { "Fields" => fields, "SigFlags" => flags } }
}

/// The signatures of `catalog`, and what reading them told.
fn read<'o, R: Resolve<'o> + Copy>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
) -> (Signatures<'o>, Vec<Fault>) {
    let form = Form::read(objects, catalog, rules, &mut Budget::default()).unwrap();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let signatures = Signatures::read(
        objects,
        catalog,
        form.as_ref(),
        rules,
        &mut Budget::default(),
        &mut told,
    );
    (
        signatures.unwrap(),
        told.into_iter().map(|(_, fault)| fault).collect(),
    )
}

/// Each signature's field and number, and whether it reads.
fn listed(signatures: &Signatures<'_>) -> Vec<(Option<usize>, Option<u32>, bool)> {
    let row = |s: &Signature<'_>| (s.field(), s.id().map(|id| id.number), s.dict().is_some());
    signatures.signed().iter().map(row).collect()
}

/// A file of a page, a form of `fields`, and `more`, whose object 4, a
/// signature dictionary of `entries`, signs it; its catalog object 1.
fn signed_file(fields: &[u32], entries: Dict, more: &[(u32, Body)]) -> Vec<u8> {
    let mut root = catalog(fields, 3);
    root.set("Type", Object::name("Catalog"));
    root.set("Pages", reference(2));
    let mut objects: Vec<(u32, Body)> = vec![
        (1, root.into()),
        (
            2,
            dict! { "Type" => Object::name("Pages"), "Kids" => vec![reference(3)], "Count" => 1 }
                .into(),
        ),
        (
            3,
            dict! { "Type" => Object::name("Page"), "Parent" => reference(2) }.into(),
        ),
        (4, entries.into()),
    ];
    objects.extend_from_slice(more);
    signed(&objects, trailer(), SLOT, cms)
}

const SLOT: Slot = Slot {
    object: 4,
    room: 300,
};

fn trailer() -> Dict {
    dict! { "Root" => reference(1) }
}

/// A CMS of the digest `signed` has, which no key signed.
fn cms(signed: &[u8]) -> Vec<u8> {
    detached_cms(&sha2::Sha256::digest(signed).into())
}

/// A signature dictionary with no more than what it is.
fn approval() -> Dict {
    dict! {
        "Type" => Object::name("Sig"),
        "Filter" => Object::name("Adobe.PPKLite"),
        "SubFilter" => Object::name("adbe.pkcs7.detached"),
    }
}

/// Whole files the fuzz body begins from: one signed, one updated since, and
/// one signed again.
pub(crate) fn files() -> Vec<Vec<u8>> {
    let first = signed_file(
        &[5],
        approval(),
        &[(5, field("a", dict! { "V" => reference(4) }).into())],
    );
    let page = dict! { "Type" => Object::name("Page"), "Parent" => reference(2), "Rotate" => 90 };
    let later = updated(&first, &[(3, page.into())], &[], trailer());
    let mut root = catalog(&[5, 7], 3);
    root.set("Pages", reference(2));
    let again: [(u32, Body); 3] = [
        (1, root.into()),
        (6, approval().into()),
        (7, field("b", dict! { "V" => reference(6) }).into()),
    ];
    let slot = Slot { object: 6, ..SLOT };
    let twice = signed_update(&first, &again, trailer(), slot, cms);
    vec![first, later, twice]
}

/// What a file's signed fields give, read whole: each with its number, its
/// dictionary's entries and what the signer claims.
#[test]
fn a_signed_file_gives_its_signature() {
    let mut entries = approval();
    entries.set("Name", Object::text("Ada"));
    entries.set("Reason", Object::text("I approve"));
    entries.set("Location", Object::text("Trenton"));
    entries.set("ContactInfo", Object::text("ada@example.com"));
    entries.set("M", Object::text("D:20261224120000Z"));
    let own = (5, field("sig", dict! { "V" => reference(4) }).into());
    let file = signed_file(&[5], entries, &[own]);
    let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
    let root = reading.trailer().dict().get("Root").unwrap();
    assert_eq!(root.as_reference(), Some(id(1)));
    let root = reading.get(id(1)).unwrap().as_dict().unwrap();
    for rules in RULES {
        let (signatures, told) = read(&reading, root, rules);
        assert_eq!(listed(&signatures), [(Some(0), Some(4), true)]);
        assert_eq!(told, []);
        assert!(!signatures.missing());
        assert!(signatures.usage_rights().is_none());
        let signature = &signatures.signed()[0];
        assert_eq!(signature.field_id(), Some(id(5)));
        assert_eq!(signature.kind(), SignatureKind::Signature);
        assert_eq!(signature.sub_filter(), Some(SubFilter::Pkcs7Detached));
        assert!(!signature.certifies());
        assert!(signature.dict().unwrap().has(b"Contents"));
        let claims = signature.claims(&reading, rules, &mut Budget::default(), &mut ());
        let claims = claims.unwrap();
        assert_eq!(claims.name.as_deref(), Some("Ada"));
        assert_eq!(claims.reason.as_deref(), Some("I approve"));
        assert_eq!(claims.location.as_deref(), Some("Trenton"));
        assert_eq!(claims.contact.as_deref(), Some("ada@example.com"));
        assert_eq!(claims.date.as_deref(), Some("D:20261224120000Z"));
    }
}

/// Each encoding Table 260 has, a handler's own, and a document timestamp.
#[test]
fn each_subfilter_and_kind_is_named() {
    let kinds = [
        ("adbe.x509.rsa_sha1", SubFilter::X509RsaSha1),
        ("adbe.pkcs7.detached", SubFilter::Pkcs7Detached),
        ("adbe.pkcs7.sha1", SubFilter::Pkcs7Sha1),
        ("ETSI.CAdES.detached", SubFilter::CadesDetached),
        ("ETSI.RFC3161", SubFilter::Rfc3161),
        ("Acme.own", SubFilter::Other(b"Acme.own")),
    ];
    for (name, sub_filter) in kinds {
        let store = Store::new([
            (1, field("a", dict! { "V" => reference(2) })),
            (2, dict! { "SubFilter" => Object::name(name) }.into()),
        ]);
        let catalog = catalog(&[1], 3);
        let (signatures, told) = read(&store, &catalog, Rules::Iso);
        assert_eq!(signatures.signed()[0].sub_filter(), Some(sub_filter));
        assert_eq!(sub_filter.name(), name.as_bytes());
        assert_eq!(signatures.signed()[0].kind(), SignatureKind::Signature);
        assert_eq!(told, []);
    }
    let store = Store::new([(
        1,
        field(
            "a",
            dict! { "V" => dict! { "Type" => Object::name("DocTimeStamp") } },
        ),
    )]);
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    let signature = &signatures.signed()[0];
    assert_eq!(signature.kind(), SignatureKind::DocTimeStamp);
    assert_eq!((signature.id(), signature.sub_filter()), (None, None));
}

/// A field in no `/Fields`, its page alone listing its widget: by PDFium's
/// rules the form's own, where the form was read with its pages; by ISO's no
/// field of the form, so what's told is that the form's flag has nothing to
/// show for it.
#[test]
fn a_signature_on_its_page_alone_is_found_by_pdfiums_rules_and_told_by_isos() {
    let widget = dict! {
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(0); 4],
        "V" => reference(3),
    };
    let store = Store::new([
        (1, dict! { "Annots" => vec![reference(2)] }.into()),
        (2, field("alone", widget)),
        (3, approval().into()),
    ]);
    let catalog = catalog(&[], 3);
    let page = store.objects[&1].as_dict().unwrap();
    for rules in RULES {
        let mut form_told: Vec<(Place, pdf_forms::Fault)> = Vec::new();
        let form = Form::read_on(
            &store,
            &catalog,
            [FormPage::new(0, page, Some(id(1)))],
            rules,
            &mut Budget::default(),
            &mut form_told,
        );
        let form = form.unwrap();
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let signatures = Signatures::read(
            &store,
            &catalog,
            form.as_ref(),
            rules,
            &mut Budget::default(),
            &mut told,
        );
        let signatures = signatures.unwrap();
        assert!(
            (form_told.iter()).any(|(_, fault)| *fault == pdf_forms::Fault::WidgetInNoField),
            "{rules:?}"
        );
        if rules == Rules::Pdfium {
            assert_eq!(listed(&signatures), [(Some(0), Some(3), true)]);
            assert!(!signatures.missing());
            assert_eq!(told, []);
        } else {
            assert_eq!(listed(&signatures), []);
            assert!(signatures.missing());
            assert_eq!(told[0].1, Fault::MissingSignatures);
        }
    }
}

/// A value the field inherits is its signature, with the number the parent
/// names; a parent that's a signature field itself holds it too.
#[test]
fn an_inherited_value_is_the_fields_signature() {
    let parent = |typed: bool| {
        let mut parent = dict! {
            "T" => Object::text("over"),
            "V" => reference(9),
            "Kids" => vec![reference(2)],
        };
        if typed {
            parent.set("FT", Object::name("Sig"));
        }
        parent.into()
    };
    for rules in RULES {
        for typed in [false, true] {
            let kid = dict! { "Parent" => reference(1) };
            let store = Store::new([
                (1, parent(typed)),
                (2, field("under", kid)),
                (9, approval().into()),
            ]);
            let catalog = catalog(&[1], 3);
            let (signatures, told) = read(&store, &catalog, rules);
            let under = (Some(1), Some(9), true);
            match typed {
                true => assert_eq!(listed(&signatures), [(Some(0), Some(9), true), under]),
                false => assert_eq!(listed(&signatures), [under]),
            }
            assert_eq!(told, []);
        }
    }
}

/// Two fields that hold one dictionary are a signature each, of one number;
/// `/Perms /DocMDP` naming it makes a certification of both, and lists no
/// third.
#[test]
fn fields_that_share_a_signature_each_have_it() {
    let store = Store::new([
        (1, field("a", dict! { "V" => reference(3) })),
        (2, field("b", dict! { "V" => reference(3) })),
        (3, approval().into()),
    ]);
    let mut catalog = catalog(&[1, 2], 3);
    for rules in RULES {
        let (signatures, _) = read(&store, &catalog, rules);
        let both = [(Some(0), Some(3), true), (Some(1), Some(3), true)];
        assert_eq!(listed(&signatures), both);
        assert!(!signatures.signed().iter().any(Signature::certifies));
    }
    catalog.set("Perms", dict! { "DocMDP" => reference(3) });
    for rules in RULES {
        let (signatures, _) = read(&store, &catalog, rules);
        assert_eq!(signatures.signed().len(), 2);
        assert!(signatures.signed().iter().all(Signature::certifies));
    }
}

/// A certification `/Perms` names and no field holds is listed last, whether
/// or not it reads; and a DocMDP reference is one with no `/Perms`.
#[test]
fn a_certification_no_field_holds_is_listed() {
    let doc_mdp = dict! {
        "Reference" => vec![Object::from(dict! { "TransformMethod" => Object::name("DocMDP") })],
    };
    let store = Store::new([
        (1, field("a", dict! { "V" => reference(2) })),
        (2, doc_mdp.into()),
        (3, approval().into()),
        (4, 7.into()),
    ]);
    for rules in RULES {
        for (named, reads) in [(3, true), (4, false)] {
            let mut catalog = catalog(&[1], 3);
            catalog.set("Perms", dict! { "DocMDP" => reference(named) });
            let (signatures, told) = read(&store, &catalog, rules);
            assert_eq!(
                listed(&signatures),
                [(Some(0), Some(2), true), (None, Some(named), reads)]
            );
            assert!(signatures.signed().iter().all(Signature::certifies));
            assert_eq!(told.contains(&Fault::UnreadableSignature), !reads);
        }
        // With no form at all.
        let catalog = dict! { "Perms" => dict! { "DocMDP" => reference(3) } };
        let (signatures, _) = read(&store, &catalog, rules);
        assert_eq!(listed(&signatures), [(None, Some(3), true)]);
    }
}

/// `/UR3`, or the older `/UR` where there's none, is no field's signature.
#[test]
fn usage_rights_are_apart_from_the_signatures() {
    let store = Store::new([(1, approval().into()), (2, approval().into())]);
    for (perms, expected) in [
        (
            dict! { "UR3" => reference(1), "UR" => reference(2) },
            Some(1),
        ),
        (dict! { "UR" => reference(2) }, Some(2)),
        (
            dict! { "UR3" => reference(8), "UR" => reference(2) },
            Some(2),
        ),
        (dict! {}, None),
    ] {
        let catalog = dict! { "Perms" => perms };
        let (signatures, _) = read(&store, &catalog, Rules::Iso);
        assert!(signatures.signed().is_empty());
        let rights = signatures.usage_rights();
        assert_eq!(rights.and_then(Signature::id), expected.map(id));
        assert!(rights.is_none_or(|rights| !rights.certifies()));
    }
}

/// A `/V` that's there and no dictionary that reads is a signature, told,
/// whatever the field would inherit; `null` and a reference to no object are
/// none.
#[test]
fn a_value_that_does_not_read_is_a_signature_still() {
    let cases: [(&str, Object, Option<u32>, bool); 9] = [
        ("damaged", reference(20), Some(20), true),
        ("a loop", reference(21), Some(21), true),
        ("a number", 7.into(), None, true),
        ("a number by reference", reference(22), Some(22), true),
        ("text", Object::text("signed"), None, true),
        ("a stream", reference(23), Some(23), true),
        ("nothing", reference(24), None, false),
        ("null", Value::Null.into(), None, false),
        ("null by reference", reference(25), None, false),
    ];
    for rules in RULES {
        for (what, value, number, signs) in &cases {
            let mut store = Store::new([
                (1, field("a", dict! { "V" => value.clone() })),
                (21, reference(21)),
                (22, 7.into()),
                (23, Stream::new(Dict::new(), b"x".to_vec()).into()),
                (25, Value::Null.into()),
            ]);
            store.unread.insert(20, Why::Damaged);
            let alone = catalog(&[1], 3);
            let (signatures, told) = read(&store, &alone, rules);
            if *signs {
                assert_eq!(
                    listed(&signatures),
                    [(Some(0), *number, false)],
                    "{what}, {rules:?}"
                );
                assert!(told.contains(&Fault::UnreadableSignature), "{what}");
                assert_eq!(told.len(), 2, "{what}: {told:?}");
            } else {
                assert_eq!(listed(&signatures), [], "{what}, {rules:?}");
            }
            assert_eq!(
                told.contains(&Fault::NamesNothing { key: "V" }),
                *what == "nothing"
            );
            assert!(!signatures.missing(), "the form has its field");

            // Under a parent that's signed, the damaged value isn't the
            // parent's.
            let over = dict! {
                "T" => Object::text("over"),
                "V" => reference(9),
                "Kids" => vec![reference(1)],
            };
            let kid = dict! { "Parent" => reference(8), "V" => value.clone() };
            store.objects.insert(8, over.into());
            store.objects.insert(9, approval().into());
            store.objects.insert(1, field("a", kid));
            let under = catalog(&[8], 3);
            let (signatures, _) = read(&store, &under, rules);
            let inherits = !signs && (rules == Rules::Iso || *what == "nothing");
            match (signs, inherits) {
                (true, _) => assert_eq!(listed(&signatures), [(Some(1), *number, false)]),
                (_, true) => assert_eq!(listed(&signatures), [(Some(1), Some(9), true)]),
                (_, false) => assert_eq!(listed(&signatures), []),
            }
        }
    }
}

/// An empty string is a value that signs nothing, the field's own or what a
/// form's root passes down to every field under it, whatever its type: told,
/// and no signature. It's the field's value all the same, so a signature over
/// it isn't inherited; and `/Perms` passes nothing down, so one there is a
/// certification that doesn't read.
#[test]
fn an_empty_string_signs_nothing() {
    let empty = |form: Option<u32>| form.map_or_else(|| Object::text(""), reference);
    for rules in RULES {
        for written in [None, Some(20)] {
            let over = dict! {
                "T" => Object::text("form1"),
                "V" => empty(written),
                "Kids" => vec![reference(2), reference(3)],
            };
            let kid = |more: Dict| {
                let mut kid = more;
                kid.set("Parent", reference(1));
                field("under", kid)
            };
            let mut store = Store::new([
                (1, over.into()),
                (2, kid(dict! {})),
                (3, kid(dict! { "V" => reference(9) })),
                (4, field("own", dict! { "V" => empty(written) })),
                (9, approval().into()),
                (20, Object::text("")),
            ]);
            let both = catalog(&[1, 4], 3);
            let (signatures, told) = read(&store, &both, rules);
            assert_eq!(listed(&signatures), [(Some(2), Some(9), true)], "{rules:?}");
            // Once where the root has it, once where the field does.
            let wrong = Fault::WrongType { key: "V" };
            assert_eq!(told, [wrong.clone(), wrong], "{rules:?}");

            // Alone: none's there, and none's missing.
            let alone = catalog(&[4], 3);
            let (signatures, _) = read(&store, &alone, rules);
            assert_eq!(listed(&signatures), []);
            assert!(!signatures.missing());

            // Under a signature, it's the field's value.
            let signed = dict! {
                "T" => Object::text("over"),
                "V" => reference(9),
                "Kids" => vec![reference(6)],
            };
            store.objects.insert(5, signed.into());
            let own = dict! { "Parent" => reference(5), "V" => empty(written) };
            store.objects.insert(6, field("a", own));
            let under = catalog(&[5], 3);
            let (signatures, _) = read(&store, &under, rules);
            assert_eq!(listed(&signatures), [], "{rules:?}");

            let mut certified = catalog(&[], 0);
            certified.set("Perms", dict! { "DocMDP" => empty(written) });
            let (signatures, told) = read(&store, &certified, rules);
            assert_eq!(listed(&signatures), [(None, written, false)]);
            assert!(signatures.signed()[0].certifies());
            assert!(told.contains(&Fault::UnreadableSignature));
        }
    }
}

/// A `/V` that's a reference to a reference is followed by ISO's rules; by
/// PDFium's the form holds no value there, so it's one that doesn't read.
#[test]
fn a_chain_of_references_reads_as_the_form_holds_it() {
    let store = Store::new([
        (1, field("a", dict! { "V" => reference(2) })),
        (2, reference(3)),
        (3, approval().into()),
    ]);
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    assert_eq!(listed(&signatures), [(Some(0), Some(3), true)]);
    let (signatures, told) = read(&store, &catalog, Rules::Pdfium);
    assert_eq!(listed(&signatures), [(Some(0), Some(2), false)]);
    assert!(told.contains(&Fault::UnreadableSignature));
}

/// A form that says it has signatures and shows none, or doesn't read, is
/// told; one whose field isn't signed yet isn't.
#[test]
fn a_file_that_says_it_is_signed_is_never_told_as_one_that_is_not() {
    let mut store = Store::new([(1, field("a", dict! {})), (3, 7.into())]);
    store.unread.insert(2, Why::Damaged);
    let by_reference = |n: u32| dict! { "AcroForm" => reference(n) };
    for (catalog, missing) in [
        (catalog(&[], 1), true),
        (catalog(&[], 2), false),
        (catalog(&[], 0), false),
        (catalog(&[1], 3), false),
        (by_reference(2), true),
        (by_reference(3), true),
        (by_reference(4), false),
        (dict! {}, false),
    ] {
        for rules in RULES {
            let (signatures, told) = read(&store, &catalog, rules);
            assert_eq!(listed(&signatures), []);
            assert_eq!(signatures.missing(), missing, "{catalog:?}, {rules:?}");
            assert_eq!(told.contains(&Fault::MissingSignatures), missing);
        }
    }

    // A signature deeper than the form's tree is read.
    let mut store = Store::default();
    for n in 1..=pdf_forms::FIELD_DEPTH as u32 + 1 {
        let mut node = dict! { "T" => Object::text("n"), "Kids" => vec![reference(n + 1)] };
        if n > 1 {
            node.set("Parent", reference(n - 1));
        }
        store.objects.insert(n, node.into());
    }
    let last = pdf_forms::FIELD_DEPTH as u32 + 2;
    let value = dict! { "V" => approval(), "Parent" => reference(last - 1) };
    store.objects.insert(last, field("deep", value));
    let catalog = catalog(&[1], 3);
    let (signatures, _) = read(&store, &catalog, Rules::Iso);
    assert!(signatures.missing());
}

/// A file that takes a password is an error, by the form or by an object of
/// the signatures' own, and never one with no signature.
#[test]
fn a_locked_file_is_an_error() {
    let objects: [(u32, Body); 3] = [
        (1, catalog(&[2], 3).into()),
        (2, field("a", dict! { "V" => reference(3) }).into()),
        (
            3,
            dict! { "Type" => Object::name("Sig"), "Name" => Object::text("Ada") }.into(),
        ),
    ];
    let file = fixture::locked(&objects, trailer());
    let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
    let locked = |error: &Unreadable| assert_eq!(error.why, Why::Locked);
    let root = reading.get(id(1)).unwrap().as_dict().unwrap();
    match Form::read(&reading, root, Rules::Iso, &mut Budget::default()) {
        Err(pdf_forms::Error::Unreadable(error)) => locked(&error),
        other => panic!("{other:?}"),
    }

    // What the signatures' own reads meet: the dictionary, and its text.
    let mut store = Store::new([(1, field("a", dict! { "V" => approval() }))]);
    store.unread.insert(2, Why::Locked);
    let mut root = catalog(&[1], 3);
    root.set("Perms", dict! { "DocMDP" => reference(2) });
    let form = Form::read(&store, &root, Rules::Iso, &mut Budget::default()).unwrap();
    let budget = &mut Budget::default();
    match Signatures::read(&store, &root, form.as_ref(), Rules::Iso, budget, &mut ()) {
        Err(Error::Unreadable(error)) => locked(&error),
        other => panic!("{other:?}"),
    }
    let perms = dict! { "Perms" => dict! { "DocMDP" => reference(3) } };
    let (signatures, _) = read(&reading, &perms, Rules::Iso);
    let claims =
        signatures.signed()[0].claims(&reading, Rules::Iso, &mut Budget::default(), &mut ());
    match claims {
        Err(Error::Unreadable(error)) => locked(&error),
        other => panic!("{other:?}"),
    }
}

/// Every value of a signature dictionary is to be direct, but a reference
/// dictionary's `/Data`: one that isn't is told, and read.
#[test]
fn a_reference_in_a_signature_dictionary_is_told() {
    let store = Store::new([
        (1, field("a", dict! { "V" => reference(2) })),
        (
            2,
            dict! {
                "SubFilter" => reference(3),
                "Reference" => vec![reference(4), Object::from(dict! {
                    "TransformMethod" => Object::name("FieldMDP"),
                    "TransformParams" => reference(5),
                    "Data" => reference(1),
                })],
            }
            .into(),
        ),
        (3, Object::name("ETSI.RFC3161")),
        (
            4,
            dict! { "TransformMethod" => Object::name("DocMDP") }.into(),
        ),
        (5, dict! {}.into()),
    ]);
    let catalog = catalog(&[1], 3);
    let (signatures, told) = read(&store, &catalog, Rules::Iso);
    assert_eq!(
        told,
        ["SubFilter", "Reference", "TransformParams"].map(|key| Fault::NotDirect { key })
    );
    let signature = &signatures.signed()[0];
    assert_eq!(signature.sub_filter(), Some(SubFilter::Rfc3161));
    assert!(signature.certifies());
}

/// A dictionary many fields hold is read once, and a value many fields
/// inherit is climbed to once: what's spent grows with the file, not with
/// their product.
#[test]
fn what_is_shared_is_read_once() {
    let spent = |fields: u32, entries: usize, depth: u32| {
        let mut sig = approval();
        for n in 0..entries {
            sig.set(format!("K{n}").as_str(), 0);
        }
        let mut store = Store::new([(1, sig.into())]);
        // A chain of nameless nodes over the fields, the value at its top.
        let kids: Vec<u32> = (0..fields).map(|n| 1000 + n).collect();
        for n in 0..depth {
            let below = match n + 1 == depth {
                true => kids.iter().map(|&n| reference(n)).collect(),
                false => vec![reference(11 + n)],
            };
            let mut node = dict! { "T" => Object::text("n"), "Kids" => below };
            match n {
                0 => node.set("V", reference(1)),
                _ => node.set("Parent", reference(9 + n)),
            };
            store.objects.insert(10 + n, node.into());
        }
        for (n, kid) in kids.iter().enumerate() {
            let under = dict! { "Parent" => reference(9 + depth) };
            store.objects.insert(*kid, field(&format!("f{n}"), under));
        }
        let catalog = catalog(&[10], 3);
        let form = Form::read(&store, &catalog, Rules::Iso, &mut Budget::default()).unwrap();
        let mut budget = Budget::default();
        let read = Signatures::read(
            &store,
            &catalog,
            form.as_ref(),
            Rules::Iso,
            &mut budget,
            &mut (),
        );
        assert_eq!(read.unwrap().signed().len(), fields as usize);
        budget.work_used()
    };
    // The file has some 4,000 entries and nodes, and their products are
    // 100,000 at the least.
    assert!(spent(100, 1000, 40) < 4_000, "{}", spent(100, 1000, 40));

    // Past the budget is an error, of work and of memory.
    let store = Store::new([
        (1, field("a", dict! { "V" => reference(2) })),
        (2, approval().into()),
    ]);
    let catalog = catalog(&[1], 3);
    let form = Form::read(&store, &catalog, Rules::Iso, &mut Budget::default()).unwrap();
    for bounds in [
        Bounds::DEFAULT.with_work(3),
        Bounds::DEFAULT.with_memory(10),
    ] {
        let read = Signatures::read(
            &store,
            &catalog,
            form.as_ref(),
            Rules::Iso,
            &mut bounds.budget(),
            &mut (),
        );
        assert!(matches!(read, Err(Error::Budget(_))), "{read:?}");
    }
}
