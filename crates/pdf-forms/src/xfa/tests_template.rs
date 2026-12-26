//! What a form's template reads as: its fields by the names an AcroForm gives
//! them, and each way it doesn't read.

use pdf_objects::fault::Place;
use pdf_objects::limits::Bounds;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{ObjectId, WithStreams};

use super::tests::{A, B, WHOLE, catalog, datasets, objects, text, to};
use super::{
    Bind, Encoding, Found, Part, Presence, Stop, StopWhy, Unread, Xfa, XfaField, XfaFieldKind,
};
use crate::hygiene::{bounded, long, one_line};
use crate::limits::Caps;
use crate::{Error, Fault};

/// A template packet that holds `inside`.
pub(super) fn template(inside: &str) -> String {
    format!("<template xmlns=\"http://www.xfa.org/schema/xfa-template/3.0/\">{inside}</template>")
}

/// What `with` makes of the XFA whose packets are `named`, one or two, each
/// a name and its data, or the one stream with no name, and of what's told;
/// what's read is alike with no sink.
pub(super) fn read_in<T>(
    named: &[(Option<&str>, &[u8])],
    caps: &Caps,
    bounds: &Bounds,
    with: impl Fn(&Xfa<'_>, Vec<(Place, Fault)>) -> T,
) -> Result<T, Error> {
    let store = objects(vec![]);
    let mut array = Vec::new();
    for (at, (name, _)) in named.iter().enumerate() {
        array.extend([text(name.unwrap_or_default()), to(at as u32 + 1)]);
    }
    let catalog = match named {
        [(None, _)] => catalog(to(1)),
        _ => catalog(array),
    };
    let file = WithStreams::new(&store, |id: ObjectId, _: usize| {
        Ok(named[id.number as usize - 1].1.to_vec())
    });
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
    assert_eq!(format!("{read:?}"), format!("{quiet:?}"));
    // A long name over many fields would be built for each.
    if read.fields().len() < 1_000 {
        assert_eq!(names(&read), names(&quiet));
    }
    Ok(with(&read, told))
}

/// The full name of each of `xfa`'s fields, which ends in its own name.
fn names(xfa: &Xfa<'_>) -> Vec<String> {
    let each = xfa.fields().iter().enumerate().map(|(index, field)| {
        let full = xfa.full_name(index).unwrap();
        if let Some(name) = field.name() {
            let own = full.rsplit_once('[').unwrap().0;
            assert!(own.ends_with(&name.replace('.', "\\.")), "{full} {name}");
        }
        full
    });
    each.collect()
}

/// How far the template packet `packet` read, its fields' names, and what's
/// told.
fn read(packet: &[u8]) -> (Part, Vec<String>, Vec<Fault>) {
    let named = [(Some("template"), packet)];
    let read = read_in(&named, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, told| {
        assert_eq!(xfa.datasets(), &Part::Absent);
        let told = told.into_iter().map(|(_, fault)| fault).collect();
        (xfa.template().clone(), names(xfa), told)
    });
    read.unwrap()
}

/// Holds the fields of a template that holds `inside`, read whole with nothing
/// told, to be named `expected`.
#[track_caller]
fn named(inside: &str, expected: &[&str]) {
    let (part, names, told) = read(template(inside).as_bytes());
    assert_eq!((part, told), (WHOLE, vec![]), "{inside}");
    assert_eq!(names, expected);
}

/// A named object is counted among those of its name, whatever their kinds, in
/// the object they're in.
#[test]
fn a_named_object_is_placed_among_its_name() {
    named(
        "<subform name=\"form1\">\
         <field name=\"a\"/><field name=\"b\"/><field name=\"a\"/>\
         <draw name=\"a\"/><field name=\"a\"/>\
         <subform name=\"Row\"><field name=\"a\"/></subform>\
         <subform name=\"Row\"><field name=\"a\"/><exclGroup name=\"a\"/></subform>\
         <exclGroup name=\"Row\"/>\
         </subform>\
         <subform name=\"form1\"><field name=\"a\"/></subform>",
        &[
            "form1[0].a[0]",
            "form1[0].b[0]",
            "form1[0].a[1]",
            "form1[0].a[3]",
            "form1[0].Row[0].a[0]",
            "form1[0].Row[1].a[0]",
            "form1[0].Row[1].a[1]",
            "form1[0].Row[2]",
            "form1[1].a[0]",
        ],
    );
}

/// An object with no name goes by its kind, and is counted among all of that
/// kind, named ones too. An empty name is none.
#[test]
fn an_unnamed_object_is_placed_among_its_kind() {
    named(
        "<subform name=\"f\">\
         <field/><field name=\"a\"/><field name=\"\"/><draw/><exclGroup/>\
         <subform name=\"s\"/><subform><field/></subform>\
         <exclGroup name=\"g\"/><exclGroup/>\
         <area><field name=\"in\"/></area><subformSet><field name=\"in\"/></subformSet>\
         </subform>",
        &[
            "f[0].#field[0]",
            "f[0].a[0]",
            "f[0].#field[2]",
            "f[0].#exclGroup[0]",
            "f[0].#subform[1].#field[3]",
            "f[0].g[0]",
            "f[0].#exclGroup[2]",
            "f[0].#area[0].in[0]",
            "f[0].#subformSet[0].in[1]",
        ],
    );
}

/// An unnamed subform counts nothing of its own: what's in it is counted with
/// what's around it, however deep.
#[test]
fn an_unnamed_subform_lends_its_count() {
    named(
        "<subform name=\"f\"><field name=\"a\"/>\
         <subform><field name=\"a\"/><subform><subform><field name=\"a\"/></subform></subform></subform>\
         <subform><field name=\"a\"/></subform><field name=\"a\"/></subform>",
        &[
            "f[0].a[0]",
            "f[0].#subform[0].a[1]",
            "f[0].#subform[0].#subform[1].#subform[2].a[2]",
            "f[0].#subform[3].a[3]",
            "f[0].a[4]",
        ],
    );
    // One at the top, with no named one around it.
    named(
        "<subform><field name=\"a\"/><subform/></subform><subform><field name=\"a\"/></subform>",
        &["#subform[0].a[0]", "#subform[2].a[1]"],
    );
}

/// An area and a set of subforms count nothing of their own either, with a name
/// or without, and are in the path.
#[test]
fn areas_and_sets_of_subforms_lend_their_count() {
    for object in ["area", "subformSet"] {
        named(
            &format!(
                "<subform name=\"f\"><{object} name=\"o\"><field name=\"a\"/>\
                 <subform name=\"s\"><field name=\"a\"/></subform></{object}>\
                 <{object} name=\"o\"><field name=\"a\"/></{object}>\
                 <field name=\"a\"/><subform name=\"s\"><field name=\"a\"/></subform></subform>"
            ),
            &[
                "f[0].o[0].a[0]",
                "f[0].o[0].s[0].a[0]",
                "f[0].o[1].a[1]",
                "f[0].a[2]",
                "f[0].s[1].a[0]",
            ],
        );
    }
}

/// A set of pages counts its own, unnamed too, so a page's field isn't the
/// body's; an unnamed page is counted in its set.
#[test]
fn a_set_of_pages_counts_its_own() {
    named(
        "<subform name=\"f\"><pageSet>\
         <pageArea name=\"Page1\"><contentArea name=\"a\"/><field name=\"a\"/></pageArea>\
         <pageArea><contentArea/><field name=\"b\"/></pageArea>\
         <pageArea><field name=\"b\"/><field name=\"a\"/></pageArea></pageSet>\
         <subform name=\"Page1\"><field name=\"a\"/></subform><field name=\"b\"/></subform>",
        &[
            "f[0].#pageSet[0].Page1[0].a[1]",
            "f[0].#pageSet[0].#pageArea[1].b[0]",
            "f[0].#pageSet[0].#pageArea[2].b[1]",
            "f[0].#pageSet[0].#pageArea[2].a[0]",
            "f[0].Page1[0].a[0]",
            "f[0].b[0]",
        ],
    );
}

/// The fields in an exclusion group are its buttons, and nothing in a field is
/// one; an unnamed group's are counted with what's around it.
#[test]
fn a_groups_buttons_are_no_fields() {
    named(
        "<subform name=\"f\">\
         <exclGroup name=\"g\"><field name=\"a\"/><field name=\"b\"/></exclGroup>\
         <field name=\"a\"><field name=\"b\"/><subform name=\"s\"><field name=\"c\"/></subform></field>\
         <field><field name=\"a\"/><field/></field>\
         <exclGroup><field name=\"a\"/><field name=\"\"/></exclGroup>\
         <field name=\"a\"/><field/></subform>",
        &[
            "f[0].g[0]",
            "f[0].a[0]",
            "f[0].#field[1]",
            "f[0].#exclGroup[1]",
            "f[0].a[2]",
            "f[0].#field[5]",
        ],
    );
    let packet = template("<field name=\"a\"/><exclGroup name=\"b\"/><field/>");
    let packets = [(Some("template"), packet.as_bytes())];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        let each = xfa.fields().iter();
        each.map(|field| (field.name().map(str::to_owned), field.kind()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        read.unwrap(),
        [
            (Some("a".to_owned()), XfaFieldKind::Field),
            (Some("b".to_owned()), XfaFieldKind::ExclGroup),
            (None, XfaFieldKind::Field),
        ]
    );
}

/// A period in a name is escaped, and nothing else is.
#[test]
fn a_period_in_a_name_is_escaped() {
    named(
        "<subform name=\"a.b\"><field name=\"e.g.\"/><field name=\"x\\y[1]&lt;&#233;\"/></subform>",
        &["a\\.b[0].e\\.g\\.[0]", "a\\.b[0].x\\y[1]<\u{e9}[0]"],
    );
}

/// Of an attribute given twice the first counts, as it does in the data.
#[test]
fn the_first_of_a_repeated_attribute_counts() {
    named("<field name=\"a\" name=\"b\"/>", &["a[0]"]);
}

/// A prototype is no part of the form, whatever's in it, and takes no place;
/// nor is what's in an element that holds no fields.
#[test]
fn prototypes_and_other_elements_are_left_out() {
    named(
        "<proto><subform name=\"f\"><field name=\"ghost\"/></subform></proto>\
         <subform name=\"f\"><proto><field name=\"a\"/><field/></proto>\
         <variables><field name=\"a\"/></variables><field name=\"a\"/><field/></subform>",
        &["f[0].a[0]", "f[0].#field[1]"],
    );
}

/// The template is one in any version of its namespace, or in none, and so is
/// each of its elements, whatever its own version.
#[test]
fn a_templates_elements_are_in_any_of_its_namespaces() {
    let base = "http://www.xfa.org/schema/xfa-template/";
    let long = "9".repeat(65);
    for version in ["2.1/", "3.6/", "", &"9".repeat(64)] {
        let packet = format!(
            "<t:template xmlns:t=\"{base}{version}\" xmlns:o=\"{base}2.0/\" xmlns:l=\"{base}{long}\">\
             <t:field name=\"a\"/><field name=\"b\"/><o:subform name=\"c\"><t:field name=\"d\"/></o:subform>\
             <l:field name=\"no\"/><x:field xmlns:x=\"x\" name=\"no\"/><t:field t:name=\"e\"/></t:template>"
        );
        let expected = ["a[0]", "b[0]", "c[0].d[0]", "#field[2]"].map(str::to_owned);
        assert_eq!(read(packet.as_bytes()), (WHOLE, expected.to_vec(), vec![]));
    }
    let packet = format!("<template><o:field xmlns:o=\"{base}2.0/\" name=\"a\"/></template>");
    let expected = vec!["a[0]".to_owned()];
    assert_eq!(read(packet.as_bytes()), (WHOLE, expected, vec![]));
    for root in [
        format!("<template xmlns=\"{base}{long}\"/>"),
        "<template xmlns=\"http://www.xfa.org/schema/xfa-data/1.0/\"/>".to_owned(),
        "<field name=\"a\"/>".to_owned(),
        datasets("<a/>"),
    ] {
        let (part, names, told) = read(root.as_bytes());
        let (packet, why) = (Some("template"), Unread::Root);
        assert_eq!((part, names), (Part::Unread(why.clone()), vec![]), "{root}");
        assert_eq!(told, [Fault::XfaUnread { packet, why }]);
    }
}

/// How far each part read of what [`read_in`] is given, how many fields and
/// data nodes there are, and what's told.
fn parts(packets: &[(Option<&str>, &str)]) -> (Part, usize, Part, usize, Vec<Fault>) {
    let packets: Vec<_> = (packets.iter())
        .map(|&(name, packet)| (name, packet.as_bytes()))
        .collect();
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, told| {
        let told = told.into_iter().map(|(_, fault)| fault).collect();
        let (template, datasets) = (xfa.template().clone(), xfa.datasets().clone());
        (
            template,
            xfa.fields().len(),
            datasets,
            xfa.data().len(),
            told,
        )
    });
    read.unwrap()
}

/// The template and the datasets are each their own packet's, or both the one
/// stream's, and one that doesn't read doesn't take the other.
#[test]
fn the_template_and_the_datasets_are_apart() {
    let (fields, data) = (template("<field/>"), datasets("<a/><b/>"));
    let (template_, datasets_) = (Some("template"), Some("datasets"));
    let whole = |of: &str| format!("<xdp xmlns=\"http://ns.adobe.com/xdp/\">{of}</xdp>");
    let both = (WHOLE, 1, WHOLE, 2, vec![]);
    assert_eq!(parts(&[(template_, &fields), (datasets_, &data)]), both);
    assert_eq!(parts(&[(datasets_, &data), (template_, &fields)]), both);
    for one in [
        format!("{fields}{data}"),
        format!("{data}<config/>{fields}"),
    ] {
        assert_eq!(parts(&[(None, &whole(&one))]), both);
    }
    let alone = (WHOLE, 1, Part::Absent, 0, vec![]);
    assert_eq!(parts(&[(None, &fields)]), alone);
    assert_eq!(parts(&[(template_, &fields)]), alone);
    assert_eq!(parts(&[(template_, &whole(&fields))]), alone);
    // A packet gives the part it's named for alone.
    assert_eq!(
        parts(&[(template_, &whole(&format!("{fields}{data}")))]),
        alone
    );
    let none = (Part::Absent, 0, WHOLE, 2, vec![]);
    assert_eq!(parts(&[(None, &data)]), none);
    assert_eq!(parts(&[(datasets_, &data)]), none);

    let twice = Fault::XfaPacketTwice("template");
    let more = template("<field/><field/>");
    let two = parts(&[(template_, &fields), (template_, &more)]);
    assert_eq!(two, (WHOLE, 1, Part::Absent, 0, vec![twice.clone()]));
    let two = parts(&[(None, &whole(&format!("{fields}{more}")))]);
    assert_eq!(two, (WHOLE, 1, Part::Absent, 0, vec![twice]));

    let root = |packet| {
        let why = Unread::Root;
        (Part::Unread(why.clone()), Fault::XfaUnread { packet, why })
    };
    let (part, told) = root(template_);
    let after = (part, 0, WHOLE, 2, vec![told]);
    assert_eq!(parts(&[(template_, &data), (datasets_, &data)]), after);
    assert_eq!(parts(&[(template_, &whole("")), (datasets_, &data)]), after);
    // Nothing of the one stream is told once, of both.
    let (part, told) = root(None);
    let neither = parts(&[(None, "<a/>")]);
    assert_eq!(neither, (part.clone(), 0, part, 0, vec![told]));
    let why = Unread::Encoding(Encoding::Declared("latin1".into()));
    let packet = format!(
        "<?xml version=\"1.0\" encoding=\"latin1\"?>{}",
        whole(&fields)
    );
    let part = Part::Unread(why.clone());
    let told = Fault::XfaUnread { packet: None, why };
    let neither = parts(&[(None, &packet)]);
    assert_eq!(neither, (part.clone(), 0, part, 0, vec![told]));

    // A stop is the part's it's in, and that of one that comes after it.
    let packet = format!(
        "<xdp xmlns=\"http://ns.adobe.com/xdp/\">{fields}{}",
        &data[..data.len() - 1]
    );
    let (template, fields, datasets, nodes, told) = parts(&[(None, &packet)]);
    assert_eq!((template, fields, nodes, told.len()), (WHOLE, 1, 2, 1));
    assert!(matches!(datasets, Part::Read { stopped: Some(_) }));
    let packet = &packet[..packet.find("</template>").unwrap()];
    let (template, fields, datasets, nodes, told) = parts(&[(None, packet)]);
    assert_eq!((fields, nodes, told.len()), (1, 0, 1));
    let stopped = |stop: Stop| (stop.stream, stop.at, stop.why);
    let end = (A, packet.len(), StopWhy::EndsEarly);
    let (
        Part::Read {
            stopped: Some(read),
        },
        Part::Unread(Unread::Stopped(unread)),
    ) = (template, datasets)
    else {
        panic!("{told:?}");
    };
    assert_eq!((stopped(read), stopped(unread)), (end, end));
}

/// A second packet is told at its stream.
#[test]
fn a_second_template_is_told_at_its_stream() {
    let packet = template("");
    let packets = [(Some("template"), packet.as_bytes()); 2];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |_, told| told);
    let at = Place::new(Some(B), None);
    assert_eq!(read.unwrap(), [(at, Fault::XfaPacketTwice("template"))]);
}

