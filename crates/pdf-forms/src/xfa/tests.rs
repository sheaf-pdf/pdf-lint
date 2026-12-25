//! What a form's XFA reads as: its packets by each rules.

use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Str, Unreadable, Value, Why, WithStreams, dict};

use super::{Packet, Packets};
use crate::{Error, Fault, FormKind};

/// The file's first stream.
const A: ObjectId = ObjectId::new(1, 0);

/// Objects 1 and 2, streams, and `more`.
fn objects(more: Vec<(u32, Object)>) -> BTreeMap<ObjectId, Object> {
    let streams = [(1, Object::stream(dict! {})), (2, Object::stream(dict! {}))];
    let each = streams.into_iter().chain(more);
    each.map(|(n, object)| (ObjectId::new(n, 0), object))
        .collect()
}

fn catalog(xfa: impl Into<Object>) -> Dict {
    dict! { "AcroForm" => dict! { "Fields" => Vec::<Object>::new(), "XFA" => xfa.into() } }
}

/// Packets, each its name and its stream's number, and what's told of them.
type Listed = (Option<Vec<(Option<String>, u32)>>, Vec<Fault>);

/// The packets of `xfa`, as (name, stream number), and what's told, by
/// `rules`; which are some exactly where the form's kind says there's XFA.
fn packets(xfa: &Object, more: &[(u32, Object)], rules: Rules) -> Listed {
    let objects = objects(more.to_vec());
    let catalog = catalog(xfa.clone());
    let budget = &mut Budget::default();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let read = Packets::read(&objects, &catalog, rules, budget, &mut told).unwrap();
    let kind = FormKind::read(&objects, &catalog, rules).unwrap();
    assert_eq!(read.is_some(), kind.has_xfa());
    let list = read.map(|packets| {
        assert_eq!(packets.len(), packets.iter().len());
        assert_eq!(packets.is_empty(), packets.is_empty());
        let one = |packet: &Packet<'_>| {
            let name = packet.name();
            let name = name.map(|name| String::from_utf8_lossy(name).into_owned());
            (name, packet.stream().number)
        };
        packets.iter().map(one).collect()
    });
    (list, told.into_iter().map(|(_, fault)| fault).collect())
}

fn text(s: &str) -> Object {
    Object::text(s)
}

fn to(n: u32) -> Object {
    Object::reference(n)
}

