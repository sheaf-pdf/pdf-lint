//! What the data holds for a template's fields: how each binds, and each way
//! its value isn't known.

use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Data, Object, ObjectId, WithStreams};

use super::tests::{catalog, datasets, objects, text, to};
use super::tests_template::{read_in, template};
use super::{NoValue, Part, Xfa, XfaValue};
use crate::hygiene::{bounded, long, one_line};
use crate::limits::Caps;
use crate::{Error, Form};

/// What the field at `index` has: its text, its items, or why it has none; and
/// a `?` where that may be another's.
fn has(xfa: &Xfa<'_>, index: usize) -> String {
    let value = match xfa.value(index).unwrap() {
        XfaValue::Text(text) => text.to_owned(),
        XfaValue::List(items) => format!("{:?}", items.collect::<Vec<_>>()),
        XfaValue::None(why) => format!("{why:?}"),
    };
    let unsure = if xfa.values[index].unsure { "?" } else { "" };
    let is_known = !matches!(xfa.value(index), Some(XfaValue::None(_)));
    assert_eq!(xfa.value_is_certain(index), is_known && unsure.is_empty());
    format!("{value}{unsure}")
}

/// What each field has of a form whose packets are `template` and `data`.
fn read(template: &str, data: &str) -> Vec<String> {
    let packets = [
        (Some("template"), template.as_bytes()),
        (Some("datasets"), data.as_bytes()),
    ];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        assert_eq!(xfa.value(xfa.fields().len()), None);
        assert!(!xfa.value_is_certain(xfa.fields().len()));
        (0..xfa.fields().len())
            .map(|index| has(xfa, index))
            .collect()
    });
    read.unwrap()
}

/// What makes an empty element of the data a group.
const GROUP: &str = "xfa:dataNode=\"dataGroup\"";

/// Holds the fields of a template that holds `inside` to have what's
/// `expected` of the data `data`.
#[track_caller]
fn binds(inside: &str, data: &str, expected: &[&str]) {
    let read = read(&template(inside), &datasets(data));
    assert_eq!(read, expected, "{inside}\n{data}");
}

/// A field takes the first value of its name that none before it has, and a
/// field with none has none.
#[test]
fn fields_of_a_name_take_its_values_in_turn() {
    binds(
        "<subform name=\"f\"><field name=\"a\"/><field name=\"b\"/><field name=\"a\"/>\
         <exclGroup name=\"g\"><field name=\"b\"/></exclGroup><field name=\"a\"/><field/>\
         <field name=\"b\"><bind match=\"once\"/></field></subform>",
        "<f><a>1</a><b>2</b><a/><g>3</g></f>",
        &["1", "2", "", "3", "NoData", "Unbound", "NoData"],
    );
    // One that binds to none, and one with no name, leave them to the next.
    binds(
        "<subform name=\"f\"><field name=\"a\"><bind match=\"none\"/></field><field name=\"a\"/>\
         </subform>",
        "<f><a>1</a><a>2</a></f>",
        &["Unbound", "1"],
    );
}

/// A subform's fields have their values in the group of its name, and where
/// that lacks one, or there's none, in those around it.
#[test]
fn a_subform_binds_to_a_group() {
    binds(
        "<subform name=\"f\"><subform name=\"s\"><field name=\"a\"/><field name=\"b\"/>\
         <field name=\"a\"/></subform><field name=\"a\"/></subform>",
        "<f><a>out</a><s><a>in</a></s><b>around</b></f>",
        &["in", "around", "out", "NoData"],
    );
    // No group, though there's a value of the name; one that binds to none;
    // and one with no name.
    for subform in [
        "<subform name=\"v\">",
        "<subform name=\"s\"><bind match=\"none\"/>",
        "<subform>",
    ] {
        binds(
            &format!(
                "<subform name=\"f\">{subform}<field name=\"a\"/></subform><subform name=\"s\">\
                 <field name=\"a\"/></subform></subform>"
            ),
            "<f><v>1</v><a>out</a><s><a>in</a></s></f>",
            &["out", "in"],
        );
    }
    // Its `bind` counts after what's in it too, and the first of two.
    binds(
        "<subform name=\"f\"><subform name=\"s\"><field name=\"a\"/><bind match=\"none\"/><bind/>\
         </subform></subform>",
        "<f><a>out</a><s><a>in</a></s></f>",
        &["out"],
    );
    // Two of a name have a group each, and `global` is as `once`.
    binds(
        "<subform name=\"f\"><subform name=\"s\"><field name=\"a\"/></subform>\
         <subform name=\"s\"><field name=\"a\"/><bind match=\"global\"/></subform></subform>",
        "<f><s><a>1</a></s><s><a>2</a></s></f>",
        &["1", "2"],
    );
}

/// An area is no group, named or not, nor is a set of subforms or a page.
#[test]
fn what_isnt_a_subform_binds_to_no_group() {
    for object in ["area", "subformSet"] {
        binds(
            &format!(
                "<subform name=\"f\"><{object} name=\"o\"><field name=\"a\"/></{object}></subform>"
            ),
            "<f><o><a>in</a></o><a>out</a></f>",
            &["out"],
        );
    }
}

/// The pages' fields take what the body's leave, wherever they are.
#[test]
fn pages_are_bound_last() {
    binds(
        "<subform name=\"f\"><pageSet name=\"f\"><pageArea name=\"P\"><field name=\"a\"/>\
         <subform name=\"P\"><field name=\"a\"/></subform></pageArea>\
         <pageSet><pageArea><field name=\"a\"/></pageArea></pageSet></pageSet>\
         <field name=\"a\"/></subform>",
        "<f><a>1</a><a>2</a><P><a>in</a></P><a>3</a></f>",
        // The second page's may be the first's on a page of its own.
        &["2", "in", "3?", "1"],
    );
}

/// The record is the data's first group, and the subform bound to it the one of
/// its name, else the first; what's outside that has no value.
#[test]
fn the_record_is_the_datas_first_group() {
    let two = "<field name=\"a\"/><subform name=\"f\"><field name=\"a\"/></subform>\
               <subform name=\"g\"><field name=\"a\"/><field name=\"b\"/></subform>";
    let data = "<b>top</b><g><a>1</a></g><f><a>2</a></f>";
    binds(two, data, &["Unbound", "Unbound", "1", "top"]);
    // Whatever that subform says of its binding.
    let other = "<subform name=\"x\"><bind match=\"none\"/><field name=\"a\"/></subform>";
    binds(
        &format!("{other}{other}"),
        "<g><a>1</a></g>",
        &["1", "Unbound"],
    );
    // A subform in another isn't the record's own, whatever its name.
    binds(
        "<subform name=\"x\"><subform name=\"f\"><field name=\"a\"/></subform>\
         <field name=\"a\"/></subform>",
        "<f><a>1</a><a>2</a></f>",
        &["1", "2"],
    );
    binds(
        &format!(
            "<subform name=\"x\">{named}<field name=\"a\"/></subform>{named}",
            named = "<subform name=\"f\"><field name=\"a\"/></subform>"
        ),
        "<f><a>1</a></f>",
        &["Unbound", "Unbound", "1"],
    );
    // No group is the data itself.
    let named = "<subform name=\"f\"><field name=\"a\"/></subform>";
    binds(named, "<a>1</a>", &["1"]);
    binds(named, "", &["NoData"]);
    binds("<field name=\"a\"/>", "<f><a>1</a></f>", &["Unbound"]);
}

