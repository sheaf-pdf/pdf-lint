//! What a form's XFA reads as: its packets by each rules, its data, and each
//! way it doesn't read.

use std::borrow::Cow;
use std::collections::BTreeMap;

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{
    Dict, Object, ObjectId, Resolve, Str, Streams, Unreadable, Value, Why, WithStreams, dict,
};

use super::{DataKind, Datasets, Encoding, Packet, Packets, Part, Stop, StopWhy, Unread, Xfa};
use crate::hygiene::{bounded, long, one_line};
use crate::limits::Caps;
use crate::{Error, Fault, FormKind, XFA_BINDINGS, XFA_DEPTH};

const DATA_NS: &str = "http://www.xfa.org/schema/xfa-data/1.0/";

/// The number of the file's streams, their data, and its other objects.
pub(super) const A: ObjectId = ObjectId::new(1, 0);
pub(super) const B: ObjectId = ObjectId::new(2, 0);

/// Objects 1 and 2, streams, and `more`.
pub(super) fn objects(more: Vec<(u32, Object)>) -> BTreeMap<ObjectId, Object> {
    let streams = [(1, Object::stream(dict! {})), (2, Object::stream(dict! {}))];
    let each = streams.into_iter().chain(more);
    each.map(|(n, object)| (ObjectId::new(n, 0), object))
        .collect()
}

pub(super) fn catalog(xfa: impl Into<Object>) -> Dict {
    dict! { "AcroForm" => dict! { "Fields" => Vec::<Object>::new(), "XFA" => xfa.into() } }
}

/// Packets, each its name and its stream's number, and what's told of them.
type Listed = (Option<Vec<(Option<String>, u32)>>, Vec<Fault>);
/// How far a packet's data read, the data, and what's told of it.
type Told = (Part, Datasets, Vec<(Place, Fault)>);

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

pub(super) fn text(s: &str) -> Object {
    Object::text(s)
}

