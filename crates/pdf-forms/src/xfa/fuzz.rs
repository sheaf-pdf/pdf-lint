//! The XFA's part of the fuzz body ([`crate::fuzz`]).

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Streams, WithStreams, dict, resolve_fn};

use super::{
    Agreement, DataKind, Datasets, Found, NoValue, Packets, Part, Untold, Xfa, XfaField, XfaValue,
};
use crate::limits::Caps;
use crate::{Error, Fault, Form, FormKind};

/// Seeds as [`crate::fuzz::SEEDS`] are, whose forms have XFA: a template and
/// datasets, with groups, repeats, marks, rich text, CDATA and references; one
/// stream that holds the whole; pairs that aren't, by reference and out of
/// step; a DOCTYPE's entities, an attribute and an end tag that don't read; a
/// template's objects, with names and without, and a name that ends as a place
/// does; a template whose fields bind each way; an AcroForm with the XFA's
/// fields, to be compared; a packet in UTF-16 and one that says it's in another
/// encoding; rich text, a list, an attribute that doesn't read and a template
/// that stops, compared too; and a template with no stream.
#[cfg(test)]
pub(crate) const SEEDS: &[&[u8]] = &[
    b"<< /AcroForm << /Fields [] /XFA [(preamble) 1 0 R (template) 2 0 R (datasets) 3 0 R (postamble) 4 0 R] >> >>\xff<< >>\nstream\n<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\xff<< >>\nstream\n<template xmlns=\"http://www.xfa.org/schema/xfa-template/2.8/\"><subform name=\"form1\"><field name=\"a\"/></subform></template>\xff<< >>\nstream\n<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><xfa:data><form1><a>1</a><a>2 &amp; &#65;</a><b xsi:nil=\"true\"/><c.d xfa:contentType=\"text/html\"><body xmlns=\"http://www.w3.org/1999/xhtml\"><p>x<br/>y</p></body></c.d><v xfa:dataNode=\"dataValue\">m<w>n</w></v><g xfa:dataNode=\"dataGroup\"/><e><![CDATA[<z>]]></e></form1></xfa:data></xfa:datasets>\xff<< >>\nstream\n</xdp:xdp>",
    b"<< /AcroForm << /Fields [] /XFA 1 0 R >> >>\xff<< >>\nstream\n<?xml version=\"1.0\" encoding=\"UTF-8\"?><xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"><template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\"/><xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><f><a>1</a></f></xfa:data></xfa:datasets></xdp:xdp>",
    b"<< /AcroForm << /XFA 1 0 R >> >>\xff[2 0 R 3 0 R (datasets) 4 0 R (datasets) 5 0 R /config 3 0 R (odd)]\xff(template)\xff<< >>\nstream\n<template/>\xff3 0 R\xff<< >>\nstream\n<datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"/>",
    b"<< /AcroForm << /XFA [(datasets) 1 0 R] >> >>\xff<< >>\nstream\n<!DOCTYPE d [<!ENTITY e \"1\">]><datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"><data><a bad>&e;</a><b>fish & chips</b><c>1</d></data></datasets>",
    b"<< /AcroForm << /XFA 1 0 R >> >>\xff<< >>\nstream\n<template xmlns=\"http://www.xfa.org/schema/xfa-template/3.0/\"><subform name=\"f\"><pageSet><pageArea name=\"P\"><field name=\"a\"/></pageArea><pageArea/></pageSet><proto><field name=\"p\"/></proto><subform><field name=\"a.b\"/><draw name=\"a\"/><field/></subform><area name=\"r\"><field name=\"a\" presence=\"hidden\"><bind match=\"dataRef\" ref=\"$.a[*]\"/><assist><toolTip>a &amp;\n b</toolTip><speak disable=\"1\">c<b> d</b></speak></assist></field></area><subformSet><subform name=\"s\" presence=\"inactive\"><field use=\"#p\"><bind match=\"global\"/><assist><toolTip>&no;</toolTip></assist></field></subform><exclGroup name=\"g\"><bind match=\"none\"/><field/></exclGroup><exclGroup><field name=\"a\"/></exclGroup></subformSet><field name=\"a\"/><field name=\"#field\"/><field name=\"a[0]\"/></subform></template>",
    b"<< /AcroForm << /XFA 1 0 R >> >>\xff<< >>\nstream\n<xdp xmlns=\"http://ns.adobe.com/xdp/\"><template xmlns=\"\"><subform name=\"f\"><pageSet><pageArea><field name=\"a\"/></pageArea></pageSet><field name=\"a\"/><subform name=\"s\"><field name=\"b\"/><occur max=\"-1\"/></subform><subform name=\"s\"><field name=\"b\"><bind match=\"none\"/></field></subform><subform name=\"t\"><bind match=\"dataRef\" ref=\"$record.s[*]\"/><occur min=\"0\" max=\"2\"/><field name=\"b\"/></subform><subform><occur max=\"0\"/><field name=\"a\"/></subform><field name=\"l\"><ui><choiceList open=\"multiSelect\"/></ui></field><field name=\"g\"><bind match=\"global\"/></field><field><bind match=\"dataRef\" ref=\"$.s[1].b\"/></field><field><bind match=\"dataRef\" ref=\"$data.h.(b)\"/></field></subform></template><datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"><data><f><a>1</a><s><b>2</b></s><s><b>3</b></s><s><b>4</b></s><l><value>5</value><value>6</value></l><a>7</a></f><h><g>8</g></h></data></datasets></xdp>",
    b"<< /AcroForm << /Fields [<< /T (f[0].a[0]) /FT /Tx /V (1) >> << /T (f[0].a[1]) /FT /Tx /V (x) >> << /T (f[0].n[0]) /FT /Tx /V (1.50) >> << /T (f[0].c[0]) /FT /Btn /V /1 >> << /T (f[0].c[1]) /FT /Btn /V /Off /Opt [(0)] >> << /T (f[0].g[0]) /FT /Btn /Ff 32768 /V /2 >> << /T (f[0].r[1].a[0]) /FT /Tx >> << /T (f[0].s[0]) /FT /Sig >>] /XFA 1 0 R >> >>\xff<< >>\nstream\n<xdp xmlns=\"http://ns.adobe.com/xdp/\"><template xmlns=\"\"><subform name=\"f\"><field name=\"a\"/><field name=\"a\"/><field name=\"n\"><format><picture>num{9.99}</picture></format></field><field name=\"c\"><items><integer>1</integer><integer>0</integer></items></field><field name=\"c\"><items><text>1</text></items></field><exclGroup name=\"g\"><field><items><text>1</text></items></field><field><items><text>2</text></items></field></exclGroup><subform name=\"r\"><occur max=\"-1\"/><field name=\"a\"/></subform><field name=\"s\"/></subform></template><datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"><data><f><a>1</a><a>2</a><n>1.5</n><c>0</c><c/><g>1</g><r><a/></r><s/></f></data></datasets></xdp>",
    b"<< /AcroForm << /XFA [(datasets) 1 0 R] >> >>\xff<< >>\nstream\n<\0d\0/\0>\0",
    b"<< /AcroForm << /Fields [<< /T (f[0].a[0]) /FT /Tx /V (1\\r2) >> << /T (f[0].b[0]) /FT /Tx /V (x) >> << /T (f[0].c[0]) /FT /Tx /V 9 0 R >> << /T (f[0].l[0]) /FT /Ch >> << /T (f.d) /FT /Tx >> << /T (f[0].z[0]) /FT /Tx >>] /XFA 1 0 R >> >>\xff<< >>\nstream\n<xdp xmlns=\"http://ns.adobe.com/xdp/\"><datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"><data><f><a><body xmlns=\"http://www.w3.org/1999/xhtml\"><p>1</p><p>2</p></body></a><l><v>1</v><v>2</v></l><b>y</b><c/></f></data></datasets><template xmlns=\"\"><subform name=\"f\"><field name=\"a\"/><field name=\"l\"><ui><choiceList open=\"multiSelect\"/></ui></field><field name=\"c\"/><field name=\"b\"><bind match=\"&no;\"/></field><field name=\"d\"/><field name=\"d\"><format use=#p/></field>",
    b"<< /AcroForm << /Fields [<< /T (f[0].a[0]) /FT /Tx >>] /XFA [(template) 9 0 R (datasets) 1 0 R] >> >>\xff<< >>\nstream\n<datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"/>",
    b"<< /AcroForm << /XFA [(datasets) 1 0 R] >> >>\xff<< >>\nstream\n<?xml version=\"1.0\" encoding=\"windows-1252\"?><datasets/>",
];