/// A template cut at every byte reads without a panic: whole only at its end,
/// each field it gives named as the whole's.
#[test]
fn a_template_cut_anywhere_is_told() {
    let packet = template(
        "\n<subform name=\"f\"><pageSet><pageArea/></pageSet><field name=\"a.&#233;\"/>\
         <area><field/></area><exclGroup name=\"g\"><field/></exclGroup><!-- --></subform>",
    );
    let (part, whole, told) = read(packet.as_bytes());
    assert_eq!((part, whole.len(), told), (WHOLE, 3, vec![]));
    for cut in 0..packet.len() {
        let (part, names, told) = read(&packet.as_bytes()[..cut]);
        assert!(
            matches!(part, Part::Unread(_) | Part::Read { stopped: Some(_) }),
            "{cut}"
        );
        assert_eq!(told.len(), 1, "{cut}");
        assert_eq!(names, whole[..names.len()], "{cut}");
    }
}

/// Each bound is a refusal, not a panic: whatever the budget's left, the read
/// fails for it or reads all.
#[test]
fn a_small_budget_is_an_error_in_a_template() {
    let packet = template(
        "<subform name=\"f\"><field name=\"a\"/><field name=\"b\"/><draw name=\"c\"/></subform>",
    );
    let packets = [(Some("template"), packet.as_bytes())];
    let of = |bounds: Bounds| match read_in(&packets, &Caps::DEFAULT, &bounds, |xfa, _| names(xfa))
    {
        Ok(names) => {
            assert_eq!(names, ["f[0].a[0]", "f[0].b[0]"]);
            true
        }
        Err(error) => {
            assert!(matches!(error, Error::Budget(_)), "{error:?}");
            false
        }
    };
    let work: Vec<bool> = (0..32)
        .map(|work| of(Bounds::DEFAULT.with_work(work)))
        .collect();
    assert!(!work[0] && work[31] && work.is_sorted(), "{work:?}");
    let memory: Vec<bool> = (0..128)
        .map(|n| of(Bounds::DEFAULT.with_memory(n * 32)))
        .collect();
    assert!(
        !memory[0] && memory[127] && memory.is_sorted(),
        "{memory:?}"
    );
}

