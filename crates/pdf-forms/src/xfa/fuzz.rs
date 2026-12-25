//! The XFA's part of the fuzz body ([`crate::fuzz`]).

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Resolve, Streams};

use super::Packets;
use crate::{Error, Fault, FormKind};

/// Seeds as [`crate::fuzz::SEEDS`] are, whose forms have XFA: a template and
/// datasets, with groups, repeats, marks, rich text, CDATA and references; one
/// stream that holds the whole; pairs that aren't, by reference and out of
/// step; a DOCTYPE's entities, an attribute and an end tag that don't read;
/// and a packet in UTF-16 and one that says it's in another encoding.
#[cfg(test)]
pub(crate) const SEEDS: &[&[u8]] = &[
    b"<< /AcroForm << /Fields [] /XFA [(preamble) 1 0 R (template) 2 0 R (datasets) 3 0 R (postamble) 4 0 R] >> >>\xff<< >>\nstream\n<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\xff<< >>\nstream\n<template xmlns=\"http://www.xfa.org/schema/xfa-template/2.8/\"><subform name=\"form1\"><field name=\"a\"/></subform></template>\xff<< >>\nstream\n<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"><xfa:data><form1><a>1</a><a>2 &amp; &#65;</a><b xsi:nil=\"true\"/><c.d xfa:contentType=\"text/html\"><body xmlns=\"http://www.w3.org/1999/xhtml\"><p>x<br/>y</p></body></c.d><v xfa:dataNode=\"dataValue\">m<w>n</w></v><g xfa:dataNode=\"dataGroup\"/><e><![CDATA[<z>]]></e></form1></xfa:data></xfa:datasets>\xff<< >>\nstream\n</xdp:xdp>",
    b"<< /AcroForm << /Fields [] /XFA 1 0 R >> >>\xff<< >>\nstream\n<?xml version=\"1.0\" encoding=\"UTF-8\"?><xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\"><template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\"/><xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"><xfa:data><f><a>1</a></f></xfa:data></xfa:datasets></xdp:xdp>",
    b"<< /AcroForm << /XFA 1 0 R >> >>\xff[2 0 R 3 0 R (datasets) 4 0 R (datasets) 5 0 R /config 3 0 R (odd)]\xff(template)\xff<< >>\nstream\n<template/>\xff3 0 R\xff<< >>\nstream\n<datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"/>",
    b"<< /AcroForm << /XFA [(datasets) 1 0 R] >> >>\xff<< >>\nstream\n<!DOCTYPE d [<!ENTITY e \"1\">]><datasets xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"><data><a bad>&e;</a><b>fish & chips</b><c>1</d></data></datasets>",
    b"<< /AcroForm << /XFA [(datasets) 1 0 R] >> >>\xff<< >>\nstream\n<\0d\0/\0>\0",
    b"<< /AcroForm << /XFA [(datasets) 1 0 R] >> >>\xff<< >>\nstream\n<?xml version=\"1.0\" encoding=\"windows-1252\"?><datasets/>",
];

/// Reads the XFA of `catalog`'s form: its packets some exactly where the
/// form's kind has XFA, and each one's data, alike under `&mut ()` and a `Vec`
/// sink, or refused.
pub(crate) fn read<'o, O: Resolve<'o> + Streams + Copy>(
    objects: O,
    catalog: &'o Dict,
    rules: Rules,
) {
    // Room for a small packet, and little enough for one to run out of.
    let bounds = Bounds::DEFAULT.with_work(1 << 10).with_memory(1 << 15);
    let packets = alike(&bounds, |budget, sink| {
        Packets::read(objects, catalog, rules, budget, sink)
    });
    if let (Ok(packets), Ok(kind)) = (&packets, FormKind::read(objects, catalog, rules)) {
        assert_eq!(packets.is_some(), kind.has_xfa());
    }
    for packet in packets.iter().flatten().flat_map(Packets::iter) {
        let _ = alike(&bounds, |budget, sink| packet.data(&objects, budget, sink));
    }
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
