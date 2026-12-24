//! What the crate's messages and `Debug`s print of a file: each fault's and
//! error's message one line for a person, quoting nothing of the file; and
//! each value's `Debug` bounded, a text never whole past 64 bytes.

use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, Unreadable, Why, chain, dict};

use crate::{Error, Fault, Signatures, SubFilter};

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
        Fault::UnreadableSignature,
        Fault::MissingSignatures,
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    let exhausted = Bounds::DEFAULT
        .budget()
        .charge_memory(usize::MAX)
        .unwrap_err();
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    for error in [Error::Budget(exhausted), Error::Unreadable(unreadable)] {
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
    assert_eq!(claims.reason, Some(long));
    for debug in [
        format!("{signatures:?}"),
        format!("{signature:?}"),
        format!("{:?}", SubFilter::Other(&[b'x'; 500])),
        format!("{claims:?}"),
    ] {
        one_line(&debug);
        assert!(!debug.contains(&"x".repeat(65)), "{debug}");
        assert!(debug.len() < 400, "{debug}");
    }
}