/// Each object and each name is memory, by what it costs to keep; so are the
/// counts of the names in each scope, which are given back.
#[test]
fn what_a_template_keeps_is_charged() {
    const MANY: usize = 500;
    // What a read of a template of `MANY` objects keeps, for each.
    let kept = |object: &dyn Fn(usize) -> String| {
        let packet = template(&(0..MANY).map(object).collect::<String>());
        let store = objects(vec![]);
        let catalog = catalog(vec![text("template"), to(1)]);
        let file = WithStreams::new(&store, |_: ObjectId, _: usize| {
            Ok(packet.clone().into_bytes())
        });
        let budget = &mut Bounds::DEFAULT.budget();
        let read = Xfa::read(file, &catalog, Rules::Iso, budget, &mut ());
        assert_eq!(read.unwrap().unwrap().template(), &WHOLE);
        budget.memory_used() / MANY
    };
    let step = kept(&|_| "<area/>".to_owned());
    assert!((40..80).contains(&step), "{step}");
    let field = kept(&|_| "<field/>".to_owned());
    assert!((step + 80..step + 160).contains(&field), "{field}");
    // A drawn thing's name alone.
    let name = kept(&|n| format!("<draw name=\"{n}\"/>"));
    assert!((96..102).contains(&name), "{name}");
    let path = kept(&|n| format!("<area name=\"{n}\"/>")) - name - step;
    assert!((20..60).contains(&path), "{path}");
}