/// A subform that may be in the form many times has that many groups of its
/// name, its fields the first's; and what comes after it may be another of it.
#[test]
fn a_subform_that_repeats_takes_a_group_each_time() {
    let form = |occur: &str| {
        format!(
            "<subform name=\"f\"><subform name=\"r\">{occur}<field name=\"a\"/></subform>\
             <subform name=\"r\"><field name=\"a\"/></subform>\
             <subform name=\"s\"><field name=\"a\"/></subform></subform>"
        )
    };
    let data = "<f><r><a>1</a></r><r><a>2</a></r><r><a>3</a></r><s><a>s</a></s></f>";
    for (occur, second) in [
        ("", "2"),
        ("<occur/>", "2"),
        ("<occur min=\"1\" max=\"1\"/>", "2"),
        ("<occur max=\"1\"/><occur max=\"-1\"/>", "2"),
        ("<occur max=\"x\"/>", "2"),
        // Named as another where the first may not be there.
        ("<occur min=\"0\"/>", "2?"),
        ("<occur max=\"2\"/>", "3?"),
        ("<occur max=\" 2 \"/>", "3?"),
        ("<occur min=\"2\"/>", "3?"),
        ("<occur min=\"2\" max=\"1\"/>", "3?"),
        ("<occur max=\"3\"/>", "NoData?"),
        ("<occur max=\"-1\"/>", "NoData?"),
        ("<occur max=\"9999999\"/>", "NoData?"),
    ] {
        binds(&form(occur), data, &["1", second, "s"]);
    }
    // One taken already, by a reference, isn't among them.
    binds(
        "<subform name=\"f\"><subform><bind match=\"dataRef\" ref=\"$.r[1]\"/></subform>\
         <subform name=\"r\"><occur max=\"2\"/><field name=\"a\"/></subform>\
         <subform name=\"r\"><field name=\"a\"/></subform></subform>",
        "<f><r><a>1</a></r><r><a>2</a></r><r><a>3</a></r><r><a>4</a></r></f>",
        &["1", "4?"],
    );
    // One that's never there takes none; or PDFium has it there once with none.
    for never in ["<occur max=\"0\"/>", "<occur min=\"3\" max=\"0\"/>"] {
        binds(&form(never), data, &["Unbound?", "1?", "s"]);
    }
}

/// A subform that repeats with no group of its own has its fields take a value
/// each time, so whose is one that's left isn't known; one that's past those
/// fields' names is.
#[test]
fn a_subform_that_repeats_shares_what_its_in() {
    for subform in [
        "<subform name=\"r\"><occur max=\"-1\"/><bind match=\"none\"/>",
        "<subform name=\"none\"><occur max=\"-1\"/>",
        "<subform name=\"r\" use=\"#p\"><bind match=\"none\"/>",
        "<subform name=\"r\"><occur use=\"#o\"/><bind match=\"none\"/>",
    ] {
        binds(
            &format!(
                "<subform name=\"f\">{subform}<field name=\"a\"/><field name=\"a\"/>\
                 <subform name=\"s\"><field name=\"b\"/></subform></subform>\
                 <subform name=\"after\"><field name=\"a\"/><field name=\"c\"/></subform>\
                 <subform name=\"s\"><field name=\"b\"/></subform></subform>"
            ),
            "<f><a>1</a><a>2</a><s><b>x</b></s><a>3</a><c>4</c><s><b>y</b></s></f>",
            &["1", "2", "x", "3?", "4", "y?"],
        );
    }
    // With no name, its fields are counted with those after it, and the first
    // time's are its own.
    binds(
        "<subform name=\"f\"><subform><occur max=\"-1\"/><field name=\"a\"/><field name=\"a\"/>\
         <area><field name=\"b\"/></area></subform><field name=\"a\"/><field name=\"b\"/></subform>",
        "<f><a>1</a><a>2</a><b>x</b><a>3</a></f>",
        &["1", "2", "x", "3?", "NoData?"],
    );
    // Nor is it for one that climbs out of a group that repeats.
    binds(
        "<subform name=\"f\"><subform name=\"r\"><occur max=\"-1\"/><field name=\"a\"/>\
         <field name=\"b\"/><subform name=\"in\"><field name=\"c\"/><field name=\"b\"/></subform>\
         </subform><field name=\"a\"/><field name=\"b\"/><field name=\"c\"/></subform>",
        "<f><r><a>1</a><in/></r><r/><a>2</a><b>3</b><b>4</b><b>5</b><c>6</c><c>7</c></f>",
        // The second group lacks its `a`, and takes the one around it.
        &["1", "3", "6", "4", "2?", "5?", "7?"],
    );
}

/// A subform is in the form again for as long as anything in it finds a value,
/// in its scope or in those around it: so what's left of a name in it, or of
/// its own, isn't known to be a later field's.
#[test]
fn what_a_subform_that_repeats_may_take_is_unsure() {
    let row = "<subform name=\"s\"><occur max=\"-1\"/><field name=\"a\"/></subform>";
    let field = |name: &str| format!("<field name=\"{name}\"/>");
    let (a, b) = (field("a"), field("b"));
    for (inside, data, expected) in [
        // One more, for the value around.
        (format!("{row}{a}"), "<s><a>1</a></s><a>2</a>", "1 2?"),
        (
            format!("{row}{a}{a}"),
            "<s><a>1</a></s><a>2</a><a>3</a>",
            "1 2? 3?",
        ),
        (
            format!("{}{a}", row.replace("-1", "2")),
            "<s><a>1</a></s><a>2</a><a>3</a>",
            "1 2?",
        ),
        // A later group with none of its own.
        (
            format!("{row}{a}"),
            &format!("<s><a>1</a></s><s {GROUP}/><a>2</a><a>3</a>"),
            "1 2?",
        ),
        // Its groups are those around it too, as many as it may have.
        (
            format!("<subform name=\"b\">{row}</subform><subform name=\"s\">{a}</subform>"),
            "<b><s><a>1</a></s></b><s><a>2</a></s><s><a>3</a></s>",
            "1 NoData",
        ),
        (
            format!(
                "<subform name=\"b\">{}</subform><subform name=\"s\">{a}</subform>",
                row.replace("-1", "2")
            ),
            "<b><s><a>1</a></s></b><s><a>2</a></s><s><a>3</a></s>",
            "1 3",
        ),
        // With one in another, what either has.
        (
            format!(
                "<subform name=\"t\"><occur max=\"-1\"/>{row}{a}{b}</subform>{a}{b}<field name=\"c\"/>"
            ),
            "<a>1</a><a>2</a><a>3</a><b>4</b><b>5</b><c>6</c>",
            "1 2? 4 3? 5? 6",
        ),
        // What it has no name of is a later field's, and so is what's in a group
        // that's bound after it.
        (format!("{row}{b}"), "<s><a>1</a></s><b>2</b>", "1 2"),
        (
            format!("{row}<subform name=\"t\">{a}{a}</subform>{a}"),
            "<s><a>1</a></s><t><a>2</a></t><a>3</a><a>4</a>",
            "1 2 3? 4?",
        ),
        // But not what's in one that was bound before.
        (
            format!("<subform name=\"t\">{a}{row}{a}</subform>"),
            "<t><a>1</a><s><a>2</a></s><a>3</a></t>",
            "1 2 3?",
        ),
        // Nor a group of a name in it, nor what's in that.
        (
            format!(
                "<subform name=\"r\"><occur max=\"-1\"/><subform name=\"s\">{b}</subform></subform>\
                 <subform name=\"t\"><subform name=\"s\">{a}</subform></subform>"
            ),
            "<s><b>1</b></s><s><a>2</a></s>",
            "1 2?",
        ),
        // In one that repeats after another does.
        (
            format!("{row}<subform name=\"t\"><occur max=\"-1\"/>{a}{a}</subform>"),
            "<s><a>1</a></s><a>2</a><a>3</a>",
            "1 2? 3?",
        ),
        // The pages come last, wherever they are.
        (
            format!("<pageSet><pageArea>{a}{b}</pageArea></pageSet>{row}"),
            "<a>1</a><a>2</a><b>3</b>",
            "2? 3 1",
        ),
    ] {
        let form = format!("<subform name=\"f\">{inside}</subform>");
        let expected: Vec<_> = expected.split(' ').collect();
        binds(&form, &format!("<f>{data}</f>"), &expected);
    }
}