/// Each shape of `/XFA` as `FPDF_GetXFAPacketCount` and its kin read it, as of
/// chromium/8152, and as ISO 32000-2 has it beside.
#[test]
fn packets_are_pdfiums_and_isos() {
    let named = |name: &str, n: u32| (Some(name.to_owned()), n);
    let both = || Some(vec![named("template", 1), named("datasets", 2)]);
    let pair = || vec![text("template"), to(1), text("datasets"), to(2)];
    let skipped = Fault::XfaPairSkipped;
    let wrong = || Fault::WrongType { key: "XFA" };
    let same = |list: Option<Vec<_>>, told: Vec<Fault>| -> [Listed; 2] {
        [(list.clone(), told.clone()), (list, told)]
    };
    let second = |item: Object| vec![text("template"), item, text("datasets"), to(2)];
    let only = |n: u32| Some(vec![named("datasets", n)]);
    let array = |items: Vec<Object>| Object::from(items);
    let utf16 = Object::from(Value::String(
        Str::Bytes(b"\xfe\xff\0A".to_vec().into()),
        None,
    ));

    // By PDFium's rules, then by ISO's.
    type Case = (&'static str, Object, Vec<(u32, Object)>, [Listed; 2]);
    let cases: Vec<Case> = vec![
        ("array", array(pair()), vec![], same(both(), vec![])),
        ("stream", to(1), vec![], same(Some(vec![(None, 1)]), vec![])),
        (
            "array by reference",
            to(3),
            vec![(3, array(pair()))],
            same(both(), vec![]),
        ),
        (
            "array by two references",
            to(3),
            vec![(3, to(4)), (4, array(pair()))],
            [(Some(vec![]), vec![wrong()]), (both(), vec![])],
        ),
        (
            "name by reference",
            array(vec![to(3), to(1), text("datasets"), to(2)]),
            vec![(3, text("template"))],
            [(only(2), vec![skipped(0)]), (both(), vec![])],
        ),
        (
            "a name object",
            array(vec![
                Object::name("template"),
                to(1),
                text("datasets"),
                to(2),
            ]),
            vec![],
            same(only(2), vec![skipped(0)]),
        ),
        (
            "an odd item",
            array(vec![text("template"), to(1), text("datasets")]),
            vec![],
            same(Some(vec![named("template", 1)]), vec![skipped(1)]),
        ),
        (
            "out of step",
            array(vec![to(1), text("template"), to(2), text("datasets")]),
            vec![],
            same(Some(vec![]), vec![skipped(0), skipped(1)]),
        ),
        (
            "a missing stream",
            array(second(to(9))),
            vec![],
            same(only(2), vec![skipped(0)]),
        ),
        (
            "a stream by two references",
            array(second(to(3))),
            vec![(3, to(1))],
            [(only(2), vec![skipped(0)]), (both(), vec![])],
        ),
        (
            "a dictionary",
            array(second(Object::from(dict! {}))),
            vec![],
            same(only(2), vec![skipped(0)]),
        ),
        (
            "a name twice",
            array(vec![text("template"), to(1), text("template"), to(2)]),
            vec![],
            same(
                Some(vec![named("template", 1), named("template", 2)]),
                vec![],
            ),
        ),
        (
            "an empty name",
            array(vec![text(""), to(1)]),
            vec![],
            same(Some(vec![named("", 1)]), vec![]),
        ),
        (
            "a name in UTF-16",
            array(vec![utf16, to(1)]),
            vec![],
            same(
                Some(vec![(
                    Some(String::from_utf8_lossy(b"\xfe\xff\0A").into_owned()),
                    1,
                )]),
                vec![],
            ),
        ),
        (
            "a number",
            Object::from(7),
            vec![],
            [(Some(vec![]), vec![wrong()]), (None, vec![wrong()])],
        ),
        ("nothing", array(vec![]), vec![], same(Some(vec![]), vec![])),
        // No file writes these: an object model may hold a stream so.
        (
            "a stream with no number",
            array(second(Object::stream(dict! {}))),
            vec![],
            same(only(2), vec![skipped(0)]),
        ),
        (
            "the one stream with no number",
            Object::stream(dict! {}),
            vec![],
            same(Some(vec![]), vec![wrong()]),
        ),
    ];
    for (what, xfa, more, [pdfium, iso]) in cases {
        assert_eq!(packets(&xfa, &more, Rules::Pdfium), pdfium, "{what}");
        assert_eq!(packets(&xfa, &more, Rules::Iso), iso, "{what} by ISO's");
    }
    // No form, and a form without the entry.
    let store = objects(vec![]);
    for catalog in [dict! {}, dict! { "AcroForm" => dict! {} }] {
        for rules in [Rules::Iso, Rules::Pdfium] {
            let budget = &mut Budget::default();
            let read = Packets::read(&store, &catalog, rules, budget, &mut ());
            assert_eq!(read.unwrap(), None);
        }
    }
}

#[test]
fn a_packet_is_found_by_its_first_name() {
    let objects = objects(vec![]);
    let catalog = catalog(vec![
        text("config"),
        to(2),
        text("template"),
        to(1),
        text("template"),
        to(2),
    ]);
    let budget = &mut Budget::default();
    let packets = Packets::read(&objects, &catalog, Rules::Pdfium, budget, &mut ());
    let packets = packets.unwrap().unwrap();
    assert_eq!(packets.get("template").unwrap().stream(), A);
    assert_eq!(packets.get("Template"), None);
}

/// A name the reader left as ciphertext names no packet that can be told.
#[test]
fn a_name_still_ciphertext_is_locked() {
    let ciphertext = || {
        Object::from(Value::String(
            Str::Encrypted(b"sealed".to_vec().into()),
            None,
        ))
    };
    let direct = (vec![], ciphertext(), Rules::Pdfium);
    let through = (vec![(3, ciphertext())], to(3), Rules::Iso);
    for (more, name, rules) in [direct, through] {
        let objects = objects(more);
        let catalog = catalog(vec![name, to(1)]);
        let budget = &mut Budget::default();
        let read = Packets::read(&objects, &catalog, rules, budget, &mut ());
        assert!(
            matches!(&read, Err(Error::Unreadable(unreadable)) if unreadable.why == Why::Locked),
            "{read:?}"
        );
    }
}

/// A packet's data is its stream's, or gone without and told where the file
/// broke it; a reason of the caller's fails the call.
#[test]
fn a_packets_data_is_gone_without_where_the_file_broke_it() {
    let store = objects(vec![]);
    let catalog = catalog(to(1));
    let budget = &mut Budget::default();
    let packets = Packets::read(&store, &catalog, Rules::Iso, budget, &mut ());
    let packet = *packets.unwrap().unwrap().iter().next().unwrap();
    let read = |why: Option<Why>| {
        let file = WithStreams::new(&store, move |id: ObjectId, _: usize| match why {
            Some(why) => Err(Unreadable::new(id, why, "it doesn't read")),
            None => Ok(b"<a/>".to_vec()),
        });
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let data = packet.data(&file, &mut Budget::default(), &mut told);
        let data = data.map(|data| data.map(std::borrow::Cow::into_owned));
        let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
        (data, told)
    };
    let (data, told) = read(None);
    assert_eq!((data.unwrap(), told), (Some(b"<a/>".to_vec()), vec![]));
    for (why, fault) in [
        (Why::Damaged, Fault::DamagedObject(A)),
        (Why::Filter, Fault::Undecoded(A)),
    ] {
        let (data, told) = read(Some(why));
        assert_eq!((data.unwrap(), told), (None, vec![fault]));
    }
    for why in [Why::Limit, Why::Locked, Why::Source] {
        let (data, told) = read(Some(why));
        assert!(matches!(data, Err(Error::Unreadable(unreadable)) if unreadable.why == why));
        assert!(told.is_empty());
    }
}

/// Finding the packets costs a unit a pair, past which it's refused.
#[test]
fn packets_past_the_budget_are_refused() {
    let objects = objects(vec![]);
    let catalog = catalog(vec![text("template"), to(1), text("datasets"), to(2)]);
    let read = |bounds: Bounds| {
        let budget = &mut bounds.budget();
        Packets::read(&objects, &catalog, Rules::Pdfium, budget, &mut ())
    };
    assert_eq!(
        read(Bounds::DEFAULT.with_work(2)).unwrap().unwrap().len(),
        2
    );
    for small in [
        Bounds::DEFAULT.with_work(1),
        Bounds::DEFAULT.with_memory(size_of::<Packet<'_>>()),
    ] {
        assert!(matches!(read(small), Err(Error::Budget(_))));
    }
}

/// The seeds whose forms have XFA pass the fuzz body's checks, whole, cut
/// short, and with a byte flipped.
#[test]
fn fuzz_seeds_pass_the_checks() {
    for seed in super::fuzz::SEEDS {
        crate::fuzz::check(seed);
        for cut in (0..seed.len()).step_by(29) {
            crate::fuzz::check(&seed[..cut]);
            let mut flipped = seed.to_vec();
            flipped[cut] ^= 0x20;
            crate::fuzz::check(&flipped);
        }
    }
}