/// Many fields under one long name cost what they and the name do, not one by
/// the other: neither is a name built, nor charged, for each.
#[test]
fn a_long_name_over_many_fields_is_kept_once() {
    const FIELDS: usize = 100_000;
    let long = "n".repeat(60_000);
    let packet = template(&format!(
        "<subform name=\"{long}\"><subform name=\"{long}\">{}</subform></subform>",
        "<field name=\"a\"/>".repeat(FIELDS)
    ));
    let packets = [(Some("template"), packet.as_bytes())];
    // An element and an attribute are a unit of work each, and what's kept of
    // a field is less than 256 bytes.
    let bounds = Bounds::DEFAULT
        .with_work((packet.len() / 64 + 2 * FIELDS + 10) as u64)
        .with_memory(packet.len() + long.len() + 256 * FIELDS);
    let last = read_in(&packets, &Caps::DEFAULT, &bounds, |xfa, _| {
        assert_eq!(xfa.fields().len(), FIELDS);
        xfa.fields().last().map(|field| field.name().map(str::len))
    });
    assert_eq!(last.unwrap(), Some(Some(1)));
}

/// No `Debug` shows a name past its first bytes, and no fault anything of the
/// packet.
#[test]
fn debug_is_bounded() {
    let long = long();
    let packet = template(&format!(
        "<field name=\"{long}\"><bind match=\"dataRef\" ref=\"{long}\"/><assist><toolTip>{long}</toolTip><speak>{long}</speak></assist></field><subform name=\"{long}&{long};\"/><{long} {long}/></{long}>"
    ));
    let packets = [(Some("template"), packet.as_bytes())];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, told| {
        bounded("Xfa", &format!("{xfa:?}"));
        assert_eq!(xfa.fields().len(), 1);
        bounded("XfaField", &format!("{:?}", xfa.fields()[0]));
        told
    });
    let told = read.unwrap();
    assert_eq!(told.len(), 3, "{told:?}");
    for (_, fault) in &told {
        bounded("Fault", &format!("{fault:?}"));
        one_line(&fault.to_string());
        assert!(!fault.to_string().contains("sss"), "{fault}");
    }
}