/// So does what a subform that repeats names by a reference, from wherever it
/// is then.
#[test]
fn what_a_reference_that_repeats_may_take_is_unsure() {
    let by =
        |path: &str| format!("<field name=\"x\"><bind match=\"dataRef\" ref=\"{path}\"/></field>");
    let row = |inside: &str| format!("<subform name=\"s\"><occur max=\"-1\"/>{inside}</subform>");
    let after = "<field name=\"a\"/><field name=\"b\"/>";
    let data = "<s><a>1</a></s><a>2</a><b>3</b><t><b>4</b></t>";
    for (inside, data, expected) in [
        (row(&by("$.a")), data, "1 2? 3"),
        (row(&by("a")), data, "1 2? 3"),
        // The same again from the record.
        (row(&by("$record.a")), data, "2 NoData 3"),
        // From the record it's no other than it was.
        (
            row(&by("$record.a[1]")),
            "<a>1</a><a>2</a><b>3</b>",
            "2 1 3",
        ),
        // One that's in a group, whichever.
        (row(&by("$.t.b")), data, "NoData 2 3?"),
        (
            row(
                "<subform name=\"x\"><bind match=\"dataRef\" ref=\"$record.r[*]\"/>\
                 <field name=\"b\"/></subform>",
            ),
            "<s><a>1</a></s><r><b>2</b></r><r><a>3</a></r><b>4</b>",
            "2 NoData 4?",
        ),
        // What's in a group a reference names looks around that.
        (
            "<subform name=\"x\"><bind match=\"dataRef\" ref=\"$.t.u\"/><occur max=\"-1\"/>\
             <field name=\"b\"/></subform><subform name=\"t\"><field name=\"b\"/></subform>"
                .to_owned(),
            "<t><u><b>1</b></u><b>2</b></t>",
            "1 2? NoData NoData",
        ),
    ] {
        let form = format!("<subform name=\"f\">{inside}{after}</subform>");
        let expected: Vec<_> = expected.split(' ').collect();
        binds(&form, &format!("<f>{data}</f>"), &expected);
    }
}

/// Where it isn't known which value a field takes, or a subform which group,
/// whether a later one of the name has its own isn't either.
#[test]
fn what_an_unknown_binding_may_take_is_unsure() {
    let by = |path: &str| format!("<bind match=\"dataRef\" ref=\"{path}\"/>");
    let global = "<bind match=\"global\"/>";
    let field = |name: &str, bind: &str| format!("<field name=\"{name}\">{bind}</field>");
    let subform =
        |bind: &str, inside: &str| format!("<subform name=\"s\">{bind}{inside}</subform>");
    let (a, b) = (field("a", ""), field("b", ""));
    let row = |max: &str, inside: &str| subform(&format!("<occur max=\"{max}\"/>"), inside);
    for (inside, data, expected) in [
        // One of several, which PDFium picks.
        (
            format!("{}{a}{b}", field("x", &by("$.a[*]"))),
            "<a>1</a><a>2</a><b>3</b>",
            "Several 1? 3",
        ),
        (
            format!("{}{a}{b}", field("a", global)),
            "<a>1</a><a>2</a><b>3</b>",
            "Several 1? 3",
        ),
        (
            format!("{}{b}{a}", subform(&by("$.t[*].u"), &a)),
            "<t><u/></t><t><u/></t><a>1</a><b>2</b>",
            "Several 2 1?",
        ),
        // Any, for all that's known.
        (
            format!("{a}{}{b}", field("x", &by("$..a"))),
            "<a>1</a><b>2</b>",
            "1 NotFollowed 2?",
        ),
        // Of a name something before already may take more of, too.
        (
            format!(
                "{}<subform name=\"t\">{}{a}</subform>",
                row("-1", &a),
                field("x", &by("$..a"))
            ),
            "<s><a>1</a></s><t><a>2</a></t>",
            "1 NotFollowed 2?",
        ),
        // The next of each of a name, however many that is.
        (
            format!(
                "<subform><bind match=\"dataRef\" ref=\"$record.s[*]\"/>\
                 <occur min=\"2\" max=\"2\"/></subform>{}",
                subform("", &a)
            ),
            "<s><a>1</a></s><s><a>2</a></s><s><a>3</a></s>",
            "3?",
        ),
        // A set of subforms, in the order the data has.
        (
            format!(
                "<subformSet relation=\"choice\">{a}</subformSet><subform name=\"t\">{a}</subform>"
            ),
            "<a>1</a><a>2</a>",
            "1? 2?",
        ),
        // A group that a subform has when it's there again, and one it may be
        // there more often for than its `max`.
        (
            row("2", &field("b", global)),
            "<s><a>1</a></s><s><b>2</b></s>",
            "2?",
        ),
        (
            format!(
                "<subform name=\"t\"><occur max=\"-1\"/><subform name=\"s\"><occur min=\"2\" max=\"-1\"/>\
                 {}</subform></subform>",
                field("a", global)
            ),
            "<t><s><a>1</a></s></t>",
            "1?",
        ),
        // A group another has: PDFium binds the second to none.
        (
            format!("{}{}{a}{b}", subform("", ""), subform(&by("$.s"), &a)),
            &format!("<s {GROUP}/><a>1</a><a>2</a><b>3</b>"),
            "1? 2? 3",
        ),
        // A value of a global name that another has already.
        (
            format!("{a}{}{}", field("a", global), field("a", global)),
            "<a>1</a>",
            "1 1? 1?",
        ),
        // Each of a name, a value the first of them.
        (
            format!("{}{}", subform(&by("$.s[*]"), &a), subform("", &a)),
            "<s>0</s><s><a>1</a></s><s><a>2</a></s>",
            "1? 2?",
        ),
        // A set that has none takes one of a button's name.
        (
            format!("<exclGroup name=\"g\">{a}</exclGroup>{a}{b}"),
            "<a>1</a><b>2</b>",
            "NoData 1? 2",
        ),
        (
            format!("<exclGroup name=\"g\">{a}</exclGroup>{a}{b}"),
            "<g>0</g><a>1</a><b>2</b>",
            "0 1 2",
        ),
    ] {
        let form = format!("<subform name=\"f\">{inside}</subform>");
        let expected: Vec<_> = expected.split(' ').collect();
        binds(&form, &format!("<f>{data}</f>"), &expected);
    }
}

/// A subform the form may be without is in it only where something in it has a
/// value of its own: a value that's shared, or that's the one of its name,
/// doesn't have it there.
#[test]
fn what_may_not_be_in_the_form_is_unsure() {
    let by =
        |path: &str| format!("<field name=\"x\"><bind match=\"dataRef\" ref=\"{path}\"/></field>");
    let may = |inside: &str| format!("<subform name=\"s\"><occur min=\"0\"/>{inside}</subform>");
    let global = "<field name=\"g\"><bind match=\"global\"/></field>";
    let (a, b) = ("<field name=\"a\"/>", "<field name=\"b\"/>");
    for (inside, expected) in [
        (format!("{}{}", by("$.a"), may(&by("$.a"))), "1 1?"),
        (
            format!("{}{}", by("$.a"), may(&format!("{}{b}", by("$.a")))),
            "1 1 2",
        ),
        (may(&by("$.a")), "1"),
        (format!("{}{global}", may(global)), "3? 3?"),
        (format!("{}{global}", may(&format!("{b}{global}"))), "2 3 3"),
        // In another it may be without, that's in the form for what's in it.
        (may(&format!("{}{global}", may(b))), "2 3"),
        // With no group of its reference, PDFium doesn't look in it.
        (
            format!(
                "{}{a}{b}",
                may("<bind match=\"dataRef\" ref=\"$.none\"/><field name=\"a\"/>")
            ),
            "1? NoData 2",
        ),
        // PDFium has one that's never there once, where it has to be there.
        (
            format!("<subform name=\"s\"><occur max=\"0\"/>{a}</subform>{a}{b}"),
            "Unbound? 1? 2",
        ),
        (
            format!("<subform name=\"s\"><occur min=\"0\" max=\"0\"/>{a}</subform>{a}{b}"),
            "Unbound 1 2",
        ),
        // Nor for a group that's named from the record.
        (
            may("<bind match=\"dataRef\" ref=\"$.none\"/><subform>\
                 <bind match=\"dataRef\" ref=\"$record.t\"/><field name=\"c\"/></subform>"),
            "4?",
        ),
        // A group of its own has it there; but one that isn't known to be doesn't.
        (
            format!("<subform name=\"t\"><occur min=\"0\"/>{global}</subform>"),
            "3",
        ),
        (
            format!(
                "<subform name=\"o\"><occur max=\"-1\"/><subform name=\"t\"/></subform>\
                 <subform name=\"u\"><bind match=\"dataRef\" ref=\"$.t[*]\"/>\
                 <occur min=\"0\"/>{global}</subform>"
            ),
            "3?",
        ),
    ] {
        let form = format!("<subform name=\"f\">{inside}</subform>");
        let expected: Vec<_> = expected.split(' ').collect();
        let data = "<a>1</a><b>2</b><g>3</g><t><c>4</c></t><t><c>5</c></t><t><c>6</c></t>";
        binds(&form, &format!("<f>{data}</f>"), &expected);
    }
}