/// Reads `data` as the one stream of a form's XFA, and as a template and a
/// datasets packet.
pub(crate) fn check(data: &[u8]) {
    let stream = Object::stream(dict! {});
    let objects = resolve_fn(|id: ObjectId| (id.number == 1).then_some(&stream));
    let file = WithStreams::new(objects, |_: ObjectId, _: usize| Ok(data.to_vec()));
    let named = Object::from(vec![
        Object::text("template"),
        Object::reference(1),
        Object::text("datasets"),
        Object::reference(1),
    ]);
    let catalogs =
        [Object::reference(1), named].map(|xfa| dict! { "AcroForm" => dict! { "XFA" => xfa } });
    for catalog in &catalogs {
        read(file, catalog, Rules::Pdfium, &Caps::DEFAULT);
    }
}

/// Room for a small packet, and little enough for one to run out of.
pub(crate) const BOUNDS: Bounds = Bounds::DEFAULT.with_work(1 << 10).with_memory(1 << 15);

/// Reads the XFA of `catalog`'s form, held to `caps`: its packets some exactly
/// where the form's kind has XFA, its fields each found by a full name and with
/// a value or a reason for none, and its data a tree whose paths find their
/// nodes; each alike under `&mut ()` and a `Vec` sink, or refused. Then
/// compares the form's fields with it.
pub(crate) fn read<'o, O: Resolve<'o> + Streams + Copy>(
    objects: O,
    catalog: &'o Dict,
    rules: Rules,
    caps: &Caps,
) {
    let bounds = BOUNDS;
    let packets = alike(&bounds, |budget, sink| {
        Packets::read(objects, catalog, rules, budget, sink)
    });
    if let (Ok(packets), Ok(kind)) = (&packets, FormKind::read(objects, catalog, rules)) {
        assert_eq!(packets.is_some(), kind.has_xfa());
    }
    for packet in packets.iter().flatten().flat_map(Packets::iter) {
        let _ = alike(&bounds, |budget, sink| packet.data(&objects, budget, sink));
    }
    let read = alike(&bounds, |budget, sink| {
        let read = Xfa::read_under(objects, catalog, rules, caps, budget, sink)?;
        Ok(read.map(|xfa| {
            holds(xfa.data());
            let names: Vec<_> = (0..xfa.fields().len())
                .map(|index| xfa.full_name(index).expect("each field has a full name"))
                .collect();
            assert_eq!(xfa.full_name(names.len()), None);
            for (index, name) in names.iter().enumerate() {
                let Some(Found::Exact(first)) = xfa.find(name) else {
                    panic!("{name} isn't found");
                };
                assert!(first <= index && names[first] == *name);
                let other = xfa
                    .find(&format!("{name}[0]"))
                    .or(xfa.find(&name[..name.len() - 1]));
                assert!(other.is_none_or(|found| found.index() < names.len()));
                // A place no field has: its path alone, if that's one's. A
                // field named `a[0]` has a path that reads as `a`'s at 0.
                let (path, _) = name.rsplit_once('[').expect("a name ends in its place");
                let other = xfa.find(&format!("{path}[4294967295]"));
                assert!(!matches!(other, Some(Found::Exact(_))));
                let nth = path.strip_suffix(']').and_then(|own| own.rsplit_once('['));
                let is_place =
                    |nth: &str| !nth.is_empty() && nth.bytes().all(|b| b.is_ascii_digit());
                if !nth.is_some_and(|(_, nth)| is_place(nth)) {
                    assert_eq!(other, xfa.find(path));
                }
            }
            let values = valued(&xfa);
            let nodes: Vec<_> = (xfa.data().nodes())
                .map(|node| (format!("{node:?}"), node.text().map(str::to_owned)))
                .collect();
            let offsets = |offsets: Vec<usize>| assert!(offsets.is_sorted());
            offsets(xfa.fields().iter().map(XfaField::offset).collect());
            offsets(xfa.data().nodes().map(|node| node.offset()).collect());
            for field in xfa.fields() {
                assert!(field.effective_presence() >= field.presence());
                for text in [field.tooltip(), field.speak()].into_iter().flatten() {
                    assert!(text.split(' ').all(|word| !word.is_empty()));
                }
            }
            let fields = format!("{:?}", xfa.fields());
            (format!("{xfa:?}"), xfa, nodes, names, fields, values)
        }))
    });
    let Ok(Some((_, xfa, ..))) = read else {
        return;
    };
    assert_eq!(xfa.packets(), &packets.unwrap().unwrap());
    if let Ok(Some(form)) = Form::read(objects, catalog, rules, &mut bounds.budget()) {
        compared(&xfa, &form, &bounds);
    }
    let whole = xfa.packets().iter().any(|packet| packet.name().is_none());
    for (part, name, is_empty) in [
        (xfa.template(), "template", xfa.fields().is_empty()),
        (xfa.datasets(), "datasets", xfa.data().is_empty()),
    ] {
        match part {
            Part::Absent => assert!(whole || xfa.packets().get(name).is_none()),
            Part::Unread(_) => {}
            Part::Read { .. } => continue,
        }
        assert!(is_empty, "{name} isn't read, and holds something");
    }
}

