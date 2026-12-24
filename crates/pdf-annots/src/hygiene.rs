//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, its own words quoting none of
//! a file's text (a lower crate's quote as that crate's do, escaped and
//! cut), and each value's `Debug` bounded, its strings and names never
//! whole past 64 bytes and an appearance's data never whole.

use pdf_content_streams::{ErrorKind, Operator};
use pdf_gfx::Rect;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, Unreadable, Why, chain, dict};

use crate::tests::Store;
use crate::{
    AnnotColor, AnnotMut, BuiltAnnot, Cap, Error, Fault, TextIcon, UnreadAnnot, page_annots_with,
};

/// Panics unless `words` are one line for a person: no character Rust's `{:?}`
/// escapes, as a quote escapes the file's text, but `"`, `'` and `\`: no
/// control or format character (a line break, and a character that turns the
/// text's direction, among them), no line or paragraph separator and no space
/// but U+0020.
fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

/// A word a file might give: ESC and a terminal's sequence, CR, LF, `"`,
/// `\`, a right-to-left override, and past 40 bytes, with `é` across the
/// 40th.
const WORD: &str = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on";

/// Each fault's and error's message is one line, its own words quoting
/// none of a file: a key's name, an object's number, a byte offset and a
/// lower crate's words. So are those reading annotations whose names, strings
/// and default appearance hold [`WORD`] tells.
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
        Fault::AnnotsNotArray,
        Fault::DanglingAnnot(id),
        Fault::AnnotNotDict,
        Fault::DirectAnnot,
        Fault::DuplicateAnnot(id),
        Fault::MissingSubtype,
        Fault::InvalidRect,
        Fault::WrongType { key: "Contents" },
        Fault::MalformedDate { key: "M" },
        Fault::InvalidColor { key: "C" },
        Fault::InvalidQuadPoints,
        Fault::InvalidPoints { key: "L" },
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceUnreadable(lexed)),
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceOperand {
            at: 3,
            operator: Operator::of(b"Tf"),
        }),
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceTextMode { at: 9 }),
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceNoFont),
        Fault::DefaultAppearance(pdf_gfx::Fault::ExtraRestore),
        Fault::LinkHasBothDestAndAction,
        Fault::InvalidReplyChain,
        Fault::Semantics(pdf_semantics::Fault::Damaged { id }),
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    let exhausted = Bounds::DEFAULT
        .budget()
        .charge_memory(usize::MAX)
        .unwrap_err();
    let errors = [
        Error::Limit(Cap::ActionChain),
        Error::Limit(Cap::DestTree),
        Error::Limit(Cap::PageDepth),
        Error::Budget(exhausted),
        Error::Unreadable(unreadable.clone()),
        Error::Semantics(pdf_semantics::Error::from(
            pdf_semantics::dest::Error::Unreadable(unreadable),
        )),
        Error::from(pdf_semantics::pages::Error::ParentLoop),
        Error::NoPage(id),
    ];
    said.extend(errors.iter().map(|error| chain(error).to_string()));
    said.extend(errors.map(|error| {
        let (index, id) = (3, Some(id));
        chain(&UnreadAnnot { index, id, error }).to_string()
    }));

    // Reading a page whose annotations are named, dated, coloured and
    // given a default appearance in such words.
    let mut store = Store::default();
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(9),
            Object::from(9),
        ]
    };
    let named = store.put(dict! {
        "Subtype" => Object::name(WORD),
        "Rect" => rect(),
        "M" => Object::text(WORD),
        "C" => vec![Object::text(WORD)],
        "Contents" => Object::name(WORD),
    });
    let da = format!("/{WORD} 12 Tf 9 Tr Tc");
    let free = store.put(dict! {
        "Subtype" => Object::name("FreeText"),
        "Rect" => rect(),
        "DA" => Object::text(&da),
        "CreationDate" => Object::text(WORD),
    });
    let page = dict! {
        "Type" => Object::name("Page"),
        "Annots" => vec![Object::from(named), Object::from(free), Object::from(named)],
    };
    let mut told = Vec::new();
    page_annots_with(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
        &mut told,
    )
    .unwrap();
    assert!(told.len() >= 5, "{told:?}");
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

/// An appearance stream's data, larger than any `Debug` shows, marked.
fn data() -> Vec<u8> {
    let mut data = b"0 0 10 10 re f ".repeat(546);
    data[..13].copy_from_slice(b"STREAM_MARKER");
    data
}