pub(super) fn to(n: u32) -> Object {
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
            "a stream with no number, in an array that has one",
            to(3),
            vec![(3, array(second(Object::stream(dict! {}))))],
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

/// What reading `/XFA`'s one packet `named` (none for the one stream) gives,
/// whose data is `packet`, by `caps` and within `bounds`; alike with no sink.
fn read_in(
    named: Option<&str>,
    packet: &[u8],
    caps: &Caps,
    bounds: &Bounds,
) -> Result<Told, Error> {
    let store = objects(vec![]);
    let catalog = match named {
        Some(name) => catalog(vec![text(name), to(1)]),
        None => catalog(to(1)),
    };
    let file = WithStreams::new(&store, |_: ObjectId, _: usize| Ok(packet.to_vec()));
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut bounds.budget();
    let read = Xfa::read_under(file, &catalog, Rules::Pdfium, caps, budget, &mut told);
    let budget = &mut bounds.budget();
    let quiet = Xfa::read_under(file, &catalog, Rules::Pdfium, caps, budget, &mut ());
    let (read, quiet) = match (read, quiet) {
        (Ok(read), Ok(quiet)) => (read.unwrap(), quiet.unwrap()),
        (Err(error), Err(_)) => return Err(error),
        (read, quiet) => panic!("{read:?} and {quiet:?} with no sink"),
    };
    assert_eq!(read.datasets(), quiet.datasets());
    assert_eq!(shown(read.data()), shown(quiet.data()));
    assert_eq!(read.packets().len(), 1);
    Ok((read.datasets().clone(), read.data().clone(), told))
}

/// [`read_in`] of a datasets packet, within the constants.
fn read(packet: &[u8]) -> (Part, Datasets, Vec<Fault>) {
    let read = read_in(Some("datasets"), packet, &Caps::DEFAULT, &Bounds::DEFAULT);
    let (part, data, told) = read.unwrap();
    (
        part,
        data,
        told.into_iter().map(|(_, fault)| fault).collect(),
    )
}

/// The data of a packet that reads whole with nothing to tell, whose `data`
/// holds `inside`.
fn data_of(inside: &str) -> Datasets {
    let (part, data, told) = read(datasets(inside).as_bytes());
    assert_eq!((part, told), (WHOLE, vec![]), "{inside}");
    data
}

pub(super) const WHOLE: Part = Part::Read { stopped: None };

/// A datasets packet whose `data` holds `inside`.
pub(super) fn datasets(inside: &str) -> String {
    format!(
        "<xfa:datasets xmlns:xfa=\"{DATA_NS}\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
         <xfa:data>{inside}</xfa:data></xfa:datasets>"
    )
}

/// Each node by its path, with its text, `{}` for a group and `?` for one
/// lost; each found again by that path.
fn shown(data: &Datasets) -> Vec<(String, String)> {
    let each = data.nodes().enumerate().map(|(index, node)| {
        assert_eq!(node.index(), index);
        let path = data.path(index).unwrap();
        assert_eq!(data.get(&path).map(|node| node.index()), Some(index));
        let text = match (node.kind(), node.is_lost()) {
            (DataKind::Group, _) => "{}",
            (DataKind::Value, true) => "?",
            (DataKind::Value, false) => node.text().unwrap(),
        };
        assert_eq!(
            node.text().is_some(),
            text.is_empty() || !["{}", "?"].contains(&text)
        );
        (path, text.to_owned())
    });
    each.collect()
}

/// [`shown`] against `(path, text)`s.
#[track_caller]
fn holds(data: &Datasets, expected: &[(&str, &str)]) {
    let shown = shown(data);
    let shown: Vec<(&str, &str)> = shown.iter().map(|(a, b)| (&**a, &**b)).collect();
    assert_eq!(shown, expected);
}

#[test]
fn values_are_read_by_path_and_repeated_names_in_order() {
    let data = data_of(
        "\n<form1>\n <name>Ada</name>\n <row><n>1</n></row>\n <row><n>2</n><n>3</n></row>\n \
         <name>Eve</name><none/></form1><other>x</other>",
    );
    holds(
        &data,
        &[
            ("form1", "{}"),
            ("form1.name", "Ada"),
            ("form1.row", "{}"),
            ("form1.row.n", "1"),
            ("form1.row[1]", "{}"),
            ("form1.row[1].n", "2"),
            ("form1.row[1].n[1]", "3"),
            ("form1.name[1]", "Eve"),
            ("form1.none", ""),
            ("other", "x"),
        ],
    );
    let second = data.get("form1.row[1]").unwrap();
    assert_eq!((second.name(), second.nth()), ("row", 1));
    assert_eq!(second.parent(), Some(0));
    assert_eq!(data.get("form1").unwrap().parent(), None);
    // The first may say so, a name out of its place finds nothing, and what
    // isn't a path neither.
    assert_eq!(data.get("form1[0].name[0]").unwrap().text(), Some("Ada"));
    for none in [
        "",
        ".",
        "form1.",
        ".form1",
        "name",
        "form1.name[2]",
        "form1.name[",
        "form1.name[]",
        "form1.name[+1]",
        "form1.name[*]",
        "form1.name[1]x",
        "form1.name[99999999999]",
        "form1\\",
        "form1.name.x",
    ] {
        assert!(data.get(none).is_none(), "{none:?}");
    }
    assert!(data.node(10).is_none() && data.path(10).is_none());
}

/// A period in a name is no step of a path.
#[test]
fn a_period_in_a_name_is_escaped_in_its_path() {
    let data = data_of("<a.b><c>1</c><c.d>2</c.d></a.b><a><b>3</b></a>");
    holds(
        &data,
        &[
            ("a\\.b", "{}"),
            ("a\\.b.c", "1"),
            ("a\\.b.c\\.d", "2"),
            ("a", "{}"),
            ("a.b", "3"),
        ],
    );
    assert_eq!(data.get("a\\.b").unwrap().name(), "a.b");
}

/// Names are local: a prefix is no part of one, whatever namespace it's in.
#[test]
fn a_name_is_without_its_prefix() {
    let data = data_of("<p:a xmlns:p=\"urn:p\"><p:b>1</p:b><b>2</b><q:b>3</q:b></p:a>");
    holds(
        &data,
        &[("a", "{}"), ("a.b", "1"), ("a.b[1]", "2"), ("a.b[2]", "3")],
    );
}

/// `dataNode` says a node's kind, then a `contentType`, then what's in it.
#[test]
fn a_nodes_kind_is_what_its_marked() {
    let data = data_of(
        "<g xfa:dataNode=\"dataGroup\"/>\
         <g xfa:dataNode=\"dataGroup\">text</g>\
         <v xfa:dataNode=\"dataValue\">a<b>b<c>c</c></b>d<b/></v>\
         <odd xfa:dataNode=\"other\">1</odd>\
         <picture xfa:contentType=\"image/png\">QUJD</picture>\
         <picture xfa:contentType=\"image/png\">1<x>2</x></picture>\
         <empty xfa:contentType=\"\"><x>1</x></empty>\
         <unmarked dataNode=\"dataValue\" contentType=\"a\"><x>1</x></unmarked>",
    );
    holds(
        &data,
        &[
            ("g", "{}"),
            ("g[1]", "{}"),
            ("v", "abcd"),
            ("v.b", "bc"),
            ("v.b.c", "c"),
            ("v.b[1]", ""),
            ("odd", "1"),
            ("picture", "QUJD"),
            ("picture[1]", "12"),
            ("picture[1].x", "2"),
            ("empty", "{}"),
            ("empty.x", "1"),
            ("unmarked", "{}"),
            ("unmarked.x", "1"),
        ],
    );
}

#[test]
fn a_nil_value_is_empty_and_says_so() {
    let data = data_of(
        "<a xsi:nil=\"true\"/><b xsi:nil=\"true\">text</b><c xsi:nil=\"false\">1</c>\
         <d nil=\"true\">2</d><e xsi:nil=\"true\"><f>3</f></e>\
         <v xfa:dataNode=\"dataValue\" xsi:nil=\"true\">4<w>5</w></v>",
    );
    holds(
        &data,
        &[
            ("a", ""),
            ("b", ""),
            ("c", "1"),
            ("d", "2"),
            ("e", "{}"),
            ("e.f", "3"),
            ("v", ""),
        ],
    );
    let nil: Vec<&str> = (data.nodes().filter(|node| node.is_nil()))
        .map(|node| node.name())
        .collect();
    assert_eq!(nil, ["a", "b", "v"]);
}

/// A value's XHTML is its text, and no node; in a group, it's a node.
#[test]
fn rich_text_is_its_text() {
    let body = "xmlns=\"http://www.w3.org/1999/xhtml\"";
    let data = data_of(&format!(
        "<note><body {body}><p>one <b>two</b></p><p>three<br/>four</p></body></note>\
         <note xfa:contentType=\"text/html\"><body {body}><p>five</p></body></note>\
         <g><x>1</x><body {body}>six</body></g>\
         <h><body {body}>gone</body><x>2</x></h>"
    ));
    holds(
        &data,
        &[
            ("note", "one twothree\nfour"),
            ("note[1]", "five"),
            ("g", "{}"),
            ("g.x", "1"),
            ("g.body", "six"),
            ("h", "{}"),
            ("h.x", "2"),
        ],
    );
}

/// CDATA is text as it's written, a character reference its character, the
/// five entities XML has theirs, and a line end `\n`.
#[test]
fn cdata_and_references_are_text() {
    let data = data_of(
        "<a>1 <![CDATA[<b>&amp;</b>]]> 2</a><b>&lt;&gt;&amp;&quot;&apos;&#65;&#x1F600;</b>\
         <c>x\r\ny\rz&#13;</c><d>  kept  </d><e>a<!-- no -->b<?pi no?>c</e>",
    );
    holds(
        &data,
        &[
            ("a", "1 <b>&amp;</b> 2"),
            ("b", "<>&\"'A\u{1F600}"),
            ("c", "x\ny\nz\r"),
            ("d", "  kept  "),
            ("e", "abc"),
        ],
    );
}

/// A reference that stands for nothing known takes its value's text, told
/// once, and no other's; one in a group beside its nodes takes nothing.
#[test]
fn a_reference_to_nothing_known_loses_its_value() {
    let (part, data, told) = read(
        datasets(
            "<a>1&name;2&name;</a><b>fish & chips</b><c>&#0;</c>\
             <v xfa:dataNode=\"dataValue\">1<w>&name;</w></v><d>4</d><g><h>5</h>&name;</g>",
        )
        .as_bytes(),
    );
    assert_eq!(part, WHOLE);
    holds(
        &data,
        &[
            ("a", "?"),
            ("b", "?"),
            ("c", "?"),
            ("v", "?"),
            ("v.w", "?"),
            ("d", "4"),
            ("g", "{}"),
            ("g.h", "5"),
        ],
    );
    assert_eq!(told, vec![Fault::XfaValue; 4]);
}

/// No entity a DOCTYPE declares is expanded, and none is fetched.
#[test]
fn a_doctypes_entities_arent_expanded() {
    let packet = format!(
        "<?xml version=\"1.0\"?><!DOCTYPE d [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;\">\
         <!ENTITY f SYSTEM \"file:///etc/hostname\">]>{}",
        datasets("<x>&b;</x><y>&f;</y><z>1</z>")
    );
    let (part, data, told) = read(packet.as_bytes());
    assert_eq!(part, WHOLE);
    holds(&data, &[("x", "?"), ("y", "?"), ("z", "1")]);
    assert_eq!(told, vec![Fault::XfaValue; 2]);
}

/// Only the first `data` is the form's, and only in XFA's namespace.
#[test]
fn the_first_data_is_read() {
    let packet = format!(
        "<d:datasets xmlns:d=\"{DATA_NS}\"><d:dataDescription><no/></d:dataDescription>\
         <data><no/></data><d:data><yes>1</yes></d:data><d:data><no/></d:data></d:datasets><after"
    );
    let (part, data, told) = read(packet.as_bytes());
    holds(&data, &[("yes", "1")]);
    // What follows the root isn't read.
    assert_eq!((part, told), (WHOLE, vec![]));
}

/// None, some with nothing in it, one that doesn't read and one that reads in
/// part are four answers.
#[test]
fn absent_empty_unread_and_part_read_are_told_apart() {
    let caps = &Caps::DEFAULT;
    let of = |named, packet: &str| {
        let read = read_in(named, packet.as_bytes(), caps, &Bounds::DEFAULT).unwrap();
        (read.0, read.1.len(), read.2.len())
    };
    assert_eq!(of(Some("template"), "<template/>"), (Part::Absent, 0, 0));
    assert_eq!(of(Some("datasets"), &datasets("")), (WHOLE, 0, 0));
    let unread = Part::Unread(Unread::Root);
    assert_eq!(of(Some("datasets"), "<a/>"), (unread.clone(), 0, 1));
    assert_eq!(of(Some("datasets"), ""), (unread.clone(), 0, 1));
    let packet = datasets("<a>1</a><b/>");
    let (part, nodes, told) = of(Some("datasets"), &packet[..packet.len() - 1]);
    assert!(matches!(part, Part::Read { stopped: Some(_) }), "{part:?}");
    assert_eq!((nodes, told), (2, 1));

    // The one stream that holds the whole: its datasets, or none.
    let xdp = |inside: &str| {
        format!(
            "<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"><config><x/></config>{inside}</xdp:xdp>"
        )
    };
    assert_eq!(of(None, &xdp(&datasets("<a>1</a>"))), (WHOLE, 1, 0));
    assert_eq!(of(None, &xdp("")), (Part::Absent, 0, 0));
    assert_eq!(
        of(None, "<template><field/></template>"),
        (Part::Absent, 0, 0)
    );
    let template = "<template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\"/>";
    assert_eq!(of(None, template), (Part::Absent, 0, 0));
    assert_eq!(of(None, "<html/>"), (unread.clone(), 0, 1));
    // A datasets packet may be an xdp too, but not one without them.
    assert_eq!(
        of(Some("datasets"), &xdp(&datasets("<a>1</a>"))),
        (WHOLE, 1, 0)
    );
    assert_eq!(of(Some("datasets"), &xdp("")), (unread, 0, 1));
    let twice = format!("{}{}", datasets("<a>1</a>"), datasets("<b/><c/>"));
    assert_eq!(of(None, &xdp(&twice)), (WHOLE, 1, 1));
}

/// A file whose object 1 is the stream of a template and of datasets, whose
/// object 6 is damaged, and which has no other.
#[derive(Clone, Copy)]
struct Broken<'o>(&'o Object);