/// What each of `xfa`'s fields has, held to be of the data, or none for a
/// reason that how the parts were read bears out.
fn valued(xfa: &Xfa<'_>) -> Vec<String> {
    let texts: std::collections::HashSet<_> =
        xfa.data().nodes().filter_map(|node| node.text()).collect();
    let whole = Part::Read { stopped: None };
    let is_whole = *xfa.template() == whole && *xfa.datasets() == whole;
    let is_read = matches!(xfa.datasets(), Part::Read { .. });
    assert_eq!(xfa.value(xfa.fields().len()), None);
    assert!(!xfa.value_is_certain(xfa.fields().len()));
    let each = (0..xfa.fields().len()).map(|index| {
        let value = xfa.value(index).expect("each field has a value or none");
        match &value {
            XfaValue::Text(text) => assert!(texts.contains(text)),
            XfaValue::List(items) => assert!(items.clone().all(|item| texts.contains(&item))),
            XfaValue::None(why) => {
                assert_eq!(*why == NoValue::NoDatasets, !is_read);
                assert!(*why != NoValue::Stopped || !is_whole);
            }
        }
        format!("{value:?}")
    });
    each.collect()
}

/// Compares each of `form`'s fields with `xfa`'s, held to say nothing of one
/// with no value that's known, to have one with a value for any it does, and
/// to say that the template has none only where all of it was read.
fn compared(xfa: &Xfa<'_>, form: &Form<'_>, bounds: &Bounds) {
    let budget = &mut bounds.budget();
    for index in 0..form.fields().len() {
        let name = form.full_name(index).expect("each field has a full name");
        let Ok(told) = xfa.compare(form, index, budget) else {
            return;
        };
        let found = xfa.find(&name);
        let Some(told) = told else {
            assert_eq!(found, None);
            continue;
        };
        let Some(found) = found else {
            match told {
                Agreement::Untold(Untold::OtherInstance) => {}
                Agreement::Untold(Untold::NoTemplate) => {
                    assert!(matches!(xfa.template(), Part::Unread(_)));
                }
                told => {
                    assert_eq!(told, Agreement::Untold(Untold::NoValue(NoValue::Stopped)));
                    let stopped = matches!(xfa.template(), Part::Read { stopped: Some(_) });
                    assert!(stopped);
                }
            }
            continue;
        };
        let value = xfa.value(found.index());
        match told {
            Agreement::Same | Agreement::Differs => {
                assert!(xfa.value_is_certain(found.index()));
                assert!(matches!(found, Found::Exact(_)));
                assert!(matches!(value, Some(XfaValue::Text(_))));
            }
            Agreement::Untold(Untold::NoValue(why)) => {
                assert_eq!(value, Some(XfaValue::None(why)));
            }
            Agreement::Untold(_) => {}
        }
    }
    assert!(matches!(
        xfa.compare(form, form.fields().len(), budget),
        Ok(None)
    ));
}