/// What `with` makes of each field of a template that holds `inside`, which
/// reads whole, and what's told.
fn fields<T>(inside: &str, with: impl Fn(&XfaField) -> T) -> (Vec<T>, Vec<Fault>) {
    let packet = template(inside);
    let packets = [(Some("template"), packet.as_bytes())];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, told| {
        assert_eq!(xfa.template(), &WHOLE, "{inside}");
        assert!(xfa.fields().iter().all(|field| !field.is_cut()));
        let told = told.into_iter().map(|(_, fault)| fault).collect();
        (xfa.fields().iter().map(&with).collect(), told)
    });
    read.unwrap()
}

/// A field binds as its first `bind` says, a container's no field's.
#[test]
fn a_field_binds_as_its_bind_says() {
    let field = |inside: &str| format!("<field>{inside}</field>");
    let path = |path: &str| Bind::DataRef(path.into());
    for (inside, bind) in [
        ("", Bind::Once),
        ("<bind/>", Bind::Once),
        ("<bind match=\"once\" ref=\"$.a\"/>", Bind::Once),
        ("<bind match=\"other\"/>", Bind::Once),
        ("<bind match=\"none\"/>", Bind::None),
        ("<bind match=\"global\"/>", Bind::Global),
        (
            "<bind match=\"dataRef\" ref=\"$.a&#46;b[*]\"/>",
            path("$.a.b[*]"),
        ),
        ("<bind match=\"dataRef\"/>", path("")),
        ("<bind/><bind match=\"none\"/>", Bind::Once),
        ("<bind match=\"none\"><picture/></bind><bind/>", Bind::None),
        ("<x:bind xmlns:x=\"x\" match=\"none\"/>", Bind::Once),
        ("<ui><bind match=\"none\"/></ui>", Bind::Once),
    ] {
        let group =
            format!("<exclGroup>{inside}<field><bind match=\"global\"/></field></exclGroup>");
        let read = fields(&(field(inside) + &group), |field| field.bind().clone());
        assert_eq!(read, (vec![bind.clone(), bind], vec![]), "{inside}");
    }
    let inside =
        "<subform><field><bind match=\"global\"/></field><bind match=\"none\"/><field/></subform>";
    let read = fields(inside, |field| field.bind().clone());
    assert_eq!(read.0, [Bind::Global, Bind::Once]);
    // One that doesn't read is told, and says nothing.
    let read = fields(&field("<bind match=\"&no;\"/>"), |field| {
        field.bind().clone()
    });
    assert_eq!(read, (vec![Bind::Once], vec![Fault::XfaAttribute]));
}

/// Each field, and each node of the data, says where its element begins in its
/// packet's data, whatever is before the element there.
#[test]
fn a_field_and_a_node_say_where_they_are() {
    let form = "<!-- <field/> -->\n<subform name=\"f\"> <field name=\"a\"/>\u{e9}<exclGroup name=\"b\">\
                <field/></exclGroup></subform>";
    let data = "<f>\u{e9}<a>1</a> <b/></f>";
    let xdp = format!(
        "\u{feff}<xdp xmlns=\"http://ns.adobe.com/xdp/\">{}{}</xdp>",
        template(form),
        datasets(data)
    );
    let apart = [
        (Some("template"), template(form)),
        (Some("datasets"), format!("\r\n{}", datasets(data))),
    ];
    for packets in [apart.to_vec(), vec![(None, xdp)]] {
        let each: Vec<_> = (packets.iter())
            .map(|(name, packet)| (*name, packet.as_bytes()))
            .collect();
        let read = read_in(&each, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
            let of = |at: usize| packets[at.min(packets.len() - 1)].1.clone();
            let (template, datasets) = (of(0), of(1));
            for (field, tag) in xfa
                .fields()
                .iter()
                .zip(["<field name=\"a\"/>", "<exclGroup"])
            {
                assert!(template[field.offset()..].starts_with(tag), "{tag}");
            }
            for (node, tag) in xfa.data().nodes().zip(["<f>", "<a>1", "<b/>"]) {
                assert!(datasets[node.offset()..].starts_with(tag), "{tag}");
            }
            (xfa.fields().len(), xfa.data().len())
        });
        assert_eq!(read.unwrap(), (2, 3));
    }
}

