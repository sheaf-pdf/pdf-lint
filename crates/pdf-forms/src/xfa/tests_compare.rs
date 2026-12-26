//! Whether an AcroForm's field and the XFA's agree: each answer, and each
//! reason there's none.

use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, Value, dict};

use super::tests::{datasets, objects, text, to};
use super::tests_template::{read_in, template};
use super::tests_values::seeded;
use super::{Agreement, NoValue, Untold, XfaValue};
use crate::hygiene::one_line;
use crate::limits::Caps;
use crate::{Error, Fault, FieldFlags, Form};

const SAME: Agreement = Agreement::Same;
const DIFFERS: Agreement = Agreement::Differs;

const fn untold(why: Untold) -> Agreement {
    Agreement::Untold(why)
}

/// A field of the AcroForm's named `name`, of the type `ft`, with `entries`.
fn field(name: &str, ft: &str, mut entries: Dict) -> Object {
    entries.set("T", text(name));
    entries.set("FT", Object::name(ft));
    Object::from(entries)
}

/// A check box, whose `/V` is the name `on`.
fn check(name: &str, on: &str) -> Object {
    field(name, "Btn", dict! { "V" => Object::name(on) })
}

/// A set of radio buttons, whose `/V` is the name `on`.
fn radio(name: &str, on: &str) -> Object {
    let flags = i64::from(FieldFlags::RADIO.bits());
    field(
        name,
        "Btn",
        dict! { "V" => Object::name(on), "Ff" => flags },
    )
}

/// How each of the AcroForm's `fields` compares with the XFA whose template
/// holds `inside` and whose data is `data`, by either rules. What's 3 and up
/// is `more`.
fn compared_with(
    template: &str,
    data: &str,
    fields: Vec<Object>,
    more: Vec<Object>,
) -> Vec<Option<Agreement>> {
    let count = fields.len();
    let numbered = (3..).zip(fields.into_iter().chain(more));
    let store = objects(numbered.collect());
    let listed: Vec<_> = (0..count as u32).map(|n| to(n + 3)).collect();
    let catalog = dict! { "AcroForm" => dict! { "Fields" => listed } };
    let packets = [
        (Some("template"), template.as_bytes()),
        (Some("datasets"), data.as_bytes()),
    ];
    let compared = [Rules::Pdfium, Rules::Iso].map(|rules| {
        let budget = &mut Budget::default();
        let form = Form::read(&store, &catalog, rules, budget)
            .unwrap()
            .unwrap();
        let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
            let none = xfa.compare(&form, form.fields().len(), &mut Budget::default());
            assert_eq!(none.unwrap(), None);
            (0..form.fields().len())
                .map(|index| xfa.compare(&form, index, &mut Budget::default()).unwrap())
                .collect::<Vec<_>>()
        });
        read.unwrap()
    });
    let [pdfium, iso] = compared;
    assert_eq!(pdfium, iso);
    pdfium
}

/// How the AcroForm's one `field` compares.
#[track_caller]
fn compares(inside: &str, data: &str, field: Object, expected: Agreement) {
    let shown = format!("{field:?}\n{inside}\n{data}");
    let form = format!("<subform name=\"f\">{inside}</subform>");
    let data = format!("<f>{data}</f>");
    let compared = compared_with(&template(&form), &datasets(&data), vec![field], vec![]);
    assert_eq!(compared, [Some(expected)], "{shown}");
}

const A: &str = "f[0].a[0]";

/// A text is the same as written, but for how its lines end; none is an empty
/// one, on either side.
#[test]
fn texts_are_compared_as_written() {
    let one = "<field name=\"a\"/>";
    for (value, data, expected) in [
        (Some("x"), "<a>x</a>", SAME),
        (Some("x"), "<a>y</a>", DIFFERS),
        (Some("x"), "<a>x </a>", DIFFERS),
        (Some("1.50"), "<a>1.5</a>", DIFFERS),
        (Some(""), "<a/>", SAME),
        (None, "<a/>", SAME),
        (None, "<a>x</a>", DIFFERS),
        (Some("x"), "<a/>", DIFFERS),
        (Some("x\ry\r\nz\n"), "<a>x\ny\nz&#13;</a>", SAME),
        (Some("x\r\r\ny"), "<a>x\n\ny</a>", SAME),
        (Some("x\n\ry"), "<a>x\ny</a>", DIFFERS),
        (Some("x"), "", untold(Untold::NoValue(NoValue::NoData))),
        (None, "", untold(Untold::NoValue(NoValue::NoData))),
        (
            Some("x"),
            "<a>&no;</a>",
            untold(Untold::NoValue(NoValue::Lost)),
        ),
    ] {
        let entries = || value.map_or(dict! {}, |value| dict! { "V" => text(value) });
        compares(one, data, field(A, "Tx", entries()), expected);
        // A choice's one value is alike.
        compares(one, data, field(A, "Ch", entries()), expected);
    }
}