impl<'o> Resolve<'o> for Broken<'o> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        match id.number {
            1 => Ok(Some(self.0)),
            6 => Err(Unreadable::new(id, Why::Damaged, "it doesn't read")),
            _ => Ok(None),
        }
    }
}

impl Streams for Broken<'_> {
    fn decoded(&self, _: ObjectId, _: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        let whole = format!(
            "<xdp xmlns=\"http://ns.adobe.com/xdp/\"><template xmlns=\"\"/>{}</xdp>",
            datasets("<a/>")
        );
        Ok(whole.into_bytes().into())
    }
}

/// A packet that's there and whose stream is damaged, missing or something else
/// isn't one that's absent, nor is one in an `/XFA` that's such itself.
#[test]
fn a_packet_with_no_stream_is_unread() {
    let stream = Object::stream(dict! {});
    let of = |xfa: Object, rules| {
        let catalog = catalog(xfa);
        let budget = &mut Budget::default();
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let read = Xfa::read(Broken(&stream), &catalog, rules, budget, &mut told).unwrap();
        let kind = FormKind::read(Broken(&stream), &catalog, rules).unwrap();
        assert_eq!(read.is_some(), kind.has_xfa());
        let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
        let parts = read.map(|xfa| (xfa.template().clone(), xfa.datasets().clone()));
        (parts, told)
    };
    let gone = || Part::Unread(Unread::NoStream);
    let damaged = || Fault::DamagedObject(ObjectId::new(6, 0));
    let pairs = |pairs: &[(&str, Object)]| -> Object {
        let each = pairs.iter().map(|(name, item)| [text(name), item.clone()]);
        each.flatten().collect::<Vec<_>>().into()
    };
    let skipped = Fault::XfaPairSkipped;
    for rules in [Rules::Pdfium, Rules::Iso] {
        for (item, first) in [
            (to(6), Some(damaged())),
            (to(9), None),
            (Object::from(dict! {}), None),
        ] {
            let told =
                |at| -> Vec<Fault> { first.clone().into_iter().chain([skipped(at)]).collect() };
            for (xfa, parts, at) in [
                (
                    pairs(&[("template", to(1)), ("datasets", item.clone())]),
                    (WHOLE, gone()),
                    1,
                ),
                (
                    pairs(&[("template", item.clone()), ("datasets", to(1))]),
                    (gone(), WHOLE),
                    0,
                ),
                // One of the name that reads is the first that does.
                (
                    pairs(&[("datasets", item.clone()), ("datasets", to(1))]),
                    (Part::Absent, WHOLE),
                    0,
                ),
                // Another's says nothing of either.
                (
                    pairs(&[("template", to(1)), ("config", item.clone())]),
                    (WHOLE, Part::Absent),
                    1,
                ),
            ] {
                assert_eq!(of(xfa.clone(), rules), (Some(parts), told(at)), "{xfa:?}");
            }
        }
        // A name with nothing after it.
        let odd = vec![text("template"), to(1), text("datasets")];
        assert_eq!(
            of(odd.into(), rules),
            (Some((WHOLE, gone())), vec![skipped(1)])
        );
        // What a packet of another name holds isn't looked for.
        assert_eq!(
            of(pairs(&[("xdp", to(1))]), rules),
            (Some((Part::Absent, Part::Absent)), vec![])
        );
        let whole = Object::stream(dict! {});
        let told = vec![Fault::WrongType { key: "XFA" }];
        assert_eq!(of(whole, rules), (Some((gone(), gone())), told));
    }
    // By ISO's rules one that's no stream and no array is no XFA.
    let wrong = || vec![Fault::WrongType { key: "XFA" }];
    for (xfa, told) in [
        (to(6), vec![damaged()]),
        (to(9), vec![]),
        (7.into(), wrong()),
    ] {
        let both = Some((gone(), gone()));
        assert_eq!(of(xfa.clone(), Rules::Pdfium), (both, told.clone()));
        assert_eq!(of(xfa, Rules::Iso), (None, told));
    }
}