/// A field's tooltip and spoken text are its own `assist`'s, the first of
/// each, white space in them made one space.
#[test]
fn a_field_has_the_texts_of_its_assist() {
    let texts = |field: &XfaField| {
        let own = |text: Option<&str>| text.map(str::to_owned);
        let alternate = field.alternate_text();
        assert_eq!(alternate, field.tooltip().or(field.speak()));
        (
            own(field.tooltip()),
            own(field.speak()),
            field.speak_is_disabled(),
        )
    };
    let some = |text: &str| Some(text.to_owned());
    for (assist, expected) in [
        ("<toolTip>tip</toolTip>", (some("tip"), None, false)),
        (
            "<speak disable=\"1\">said</speak>",
            (None, some("said"), true),
        ),
        (
            "<speak disable=\"0\" priority=\"toolTip\">said</speak><toolTip>tip</toolTip>",
            (some("tip"), some("said"), false),
        ),
        (
            "<toolTip>\r\n a\t&#160;b<!-- no -->c <![CDATA[ <d>]]>&amp;&#x20;&#233; </toolTip>",
            (some("a bc <d>& \u{e9}"), None, false),
        ),
        (
            "<toolTip>a<b>b <i>c</i></b>d</toolTip>",
            (some("ab cd"), None, false),
        ),
        ("<toolTip/><toolTip>second</toolTip>", (None, None, false)),
        ("<toolTip> \n </toolTip><speak/>", (None, None, false)),
        (
            "<speak>1</speak><speak disable=\"1\">2</speak>",
            (None, some("1"), false),
        ),
        ("<other><toolTip>no</toolTip></other>", (None, None, false)),
        (
            "<x:toolTip xmlns:x=\"x\">no</x:toolTip>",
            (None, None, false),
        ),
    ] {
        let inside = format!(
            "<field><toolTip>no</toolTip><assist>{assist}</assist></field>\
             <exclGroup><assist>{assist}</assist>\
             <field><assist><toolTip>no</toolTip></assist></field></exclGroup>\
             <subform><assist><toolTip>no</toolTip></assist><field/></subform>"
        );
        let read = fields(&inside, texts);
        let each = vec![expected.clone(), expected, (None, None, false)];
        assert_eq!(read, (each, vec![]), "{assist}");
    }
}

/// A text with a reference to nothing known isn't given in part, and is told
/// once; the field's other text is given.
#[test]
fn a_text_with_an_unknown_reference_is_lost() {
    let texts = |field: &XfaField| {
        let own = |text: Option<&str>| text.map(str::to_owned);
        (own(field.tooltip()), own(field.alternate_text()))
    };
    let inside = "<field><assist><toolTip>one &two; <b>&three;</b> four</toolTip>\
                  <speak>said</speak></assist></field>\
                  <field><assist><toolTip>fish & chips</toolTip></assist></field>\
                  <field><assist><toolTip>whole</toolTip></assist></field>";
    let (read, told) = fields(inside, texts);
    let some = |text: &str| Some(text.to_owned());
    assert_eq!(
        read,
        [
            (None, some("said")),
            (None, None),
            (some("whole"), some("whole")),
        ]
    );
    assert_eq!(told, [Fault::XfaValue, Fault::XfaValue]);
}

/// A field's presence is its own, and in effect the strongest of its own and
/// those of the subforms it's in.
#[test]
fn a_field_is_as_hidden_as_what_its_in() {
    use Presence::{Hidden, Inactive, Invisible, Visible};
    let inside = "<field/><field presence=\"visible\"/><field presence=\"other\"/>\
        <field presence=\"invisible\"/><exclGroup presence=\"hidden\"/><field presence=\"inactive\"/>\
        <subform presence=\"hidden\"><field/><field presence=\"invisible\"/>\
        <area presence=\"inactive\"><subformSet><subform name=\"s\" presence=\"visible\"><field/>\
        <field presence=\"inactive\"/></subform></subformSet></area>\
        <subform presence=\"inactive\"><field presence=\"hidden\"/></subform>\
        <pageSet presence=\"inactive\"><pageArea presence=\"inactive\"><field/></pageArea></pageSet>\
        </subform><field/>";
    let read = fields(inside, |field| {
        (field.presence(), field.effective_presence())
    });
    assert_eq!(read.1, []);
    assert_eq!(
        read.0,
        [
            (Visible, Visible),
            (Visible, Visible),
            (Visible, Visible),
            (Invisible, Invisible),
            (Hidden, Hidden),
            (Inactive, Inactive),
            (Visible, Hidden),
            (Invisible, Hidden),
            (Visible, Hidden),
            (Inactive, Inactive),
            (Hidden, Inactive),
            (Visible, Hidden),
            (Visible, Visible),
        ]
    );
    assert!(Visible < Invisible && Invisible < Hidden && Hidden < Inactive);
}

/// A prototype isn't followed: what's based on one is told, and a field that
/// is, or whose pieces are, says so.
#[test]
fn a_prototype_is_told_and_not_followed() {
    let inside = "<proto><field id=\"p\" use=\"#q\"><bind match=\"none\"/></field></proto>\
        <field use=\"#p\"/><field usehref=\"a.xdp#p\"/><field use=\"\" usehref=\"\"/>\
        <field><bind use=\"#b\"/></field><field><assist use=\"#a\"/></field>\
        <field><assist><toolTip use=\"#t\"/><speak usehref=\"#s\">said</speak></assist></field>\
        <field><border use=\"#e\"/><assist><other use=\"#o\"/></assist></field>\
        <draw use=\"#d\"/><subform use=\"#f\"><field/></subform><exclGroup use=\"#g\"/>\
        <field><ui use=\"#u\"/></field><field><ui><choiceList use=\"#c\"/></ui></field>\
        <subform><field/><bind use=\"#b\"/><occur use=\"#o\"/></subform>\
        <area><bind use=\"#b\"/><occur use=\"#o\"/></area>";
    let (read, told) = fields(inside, |field| {
        assert_eq!(field.bind(), &Bind::Once);
        field.has_prototype()
    });
    assert_eq!(
        read,
        [
            true, true, false, true, true, true, false, false, true, true, true, false
        ]
    );
    assert_eq!(told, vec![Fault::XfaPrototype; 12]);
}