/// Each reason a field's XFA has no value for it is said.
#[test]
fn no_value_is_said_why() {
    let bind = |bind: &str| format!("<field name=\"a\"><bind {bind}/></field>");
    for (inside, why) in [
        (bind("match=\"none\""), NoValue::Unbound),
        (bind("match=\"dataRef\" ref=\"$.#a\""), NoValue::NotFollowed),
        (bind("match=\"global\""), NoValue::Several),
        (bind("use=\"#b\""), NoValue::Prototype),
        (bind("match=\"&no;\""), NoValue::AttributeUnread),
    ] {
        let x = field(A, "Tx", dict! { "V" => text("x") });
        let expected = untold(Untold::NoValue(why));
        compares(&inside, "<a>x</a><s><a>x</a></s>", x, expected);
    }
    let form = template("<subform name=\"f\"><field name=\"a\"/></subform>");
    let x = || vec![field(A, "Tx", dict! { "V" => text("x") })];
    assert_eq!(
        compared_with(&form, "<other/>", x(), vec![]),
        [Some(untold(Untold::NoValue(NoValue::NoDatasets)))]
    );
}

/// A field after the stop of the datasets, or in what the stop cut, is untold,
/// and one before it isn't.
#[test]
fn a_field_after_a_stop_is_untold() {
    let form = template(
        "<subform name=\"f\"><field name=\"a\"/><field name=\"b\"/><field name=\"c\"/></subform>",
    );
    let data = datasets("<f><a>1</a><b>2</b><c>3</c></f>");
    let fields = || {
        let one = |name: &str| field(&format!("f[0].{name}[0]"), "Tx", dict! { "V" => text("1") });
        vec![one("a"), one("b"), one("c")]
    };
    let stopped = Some(untold(Untold::NoValue(NoValue::Stopped)));
    assert_eq!(
        compared_with(&form, &data, fields(), vec![]),
        [Some(SAME), Some(DIFFERS), Some(DIFFERS)]
    );
    for at in ["</b>", "<b>", "<c>", "</c>"] {
        let compared = compared_with(&form, &data[..data.find(at).unwrap()], fields(), vec![]);
        assert_eq!(compared[0], Some(SAME));
        let b = if at.contains('c') {
            Some(DIFFERS)
        } else {
            stopped
        };
        assert_eq!(compared[1..], [b, stopped], "{at}");
    }
}