/// A stop after the datasets' end cuts nothing of them, and is told.
#[test]
fn a_stop_past_the_datasets_leaves_them_whole() {
    let packet = format!(
        "<xdp xmlns=\"http://ns.adobe.com/xdp/\">{}<form></xdp>",
        datasets("<a>1</a>")
    );
    let read = read_in(None, packet.as_bytes(), &Caps::DEFAULT, &Bounds::DEFAULT);
    let (part, data, told) = read.unwrap();
    assert_eq!(part, WHOLE);
    holds(&data, &[("a", "1")]);
    let [(place, Fault::XfaStopped(stop))] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(stop.why, StopWhy::Syntax);
    assert_eq!(*place, Place::in_decoded(Some(A), stop.at, stop.at));
}

/// Of two datasets packets the first is read.
#[test]
fn a_second_packet_of_a_name_is_told() {
    let store = objects(vec![]);
    let catalog = catalog(vec![text("datasets"), to(1), text("datasets"), to(2)]);
    let file = WithStreams::new(&store, |id: ObjectId, _: usize| {
        Ok(datasets(if id == A { "<a/>" } else { "<b/><c/>" }).into_bytes())
    });
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut Budget::default();
    let xfa = Xfa::read(file, &catalog, Rules::Iso, budget, &mut told);
    let xfa = xfa.unwrap().unwrap();
    holds(xfa.data(), &[("a", "")]);
    let at = Place::new(Some(B), None);
    assert_eq!(told, [(at, Fault::XfaPacketTwice("datasets"))]);
}