/// A field the read stopped in says so, and gives no text cut short.
#[test]
fn a_field_a_stop_is_in_is_cut() {
    let whole = template(
        "<field name=\"a\"/><field name=\"b\" presence=\"hidden\"><bind match=\"none\"/>\
         <assist><toolTip>one</toolTip><speak>two</speak></assist></field><field name=\"c\"/>",
    );
    let of = |until: &str| {
        let packet = &whole[..whole.find(until).unwrap()];
        let packets = [(Some("template"), packet.as_bytes())];
        let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
            let fields = xfa.fields().iter().map(|field| {
                let (tooltip, speak) = (field.tooltip().is_some(), field.speak().is_some());
                (field.is_cut(), field.bind().clone(), tooltip, speak)
            });
            fields.collect::<Vec<_>>()
        });
        read.unwrap()
    };
    let a = (false, Bind::Once, false, false);
    let b = |cut, bind, tooltip, speak| vec![a.clone(), (cut, bind, tooltip, speak)];
    assert_eq!(of("<bind"), b(true, Bind::Once, false, false));
    assert_eq!(of("<assist"), b(true, Bind::None, false, false));
    assert_eq!(of("</toolTip"), b(true, Bind::None, false, false));
    assert_eq!(of("wo</speak"), b(true, Bind::None, true, false));
    assert_eq!(of("<field name=\"c\""), b(false, Bind::None, true, true));
}

/// A template of the shapes real forms have, each with its name and what it
/// says for one who can't see it.
#[test]
fn a_form_reads_as_its_designer_named_it() {
    let packet = "<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\
        <template xmlns=\"http://www.xfa.org/schema/xfa-template/3.0/\">\n\
        <subform name=\"topmostSubform\"><subform name=\"Page1\"><bind match=\"none\"/>\n  \
        <draw name=\"c1_1\"/>\n  \
        <field name=\"f1_01\"><assist><speak disable=\"1\">Your first name</speak></assist></field>\n  \
        <field name=\"f1_01\"><assist><toolTip>Second &amp; last</toolTip><speak>not this</speak></assist></field>\n  \
        <field name=\"c1_1\"><items><integer>1</integer><integer>0</integer></items></field>\n  \
        <exclGroup name=\"status\"><field name=\"single\"/><field name=\"married\"/></exclGroup>\n  \
        <subform name=\"Row\"><field name=\"cell\"/></subform>\n  \
        <subform><field name=\"inner\"/><field name=\"f1_01\"/></subform>\n  \
        <field name=\"nowhere\"><bind match=\"none\"/></field>\n  \
        <field name=\"byref\"><bind match=\"dataRef\" ref=\"$record.other.thing\"/></field>\n  \
        <field name=\"e.g.\"/>\n  <proto><field name=\"ghost\"/></proto>\n\
        </subform></subform></template></xdp:xdp>";
    let read = read_in(
        &[(None, packet.as_bytes())],
        &Caps::DEFAULT,
        &Bounds::DEFAULT,
        |xfa, told| {
            assert_eq!((xfa.template(), told), (&WHOLE, vec![]));
            let texts =
                (xfa.fields().iter()).map(|field| field.alternate_text().map(str::to_owned));
            names(xfa).into_iter().zip(texts).collect::<Vec<_>>()
        },
    );
    let expected = [
        ("f1_01[0]", Some("Your first name")),
        ("f1_01[1]", Some("Second & last")),
        // A drawn one of the same name came first.
        ("c1_1[1]", None),
        ("status[0]", None),
        ("Row[0].cell[0]", None),
        // An unnamed subform is the second subform, and Page1's third f1_01 is
        // in it.
        ("#subform[1].inner[0]", None),
        ("#subform[1].f1_01[2]", None),
        ("nowhere[0]", None),
        ("byref[0]", None),
        ("e\\.g\\.[0]", None),
    ]
    .map(|(name, text)| {
        let full = format!("topmostSubform[0].Page1[0].{name}");
        (full, text.map(str::to_owned))
    });
    assert_eq!(read.unwrap(), expected);
}

/// What a field keeps of its texts and its reference is memory, and a text
/// that's lost is none.
#[test]
fn a_fields_texts_are_charged() {
    let long = "x".repeat(50_000);
    let reads = |inside: &str, more: usize| {
        let packet = template(inside);
        let packets = [(Some("template"), packet.as_bytes())];
        let bounds = Bounds::DEFAULT.with_memory(packet.len() + more);
        read_in(&packets, &Caps::DEFAULT, &bounds, |_, _| ()).is_ok()
    };
    for inside in [
        format!("<field><assist><toolTip>{long}</toolTip></assist></field>"),
        format!("<field><assist><speak>{long}</speak></assist></field>"),
        format!("<field><bind match=\"dataRef\" ref=\"{long}\"/></field>"),
    ] {
        assert!(!reads(&inside, 50_000) && reads(&inside, 51_000));
    }
    let lost = format!("<field><assist><toolTip>{long}&no;</toolTip></assist></field>");
    assert!(reads(&lost.repeat(4), 52_000));
    assert!(!reads(&lost.replace("&no;", "").repeat(4), 190_000));
    let spaces = " ".repeat(50_000);
    assert!(reads(
        &format!("<field><assist><toolTip>{spaces}</toolTip></assist></field>"),
        1_000
    ));
}