/// A field that a template read in part doesn't have, or that one that wasn't
/// read may have, isn't said to be none of the template's; one that's none of
/// a whole template's is, and so is an object known to be no field.
#[test]
fn a_field_the_template_may_have_is_untold() {
    let form = template(
        "<subform name=\"f\"><field name=\"a\"/><subform name=\"s\"><field name=\"b\"/></subform>\
         <field name=\"c\"/></subform>",
    );
    let data = datasets("<f><a>1</a><s><b>1</b></s><c>1</c></f>");
    let names = [
        "f[0]",
        "f[0].a[0]",
        "f[0].s[0]",
        "f[0].s[0].b[0]",
        "f[0].c[0]",
    ];
    let fields = || {
        let each = names.map(|name| field(name, "Tx", dict! { "V" => text("1") }));
        each.to_vec()
    };
    let same = Some(SAME);
    let whole = [None, same, None, same, same];
    assert_eq!(compared_with(&form, &data, fields(), vec![]), whole);
    let stopped = Some(untold(Untold::NoValue(NoValue::Stopped)));
    for (at, expected) in [
        ("<field name=\"c", [None, same, None, same, stopped]),
        ("<field name=\"b", [None, same, None, stopped, stopped]),
        ("<subform name=\"s", [None, same, stopped, stopped, stopped]),
        (
            "<field name=\"a",
            [None, stopped, stopped, stopped, stopped],
        ),
        ("<subform name=\"f", [stopped; 5]),
    ] {
        let cut = &form[..form.find(at).unwrap()];
        assert_eq!(
            compared_with(cut, &data, fields(), vec![]),
            expected,
            "{at}"
        );
    }
    let unread = compared_with("<other/>", &data, fields(), vec![]);
    assert_eq!(unread, [Some(untold(Untold::NoTemplate)); 5]);

    // An XFA with no template has none of its fields.
    let store = objects(vec![(3, field(A, "Tx", dict! {}))]);
    let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![to(3)] } };
    let acro = Form::read(&store, &catalog, Rules::Iso, &mut Budget::default());
    let acro = acro.unwrap().unwrap();
    let packets = [(Some("datasets"), data.as_bytes())];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        xfa.compare(&acro, 0, &mut Budget::default()).unwrap()
    });
    assert_eq!(read.unwrap(), None);
}

/// A field that's another of the template's times, or may be, isn't compared.
#[test]
fn a_field_of_a_repeat_is_untold() {
    let form = template(
        "<subform name=\"f\"><subform name=\"r\"><occur max=\"-1\"/><field name=\"a\"/>\
         <field name=\"c\"/></subform><subform name=\"r\"><field name=\"b\"/><field name=\"c\"/>\
         </subform></subform>",
    );
    let data = datasets("<f><r><a>1</a></r><r><a>2</a></r><b>3</b></f>");
    let names = [
        "f[0].r[0].a[0]",
        "f[0].r[1].a[0]",
        "f.r.a",
        "f[0].r[1].b[0]",
        "f[0].x[0]",
        // Of either of two of the template's.
        "f[0].r[2].c[0]",
        "f.r.c",
    ];
    let fields = names.map(|name| field(name, "Tx", dict! { "V" => text("1") }));
    assert_eq!(
        compared_with(&form, &data, fields.to_vec(), vec![]),
        [
            Some(SAME),
            Some(untold(Untold::OtherInstance)),
            Some(untold(Untold::OtherInstance)),
            Some(untold(Untold::AfterRepeat)),
            None,
            Some(untold(Untold::OtherInstance)),
            Some(untold(Untold::OtherInstance)),
        ]
    );
}

/// The AcroForm's name is made of its parents', and its value may be one of
/// theirs.
#[test]
fn a_field_under_others_is_compared() {
    let form = template("<subform name=\"f\"><field name=\"a\"/></subform>");
    let data = datasets("<f><a>1</a></f>");
    for (value, expected) in [
        (text("1"), SAME),
        (text("2"), DIFFERS),
        (Object::from(1), untold(Untold::Kind)),
    ] {
        let parent = dict! { "T" => text("f[0]"), "V" => value, "Kids" => vec![to(4)] };
        let kid = dict! { "T" => text("a[0]"), "FT" => Object::name("Tx"), "Parent" => to(3) };
        let compared = compared_with(&form, &data, vec![parent.into()], vec![kid.into()]);
        assert_eq!(compared, [None, Some(expected)]);
    }
}