/// A namespace of XFA's is known by its start, whatever the version, up to a
/// bound past which it's another.
#[test]
fn a_namespace_is_taken_in_any_version_up_to_a_bound() {
    let of = |version: &str| {
        let ns = format!("http://www.xfa.org/schema/xfa-data/{version}");
        read(format!("<datasets xmlns=\"{ns}\"><data><a/></data></datasets>").as_bytes()).0
    };
    for version in ["1.0/", "", "9.9/", &"9".repeat(64)] {
        assert_eq!(of(version), WHOLE, "{version}");
    }
    assert_eq!(of(&"9".repeat(65)), Part::Unread(Unread::Root));
    let (part, ..) = read(b"<datasets><data/></datasets>");
    assert_eq!(part, Part::Unread(Unread::Root));
}

/// What's in no encoding that's read is told, and none of it guessed at.
#[test]
fn another_encoding_is_unread_and_told() {
    let packet = datasets("<a>\u{e9}</a>");
    let utf16 = |unit: fn(u16) -> [u8; 2]| packet.encode_utf16().flat_map(unit).collect();
    let utf32 = |unit: fn(u32) -> [u8; 4]| -> Vec<u8> {
        packet.chars().flat_map(|c| unit(u32::from(c))).collect()
    };
    let with = |mark: &[u8], packet: Vec<u8>| [mark, &packet].concat();
    let declares = |name: &str| {
        format!("\n<?xml version=\"1.0\" encoding=\"{name}\"?>\n{packet}").into_bytes()
    };
    let declared = |name: &str| Encoding::Declared(name.into());
    let long = "x".repeat(41);
    let cases: Vec<(Vec<u8>, Encoding)> = vec![
        (with(b"\xff\xfe", utf16(u16::to_le_bytes)), Encoding::Utf16),
        (with(b"\xfe\xff", utf16(u16::to_be_bytes)), Encoding::Utf16),
        (utf16(u16::to_le_bytes), Encoding::Utf16),
        (utf16(u16::to_be_bytes), Encoding::Utf16),
        (
            with(b"\xff\xfe\0\0", utf32(u32::to_le_bytes)),
            Encoding::Utf32,
        ),
        (
            with(b"\0\0\xfe\xff", utf32(u32::to_be_bytes)),
            Encoding::Utf32,
        ),
        (utf32(u32::to_le_bytes), Encoding::Utf32),
        (utf32(u32::to_be_bytes), Encoding::Utf32),
        (b"\0".to_vec(), Encoding::Unknown),
        (declares("ISO-8859-1"), declared("ISO-8859-1")),
        (declares("windows-1252"), declared("windows-1252")),
        (declares("utf-16"), declared("utf-16")),
        (declares(""), Encoding::Unknown),
        (declares("a b\u{202e}"), Encoding::Unknown),
        (declares(&long), Encoding::Unknown),
        (
            format!("<?xml version=\"1.0\" encoding=UTF-8?>{packet}").into_bytes(),
            Encoding::Unknown,
        ),
    ];
    for (packet, encoding) in cases {
        let why = Unread::Encoding(encoding);
        let (part, data, told) = read(&packet);
        assert_eq!(part, Part::Unread(why.clone()));
        assert!(data.is_empty());
        let packet = Some("datasets");
        assert_eq!(told, [Fault::XfaUnread { packet, why }]);
    }
    // UTF-8 by any of its names, marked, and by none.
    for packet in [
        packet.clone().into_bytes(),
        with(b"\xef\xbb\xbf", packet.clone().into_bytes()),
        with(b"\xef\xbb\xbf", declares("UTF-8")),
        declares("utf8"),
    ] {
        let (part, data, told) = read(&packet);
        assert_eq!((part, told), (WHOLE, vec![]));
        holds(&data, &[("a", "\u{e9}")]);
    }
    let ascii = datasets("<a>1</a>");
    let ascii = format!("<?xml version='1.0' encoding='US-ASCII'?>{ascii}");
    assert_eq!(read(ascii.as_bytes()).0, WHOLE);
}

