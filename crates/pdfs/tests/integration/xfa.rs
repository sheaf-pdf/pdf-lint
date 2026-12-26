//! A form's XFA copy read through the facade, by the file's rules, password
//! and bounds, in files written by hand (`xfa` feature). What its packets hold
//! and how they're read is pdf-forms', whose tests hold it.

use pdf_fixtures::fixture::{self, Body, Xref};
use pdfs::forms::xfa::{Agreement, Part, Unread, Xfa, XfaValue};
use pdfs::forms::{self, Fault};
use pdfs::pdf_crypt::writer::{Kind, Settings};
use pdfs::pdf_objects::{Dict, dict};
use pdfs::prelude::*;

/// A template of one subform of two text fields, the first with a tooltip.
const TEMPLATE: &str = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="form1">
<field name="name"><assist><toolTip>Your name</toolTip></assist></field>
<field name="town"/>
</subform></template>"#;

/// The template's data.
const DATASETS: &str = r#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/">
<xfa:data><form1><name>Ada</name><town>London</town></form1></xfa:data></xfa:datasets>"#;

/// The names of a file's packets and the numbers of the streams they're in.
type Named<'a> = [(&'a str, u32)];

fn r(n: u32) -> Object {
    Object::reference(n)
}

/// A file of one page and a form of `form1[0].name[0]`, of "Grace", and
/// `form1[0].town[0]`, of "London"; stream 10 its template, and stream 11 its
/// data. `xfa` is the form's `/XFA`, where it has one.
fn objects(xfa: Option<Object>) -> Vec<(u32, Body)> {
    let field = |name: &str, value: &str| {
        Body::from(dict! {
            "FT" => Object::name("Tx"), "T" => Object::text(name), "Parent" => r(6),
            "V" => Object::text(value),
        })
    };
    let mut form = dict! { "Fields" => vec![r(6)] };
    if let Some(xfa) = xfa {
        form.set("XFA", xfa);
    }
    let catalog = dict! {
        "Type" => Object::name("Catalog"), "Pages" => r(2), "AcroForm" => r(5),
    };
    let pages = dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 };
    let page = dict! { "Type" => Object::name("Page"), "Parent" => r(2) };
    let subform = dict! { "T" => Object::text("form1[0]"), "Kids" => vec![r(7), r(8)] };
    vec![
        (1, Body::from(catalog)),
        (2, Body::from(pages)),
        (3, Body::from(page)),
        (5, Body::from(form)),
        (6, Body::from(subform)),
        (7, field("name[0]", "Grace")),
        (8, field("town[0]", "London")),
        (10, Body::stream(dict! {}, TEMPLATE.as_bytes())),
        (11, Body::stream(dict! {}, DATASETS.as_bytes())),
    ]
}

/// An `/XFA` of these packets.
fn packets(named: &Named<'_>) -> Object {
    let pair = |&(name, stream): &(&str, u32)| [Object::text(name), r(stream)];
    Object::from(named.iter().flat_map(pair).collect::<Vec<_>>())
}

const BOTH: &Named<'_> = &[("template", 10), ("datasets", 11)];

fn root() -> Dict {
    dict! { "Root" => r(1) }
}

fn written(objects: &[(u32, Body)]) -> Vec<u8> {
    fixture::file("1.7", objects, root(), Xref::Table)
}

/// Each packet's name and data.
fn data(pdf: &Pdf<&[u8]>, xfa: &Xfa<'_>) -> Vec<(String, Vec<u8>)> {
    let mut budget = Budget::from_bounds(pdf.bounds());
    (xfa.packets().iter())
        .map(|packet| {
            let name = String::from_utf8(packet.name().unwrap().to_vec()).unwrap();
            let data = packet.data(pdf.reading(), &mut budget, &mut ()).unwrap();
            (name, data.unwrap().into_owned())
        })
        .collect()
}

/// The packets, the fields and the data of [`BOTH`], and whether each of the
/// form's fields has the value the data has for it.
fn holds_both(pdf: &Pdf<&[u8]>) {
    let xfa = pdf.xfa().unwrap().unwrap();
    let whole = Part::Read { stopped: None };
    assert_eq!((xfa.template(), xfa.datasets()), (&whole, &whole));
    let wanted = [("template", TEMPLATE), ("datasets", DATASETS)]
        .map(|(name, data)| (name.to_owned(), data.as_bytes().to_vec()));
    assert_eq!(data(pdf, &xfa), wanted);

    let names: Vec<_> = (0..xfa.fields().len())
        .map(|index| xfa.full_name(index).unwrap())
        .collect();
    assert_eq!(names, ["form1[0].name[0]", "form1[0].town[0]"]);
    assert_eq!(xfa.fields()[0].tooltip(), Some("Your name"));
    assert_eq!(xfa.value(0), Some(XfaValue::Text("Ada")));
    assert_eq!(xfa.value(1), Some(XfaValue::Text("London")));

    let form = pdf.form().unwrap().unwrap();
    let mut budget = Budget::from_bounds(pdf.bounds());
    let mut fields = Vec::new();
    for index in 0..form.fields().len() {
        let agreement = xfa.compare(&form, index, &mut budget).unwrap();
        fields.push((form.full_name(index).unwrap(), agreement));
    }
    let wanted = [
        ("form1[0]", None),
        ("form1[0].name[0]", Some(Agreement::Differs)),
        ("form1[0].town[0]", Some(Agreement::Same)),
    ]
    .map(|(name, agreement)| (name.to_owned(), agreement));
    assert_eq!(fields, wanted);
}