/// Rich text's paragraphs and white space are the AcroForm's otherwise, so
/// only what's the same is told.
#[test]
fn rich_text_that_differs_is_untold() {
    let one = "<field name=\"a\"/>";
    let body =
        |inside: &str| format!("<body xmlns=\"http://www.w3.org/1999/xhtml\">{inside}</body>");
    let rich = untold(Untold::RichText);
    for (value, data, expected) in [
        ("one", body("<p>one</p>"), SAME),
        ("one\rtwo", body("<p>one<br/>two</p>"), SAME),
        ("one\rtwo", body("<p>one</p><p>two</p>"), rich),
        ("one", format!("\n{}\n", body("\n<p>one</p>\n")), rich),
        ("two", body("<p>one</p>"), rich),
        ("one", body(""), rich),
        // What it's in has its text.
        ("one", format!("<b>{}</b>", body("one ")), rich),
    ] {
        let data = format!("<a xfa:dataNode=\"dataValue\">{data}</a>");
        compares(
            one,
            &data,
            field(A, "Tx", dict! { "V" => text(value) }),
            expected,
        );
    }
    // None is a nil value's.
    let nil = format!("<a xsi:nil=\"true\">{}</a>", body("one"));
    compares(
        one,
        &nil,
        field(A, "Tx", dict! { "V" => text("one") }),
        DIFFERS,
    );
    // A picture is told first, and a button's state is by its item.
    let pictured = "<field name=\"a\"><format><picture>9</picture></format></field>";
    let data = format!("<a>{}</a>", body("1"));
    let typed = field(A, "Tx", dict! { "V" => text("2") });
    compares(pictured, &data, typed, untold(Untold::Formatted));
    let items = "<field name=\"a\"><items><text>1</text><text>0</text></items></field>";
    compares(items, &data, check(A, "1"), SAME);
    compares(items, &data, check(A, "Off"), rich);
}

/// A field with a picture whose values differ may have one of them by it.
#[test]
fn a_formatted_value_is_untold() {
    let with = |inside: &str| format!("<field name=\"a\">{inside}</field>");
    let value = |value: &str| field(A, "Tx", dict! { "V" => text(value) });
    let formatted = untold(Untold::Formatted);
    for (inside, expected) in [
        (
            "<format><picture>num{$z,zz9.99}</picture></format>",
            formatted,
        ),
        ("<bind><picture>num{zz9.99}</picture></bind>", formatted),
        ("<format><picture>&no;</picture></format>", formatted),
        ("<format/><format><picture>9</picture></format>", formatted),
        // Of what's typed, and none.
        ("<ui><picture>9</picture></ui>", DIFFERS),
        ("<validate><picture>9</picture></validate>", DIFFERS),
        ("<format><picture> </picture></format>", DIFFERS),
        ("<format><other/></format>", DIFFERS),
        ("<bind/><bind><picture>9</picture></bind>", DIFFERS),
        // As may a prototype that an attribute may name.
        ("<format use=\"&no;\"/>", untold(Untold::PartlyRead)),
        ("<format use=#p/>", untold(Untold::PartlyRead)),
        ("<ui bad/>", untold(Untold::PartlyRead)),
        // A prototype may have one, and a picture is known whatever it has.
        ("<format use=\"#p\"/>", untold(Untold::PartlyRead)),
        (
            "<format><picture use=\"#p\"/></format>",
            untold(Untold::PartlyRead),
        ),
        ("<ui use=\"#p\"/>", untold(Untold::PartlyRead)),
        (
            "<format use=\"#p\"><picture>9</picture></format>",
            formatted,
        ),
    ] {
        compares(&with(inside), "<a>1234.5</a>", value("$1,234.50"), expected);
        compares(&with(inside), "<a>1234.5</a>", value("1234.5"), SAME);
    }
    // The read stopped in the field, past its `bind`.
    let form = template("<subform name=\"f\"><field name=\"a\"><bind/>");
    let form = form.strip_suffix("</template>").unwrap();
    let data = datasets("<f><a>1</a></f>");
    for (typed, expected) in [("1", SAME), ("2", untold(Untold::PartlyRead))] {
        let compared = compared_with(form, &data, vec![value(typed)], vec![]);
        // What's in a subform cut may bind around it.
        assert_eq!(compared, [Some(expected)]);
    }
}