/// The place in the form of what's after an object that repeats, or that may
/// not be there, isn't known where it's counted with it.
#[test]
fn what_an_object_that_repeats_moves_is_unsure() {
    let many = "<occur max=\"-1\"/>";
    // One with no name moves those with none, and what's in it those of its
    // name beside it, and what's in them; a name of its own moves neither.
    binds(
        &format!(
            "<subform name=\"f\"><subform><field name=\"a\"/>{many}</subform>\
             <field name=\"b\"/><subform name=\"a\"><field name=\"in\"/></subform>\
             <subform><field name=\"c\"/></subform>\
             <subform name=\"d\"><field name=\"a\"/><subform><field name=\"e\"/></subform></subform>\
             </subform>"
        ),
        "<f><b>1</b><a><in>2</in></a><c>3</c><d><a>4</a><e>5</e></d></f>",
        &["NoData", "1", "2?", "3?", "4", "5"],
    );
    // One with a name moves those of its name, and those with none.
    binds(
        &format!(
            "<subform name=\"f\"><subform name=\"s\">{many}<field name=\"a\"/></subform>\
             <field name=\"a\"/><field name=\"s\"/><subform><field name=\"b\"/></subform>\
             <exclGroup name=\"g\"/></subform>"
        ),
        "<f><a>1</a><a>2</a><s>3</s><b>4</b><g>5</g></f>",
        &["1", "2?", "3?", "4?", "5"],
    );
    // A set of subforms may have them in another order, or leave some out, and
    // an unnamed one of buttons in it has them counted beside it.
    binds(
        "<subform name=\"f\"><subformSet relation=\"unordered\"><exclGroup><field name=\"a\"/>\
         </exclGroup></subformSet><field name=\"a\"/><field name=\"b\"/></subform>",
        "<f><b>1</b></f>",
        &["Unbound?", "NoData?", "1"],
    );
    for (relation, unsure) in [
        ("", ""),
        (" relation=\"ordered\"", ""),
        (" relation=\"choice\"", "?"),
    ] {
        binds(
            &format!(
                "<subform name=\"f\"><subformSet{relation}><field name=\"a\"/></subformSet>\
                 <field name=\"a\"/></subform>"
            ),
            "<f><a>1</a><a>2</a></f>",
            &[&format!("1{unsure}"), &format!("2{unsure}")],
        );
    }
}

/// `global` is the one value of its name, for each field of it, wherever it
/// is: the record's, where that has one.
#[test]
fn a_global_name_is_shared() {
    let form = |inside: &str| {
        format!(
            "<subform name=\"f\"><field name=\"a\"><bind match=\"global\"/></field>\
             <subform name=\"s\"><field name=\"a\"><bind match=\"global\"/></field>{inside}</subform>\
             </subform>"
        )
    };
    binds(&form(""), "<f><x><a>1</a></x></f>", &["1", "1"]);
    binds(
        &form(""),
        "<f><x><a>1</a></x></f><g><a>2</a><a>3</a></g>",
        &["1", "1"],
    );
    binds(&form(""), "<b/><f/><g><a>2</a></g>", &["2", "2"]);
    binds(&form(""), "<f><a>1</a><x><a>1</a></x></f>", &["Several"; 2]);
    binds(&form(""), "<f><a><b/></a></f>", &["NoData", "NoData"]);
    // What's in a value is no value of its own.
    let data = "<f><v xfa:dataNode=\"dataValue\"><a>1</a></v></f>";
    binds(&form(""), data, &["NoData", "NoData"]);
    // It's taken, once a field has it.
    binds(
        &form("<field name=\"a\"/>"),
        "<f><a>1</a></f>",
        &["1", "1", "NoData"],
    );
    let unnamed = "<subform name=\"f\"><field><bind match=\"global\"/></field></subform>";
    binds(unnamed, "<f><a>1</a></f>", &["Unbound"]);
}

/// A reference is followed through names and places, from what it's in, the
/// record, the data, or a name found around it.
#[test]
fn a_reference_is_followed() {
    let data = "<f><a>1</a><s><a>2</a><a>3</a><b><c.d>4</c.d></b><row><n>5</n></row>\
                <row><n>6</n></row><one><n>7</n></one></s></f><g><a>8</a></g>";
    for (path, value) in [
        ("$.a", "2"),
        ("$.a[0]", "2"),
        ("$.a[1]", "3"),
        ("$.a[2]", "NoData"),
        ("$.b.c\\.d", "4"),
        ("$.row.n", "5"),
        ("$.row[1].n[0]", "6"),
        ("$.one[*].n[*]", "7"),
        ("$.row[*].n", "Several"),
        ("$.none[*]", "NoData"),
        ("$record.a", "1"),
        ("$record.s.a[1]", "3"),
        ("$record.g.a", "NoData"),
        ("$data.f.a", "1"),
        ("$data.g.a", "8"),
        ("a", "2"),
        ("b.c\\.d", "4"),
        ("s.a", "2"),
        ("s[0].row[1].n", "6"),
        ("g.a", "8"),
        ("none.a", "NoData"),
        // Of another kind.
        ("$.b", "NoData"),
        ("$", "NoData"),
        ("$record", "NoData"),
        // The data has no reference to follow, or it isn't one of names alone.
        ("", "NotFollowed"),
        ("$data", "NotFollowed"),
        ("$.", "NotFollowed"),
        ("$..a", "NotFollowed"),
        ("$a", "NotFollowed"),
        ("$template.a", "NotFollowed"),
        ("$[*].a", "NotFollowed"),
        ("$.a[+1]", "NotFollowed"),
        ("$.a[-1]", "NotFollowed"),
        ("$.a[", "NotFollowed"),
        ("$.#a", "NotFollowed"),
        ("$.*", "NotFollowed"),
        ("$.none.#a", "NotFollowed"),
        ("$.row.[n == 5].n", "NotFollowed"),
        ("$.row.(this.n).n", "NotFollowed"),
        ("none.*", "NotFollowed"),
        ("!data.f.a", "NotFollowed"),
        ("xfa.datasets.data.f.a", "NotFollowed"),
        ("*", "NotFollowed"),
    ] {
        let form = format!(
            "<subform name=\"f\"><subform name=\"s\"><field name=\"x\">\
             <bind match=\"dataRef\" ref=\"{path}\"/></field></subform></subform>"
        );
        binds(&form, data, &[value]);
    }
    // What a reference is to is taken, but for another reference.
    let by =
        |path: &str| format!("<field name=\"x\"><bind match=\"dataRef\" ref=\"{path}\"/></field>");
    binds(
        &format!(
            "<subform name=\"f\">{}{}<field name=\"a\"/></subform>",
            by("$.a"),
            by("$record.a")
        ),
        "<f><a>1</a><a>2</a></f>",
        &["1", "1", "2"],
    );
    // With no group there's no record.
    binds(
        &format!("<subform>{}</subform>", by("$record.a")),
        "<a>1</a>",
        &["NoData"],
    );
}

/// A subform's reference is to a group, or with `[*]` to as many as it may
/// have.
#[test]
fn a_subform_binds_by_a_reference() {
    let form = |path: &str, occur: &str| {
        let subform = format!(
            "<subform name=\"x\"><bind match=\"dataRef\" ref=\"{path}\"/>{occur}<field name=\"n\"/></subform>"
        );
        format!("<subform name=\"f\">{subform}{subform}</subform>")
    };
    let data = "<f><n>out</n><n>2</n><t><r><n>1</n></r><r><n>2</n></r><r><n>3</n></r></t></f>";
    let many = "<occur max=\"-1\"/>";
    let two = "<occur max=\"2\"/>";
    for (path, occur, values) in [
        ("$.t.r[*]", "", ["1", "2"]),
        ("$record.t.r[*]", two, ["1", "3?"]),
        ("t.r[*]", many, ["1", "out?"]),
        ("$.t.r[1]", "", ["2", "out?"]),
        ("$.t[*].r[2]", "", ["3", "out?"]),
        // None there, or what it's in already.
        ("$.t.none", "", ["out", "2"]),
        ("$.none[*]", "", ["out", "2"]),
        ("$", "", ["out", "2"]),
        ("$.n", "", ["out", "2"]),
        ("$.t.r[*].n", "", ["Several"; 2]),
        ("$.t.(r)", "", ["NotFollowed"; 2]),
    ] {
        binds(&form(path, occur), data, &values);
    }
    // What isn't known to bind says nothing of what's in it but by a path of
    // its own.
    binds(
        "<subform name=\"f\"><subform name=\"x\"><bind match=\"dataRef\" ref=\"#t\"/>\
         <field name=\"n\"/><subform name=\"t\"><field name=\"n\"/></subform>\
         <field name=\"y\"><bind match=\"dataRef\" ref=\"$.n\"/></field>\
         <field name=\"y\"><bind match=\"dataRef\" ref=\"n\"/></field>\
         <field name=\"y\"><bind match=\"dataRef\" ref=\"$record.n\"/></field>\
         <field name=\"y\"><bind match=\"none\"/></field>\
         <subform name=\"y\"><bind match=\"dataRef\" ref=\"$record.t\"/><field name=\"n\"/></subform>\
         </subform></subform>",
        data,
        &[
            "NotFollowed",
            "NotFollowed",
            "NotFollowed",
            "NotFollowed",
            "out",
            "Unbound",
            // `x` may be bound to any group, this one too.
            "2?",
        ],
    );
}