/// The most a `Debug` or a message below may print: an annotation prints
/// its numbers, kinds and ids, and its strings bounded.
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

/// The `Debug` of each annotation read (a link and its URI action, a
/// redaction, a file attachment, one of a subtype no table has, a widget
/// and its named action, a text note and its states, one with an
/// appearance of 8 KiB), of each fault told, of an annotation built and of
/// the setters' wrapper, over strings and names of 2,000 bytes, is under
/// 2 KiB and holds neither a string's end nor the appearance's data; so is
/// each fault's message.
#[test]
fn each_debug_and_message_is_bounded() {
    let long = long();
    let at = |tag: &str| format!("{tag}{long}");
    let mut store = Store::default();
    let rect = |w: i64, h: i64| {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(w),
            Object::from(h),
        ]
    };
    let fs_id = store.put(dict! {
        "Type" => Object::name("Filespec"),
        "UF" => Object::text(&at("U")),
    });
    let ap = store.put_stream(
        dict! { "Subtype" => Object::name("Form"), "BBox" => rect(10, 10) },
        data(),
    );
    let link = store.put(dict! {
        "Subtype" => Object::name("Link"),
        "Rect" => rect(50, 20),
        "Contents" => Object::text(&at("C")),
        "NM" => Object::text(&at("N")),
        "A" => dict! {
            "S" => Object::name("URI"),
            "URI" => Object::text(&at("https://example.com/")),
        },
    });
    let redact = store.put(dict! {
        "Subtype" => Object::name("Redact"),
        "Rect" => rect(80, 30),
        "T" => Object::text(&at("T")),
        "Subj" => Object::text(&at("S")),
        "RC" => Object::text(&at("R")),
        "OverlayText" => Object::text(&at("O")),
        "DA" => Object::text(&format!("/{} 11 Tf 0 g", at("F"))),
    });
    let attachment = store.put(dict! {
        "Subtype" => Object::name("FileAttachment"),
        "Rect" => rect(16, 16),
        "FS" => fs_id,
        "Name" => Object::name(at("I")),
    });
    let unknown = store.put(dict! {
        "Subtype" => Object::name(at("X")),
        "Rect" => rect(10, 10),
    });
    let widget = store.put(dict! {
        "Subtype" => Object::name("Widget"),
        "Rect" => rect(60, 20),
        "MK" => dict! { "CA" => Object::text(&at("B")) },
        "A" => dict! {
            "S" => Object::name("Named"),
            "N" => Object::name(at("A")),
        },
    });
    let note = store.put(dict! {
        "Subtype" => Object::name("Text"),
        "Rect" => rect(16, 16),
        "StateModel" => Object::text(&at("M")),
        "State" => Object::text(&at("V")),
    });
    let square = store.put(dict! {
        "Subtype" => Object::name("Square"),
        "Rect" => rect(10, 10),
        "AP" => dict! { "N" => ap },
        "M" => Object::text(&at("D")),
    });

    let built = BuiltAnnot::text_note(
        Rect::new(0.0, 0.0, 20.0, 20.0),
        &long,
        TextIcon::Comment,
        AnnotColor::Rgb([1.0, 0.9, 0.2]),
    );
    let mut raw_mut_dict = dict! { "Contents" => Object::text(&long) };
    let annot_mut = AnnotMut::new(&mut raw_mut_dict);

    let page = dict! {
        "Type" => Object::name("Page"),
        "Annots" => [link, redact, attachment, unknown, widget, note, square]
            .map(Object::from)
            .to_vec(),
    };
    let mut faults = Vec::new();
    let annots = page_annots_with(
        &store.objects,
        &page,
        None,
        Rules::Pdfium,
        &mut Budget::default(),
        &mut faults,
    )
    .unwrap();
    assert_eq!(annots.len(), 7);
    for annot in &annots {
        bounded("Annot", &format!("{annot:?}"));
    }
    assert!(!faults.is_empty());
    for (_, fault) in &faults {
        bounded("Fault", &format!("{fault:?}"));
        bounded("Fault's message", &fault.to_string());
    }
    bounded("BuiltAnnot", &format!("{built:?}"));
    bounded("AnnotMut", &format!("{annot_mut:?}"));
}