/// A check box is on or off by its items' order, whatever its on state is
/// called where they don't say.
#[test]
fn check_boxes_are_compared_by_state() {
    let items = |items: &str| {
        format!("<field name=\"a\"><ui><checkButton/></ui><items>{items}</items></field>")
    };
    let three = items("<text>Y</text><text>N</text><text>?</text>");
    let two = items("<integer>1</integer><integer>0</integer>");
    let none = "<field name=\"a\"/>".to_owned();
    let state = untold(Untold::State);
    for (inside, on, data, expected) in [
        (&two, "1", "1", SAME),
        (&two, "Off", "0", SAME),
        (&two, "Off", "", SAME),
        (&two, "0", "", SAME),
        (&two, "", "0", SAME),
        (&two, "1", "0", DIFFERS),
        (&two, "1", "", DIFFERS),
        (&two, "Off", "1", DIFFERS),
        // On by a name that isn't the data's.
        (&two, "Yes", "1", state),
        (&two, "Yes", "0", state),
        (&two, "1", "7", state),
        (&two, "7", "7", SAME),
        (&two, "1", "1 ", state),
        (&three, "Y", "Y", SAME),
        (&three, "Off", "N", SAME),
        (&three, "Off", "?", SAME),
        (&three, "N", "?", SAME),
        (&three, "Y", "?", DIFFERS),
        (&three, "Off", "Y", DIFFERS),
        (&none, "1", "1", SAME),
        (&none, "Off", "", SAME),
        (&none, "Off", "0", state),
        (&none, "1", "0", state),
    ] {
        let data = format!("<a>{data}</a>");
        compares(inside, &data, check(A, on), expected);
    }
    compares(&two, "<a>0</a>", field(A, "Btn", dict! {}), SAME);
    compares(&two, "<a>1</a>", field(A, "Btn", dict! {}), DIFFERS);
    // A string is read as a name is, and a name that's no text as neither.
    compares(
        &two,
        "<a>1</a>",
        field(A, "Btn", dict! { "V" => text("1") }),
        SAME,
    );
    compares(&two, "<a>1</a>", check(A, "\u{e9}"), state);
    let bytes = field(A, "Btn", dict! { "V" => Object::name(b"\xff") });
    compares(&two, "<a>1</a>", bytes, state);

    // An item's white space is its own; one lost may be either; one past the
    // third isn't kept, nor is a second list of them.
    let spaced = items("<text> 1 </text><text>1</text>");
    compares(&spaced, "<a>1</a>", check(A, "Off"), SAME);
    compares(&spaced, "<a> 1 </a>", check(A, "Off"), DIFFERS);
    let lost = items("<text>&no;</text><text>0</text>");
    compares(&lost, "<a>1</a>", check(A, "Off"), state);
    compares(&lost, "<a>0</a>", check(A, "Off"), SAME);
    let four = items("<text>1</text><text>0</text><text>2</text><text>3</text>");
    compares(&four, "<a>2</a>", check(A, "Off"), SAME);
    compares(&four, "<a>3</a>", check(A, "Off"), state);
    let twice =
        "<field name=\"a\"><items><text>1</text></items><items><text>9</text></items></field>";
    compares(twice, "<a>9</a>", check(A, "Off"), state);
    // A prototype may have others.
    let based = "<field name=\"a\"><items use=\"#p\"><text>1</text></items></field>";
    compares(
        based,
        "<a>1</a>",
        check(A, "Off"),
        untold(Untold::PartlyRead),
    );
    compares(based, "<a>1</a>", check(A, "1"), SAME);
    let unread = "<field name=\"a\"><items use=#p><text>1</text></items></field>";
    let partly = untold(Untold::PartlyRead);
    compares(unread, "<a>1</a>", check(A, "Off"), partly);
}

/// With an `/Opt`, a button's `/V` is a place in it, so its characters say
/// nothing, but for one that's off.
#[test]
fn a_button_on_with_an_opt_is_untold() {
    let items = "<items><text>0</text><text>1</text></items>";
    let one = format!("<field name=\"a\">{items}</field>");
    let set = format!("<exclGroup name=\"a\"><field>{items}</field></exclGroup>");
    let opt = || vec![text("0"), text("1")];
    for (inside, flags) in [(&one, 0), (&set, FieldFlags::RADIO.bits())] {
        for (on, data, expected) in [
            ("0", "0", untold(Untold::State)),
            ("1", "0", untold(Untold::State)),
            ("0", "", untold(Untold::State)),
            ("Off", "0", DIFFERS),
            ("Off", "", SAME),
        ] {
            let entries = dict! {
                "V" => Object::name(on), "Ff" => i64::from(flags), "Opt" => opt(),
            };
            let data = format!("<a>{data}</a>");
            compares(inside, &data, field(A, "Btn", entries), expected);
        }
    }
    // A choice's is its options.
    let choice = field(A, "Ch", dict! { "V" => text("0"), "Opt" => opt() });
    compares(&one, "<a>0</a>", choice, SAME);
}