/// Bytes that stop being UTF-8 stop the read there, wherever they are.
#[test]
fn bytes_that_arent_utf8_stop_the_read() {
    for (inside, expected) in [
        (
            &b"<a>1</a><b>2\xff</b><c>3</c>"[..],
            &[("a", "1"), ("b", "?")][..],
        ),
        (b"<a>1</a><b\xe9>2</b><c>3</c>", &[("a", "1")]),
    ] {
        let (head, tail) = (datasets("|"), b"|".to_vec());
        let (head, rest) = head.split_once('|').unwrap();
        assert_eq!(tail, b"|");
        let packet = [b"\xef\xbb\xbf", head.as_bytes(), inside, rest.as_bytes()].concat();
        let at = packet.iter().rposition(|&b| b >= 0x80).unwrap();
        let (part, data, told) = read(&packet);
        let stop = Stop {
            stream: A,
            at,
            why: StopWhy::NotUtf8,
        };
        assert_eq!(
            part,
            Part::Read {
                stopped: Some(stop)
            }
        );
        assert_eq!(told, [Fault::XfaStopped(stop)]);
        holds(&data, expected);
    }
}

/// XML that isn't well formed stops the read where it goes wrong, what came
/// before it kept and what was open lost.
#[test]
fn malformed_xml_stops_the_read() {
    for (inside, why) in [
        ("<a>1</a><b>2</c>", StopWhy::Syntax),
        ("<a>1</a><b>2<!oops></b>", StopWhy::Syntax),
        ("<a>1</a><b>2<![CDATA[", StopWhy::EndsEarly),
        ("<a>1</a><b>2<!-- ", StopWhy::EndsEarly),
    ] {
        let (part, data, told) = read(datasets(inside).as_bytes());
        let Part::Read {
            stopped: Some(stop),
        } = part
        else {
            panic!("{inside}: {part:?}");
        };
        assert_eq!(stop.why, why, "{inside}");
        assert_eq!(told, [Fault::XfaStopped(stop)]);
        holds(&data, &[("a", "1"), ("b", "?")]);
    }
    // Where it stopped is in the packet, its mark counted.
    let packet = datasets("<b>2</c>");
    let at = packet.find("</c>").unwrap();
    for (mark, packet) in [(0, packet.clone()), (3, format!("\u{feff}{packet}"))] {
        let (part, ..) = read(packet.as_bytes());
        let stop = Stop {
            stream: A,
            at: at + mark,
            why: StopWhy::Syntax,
        };
        assert_eq!(
            part,
            Part::Read {
                stopped: Some(stop)
            }
        );
    }
    let (part, _, told) = read(b"</a>");
    assert!(matches!(part, Part::Unread(Unread::Stopped(_))), "{part:?}");
    assert_eq!(told.len(), 1);
}

/// An attribute that doesn't read is told, and the element read on; one read
/// before it still says what it says.
#[test]
fn an_attribute_that_doesnt_read_is_told() {
    for (inside, expected) in [
        ("<a bad>1</a>", ("a", "1")),
        ("<a bad=1>1</a>", ("a", "1")),
        ("<a bad= >1</a>", ("a", "1")),
        ("<a xfa:dataNode=\"dataGroup\" bad>1</a>", ("a", "{}")),
        ("<a bad xfa:dataNode=\"dataGroup\">1</a>", ("a", "{}")),
        ("<a xfa:dataNode=\"&none;\">1</a>", ("a", "1")),
    ] {
        let (part, data, told) = read(datasets(inside).as_bytes());
        assert_eq!((part, told), (WHOLE, vec![Fault::XfaAttribute]), "{inside}");
        holds(&data, &[expected]);
    }
}

/// A packet cut at every byte reads without a panic: whole only at its end,
/// and every value given one it has whole.
#[test]
fn a_cut_anywhere_is_told() {
    let packet = format!(
        "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- c --><!DOCTYPE x [<!ENTITY e \"1\">]>{}\n",
        datasets(
            "<f><a xfa:dataNode=\"dataValue\">1<w>\u{e9}</w></a><b>&lt;<![CDATA[]]>&#65;</b><c/></f>"
        )
    );
    let (part, whole, told) = read(packet.as_bytes());
    assert_eq!((part, told), (WHOLE, vec![]));
    let whole = shown(&whole);
    let end = packet.trim_end().len();
    for cut in 0..packet.len() {
        let (part, data, told) = read(&packet.as_bytes()[..cut]);
        if cut >= end {
            assert_eq!((part, told), (WHOLE, vec![]), "{cut}");
            assert_eq!(shown(&data), whole);
            continue;
        }
        assert_ne!(part, WHOLE, "{cut}");
        assert_ne!(part, Part::Absent, "{cut}");
        // The stop, after a reference cut short.
        let (last, before) = told.split_last().unwrap();
        assert!(
            matches!(last, Fault::XfaStopped(_) | Fault::XfaUnread { .. }),
            "{cut}: {told:?}"
        );
        assert!(before.is_empty() || before == [Fault::XfaValue], "{cut}");
        for (path, text) in shown(&data) {
            // A group cut short may read as a value, lost.
            let known = whole.contains(&(path.clone(), text.clone()));
            assert!(known || text == "?", "{cut}: {path} {text}");
        }
    }
}

