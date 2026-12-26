//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, its own words quoting none of
//! a file's text (a lower crate's quote as that crate's do, escaped and
//! cut), and each value's `Debug` bounded, its names and strings never
//! whole past 64 bytes and a widget's appearance never whole.

use std::collections::BTreeMap;

use pdf_content_streams::{ErrorKind, Operator};
use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, Stream, Unreadable, Why, chain, dict};

use crate::{Cap, Error, Fault, Form};

/// Panics unless `words` are one line for a person: no character Rust's `{:?}`
/// escapes, as a quote escapes the file's text, but `"`, `'` and `\`: no
/// control or format character (a line break, and a character that turns the
/// text's direction, among them), no line or paragraph separator and no space
/// but U+0020.
pub(crate) fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

/// A word a file might give: ESC and a terminal's sequence, CR, LF, `"`,
/// `\`, a right-to-left override, and past 40 bytes, with `é` across the
/// 40th.
const WORD: &str = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on";

/// Each fault of the form's XFA, for each reason it has.
#[cfg(feature = "xfa")]
fn xfa_faults(stream: ObjectId) -> Vec<Fault> {
    use crate::xfa::{Encoding, Stop, StopWhy, Unread};

    let stops = [
        StopWhy::Syntax,
        StopWhy::EndsEarly,
        StopWhy::NotUtf8,
        StopWhy::TooDeep,
        StopWhy::TooManyBindings,
    ]
    .map(|why| Stop { stream, at: 7, why });
    let mut unread = vec![
        Unread::NoStream,
        Unread::Undecoded,
        Unread::TooLong,
        Unread::Encoding(Encoding::Utf16),
        Unread::Encoding(Encoding::Utf32),
        Unread::Encoding(Encoding::Declared("windows-1252".into())),
        Unread::Encoding(Encoding::Unknown),
        Unread::Root,
    ];
    unread.extend(stops.map(Unread::Stopped));
    let mut faults = vec![
        Fault::XfaPairSkipped(3),
        Fault::XfaPacketTwice("datasets"),
        Fault::XfaAttribute,
        Fault::XfaValue,
        Fault::XfaPrototype,
    ];
    faults.extend(stops.map(Fault::XfaStopped));
    faults.extend([None, Some("template")].into_iter().flat_map(|packet| {
        let each = unread.iter().cloned();
        each.map(move |why| Fault::XfaUnread { packet, why })
    }));
    faults
}

/// Each fault's and error's message is one line, its own words quoting
/// none of a file: a key's name, an object's number, a lower crate's words.
/// So are those reading a form whose fields' names, values and default
/// appearances hold [`WORD`] tells.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let id = ObjectId::new(4, 0);
    let lexed = pdf_content_streams::Error {
        at: 7,
        kind: ErrorKind::String,
    };
    let faults = [
        Fault::ReferenceLoop,
        Fault::DamagedObject(id),
        Fault::Undecoded(id),
        Fault::WrongType { key: "Kids" },
        Fault::FieldNotDict,
        Fault::DirectField,
        Fault::FieldLoop(id),
        Fault::KidsShared,
        Fault::TooDeep,
        Fault::MissingFieldType,
        Fault::ParentMismatch,
        Fault::MissingName,
        Fault::WidgetInNoField,
        Fault::AnnotUnread(Unreadable::new(id, Why::Capped, "4 0 R doesn't read")),
        Fault::CalculationNoField,
        Fault::Annot(pdf_annots::Fault::InvalidRect),
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceUnreadable(lexed)),
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceOperand {
            at: 3,
            operator: Operator::of(b"Tf"),
        }),
        Fault::MissingDefaultAppearance,
        Fault::FontNotInResources,
        Fault::Font(pdf_fonts::Fault::NoWidths),
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    #[cfg(feature = "xfa")]
    said.extend(xfa_faults(id).iter().map(ToString::to_string));
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    let exhausted = Bounds::DEFAULT
        .budget()
        .charge_memory(usize::MAX)
        .unwrap_err();
    let errors = [
        Error::Limit(Cap::CombCells),
        Error::Limit(Cap::Annots(pdf_annots::Cap::ActionChain)),
        Error::Budget(exhausted),
        Error::Unreadable(unreadable.clone()),
        Error::Annots(pdf_annots::Error::Unreadable(unreadable.clone())),
        Error::Fonts(pdf_fonts::Error::Unreadable(unreadable)),
        Error::NoCatalog(id),
    ];
    said.extend(errors.iter().map(|error| chain(error).to_string()));
    #[cfg(feature = "text-layout")]
    {
        use crate::appearance::Unmade;
        let character = pdf_gfx::UnencodableChar {
            at: 3,
            character: '\u{1b}',
        };
        let unmade = [
            Unmade::Unencodable(character),
            Unmade::UnencodableOption {
                option: 2,
                character,
            },
            Unmade::NoBox,
            Unmade::NotFinite,
            Unmade::NotText,
            Unmade::FontNotBindable,
            Unmade::NotButton,
            Unmade::Icon,
            Unmade::NotChoice,
        ];
        said.extend(unmade.iter().map(|error| chain(error).to_string()));
        said.extend(errors.map(|error| chain(&Unmade::from(error)).to_string()));
    }

    // Reading a form whose fields are named, valued and given a default
    // appearance in such words, one written directly and one of no type.
    let mut objects = BTreeMap::new();
    let da = format!("/{WORD} 12 Tf 9 Tr Tc");
    let field = |n: u32| ObjectId::new(n, 0);
    objects.insert(
        field(1),
        Object::from(dict! {
            "T" => Object::text(WORD),
            "FT" => Object::name("Tx"),
            "V" => Object::text(WORD),
            "DA" => Object::text(&da),
            "Kids" => vec![Object::from(field(2)), Object::from(field(1))],
        }),
    );
    objects.insert(
        field(2),
        Object::from(dict! {
            "Parent" => field(3),
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::text(WORD)],
            "DA" => Object::text(&da),
        }),
    );
    let catalog = dict! { "AcroForm" => dict! {
        "Fields" => vec![
            Object::from(field(1)),
            Object::from(dict! { "T" => Object::name(WORD), "V" => Object::name(WORD) }),
            Object::name(WORD),
        ],
        "DA" => Object::text(&da),
    } };
    let mut told: Vec<(Place, Fault)> = Vec::new();
    Form::read_with(
        &objects,
        &catalog,
        Rules::Iso,
        &mut Budget::default(),
        &mut told,
    )
    .unwrap()
    .unwrap();
    assert!(told.len() >= 4, "{told:?}");
    said.extend(told.iter().map(|(_, fault)| fault.to_string()));
    for words in &said {
        one_line(words);
        assert!(!words.contains("nnnn"), "{words}");
    }
}