/// A set of radio buttons is the same by which of its items is on, and never
/// for one being on in both.
#[test]
fn radio_buttons_are_compared_by_item() {
    let button =
        |item: &str| format!("<field><items><text>{item}</text><text>x</text></items></field>");
    let set = format!(
        "<exclGroup name=\"a\">{}<draw/>{}{}</exclGroup>",
        button("1"),
        button("2"),
        "<field name=\"b\"/>"
    );
    let state = untold(Untold::State);
    for (on, data, expected) in [
        ("1", "1", SAME),
        ("2", "2", SAME),
        ("Off", "", SAME),
        ("", "", SAME),
        ("1", "2", DIFFERS),
        ("2", "1", DIFFERS),
        ("Off", "2", DIFFERS),
        ("1", "", DIFFERS),
        ("3", "1", state),
        ("1", "3", state),
        ("3", "4", state),
        ("Off", "3", state),
        // What a button's is when it's off is none of the set's.
        ("Off", "x", state),
        ("3", "3", SAME),
    ] {
        let data = format!("<a>{data}</a>");
        compares(&set, &data, radio(A, on), expected);
        // A set the AcroForm has as check boxes is one too.
        compares(&set, &data, check(A, on), expected);
    }
    // A set with no name has its buttons' fields counted with what's around
    // it, and is compared under the name it goes by.
    let bare = "<exclGroup><bind match=\"dataRef\" ref=\"$.a\"/><field name=\"x\"><items><text>1</text></items>\
                </field></exclGroup>";
    compares(bare, "<a/>", radio("f[0].#exclGroup[0]", "1"), DIFFERS);
    // A button that a prototype may give an item.
    let based = "<exclGroup name=\"a\"><field use=\"#p\"/><field><items><text>2</text></items></field></exclGroup>";
    compares(based, "<a>2</a>", radio(A, "2"), SAME);
    compares(
        based,
        "<a>2</a>",
        radio(A, "Off"),
        untold(Untold::PartlyRead),
    );
    compares(based, "<a>1</a>", radio(A, "Off"), state);
}

/// Values of kinds that aren't compared, or that don't read.
#[test]
fn other_kinds_are_untold() {
    let one = "<field name=\"a\"/>";
    let set = "<exclGroup name=\"a\"/>";
    let kind = untold(Untold::Kind);
    let push = i64::from(FieldFlags::PUSHBUTTON.bits());
    for field in [
        field(A, "Sig", dict! {}),
        field(
            A,
            "Sig",
            dict! { "V" => dict! { "Type" => Object::name("Sig") } },
        ),
        field(A, "Btn", dict! { "Ff" => push }),
        field(A, "Other", dict! { "V" => text("1") }),
        field(A, "Ch", dict! { "V" => vec![text("1")] }),
        field(A, "Tx", dict! { "V" => to(1) }),
        field(A, "Tx", dict! { "V" => 1 }),
        field(A, "Tx", dict! { "V" => Object::name("1") }),
    ] {
        compares(one, "<a>1</a>", field, kind);
    }
    compares(
        set,
        "<a>1</a>",
        field(A, "Tx", dict! { "V" => text("1") }),
        kind,
    );
    let list = "<field name=\"a\"><ui><choiceList open=\"multiSelect\"/></ui></field>";
    let chosen = field(A, "Ch", dict! { "V" => text("1") });
    compares(list, "<a><value>1</value></a>", chosen, kind);
    // A reference to no object comes to none, but isn't taken for none.
    for data in ["<a/>", "<a>1</a>"] {
        compares(one, data, field(A, "Tx", dict! { "V" => to(99) }), kind);
    }
    // `null` is no value.
    let null = field(A, "Tx", dict! { "V" => Object::from(Value::Null) });
    compares(one, "<a/>", null, SAME);
}