/// A hybrid form's XFA is read beside its fields, and the two compared; a file
/// with no form, and one whose form has no XFA, have none. A document edited
/// from the file is saved with it as it was.
#[test]
fn a_hybrid_forms_xfa_is_read_beside_its_fields() {
    let file = written(&objects(Some(packets(BOTH))));
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    holds_both(&pdf);
    let saved = pdf.edit().unwrap().to_bytes().unwrap();
    holds_both(&pdfs::from_bytes(&saved[..]).unwrap());

    let mut no_form = objects(None);
    let catalog = dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) };
    no_form[0].1 = Body::from(catalog);
    for objects in [objects(None), no_form] {
        let file = written(&objects);
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        assert!(pdf.xfa().unwrap().is_none());
        let mut faults = Vec::new();
        assert!(pdf.xfa_with(&mut faults).unwrap().is_none());
        assert!(faults.is_empty(), "{faults:?}");
    }

    // No catalog to look for a form in.
    let file = fixture::file("1.7", &objects(None), dict! { "Root" => r(9) }, Xref::Table);
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    assert!(matches!(pdf.xfa(), Err(Error::NoCatalog)));
}

/// An encrypted file's packets come out decrypted once a password opens it.
/// Until then its XFA is refused as locked, its packets' names being strings,
/// and so is one stream, which has no name.
#[test]
fn an_encrypted_files_xfa_is_read_decrypted() {
    let settings = Settings {
        kind: Kind::Aes256,
        user: b"user",
        owner: b"owner",
        p: -4,
        id: b"0123456789abcdef",
        encrypt_metadata: true,
    };
    let given = [Password("user")];
    let mut options = Options::DEFAULT;
    options.passwords = &given;

    let file = fixture::encrypted(&settings, &objects(Some(packets(BOTH))), root());
    let within = |part: &str| {
        file.windows(part.len())
            .any(|bytes| bytes == part.as_bytes())
    };
    assert!(!within(TEMPLATE) && !within(DATASETS));
    holds_both(&options.from_bytes(&file[..]).unwrap());

    let one = fixture::encrypted(&settings, &objects(Some(r(11))), root());
    let pdf = options.from_bytes(&one[..]).unwrap();
    let xfa = pdf.xfa().unwrap().unwrap();
    assert_eq!(xfa.template(), &Part::Absent);
    let name = xfa.data().get("form1.name").unwrap();
    assert_eq!(name.text(), Some("Ada"));

    for file in [&file, &one] {
        let locked = pdfs::from_bytes(&file[..]).unwrap();
        assert_eq!(*locked.encryption(), Encryption::Locked);
        let refused = locked.xfa().unwrap_err();
        assert!(matches!(refused, Error::Forms(_)), "{refused:?}");
        assert_eq!(refused.unreadable().unwrap().why, Why::Locked);
    }
}

/// The packets are those the file's rules find: a name given by reference is
/// one by ISO 32000-2's, and by PDFium's, the facade's own, its pair is passed
/// over and told.
#[test]
fn a_files_xfa_is_read_by_its_rules() {
    let xfa = vec![r(12), r(10), Object::text("datasets"), r(11)];
    let mut objects = objects(Some(Object::from(xfa)));
    objects.push((12, Body::Object(Object::text("template"))));
    let file = written(&objects);
    let read = |rules| {
        let mut options = Options::DEFAULT;
        options.rules = rules;
        let pdf = options.from_bytes(&file[..]).unwrap();
        let mut faults = Vec::new();
        let xfa = pdf.xfa_with(&mut faults).unwrap().unwrap();
        let quiet = pdf.xfa().unwrap().unwrap();
        assert_eq!(format!("{quiet:?}"), format!("{xfa:?}"));
        let faults: Vec<_> = faults.into_iter().map(|(_, fault)| fault).collect();
        (xfa.packets().len(), xfa.fields().len(), faults)
    };
    assert_eq!(Options::DEFAULT.rules, Rules::Pdfium);
    assert_eq!(read(Rules::Pdfium), (1, 0, vec![Fault::XfaPairSkipped(0)]));
    assert_eq!(read(Rules::Iso), (2, 2, vec![]));
}

/// The read is within the file's bounds: past a budget of them it's refused,
/// and a packet longer than `stream_bytes` is unread, the other read.
#[test]
fn a_files_xfa_is_read_within_its_bounds() {
    let file = written(&objects(Some(packets(BOTH))));
    let under = |bounds: Bounds| {
        let mut options = Options::DEFAULT;
        options.bounds = bounds;
        options.from_bytes(&file[..]).unwrap()
    };
    for bounds in [
        Bounds::DEFAULT.with_work(2),
        Bounds::DEFAULT.with_memory(TEMPLATE.len()),
    ] {
        let pdf = under(bounds);
        for refused in [pdf.xfa(), pdf.xfa_with(&mut Vec::new())] {
            let refused = refused.unwrap_err();
            assert!(
                matches!(refused, Error::Forms(forms::Error::Budget(_))),
                "{refused:?}"
            );
            assert!(refused.budget().is_some());
        }
    }

    assert!(DATASETS.len() < TEMPLATE.len());
    let pdf = under(Bounds::DEFAULT.with_stream_bytes(DATASETS.len()));
    let xfa = pdf.xfa().unwrap().unwrap();
    assert_eq!(xfa.template(), &Part::Unread(Unread::TooLong));
    assert_eq!(xfa.datasets(), &Part::Read { stopped: None });
    let town = xfa.data().get("form1.town").unwrap();
    assert_eq!(town.text(), Some("London"));
}