/// A field that a prototype may say the binding of has no value that's known,
/// nor has what's in such a subform; and the next of the name may have its.
#[test]
fn a_prototype_may_say_how_a_field_binds() {
    let data = "<f><a>1</a><a>2</a><s><a>3</a></s><s><a>4</a></s></f>";
    for field in [
        "<field name=\"a\" use=\"#p\"/>",
        "<field name=\"a\"><bind use=\"#p\"/></field>",
    ] {
        let form =
            format!("<subform name=\"f\">{field}<field name=\"a\"/><field name=\"s\"/></subform>");
        binds(&form, data, &["Prototype", "2?", "NoData"]);
    }
    for field in [
        "<field name=\"a\" use=\"#p\"><bind/></field>",
        "<field name=\"a\"><assist use=\"#p\"/></field>",
    ] {
        let form = format!("<subform name=\"f\">{field}<field name=\"a\"/></subform>");
        binds(&form, data, &["1", "2"]);
    }
    for (subform, first) in [
        ("<subform name=\"s\" use=\"#p\">", "Prototype"),
        ("<subform name=\"s\"><bind use=\"#p\"/>", "Prototype"),
        ("<subform name=\"s\" use=\"#p\"><bind/>", "3"),
        ("<subform name=\"s\"><occur use=\"#p\"/>", "3"),
    ] {
        let form = format!(
            "<subform name=\"f\">{subform}<field name=\"a\"/></subform>\
             <subform name=\"s\"><field name=\"a\"/></subform></subform>"
        );
        binds(&form, data, &[first, "4?"]);
    }
}

/// A list of which more than one may be chosen has the values of a group.
#[test]
fn a_list_has_its_items() {
    let list = |bind: &str| {
        format!(
            "<subform name=\"f\"><field name=\"l\">{bind}<ui><choiceList open=\"multiSelect\"/></ui>\
             </field><field name=\"l\"><ui><choiceList open=\"always\"/></ui></field></subform>"
        )
    };
    let data = "<f><l>one</l><l><value>1</value><x><y>no</y></x><value/></l><m>after</m></f>";
    binds(&list(""), data, &["[\"1\", \"\"]", "one"]);
    let global = "<bind match=\"global\"/>";
    binds(&list(global), data, &["[\"1\", \"\"]", "one"]);
    let by = "<bind match=\"dataRef\" ref=\"$.l[1]\"/>";
    binds(&list(by), data, &["[\"1\", \"\"]", "one"]);
    binds(&list(""), "<f><l/></f>", &["NoData", ""]);
    let none = "<f><l xfa:dataNode=\"dataGroup\"/></f>";
    binds(&list(""), none, &["[]", "NoData"]);
    let lost = "<f><l><value>1</value><value>&no;</value></l></f>";
    binds(&list(""), lost, &["Lost", "NoData"]);
}

/// A value that isn't wholly known isn't given, nor one where there's no data
/// that was read.
#[test]
fn a_value_that_doesnt_read_is_told_apart() {
    let form = template("<subform name=\"f\"><field name=\"a\"/></subform>");
    assert_eq!(read(&form, &datasets("<f><a>&no;</a></f>")), ["Lost"]);
    assert_eq!(read(&form, "<other/>"), ["NoDatasets"]);
    assert_eq!(
        read(&form, &datasets("").replace("data>", "date>")),
        ["NoData"]
    );
    let packets = [(Some("template"), form.as_bytes())];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        assert_eq!(xfa.datasets(), &Part::Absent);
        has(xfa, 0)
    });
    assert_eq!(read.unwrap(), "NoDatasets");
}

/// What a stop in the data leaves out isn't taken for what isn't there: a field
/// has a value only where no more data could give it another.
#[test]
fn a_stop_in_the_data_is_told_apart() {
    let form = template(
        "<subform name=\"f\"><field name=\"a\"/>\
         <subform name=\"s\"><field name=\"b\"/><field name=\"a\"/></subform>\
         <subform name=\"t\"><field name=\"a\"/></subform>\
         <field name=\"g\"><bind match=\"global\"/></field>\
         <field name=\"r\"><bind match=\"dataRef\" ref=\"$.s.b\"/></field>\
         <field name=\"r\"><bind match=\"dataRef\" ref=\"$.s[*].b\"/></field>\
         <field name=\"r\"><bind match=\"dataRef\" ref=\"t.a\"/></field></subform>",
    );
    let whole = datasets("<f><a>1</a><g>2</g><a>3</a><s><b>4</b></s><t><a>5</a></t></f>");
    let cut = |at: &str| {
        let values = read(&form, &whole[..whole.find(at).unwrap()]);
        values.join(" ")
    };
    let all = ["1", "4", "3", "5", "2", "4", "4", "5"];
    assert_eq!(read(&form, &whole), all);
    // Past the data's end, a stop leaves nothing out.
    assert_eq!(
        read(&form, &whole[..whole.rfind("</xfa:datasets").unwrap()]),
        all
    );
    assert_eq!(cut("</xfa:data"), "1 4 3 5 Stopped 4 4 5");
    assert_eq!(cut("</f>"), "1 4 3 5 Stopped 4 Stopped 5");
    assert_eq!(cut("</t>"), "1 4 3 5 Stopped 4 Stopped 5");
    assert_eq!(cut("</a></t"), "1 4 3 Stopped Stopped 4 Stopped Stopped");
    assert_eq!(
        cut("<a>5"),
        format!(
            "1 4 3{}",
            " Stopped 4 Stopped Stopped".replacen("Stopped", "Stopped Stopped", 1)
        )
    );
    // `s` has its `b`, and may have an `a`.
    assert_eq!(cut("</s>"), "1 4 Stopped Stopped Stopped 4 Stopped Stopped");
    assert_eq!(
        cut("</b>"),
        "1 Stopped Stopped Stopped Stopped Stopped Stopped Stopped"
    );
    assert_eq!(cut("1</a>"), ["Stopped"; 8].join(" "));
    assert_eq!(cut("<f>"), ["Stopped"; 8].join(" "));
    assert_eq!(cut("<xfa:data>"), ["Stopped"; 8].join(" "));
}

/// What a stop in the template leaves out may bind before what's read: a field
/// in what's cut, the pages' fields, and all of them where the record's own
/// subform may come.
#[test]
fn a_stop_in_the_template_is_told_apart() {
    let whole = template(
        "<subform name=\"f\"><pageSet><pageArea><field name=\"p\"/></pageArea></pageSet>\
         <field name=\"a\"/><subform name=\"s\"><field name=\"b\"/><field name=\"c\"><bind/><ui/>\
         </field></subform></subform>",
    );
    let data = "<f><p>1</p><a>2</a><s><b>3</b><c>4</c></s></f>";
    let cut = |at: &str, data: &str| {
        let values = read(&whole[..whole.find(at).unwrap()], &datasets(data));
        values.join(" ")
    };
    assert_eq!(read(&whole, &datasets(data)), ["1", "2", "3", "4"]);
    // The subform still open may say it binds to none.
    assert_eq!(cut("<ui/>", data), "Stopped 2 Stopped Stopped");
    assert_eq!(cut("<subform name=\"s\"", data), "Stopped 2");
    // So may the field.
    let form = &whole[..whole.find("/><subform name=\"s\"").unwrap()];
    assert_eq!(
        read(&format!("{form}>"), &datasets(data)),
        ["Stopped", "Stopped"]
    );
    // Another subform may be the record's.
    let other = data.replace("f>", "g>");
    assert_eq!(read(&whole, &datasets(&other)), ["1", "2", "3", "4"]);
    assert_eq!(cut("<subform name=\"s\"", &other), "Stopped Stopped");
    // Its bind read, a field cut has its value.
    let form = "<subform name=\"f\"><field name=\"a\"><bind/>";
    let form = template(form);
    let form = form.strip_suffix("</template>").unwrap();
    assert_eq!(read(form, &datasets(data)), ["2"]);
}