/// Each comparison is charged the AcroForm's name, which many fields may share
/// a long one of, the values and the items gone through.
#[test]
fn comparing_is_charged() {
    let long = "n".repeat(1 << 18);
    let count = 20_u32;
    let compare =
        |parent: Dict, kids: &dyn Fn(u32) -> Dict, inside: &str, data: &str, bounds: Bounds| {
            let kids = (4..4 + count).map(|n| {
                let mut kid = kids(n);
                kid.set("Parent", to(3));
                (n, Object::from(kid))
            });
            let mut parent = parent;
            parent.set("Kids", (4..4 + count).map(to).collect::<Vec<_>>());
            let store = objects(std::iter::once((3, parent.into())).chain(kids).collect());
            let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![to(3)] } };
            let budget = &mut Budget::default();
            let form = Form::read(&store, &catalog, Rules::Pdfium, budget);
            let form = form.unwrap().unwrap();
            let (form_xml, data) = (template(inside), datasets(data));
            let packets = [
                (Some("template"), form_xml.as_bytes()),
                (Some("datasets"), data.as_bytes()),
            ];
            let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
                let budget = &mut bounds.budget();
                let each = 1..form.fields().len();
                let first = xfa.compare(&form, 1, &mut Budget::default()).unwrap();
                (
                    first,
                    each.map(|index| xfa.compare(&form, index, budget))
                        .collect::<Result<Vec<_>, _>>(),
                )
            });
            read.unwrap()
        };
    let name = |n: u32| format!("a[{}]", n - 4);
    // The name, 16 Ki units a field.
    let fields = "<field name=\"a\"/>".repeat(count as usize);
    let named = |bounds| {
        let parent = dict! { "T" => text(&format!("{long}[0]")) };
        let kid = |n| dict! { "T" => text(&name(n)), "FT" => Object::name("Tx") };
        let inside = format!("<subform name=\"{long}\">{fields}</subform>");
        compare(parent, &kid, &inside, "<f><a/></f>", bounds)
    };
    // The values, as long.
    let valued = |bounds| {
        let parent = dict! { "T" => text("f[0]"), "FT" => Object::name("Tx"), "V" => text(&long) };
        let kid = |n| dict! { "T" => text(&name(n)) };
        let by = "><bind match=\"dataRef\" ref=\"$.a\"/></field>";
        let inside = format!("<subform name=\"f\">{}</subform>", fields.replace("/>", by));
        compare(
            parent,
            &kid,
            &inside,
            &format!("<f><a>{long}</a></f>"),
            bounds,
        )
    };
    // The items of a set, a unit each and more.
    let listed = |bounds| {
        let parent =
            dict! { "T" => text("f[0]"), "FT" => Object::name("Btn"), "V" => Object::name("x") };
        let kid = |_| dict! { "T" => text("a[0]") };
        let button = "<field><items><text>1</text></items></field>".repeat(5_000);
        let inside =
            format!("<subform name=\"f\"><exclGroup name=\"a\">{button}</exclGroup></subform>");
        compare(parent, &kid, &inside, "<f><a>x</a></f>", bounds)
    };
    let small = Bounds::DEFAULT.with_work(1 << 16);
    for (what, shape) in [
        ("names", &named as &dyn Fn(Bounds) -> _),
        ("values", &valued),
        ("items", &listed),
    ] {
        let (first, all) = shape(small);
        assert_eq!(first, Some(SAME), "{what}");
        assert!(matches!(all, Err(Error::Budget(_))), "{what}");
        assert_eq!(shape(Bounds::DEFAULT).1.unwrap().len(), count as usize);
    }
    // A name's memory is given back, so one's room is all of them's.
    let room = |bytes| named(Bounds::DEFAULT.with_memory(bytes)).1;
    assert!(room(long.len() + 64).is_ok());
    assert!(matches!(room(long.len()), Err(Error::Budget(_))));
}