/// What `call` gives within a budget of `bounds`, held to be the same
/// whatever the sink, each fault's message with it.
fn alike<T: std::fmt::Debug>(
    bounds: &Bounds,
    call: impl Fn(&mut Budget, &mut dyn Sink<Fault>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let loud = call(&mut bounds.budget(), &mut told);
    let quiet = call(&mut bounds.budget(), &mut ());
    assert_eq!(format!("{loud:?}"), format!("{quiet:?}"));
    for (_, fault) in &told {
        assert!(!fault.to_string().contains('\n'));
    }
    quiet
}

/// Holds `data` to a tree: each node after the one it's in, found by its path
/// and by no other's, a value's text or its loss.
fn holds(data: &Datasets) {
    for (index, node) in data.nodes().enumerate() {
        assert_eq!(node.index(), index);
        assert!(node.parent().is_none_or(|parent| parent < index));
        let path = data.path(index).expect("each node has a path");
        let found = data.get(&path).expect("a node's path finds it");
        assert_eq!(found.index(), index, "{path}");
        let lost = node.is_lost();
        assert_eq!(
            node.text().is_some(),
            node.kind() == DataKind::Value && !lost
        );
        assert!(!lost || node.kind() == DataKind::Value);
        assert!(!node.is_nil() || node.text().is_none_or(str::is_empty));
    }
}
