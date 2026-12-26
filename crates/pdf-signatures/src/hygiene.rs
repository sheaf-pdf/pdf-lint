//! What the crate's messages and `Debug`s print of a file: each fault's,
//! reason's and error's message one line for a person, quoting nothing of the
//! file; and each value's `Debug` bounded, a text never whole past 64 bytes.

use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, Unreadable, Why, chain, dict};

use crate::{
    Error, Fault, FileError, GapFault, Layout, Lock, SeedValue, Signatures, SubFilter, Unchecked,
    Unplaced,
};

/// Panics unless `words` are one line for a person: no control or format
/// character, and no space but U+0020.
fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

#[test]
fn each_message_is_one_line() {
    let id = ObjectId::new(4, 0);
    let faults = [
        Fault::ReferenceLoop,
        Fault::DamagedObject(id),
        Fault::WrongType { key: "Reference" },
        Fault::BadValue { key: "P" },
        Fault::NamesNothing { key: "V" },
        Fault::NotDirect { key: "Reference" },
        Fault::Twice { key: "Lock" },
        Fault::UnreadableSignature,
        Fault::MissingSignatures,
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    let gaps = [
        GapFault::Pairs,
        GapFault::Start,
        GapFault::Order,
        GapFault::Compressed,
        GapFault::NotDirect,
        GapFault::Contents,
    ];
    said.extend(gaps.iter().map(ToString::to_string));
    let unplaced = [
        Unplaced::Unreadable,
        Unplaced::NoRange,
        Unplaced::BadRange,
        Unplaced::NoContents,
        Unplaced::Twice,
        Unplaced::NoPlace,
    ];
    said.extend(unplaced.iter().map(ToString::to_string));
    let unchecked = [
        Unchecked::PastEnd,
        Unchecked::Overlaps,
        Unchecked::Limit,
        Unchecked::Malformed,
        Unchecked::Signers,
        Unchecked::NoDigest,
        Unchecked::Algorithm("1.2.643.7.1.1.2.2".into()),
        Unchecked::Key,
        Unchecked::Value,
        Unchecked::Encapsulated,
        Unchecked::Collision,
    ];
    said.extend(unchecked.iter().map(ToString::to_string));
    let within = Unchecked::Unplaced(Unplaced::NoRange).to_string();
    assert_eq!(within, Unplaced::NoRange.to_string());
    let exhausted = Bounds::DEFAULT
        .budget()
        .charge_memory(usize::MAX)
        .unwrap_err();
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    let file = FileError::new("the disk failed");
    for error in [
        Error::Budget(exhausted),
        Error::Unreadable(unreadable),
        Error::File(file),
    ] {
        said.push(chain(&error).to_string());
    }
    for (at, words) in said.iter().enumerate() {
        one_line(words);
        assert!(!said[..at].contains(words), "{words}");
    }
}

#[test]
fn debug_output_is_bounded_and_escaped() {
    let long = format!("\u{7}\r\n{}", "x".repeat(500));
    let objects = std::collections::BTreeMap::from([(
        ObjectId::new(1, 0),
        Object::from(dict! {
            "T" => Object::text(&long),
            "FT" => Object::name("Sig"),
            "Lock" => dict! {
                "Action" => Object::name("Include"),
                "Fields" => vec![Object::text(&long)],
            },
            "SV" => dict! {
                "Filter" => Object::name(&long),
                "Reasons" => vec![Object::text(&long)],
                "AppearanceFilter" => Object::text(&long),
                "TimeStamp" => dict! { "URL" => Object::text(&long) },
                "Cert" => dict! {
                    "Subject" => vec![Object::text(&long)],
                    "URL" => Object::text(&long),
                    "URLType" => Object::name(&long),
                    "SignaturePolicyOID" => Object::text(&long),
                    "SignaturePolicyHashValue" => Object::text(&long),
                },
            },
            "V" => dict! { "SubFilter" => Object::name(&long), "Reason" => Object::text(&long) },
        }),
    )]);
    let fields = vec![Object::from(ObjectId::new(1, 0))];
    let catalog = dict! { "AcroForm" => dict! { "Fields" => fields } };
    let budget = &mut Budget::default();
    let form = pdf_forms::Form::read(&objects, &catalog, Rules::Iso, budget).unwrap();
    let read = Signatures::read(
        &objects,
        &catalog,
        form.as_ref(),
        Rules::Iso,
        budget,
        &mut (),
    );
    let signatures = read.unwrap();
    let signature = &signatures.signed()[0];
    assert_eq!(signature.sub_filter().unwrap().name(), long.as_bytes());
    let claims = signature
        .claims(&objects, Rules::Iso, budget, &mut ())
        .unwrap();
    assert_eq!(claims.reason.as_deref(), Some(&*long));
    let field = &form.as_ref().unwrap().fields()[0];
    let seed = SeedValue::read(&objects, field, Rules::Iso, budget, &mut ());
    let seed = seed.unwrap().unwrap();
    assert_eq!(seed.appearance.as_ref(), Some(&long));
    let lock = Lock::read(&objects, field, Rules::Iso, budget, &mut ()).unwrap();
    assert!(matches!(lock.as_ref().unwrap().lock, Lock::Include(_)));
    for debug in [
        format!("{:?}", seed.cert),
        format!("{:?}", seed.time_stamp),
        format!("{lock:?}"),
        format!("{signatures:?}"),
        format!("{signature:?}"),
        format!("{:?}", SubFilter::Other(&[b'x'; 500])),
        format!("{claims:?}"),
        format!(
            "{:?}",
            Layout {
                header: 0,
                revisions: &[None; 500]
            }
        ),
    ] {
        one_line(&debug);
        assert!(!debug.contains(&"x".repeat(65)), "{debug}");
        assert!(debug.len() < 500, "{debug}");
    }
    let debug = format!("{seed:?}");
    one_line(&debug);
    assert!(
        !debug.contains(&"x".repeat(65)) && debug.len() < 1_200,
        "{debug}"
    );
}