/// Nesting and namespaces past the caps stop the read; at them it goes on.
#[test]
fn nesting_and_bindings_stop_at_their_caps() {
    let caps = Caps {
        xfa_depth: 4,
        xfa_bindings: 3,
        ..Caps::DEFAULT
    };
    let of = |inside: &str| {
        let packet = datasets(inside);
        let read = read_in(Some("datasets"), packet.as_bytes(), &caps, &Bounds::DEFAULT);
        let (part, data, _) = read.unwrap();
        let Part::Read { stopped } = part else {
            panic!("{part:?}")
        };
        (stopped.map(|stop| stop.why), data.len())
    };
    // `datasets` and `data` are two levels, and bind two.
    assert_eq!(of("<a><b/></a>"), (None, 2));
    assert_eq!(of("<a><b><c/></b></a>"), (Some(StopWhy::TooDeep), 2));
    let bound = "<a xmlns:p=\"p\"/>";
    assert_eq!(of(&bound.repeat(9)), (None, 9));
    let many = "<a xmlns:p=\"p\"><b xmlns:q=\"q\"/></a>";
    assert_eq!(of(many), (Some(StopWhy::TooManyBindings), 1));
    let one = "<a xmlns:p=\"p\" xmlns:q=\"q\"/>";
    assert_eq!(of(one), (Some(StopWhy::TooManyBindings), 0));
    let four = "<a xmlns:p=\"p\" xmlns:q=\"q\" xmlns:r=\"r\" xmlns:s=\"s\"/>";
    assert_eq!(of(four), (Some(StopWhy::TooManyBindings), 0));

    // The constants themselves.
    let deep = |levels: usize| {
        let inside = "<a>".repeat(levels) + &"</a>".repeat(levels);
        read(datasets(&inside).as_bytes())
    };
    assert_eq!(deep(XFA_DEPTH - 2).0, WHOLE);
    let (part, data, _) = deep(XFA_DEPTH - 1);
    assert_eq!(data.len(), XFA_DEPTH - 2);
    assert!(matches!(part, Part::Read { stopped: Some(stop) } if stop.why == StopWhy::TooDeep));
    let binds = |count: usize| {
        let bound: String = (0..count).map(|n| format!(" xmlns:n{n}=\"n\"")).collect();
        read(datasets(&format!("<a{bound}/>")).as_bytes()).0
    };
    assert_eq!(binds(XFA_BINDINGS - 2), WHOLE);
    assert_ne!(binds(XFA_BINDINGS - 1), WHOLE);
}

/// Each bound is a refusal, not a panic: whatever the budget's left, the read
/// fails for it or reads all.
#[test]
fn a_small_budget_is_an_error() {
    let packet = datasets("<f><a>1</a><a>2</a><b>three</b></f>");
    let whole = shown(&read(packet.as_bytes()).1);
    let of = |bounds: Bounds| {
        let read = read_in(Some("datasets"), packet.as_bytes(), &Caps::DEFAULT, &bounds);
        match read {
            Ok((part, data, _)) => {
                assert_eq!(part, WHOLE);
                assert_eq!(shown(&data), whole);
                true
            }
            Err(error) => {
                assert!(matches!(error, Error::Budget(_)), "{error:?}");
                false
            }
        }
    };
    let work: Vec<bool> = (0..64)
        .map(|work| of(Bounds::DEFAULT.with_work(work)))
        .collect();
    assert!(!work[0] && work[63] && work.is_sorted(), "{work:?}");
    let memory: Vec<bool> = (0..64)
        .map(|n| of(Bounds::DEFAULT.with_memory(n * 32)))
        .collect();
    assert!(!memory[0] && memory[63] && memory.is_sorted(), "{memory:?}");
}

/// Each element, attribute and reference is a unit of work beside the
/// packet's bytes', and each node and value's text memory beside the
/// packet's.
#[test]
fn what_is_read_is_charged() {
    let packet = |inside: &str| datasets(&format!("<f>{inside}</f>"));
    let reads = |packet: &str, bounds: Bounds| {
        let read = read_in(Some("datasets"), packet.as_bytes(), &Caps::DEFAULT, &bounds);
        read.is_ok()
    };
    // An element that's a node is a unit more, as it's numbered.
    for (inside, least) in [
        ("<a/>".repeat(500), 999),
        (" b=\"\"".repeat(500), 499),
        ("&lt;".repeat(500), 499),
    ] {
        let packet = match inside.starts_with(' ') {
            true => packet(&format!("<a{inside}/>")),
            false => packet(&inside),
        };
        let work = |work: usize| Bounds::DEFAULT.with_work(work as u64);
        assert!(
            !reads(&packet, work(packet.len() / 64 + least)),
            "{inside:.6}"
        );
        assert!(
            reads(&packet, work(packet.len() / 64 + 1_600)),
            "{inside:.6}"
        );
    }
    let memory = |packet: &str, more: usize| {
        let bounds = Bounds::DEFAULT.with_memory(packet.len() + more);
        reads(packet, bounds)
    };
    let nodes = packet(&"<a/>".repeat(500));
    assert!(!memory(&nodes, 500 * 20) && memory(&nodes, 500 * 40));
    let long = packet(&"x".repeat(50_000));
    assert!(!memory(&long, 50_000) && memory(&long, 51_000));
    // What came before a group's first element is no value's, and is let go.
    let spaced = packet(&format!("{}<a>x</a>", " ".repeat(50_000)));
    let (_, data, _) = read(spaced.as_bytes());
    assert_eq!(format!("{data:?}"), "Datasets { nodes: 2, text: 1 bytes }");
}