/// Many lists may be bound to one group, and a comparison goes through none of
/// it: were it to, this would take minutes.
#[test]
fn lists_of_one_group_cost_what_the_fields_do() {
    const COUNT: usize = 40_000;
    let list = "<field name=\"a\"><bind match=\"dataRef\" ref=\"$.g\"/>\
                <ui><choiceList open=\"multiSelect\"/></ui></field>";
    let form = template(&format!(
        "<subform name=\"f\">{}</subform>",
        list.repeat(COUNT)
    ));
    let data = datasets(&format!("<f><g>{}</g></f>", "<v/>".repeat(COUNT)));
    let store = objects(vec![(3, field(A, "Ch", dict! { "V" => text("1") }))]);
    let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![to(3)] } };
    let read = Form::read(&store, &catalog, Rules::Iso, &mut Budget::default());
    let acro = read.unwrap().unwrap();
    let packets = [
        (Some("template"), form.as_bytes()),
        (Some("datasets"), data.as_bytes()),
    ];
    let read = read_in(&packets, &Caps::DEFAULT, &Bounds::DEFAULT, |xfa, _| {
        let budget = &mut Bounds::DEFAULT.with_work(8 * COUNT as u64).budget();
        for index in 0..COUNT {
            assert!(matches!(xfa.value(index), Some(XfaValue::List(_))));
            let told = xfa.compare(&acro, 0, budget).unwrap();
            assert_eq!(told, Some(untold(Untold::Kind)));
        }
    });
    read.unwrap();
}

/// What's read of a template's pictures and items is charged, and told where
/// it isn't wholly read.
#[test]
fn items_are_charged_and_told() {
    let item = "1".repeat(1 << 16);
    let form = |lists: usize| {
        let field = format!("<field><items><text>{item}</text></items></field>");
        template(&field.repeat(lists))
    };
    let read = |form: &str| {
        let bounds = Bounds::DEFAULT.with_memory(1 << 20);
        read_in(
            &[(Some("template"), form.as_bytes())],
            &Caps::DEFAULT,
            &bounds,
            |_, told| told,
        )
    };
    assert!(read(&form(4)).unwrap().is_empty());
    assert!(matches!(read(&form(10)), Err(Error::Budget(_))));
    let told = |inside: &str| -> Vec<Fault> {
        let told = read(&template(inside)).unwrap();
        told.into_iter().map(|(_, fault)| fault).collect()
    };
    assert_eq!(
        told(
            "<field><items use=\"#i\"><text use=\"#t\"/><text>&no;</text></items>\
              <format use=\"#f\"><picture use=\"#p\"/></format></field>\
              <exclGroup><field use=\"#b\"/></exclGroup>"
        ),
        [
            Fault::XfaPrototype,
            Fault::XfaPrototype,
            Fault::XfaValue,
            Fault::XfaPrototype,
            Fault::XfaPrototype,
            Fault::XfaPrototype,
        ]
    );
}

/// The seed that has both copies gives the fuzzer each answer to begin from.
#[test]
fn the_fuzz_seed_is_compared() {
    let compared = seeded(6, |xfa, form| -> Vec<_> {
        (0..form.fields().len())
            .map(|index| xfa.compare(form, index, &mut Budget::default()).unwrap())
            .collect()
    });
    assert_eq!(
        compared,
        [
            SAME,
            DIFFERS,
            untold(Untold::Formatted),
            DIFFERS,
            SAME,
            DIFFERS,
            untold(Untold::OtherInstance),
            untold(Untold::Kind),
        ]
        .map(Some)
    );
}

/// So do those of what isn't known.
#[test]
fn the_fuzz_seeds_of_whats_not_known_are_compared() {
    let of = |seed| {
        seeded(seed, |xfa, form| -> Vec<_> {
            (0..form.fields().len())
                .map(|index| xfa.compare(form, index, &mut Budget::default()).unwrap())
                .collect()
        })
    };
    assert_eq!(
        of(8),
        [
            Untold::RichText,
            Untold::NoValue(NoValue::AttributeUnread),
            Untold::Kind,
            Untold::Kind,
            Untold::OtherInstance,
            Untold::NoValue(NoValue::Stopped),
        ]
        .map(|why| Some(untold(why)))
    );
    assert_eq!(of(9), [Some(untold(Untold::NoTemplate))]);
}

#[test]
fn each_reason_is_one_line() {
    for why in [
        Untold::NoTemplate,
        Untold::OtherInstance,
        Untold::AfterRepeat,
        Untold::NoValue(NoValue::NoData),
        Untold::Formatted,
        Untold::RichText,
        Untold::PartlyRead,
        Untold::State,
        Untold::Kind,
    ] {
        one_line(&why.to_string());
    }
}