/// However much of either packet is read, what's said of a field is what the
/// whole says of it, or that the read stopped before what would say.
#[test]
fn no_stop_gives_another_value() {
    let by = |path: &str| format!("<bind match=\"dataRef\" ref=\"{path}\"/>");
    let (b, global) = (
        "<field name=\"b\"/>",
        "<field name=\"b\"><bind match=\"global\"/></field>",
    );
    for (inside, data) in [
        (
            "<pageSet><pageArea><field name=\"a\"/></pageArea></pageSet>\
             <field name=\"a\"/><subform name=\"s\"><field name=\"a\"/><field name=\"b\"/>\
             <occur max=\"2\"/></subform><subform name=\"s\"><field name=\"b\"/><field name=\"c\"/>\
             <bind match=\"none\"/></subform><subform name=\"s\"><field name=\"b\"/></subform>\
             <subform name=\"t\"><field name=\"b\"/><occur max=\"0\"/></subform>\
             <subform name=\"u\"><bind match=\"dataRef\" ref=\"$record.s[*]\"/><field name=\"b\"/></subform>\
             <field name=\"b\"><ui><choiceList open=\"multiSelect\"/></ui></field>\
             <field name=\"d\"><bind match=\"global\"/></field><field name=\"c\"><bind match=\"none\"/></field>\
             <field name=\"e\"><bind match=\"dataRef\" ref=\"$.s[*].b\"/></field>\
             <field name=\"e\"><bind match=\"dataRef\" ref=\"$data.g.b\"/></field>"
                .to_owned(),
            "<a>1</a><s><b>2</b><a>3</a></s><c>4 &amp; 5</c><s><b>6</b></s><b>7</b><a/>\
             <s><b>8</b></s><b><value>9</value></b><d>10</d><t><b>11</b></t>",
        ),
        // A value that's taken from around a group with none, and from around one
        // that's named by a reference.
        (
            format!("<subform name=\"s\">{b}</subform>{b}"),
            "<b>1</b><s><c/></s><b>2</b>",
        ),
        (
            format!("<subform name=\"o\">{}{b}</subform>{b}", by("$record.s")),
            "<b>1</b><b>2</b><s><c/></s>",
        ),
        // A value a field of a set has, which isn't known to be in the form
        // before the set ends.
        (
            format!(
                "<subformSet name=\"q\">{global}<subform name=\"c\">{b}</subform></subformSet>\
                 <field name=\"c\"/>"
            ),
            "<c><b>1</b></c>",
        ),
        // A group the one that isn't read whole may have.
        (
            format!(
                "<subform name=\"o\">{}<subform name=\"c\">{}{b}</subform></subform>",
                by("$.a"),
                by("$record.a[*]")
            ),
            "<a><b>1</b></a><a><b>2</b></a>",
        ),
        // Groups that are each of a name only while they're in the one.
        (
            format!("<subform name=\"a\">{}{b}</subform>", by("$record.a[*].b[*]")),
            "<a><b><b>1</b></b><b>2</b></a><c/>",
        ),
        // A group named from the record in what several groups may be.
        (
            format!(
                "<subform name=\"a\">{}<subform name=\"b\">{}{b}</subform></subform>",
                by("$record.b[*].a"),
                by("$record.b[1].c[0]")
            ),
            "<b><a/></b><b><c><b>1</b></c></b>",
        ),
        (
            format!(
                "<subform name=\"o\">{}<subform name=\"c\">{}<subform name=\"a\">{}{b}</subform>\
                 </subform></subform>",
                by("$.a"),
                by("$record.a[*].a"),
                by("$record.a[0]")
            ),
            "<a><a>1</a><b>2</b></a><a>3</a>",
        ),
    ] {
        let form = template(&format!(
            "<subform name=\"x\"><field name=\"a\"/></subform><subform name=\"f\">{inside}</subform>"
        ));
        let data = datasets(&format!("<k>0</k><f>{data}</f><g><b>12</b></g>"));
        let whole = read(&form, &data);
        let known = |value: &String| !value.starts_with("Stopped");
        assert!(whole.iter().all(known), "{whole:?}");
        let same = |form: &str, data: &str| {
            let read = read(form, data);
            for (index, value) in read.iter().enumerate().filter(|(_, value)| known(value)) {
                let of = |value: &str| value.trim_end_matches('?').to_owned();
                assert_eq!(
                    of(value),
                    of(&whole[index]),
                    "field {index}\n{form}\n{data}"
                );
            }
        };
        // Before the datasets begin there are none.
        for end in data.find("<xfa:data>").unwrap()..data.len() {
            same(&form, &data[..end]);
        }
        for end in form.find("<subform").unwrap()..form.len() {
            same(&form[..end], &data);
        }
    }
}

/// The form whose names a test of the template's holds: each field's value.
#[test]
fn a_form_has_the_values_its_designer_bound() {
    let form = template(
        "\n<subform name=\"topmostSubform\"><subform name=\"Page1\"><bind match=\"none\"/>\n  \
         <draw name=\"c1_1\"/>\n  <field name=\"f1_01\"/>\n  <field name=\"f1_01\"/>\n  \
         <field name=\"c1_1\"><items><integer>1</integer><integer>0</integer></items></field>\n  \
         <exclGroup name=\"status\"><field name=\"single\"/><field name=\"married\"/></exclGroup>\n  \
         <subform name=\"Row\"><field name=\"cell\"/></subform>\n  \
         <subform><field name=\"inner\"/><field name=\"f1_01\"/></subform>\n  \
         <field name=\"nowhere\"><bind match=\"none\"/></field>\n  \
         <field name=\"byref\"><bind match=\"dataRef\" ref=\"$record.other.thing\"/></field>\n  \
         <field name=\"bydata\"><bind match=\"dataRef\" ref=\"$data.other.thing\"/></field>\n  \
         <field name=\"e.g.\"/>\n  <proto><field name=\"ghost\"/></proto>\n</subform></subform>",
    );
    let data = datasets(
        "\n<topmostSubform><f1_01>Ann</f1_01><f1_01/><c1_1>0</c1_1><status>2</status>\n\
         <inner>in</inner><Row><cell>c</cell></Row><nowhere>x</nowhere>\
         <Empty xfa:dataNode=\"dataGroup\"/></topmostSubform>\n\
         <other><thing>ref'd</thing></other>",
    );
    assert_eq!(
        read(&form, &data),
        [
            "Ann", "", "0", "2", "c", "in", "NoData", "Unbound",
            // The record is `topmostSubform`, and what's beside it isn't in it.
            "NoData", "ref'd", "NoData",
        ]
    );
}