/// A packet past a stream's bound is told as unread, and the call goes on.
#[test]
fn a_packet_past_a_streams_bound_is_unread() {
    let packet = datasets("<a/>");
    let small = Bounds::DEFAULT.with_stream_bytes(packet.len() - 1);
    let store = objects(vec![]);
    let catalog = catalog(vec![text("datasets"), to(1)]);
    let file = WithStreams::new(&store, |id: ObjectId, cap: usize| {
        if packet.len() > cap {
            return Err(Unreadable::new(id, Why::Limit, "too long"));
        }
        Ok(packet.clone().into_bytes())
    });
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut small.budget();
    let xfa = Xfa::read(file, &catalog, Rules::Iso, budget, &mut told);
    let xfa = xfa.unwrap().unwrap();
    let why = Unread::TooLong;
    assert_eq!(xfa.datasets(), &Part::Unread(why.clone()));
    let packet = Some("datasets");
    assert_eq!(told[0].1, Fault::XfaUnread { packet, why });
}

/// A stream the file broke is unread, told as any other is; a reason of the
/// caller's fails the call. The packet's memory is given back either way.
#[test]
fn a_packet_that_doesnt_decode_is_unread() {
    let store = objects(vec![]);
    let catalog = catalog(vec![text("datasets"), to(1)]);
    let read = |why: Why| {
        let file = WithStreams::new(&store, move |id: ObjectId, _: usize| {
            Err::<Vec<u8>, _>(Unreadable::new(id, why, "it doesn't read"))
        });
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let xfa = Xfa::read(
            file,
            &catalog,
            Rules::Iso,
            &mut Budget::default(),
            &mut told,
        );
        (xfa.map(|xfa| xfa.unwrap().datasets().clone()), told)
    };
    for (why, fault) in [
        (Why::Damaged, Fault::DamagedObject(A)),
        (Why::Filter, Fault::Undecoded(A)),
    ] {
        let (part, told) = read(why);
        assert_eq!(part.unwrap(), Part::Unread(Unread::Undecoded));
        assert_eq!(told[0].1, fault);
    }
    for why in [Why::Locked, Why::Source, Why::Bounds, Why::Capped] {
        assert!(matches!(read(why).0, Err(Error::Unreadable(error)) if error.why == why));
    }
}

/// What a read keeps is what's charged of memory; the packet itself isn't.
#[test]
fn a_packets_memory_is_given_back() {
    let store = objects(vec![]);
    let catalog = catalog(vec![text("datasets"), to(1)]);
    let packet = format!("{}<!--{}-->", datasets("<a>1</a>"), "x".repeat(10_000));
    let bounds = Bounds::DEFAULT.with_memory(packet.len() + 1_000);
    let file = WithStreams::new(&store, |_: ObjectId, _: usize| {
        Ok(packet.clone().into_bytes())
    });
    let budget = &mut bounds.budget();
    for _ in 0..3 {
        assert!(Xfa::read(file, &catalog, Rules::Iso, budget, &mut ()).is_ok());
    }
}

/// No `Debug` shows a value, or a name past its first bytes, and no fault
/// anything of the packet.
#[test]
fn debug_shows_no_value() {
    let data = data_of("<name>Ada Lovelace</name>");
    assert_eq!(format!("{data:?}"), "Datasets { nodes: 1, text: 12 bytes }");
    let node = format!("{:?}", data.get("name").unwrap());
    assert!(node.contains("name") && node.contains("Some(12)"), "{node}");
    assert!(!node.contains("Ada"), "{node}");

    let long = long();
    let packet = datasets(&format!(
        "<{long} {long}>{long}&{long};</{long}><a>&</{long}>"
    ));
    let store = objects(vec![]);
    let catalog = catalog(vec![text(&long), to(2), text("datasets"), to(1)]);
    let file = WithStreams::new(&store, |_: ObjectId, _: usize| {
        Ok(packet.clone().into_bytes())
    });
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let budget = &mut Budget::default();
    let xfa = Xfa::read(file, &catalog, Rules::Iso, budget, &mut told);
    let xfa = xfa.unwrap().unwrap();
    bounded("Xfa", &format!("{xfa:?}"));
    for packet in xfa.packets().iter() {
        bounded("Packet", &format!("{packet:?}"));
    }
    for node in xfa.data().nodes() {
        bounded("DataNode", &format!("{node:?}"));
    }
    assert_eq!((xfa.data().len(), told.len()), (2, 4), "{told:?}");
    for (_, fault) in &told {
        bounded("Fault", &format!("{fault:?}"));
        one_line(&fault.to_string());
        assert!(!fault.to_string().contains("sss"), "{fault}");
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