/// What each of `names` is found to be in a template that holds `inside`,
/// each of whose own names finds its field.
#[track_caller]
fn finds(inside: &str, expected: &[(&str, Option<Found>)]) {
    let packet = template(inside);
    let packets = [(Some("template"), packet.as_bytes())];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        let own = names(xfa);
        for (index, name) in own.iter().enumerate() {
            let first = own.iter().position(|other| other == name);
            assert_eq!(xfa.find(name), first.map(Found::Exact), "{index} {name}");
        }
        let found = expected.iter().map(|&(name, _)| (name, xfa.find(name)));
        found.collect::<Vec<_>>()
    });
    assert_eq!(read.unwrap(), expected);
}

/// A name finds its own field, else the one field of its path, and nothing
/// where two have it, under one parent or under two of one name.
#[test]
fn a_field_is_found_by_its_name_or_its_path() {
    use Found::{Exact, OtherInstance};
    finds(
        "<subform name=\"f\"><field name=\"a\"/><field name=\"b\"/><field name=\"b\"/>\
         <subform name=\"Row\"><field name=\"cell\"/><field name=\"one\"/></subform>\
         <subform name=\"Row\"><field name=\"cell\"/><field name=\"two\"/></subform></subform>",
        &[
            ("f[0].a[0]", Some(Exact(0))),
            ("f[0].a[1]", Some(OtherInstance(0))),
            ("f[2].a[0]", Some(OtherInstance(0))),
            ("f.a", Some(OtherInstance(0))),
            ("f[0].a", Some(OtherInstance(0))),
            ("f[0].a[00]", Some(OtherInstance(0))),
            ("f[0].a[99999999999]", Some(OtherInstance(0))),
            ("f[0].b[1]", Some(Exact(2))),
            ("f[0].b[2]", None),
            ("f.b", None),
            ("f[0].Row[1].cell[0]", Some(Exact(5))),
            ("f[0].Row[2].cell[0]", None),
            // Each is in one of the two rows alone.
            ("f[0].Row[2].one[0]", Some(OtherInstance(4))),
            ("f[0].Row[0].two[0]", Some(OtherInstance(6))),
            // What isn't a field, or isn't there.
            ("f[0]", None),
            ("f[0].Row[0]", None),
            ("f[0].c[0]", None),
            ("a[0]", None),
            ("f[0].a[0].a[0]", None),
            ("", None),
            (".", None),
            ("f[0].", None),
            (".f[0].a[0]", None),
            ("f[0]..a[0]", None),
            ("f[0].a[]", None),
            ("f[0].a[-1]", None),
            ("f[0].a[0]x", None),
        ],
    );
}

/// Periods in names, unnamed objects, and names a designer wouldn't write are
/// found as they're written.
#[test]
fn odd_names_are_found_as_theyre_written() {
    use Found::{Exact, OtherInstance};
    finds(
        "<subform name=\"a.b\"><field name=\"e.g.\"/><field/><subform><field name=\"c\"/></subform>\
         </subform><subform name=\"a\"><subform name=\"b\"><field name=\"x[1]\"/>\
         <field name=\"\\\"/><field name=\"\\.y\"/></subform></subform>",
        &[
            ("a\\.b[0].e\\.g\\.[0]", Some(Exact(0))),
            ("a\\.b.e\\.g\\.", Some(OtherInstance(0))),
            ("a.b[0].e\\.g\\.[0]", None),
            ("a\\.b[0].#field[0]", Some(OtherInstance(1))),
            ("a\\.b[0].#field[1]", Some(Exact(1))),
            ("a\\.b[0].#field[2]", Some(OtherInstance(1))),
            ("a\\.b[0].#subform[0].c[0]", Some(Exact(2))),
            ("a\\.b[0].#subform[4].c[0]", Some(OtherInstance(2))),
            ("a\\.b[0].c[0]", None),
            ("a[0].b[0].x[1][0]", Some(Exact(3))),
            ("a[0].b[0].x[1][2]", Some(OtherInstance(3))),
            // Without its place, it's an `x` at the place 1.
            ("a[0].b[0].x[1]", None),
            ("a[0].b[0].\\[0]", Some(Exact(4))),
            ("a[0].b[0].\\\\.y[0]", Some(Exact(5))),
        ],
    );
    // One named as another, unnamed, is called: the first has the name, and
    // neither alone has the path.
    finds(
        "<subform><field name=\"a\"/></subform><subform name=\"#subform\"><field name=\"a\"/>\
         <field name=\"b\"/></subform>",
        &[
            ("#subform[0].a[0]", Some(Exact(0))),
            ("#subform[0].b[0]", Some(Exact(2))),
            ("#subform[1].a[0]", None),
            ("#subform[1].b[0]", Some(OtherInstance(2))),
        ],
    );
}

/// However many subforms of a name there are, they're one step of a path
/// without places, so a name not found by its places isn't looked for in each.
#[test]
fn many_subforms_of_a_name_are_one_step_of_a_path() {
    for rows in [1, 1_000] {
        let packet = template(&format!(
            "<subform name=\"f\">{}<subform name=\"Row\"><field name=\"last\"/></subform></subform>",
            "<subform name=\"Row\"><field name=\"cell\"/></subform>".repeat(rows)
        ));
        let packets = [(Some("template"), packet.as_bytes())];
        let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
            // `f`, `Row`, `cell` and `last`.
            assert_eq!(xfa.fields.bare_steps(), 4);
            [
                xfa.find("f[0].Row[5000].last[0]"),
                xfa.find("f[0].Row[5000].cell[0]"),
            ]
        });
        let cell = (rows == 1).then_some(Found::OtherInstance(0));
        assert_eq!(read.unwrap(), [Some(Found::OtherInstance(rows)), cell]);
    }
}