/// Many values, and many groups, of one name bind in work and memory as their
/// count: a field, or a subform, doesn't look through those taken before it,
/// nor through those of the other kind.
#[test]
fn many_of_a_name_are_bound_in_proportion() {
    let subform = |inside: &str| format!("<subform name=\"f\">{inside}</subform>");
    let field = |many: usize| "<field name=\"a\"/>".repeat(many);
    let by = |many: usize, bind: &str| {
        subform(&field(many).replace("/>", &format!("><bind {bind}/></field>")))
    };
    let groups = |many: usize| "<a><x/></a>".repeat(many);
    let values = |many: usize| "<a>1</a>".repeat(many);
    const MANY: usize = 100_000;
    const SOME: usize = 10_000;
    // Each form, its data, and how many fields of it have a value.
    let shapes = [
        (
            subform(&format!(
                "<subform name=\"a\"><occur max=\"-1\"/></subform>{}",
                field(MANY)
            )),
            format!("<f>{}{}</f>", groups(MANY), values(MANY)),
            MANY,
        ),
        // Each climbs out of the group it's in.
        (
            subform(&format!("<subform name=\"a\">{}</subform>", field(SOME))),
            format!("<f>{}{}</f>", groups(SOME), values(SOME)),
            SOME,
        ),
        (
            subform(
                &"<subform name=\"a\"><occur max=\"2\"/><field name=\"x\"/></subform>".repeat(SOME),
            ),
            format!("<f>{}{}</f>", values(SOME), groups(SOME)),
            SOME / 2,
        ),
        (
            by(SOME, "match=\"global\""),
            format!("<f><s>{}</s><b><a>1</a></b></f>", groups(SOME)),
            SOME,
        ),
        (
            by(SOME, "match=\"dataRef\" ref=\"$.a[9999]\""),
            format!("<f>{}</f>", values(SOME)),
            SOME,
        ),
        // A long name is looked up once.
        (
            subform(&format!(
                "<subform name=\"{0}\"><field name=\"{0}\"/></subform>{1}",
                "n".repeat(60_000),
                field(SOME)
            )),
            format!("<f>{}</f>", values(SOME)),
            SOME,
        ),
    ];
    for (form, data, having) in shapes {
        let (form, data) = (template(&form), datasets(&data));
        let packets = [
            (Some("template"), form.as_bytes()),
            (Some("datasets"), data.as_bytes()),
        ];
        let bytes = form.len() + data.len();
        let bounds = Bounds::DEFAULT
            .with_work(bytes as u64)
            .with_memory(40 * bytes);
        let read = read_in(&packets, &Caps::DEFAULT, &bounds, |xfa, _| {
            let has = |index: &usize| matches!(xfa.value(*index), Some(XfaValue::Text(_)));
            (0..xfa.fields().len()).filter(has).count()
        });
        assert_eq!(read.unwrap(), having);
    }
}

/// Binding is charged, and past the budget refused; what it's done with is
/// given back.
#[test]
fn binding_is_charged() {
    let form = template(&format!(
        "<subform name=\"f\">{}</subform>",
        "<subform name=\"s\"><occur max=\"-1\"/><field name=\"a\"/><field name=\"g\">\
         <bind match=\"global\"/></field></subform>"
            .repeat(20)
    ));
    let data = datasets(&format!("<f><g/>{}</f>", "<s><a>1</a></s>".repeat(20)));
    let packets = [
        (Some("template"), form.as_bytes()),
        (Some("datasets"), data.as_bytes()),
    ];
    let reads = |bounds: Bounds| match read_in(&packets, &Caps::DEFAULT, &bounds, |_, _| ()) {
        Ok(()) => true,
        Err(Error::Budget(_)) => false,
        Err(error) => panic!("{error:?}"),
    };
    let work: Vec<bool> = (0..200)
        .map(|n| reads(Bounds::DEFAULT.with_work(n * 5)))
        .collect();
    let memory: Vec<bool> = (0..200)
        .map(|n| reads(Bounds::DEFAULT.with_memory(n as usize * 400)))
        .collect();
    for each in [work, memory] {
        assert!(!each[0] && each[199] && each.is_sorted());
    }
}

/// The least of a bound that `reads` within, to a hundredth.
fn least(reads: impl Fn(usize) -> bool) -> usize {
    let (mut less, mut enough) = (0_usize, 1 << 26);
    while enough - less > 1 + enough / 100 {
        let middle = less.midpoint(enough);
        *(if reads(middle) {
            &mut enough
        } else {
            &mut less
        }) = middle;
    }
    enough
}

/// Each group a subform takes is a unit of work, each node's own list is
/// memory while they're bound, and each set of pages left for last is.
#[test]
fn what_binding_goes_through_is_charged() {
    const MANY: usize = 2_000;
    let reads = |form: &str, data: &str, bounds: Bounds| {
        let packets = [
            (Some("template"), form.as_bytes()),
            (Some("datasets"), data.as_bytes()),
        ];
        read_in(&packets, &Caps::DEFAULT, &bounds, |_, _| ()).is_ok()
    };
    let form = |inside: &str| template(&format!("<subform name=\"f\">{inside}</subform>"));
    let work = |form: &str, data: &str| {
        least(|work| reads(form, data, Bounds::DEFAULT.with_work(work as u64)))
    };
    let memory = |form: &str, data: &str| {
        least(|memory| reads(form, data, Bounds::DEFAULT.with_memory(memory)))
    };
    let subform = |most: &str| {
        form(&format!(
            "<subform name=\"a\"><occur max=\"{most}\"/></subform><field/>"
        ))
    };
    let groups = datasets(&format!("<f>{}</f>", "<a><b/></a>".repeat(MANY)));
    assert!(work(&subform("-1"), &groups) > work(&subform("1"), &groups) + MANY / 2);

    let each: String = (0..MANY).map(|n| format!("<a{n}/>")).collect();
    let each = datasets(&format!("<f>{each}</f>"));
    let with = memory(&form("<field/>"), &each);
    // With no field there's none to bind.
    assert!(with > memory(&form(""), &each) + 40 * MANY);

    let pages = |set: &str| form(&format!("<field/>{}", set.repeat(MANY)));
    let one = datasets("<f/>");
    let sets = memory(&pages("<pageSet/>"), &one);
    // Less than one costs: reading the template came near it.
    assert!(sets > memory(&pages("<area/>"), &one) + 20 * MANY);

    // Each name an object that repeats may take one of, each object the form
    // may be without, and each field in one whose value is by a reference.
    let row = |max: u32, name: &str| {
        format!("<subform name=\"s\"><occur max=\"{max}\"/><field name=\"{name}\"/></subform>")
    };
    let rows = |max| {
        form(
            &(0..MANY)
                .map(|n| row(max, &format!("a{n}")))
                .collect::<String>(),
        )
    };
    assert!(memory(&rows(2), &each) > memory(&rows(1), &each) + 20 * MANY);
    let shared = |least: u32| {
        let set = format!(
            "<subformSet><occur min=\"{least}\"/><field><bind match=\"dataRef\" ref=\"$.a1\"/>\
             </field></subformSet>"
        );
        form(&set.repeat(MANY))
    };
    // More than either costs alone.
    assert!(memory(&shared(0), &each) > memory(&shared(1), &each) + 20 * MANY);
}

/// Binding keeps nothing but what's kept of each field: a template and its data
/// read together hold what they do read apart.
#[test]
fn what_binds_is_given_back() {
    const MANY: usize = 1_000;
    // Each may be in the form many times, so each name is one that's moved.
    let repeats: String = (0..MANY)
        .map(|n| {
            format!(
                "<subform name=\"r{n}\"><occur min=\"0\" max=\"-1\"/>\
                 <field name=\"a{n}\"><bind match=\"dataRef\" ref=\"$.a{n}\"/></field></subform>"
            )
        })
        .collect();
    let form = template(&format!(
        "<subform name=\"f\">{repeats}<field name=\"a1\"><bind match=\"global\"/></field>{}</subform>",
        "<pageSet/>".repeat(MANY)
    ));
    let each: String = (0..MANY).map(|n| format!("<a{n}/>")).collect();
    let data = datasets(&format!("<f>{each}</f>"));
    let kept = |packets: &[(&str, &str)]| {
        let store = objects(vec![]);
        let named = (1..)
            .zip(packets)
            .flat_map(|(n, (name, _))| [text(name), to(n)]);
        let catalog = catalog(named.collect::<Vec<_>>());
        let file = WithStreams::new(&store, |id: ObjectId, _: usize| {
            Ok(packets[id.number as usize - 1].1.as_bytes().to_vec())
        });
        let budget = &mut Budget::default();
        let xfa = Xfa::read(file, &catalog, Rules::Iso, budget, &mut ());
        assert_eq!(xfa.unwrap().unwrap().packets().len(), packets.len());
        budget.memory_used()
    };
    let (form, data) = (("template", &*form), ("datasets", &*data));
    let apart = kept(&[form]) + kept(&[data]);
    assert!(kept(&[form, data]).abs_diff(apart) < 100);
}

/// What the XFA of the fuzz seed at `index` reads as within the fuzz body's
/// bounds, given to `with` beside the form.
pub(super) fn seeded<T>(index: usize, with: impl Fn(&Xfa<'_>, &Form<'_>) -> T) -> T {
    let (objects, catalog) = crate::fuzz::parsed(super::fuzz::SEEDS[index]);
    let file = WithStreams::new(&objects, |id: ObjectId, _: usize| {
        match objects
            .get(&id)
            .and_then(Object::as_stream)
            .map(|stream| &stream.data)
        {
            Some(Data::Bytes(bytes)) => Ok(bytes.clone()),
            data => panic!("{id} holds {data:?}"),
        }
    });
    let budget = &mut super::fuzz::BOUNDS.budget();
    let read = Xfa::read(file, &catalog, Rules::Pdfium, budget, &mut ());
    let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default());
    with(&read.unwrap().unwrap(), &form.unwrap().unwrap())
}