/// A string or a name as long as a file may give, past the 64 bytes a
/// `Debug` shows, its end marked.
pub(crate) fn long() -> String {
    format!("{}STRING_END", "s".repeat(1990))
}

/// A widget's appearance's data, larger than any `Debug` shows, marked.
fn data() -> Vec<u8> {
    let mut data = b"0 0 10 10 re f ".repeat(546);
    data[..13].copy_from_slice(b"STREAM_MARKER");
    data
}

/// The most a `Debug` or a message below may print: a field prints its
/// numbers, kinds and widgets, its strings bounded.
const MOST: usize = 2048;

/// That `shown`, what `what` prints, is under [`MOST`] bytes and holds
/// neither a stream's data nor the long string's end; and holds
/// something.
pub(crate) fn bounded(what: &str, shown: &str) {
    assert!(!shown.is_empty(), "{what} prints nothing");
    assert!(shown.len() < MOST, "{what}: {} bytes: {shown}", shown.len());
    assert!(
        !shown.contains("STREAM_MARKER") && !shown.contains("STRING_END"),
        "{what} prints the data or a long string whole: {shown}"
    );
}

/// The `Debug` of a form read, each field, its widgets and value, each
/// fault told and each message, over fields whose names, values, options,
/// tips, states and default appearances are 2,000 bytes and whose widget's
/// appearance is 8 KiB, is under 2 KiB and holds neither a string's end
/// nor the appearance's data. (The appearance makers' values are their
/// modules' `debug_gives_*_bounded` tests'.)
#[test]
fn each_debug_and_message_is_bounded() {
    let long = long();
    let at = |tag: &str| format!("{tag}{long}");
    let id = |n: u32| ObjectId::new(n, 0);
    let mut objects = BTreeMap::new();
    objects.insert(
        id(1),
        Object::from(dict! {
            "T" => Object::text(&at("T")),
            "TU" => Object::text(&at("U")),
            "TM" => Object::text(&at("M")),
            "FT" => Object::name("Ch"),
            "V" => Object::text(&at("V")),
            "DV" => vec![Object::text(&at("D"))],
            "Opt" => vec![
                Object::from(vec![Object::text(&at("E")), Object::text(&at("L"))]),
                Object::text(&at("O")),
            ],
            "DA" => Object::text(&format!("/{} 9 Tf", at("F"))),
            "Kids" => vec![Object::from(id(2))],
        }),
    );
    objects.insert(
        id(2),
        Object::from(dict! {
            "Parent" => id(1),
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(10), Object::from(20), Object::from(110), Object::from(40)],
            "AS" => Object::name(at("S")),
            "AP" => dict! { "N" => dict! { at("N") => id(3) } },
            "MK" => dict! { "CA" => Object::text(&at("C")) },
        }),
    );
    objects.insert(
        id(3),
        Object::from(Stream::new(
            dict! { "Subtype" => Object::name("Form") },
            data(),
        )),
    );
    objects.insert(
        id(4),
        Object::from(dict! {
            "T" => Object::text(&at("B")),
            "FT" => Object::name("Btn"),
            "V" => Object::name(at("Y")),
        }),
    );
    let catalog = dict! { "AcroForm" => dict! {
        "Fields" => vec![Object::from(id(1)), Object::from(id(4)), Object::from(id(1))],
        "DA" => Object::text(&format!("/{} 0 Tf", at("A"))),
    } };
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let form = Form::read_with(
        &objects,
        &catalog,
        Rules::Pdfium,
        &mut Budget::default(),
        &mut told,
    )
    .unwrap()
    .unwrap();
    bounded("Form", &format!("{form:?}"));
    let page = crate::FormPage::new(0, objects[&id(1)].as_dict().unwrap(), Some(id(1)));
    bounded("FormPage", &format!("{page:?}"));
    assert_eq!(form.fields().len(), 2);
    for field in form.fields() {
        bounded("Field", &format!("{field:?}"));
        bounded("FieldValue", &format!("{:?}", field.value()));
        for widget in field.widgets() {
            bounded("Widget", &format!("{widget:?}"));
        }
    }
    assert!(!told.is_empty());
    for (_, fault) in &told {
        bounded("Fault", &format!("{fault:?}"));
        bounded("Fault's message", &fault.to_string());
    }
}