/// How an object binds, or occurs, isn't taken for what it is with no attribute
/// where one doesn't read, or none is there and another doesn't: it has no
/// value, and what's after it may be another's.
#[test]
fn an_attribute_that_doesnt_read_isnt_none() {
    let data = "<f><a>1</a><s><a>2</a></s><b>3</b><a>4</a></f>";
    let field = |bind: &str| {
        format!(
            "<subform name=\"f\"><field name=\"b\"/><field name=\"a\">{bind}</field>\
             <field name=\"a\"/></subform>"
        )
    };
    let unread = ["3", "AttributeUnread", "1?"];
    for bind in [
        "<bind match=\"&no;\"/>",
        "<bind match=none/>",
        "<bind match/>",
        "<bind bad/>",
        "<bind match=\"dataRef\" ref=\"&no;\"/>",
        "<bind match=\"dataRef\" ref=$.b/>",
        "<bind match=\"once\" use=\"&no;\"/>",
        "<bind match=\"once\" use=#b/>",
        "<ui><choiceList open=\"&no;\"/></ui>",
        "<ui><choiceList open=multiSelect/></ui><bind match=\"once\"/>",
        "<bind match=\"once\"/><ui><choiceList open=multiSelect/></ui>",
    ] {
        binds(&field(bind), data, &unread);
    }
    // One of the field's own may be its `use`, unless its `bind` says.
    let own = |bind: &str| field(bind).replacen("name=\"a\"", "name=\"a\" use=#p", 1);
    binds(&own(""), data, &unread);
    binds(
        &own("<bind match=\"once\" ref=\"$\"/>"),
        data,
        &["3", "1", "4"],
    );
    // What says nothing of how it binds isn't asked after.
    for bind in [
        "<bind match=\"once\" ref=\"&no;\"/>",
        "<bind match=\"once\" other=\"&no;\"/>",
        "<bind other=\"&no;\"/>",
    ] {
        binds(&field(bind), data, &["3", "1", "4"]);
    }

    // A subform's, whose fields bind in it.
    let subform = |own: &str, inside: &str| {
        format!(
            "<subform name=\"f\"><subform name=\"s\"{own}>{inside}<field name=\"a\"/></subform>\
             <field name=\"a\"/></subform>"
        )
    };
    for (own, inside) in [
        ("", "<bind match=\"&no;\"/>"),
        ("", "<bind match=none/>"),
        ("", "<bind match=\"dataRef\" ref=\"&no;\"/>"),
        (" use=#p", ""),
    ] {
        binds(&subform(own, inside), data, &["AttributeUnread", "1?"]);
    }
    // It may take a group of any name, and what's in that.
    let other = "<subform name=\"f\"><subform name=\"q\"><bind match=\"&no;\"/></subform>\
                 <subform name=\"s\"><field name=\"a\"/></subform><field name=\"b\"/></subform>";
    binds(other, data, &["2?", "3?"]);
    binds(&other.replace("&no;", "none"), data, &["2", "3"]);
    // How often it's there: the second may be another's.
    for occur in [
        "<occur max=\"&no;\"/>",
        "<occur max=2/>",
        "<occur min=\"&no;\" max=\"1\"/>",
        "<occur max=\"1\" min=0/>",
        "<occur min=\"1\" max=\"1\" use=#o/>",
    ] {
        binds(&subform("", occur), data, &["2", "1?"]);
    }
    binds(
        &subform("", "<occur min=\"1\" max=\"1\"/>"),
        data,
        &["2", "1"],
    );
    // And which of a set of subforms are.
    let set = |relation: &str| {
        format!(
            "<subform name=\"f\"><subformSet {relation}><subform name=\"s\"><field name=\"a\"/>\
             </subform></subformSet></subform>"
        )
    };
    binds(&set("relation=\"ordered\""), data, &["2"]);
    for relation in ["relation=\"&no;\"", "relation=choice"] {
        binds(&set(relation), data, &["2?"]);
    }
}

/// A list's items are the values of its group alone, in order and however far
/// apart, each found as it's asked for, and it's none where one is lost.
#[test]
fn a_lists_items_are_found_as_theyre_asked_for() {
    let form = template(
        "<subform name=\"f\"><field name=\"l\"><ui><choiceList open=\"multiSelect\"/></ui></field>\
         <field name=\"l\"><ui><choiceList open=\"multiSelect\"/></ui></field></subform>",
    );
    let nested = "<n><v>x</v><l/></n><v xfa:dataNode=\"dataValue\">b<w>c</w></v>";
    let lists = |lost: &str| {
        datasets(&format!(
            "<f><l><v>a</v>{nested}<v/></l><l><n><v>{lost}</v></n><v>d</v></l><v>e</v></f>"
        ))
    };
    let read = |data: &str, asked: &dyn Fn(&Xfa<'_>)| {
        let packets = [
            (Some("template"), form.as_bytes()),
            (Some("datasets"), data.as_bytes()),
        ];
        let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
            asked(xfa);
        });
        read.unwrap();
    };
    read(&lists("x"), &|xfa| {
        let (Some(XfaValue::List(mut first)), Some(XfaValue::List(second))) =
            (xfa.value(0), xfa.value(1))
        else {
            panic!("a list has items");
        };
        assert_ne!(first, second);
        assert_eq!(first.next(), Some("a"));
        assert_eq!(first.clone().collect::<Vec<_>>(), ["bc", ""]);
        assert_eq!(format!("{first:?}"), "2 items");
        assert_eq!(
            (first.nth(1), first.next(), first.next()),
            (Some(""), None, None)
        );
        assert_eq!(second.collect::<Vec<_>>(), ["d"]);
    });
    // One in a group of its group's is no item of it.
    read(&lists("&no;"), &|xfa| {
        assert!(matches!(xfa.value(1), Some(XfaValue::List(_))));
    });
    read(&lists("x").replace("<v>a</v>", "<v>&no;</v>"), &|xfa| {
        assert_eq!(xfa.value(0), Some(XfaValue::None(NoValue::Lost)));
        assert!(matches!(xfa.value(1), Some(XfaValue::List(_))));
    });
}

/// The seed whose fields bind each way gives the fuzzer values to begin from.
#[test]
fn the_fuzz_seed_binds_each_way() {
    let values: Vec<_> = seeded(5, |xfa, _| {
        (0..xfa.fields().len())
            .map(|index| has(xfa, index))
            .collect()
    });
    assert_eq!(
        values,
        [
            "7?",
            "1",
            "2",
            "Unbound?",
            "NoData?",
            "Unbound?",
            "[\"5\", \"6\"]",
            "8",
            "3?",
            "NotFollowed?"
        ]
    );
}

/// No value is printed, and why there's none is one line.
#[test]
fn debug_is_bounded() {
    let value = long();
    bounded("XfaValue", &format!("{:?}", XfaValue::Text(&value)));
    let data = datasets(&format!(
        "<f><g>{}</g></f>",
        format!("<v>{value}</v>").repeat(100)
    ));
    let list = "<field name=\"g\"><ui><choiceList open=\"multiSelect\"/></ui></field>";
    let form = template(&format!("<subform name=\"f\">{list}</subform>"));
    let packets = [
        (Some("template"), form.as_bytes()),
        (Some("datasets"), data.as_bytes()),
    ];
    let shown = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        format!("{:?}", xfa.value(0).unwrap())
    });
    assert_eq!(shown.unwrap(), "List(100 items)");
    assert!(!format!("{:?}", XfaValue::Text("typed")).contains("typed"));
    for why in [
        NoValue::Unbound,
        NoValue::NoData,
        NoValue::NotFollowed,
        NoValue::Several,
        NoValue::Prototype,
        NoValue::AttributeUnread,
        NoValue::Lost,
        NoValue::NoDatasets,
        NoValue::Stopped,
    ] {
        bounded("XfaValue", &format!("{:?}", XfaValue::None(why)));
        one_line(&why.to_string());
    }
}
