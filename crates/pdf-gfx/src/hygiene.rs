//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, a resource's name it quotes
//! escaped and cut (pdf-objects' [`fault::quote`](pdf_objects::fault::quote)),
//! and each value's `Debug` bounded, a stream's data never whole.

use std::ops::ControlFlow;

use pdf_content_streams::{Concat, ErrorKind, Operator};
use pdf_fonts::{Fonts, Std14};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Object, ObjectId, Unreadable, Why, chain, dict};

use crate::fuzz::one_line;
use crate::tests::Store;
use crate::{Cap, Error, Fault, Kind, Opts, TextPiece, Unwritable, encode, interpret_with};

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40
/// bytes, with `é` across the 40th.
const WORD: &[u8] = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on".as_bytes();

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, and cut before `é`, `…` after.
fn quoted() -> String {
    format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}…"#, "n".repeat(28))
}

/// A missing resource's name, given [`WORD`], is said one line, quoted
/// escaped and cut; every other fault and every error is one line too, and
/// quotes none of it. So is what interpreting content that names such a
/// resource tells, and what the fuzz body is told of content that restores
/// and ends what it never began.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    crate::fuzz::check(b"Q EMC /A gs");
    let missing = Fault::MissingResource {
        category: "ExtGState",
        name: WORD.to_vec(),
    }
    .to_string();
    one_line(&missing);
    assert_eq!(
        missing,
        format!("the resources' /ExtGState has no /{}", quoted())
    );

    let form = ObjectId::new(4, 0);
    let lexed = pdf_content_streams::Error {
        at: 7,
        kind: ErrorKind::String,
    };
    let unreadable = Unreadable::new(form, Why::Locked, "4 0 R doesn't read");
    let faults = [
        Fault::ExtraRestore,
        Fault::ExtraEndMarked,
        Fault::UnclosedMarked { count: 2 },
        Fault::FormCycle { form },
        Fault::FormDepth { form },
        Fault::FormUnread {
            form,
            why: unreadable.clone(),
        },
        Fault::Damaged { id: form },
        Fault::DefaultAppearanceUnreadable(lexed),
        Fault::DefaultAppearanceOperand {
            at: 3,
            operator: Operator::of(b"Tf"),
        },
        Fault::DefaultAppearanceTextMode { at: 9 },
        Fault::DefaultAppearanceNoFont,
        Fault::ContentUnlexed(lexed),
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    assert_eq!(
        said[8],
        "a default appearance string's Tf at byte 3 lacks an operand it needs"
    );
    let exhausted = Bounds::DEFAULT
        .budget()
        .charge_memory(usize::MAX)
        .unwrap_err();
    let errors = [
        Error::Content {
            form: Some(form),
            error: lexed,
        },
        Error::FormStream {
            form,
            source: unreadable.clone(),
        },
        Error::PageStream(unreadable.clone()),
        Error::CappedInlineImage { form: None, at: 5 },
        Error::Unwritable {
            form: None,
            at: 6,
            why: Unwritable::LoneBi,
        },
        Error::Limit(Cap::Marked),
        Error::Budget(exhausted),
        Error::NotFinite,
        Error::Unreadable(unreadable.clone()),
        Error::Font(pdf_fonts::Error::Unreadable(unreadable)),
    ];
    said.extend(errors.iter().map(|error| chain(error).to_string()));
    #[cfg(feature = "text-layout")]
    {
        use crate::{TextBoxError, UnencodableChar};
        let unencodable = UnencodableChar {
            at: 3,
            character: '\u{1b}',
        };
        said.push(unencodable.to_string());
        said.push(TextBoxError::Unencodable(unencodable).to_string());
        said.push(TextBoxError::NoResource { face: 1 }.to_string());
    }
    for words in &said {
        one_line(words);
        assert!(!words.contains("nnnn"), "{words}");
    }

    // What interpreting content tells of a graphics state it names, with
    // ESC, `"`, `\`, a right-to-left isolate and past 40 bytes, that the
    // resources don't have.
    let name = [&b"/A\x1b\"\\\xe2\x81\xa7"[..], &[b'n'; 40], b" gs"].concat();
    let store = Store::default();
    let mut told = Vec::new();
    interpret_with(
        store.as_streams(),
        &Concat::new(&[&name]),
        None,
        &Fonts::default(),
        Opts::default(),
        &mut Budget::default(),
        &mut told,
        |_| ControlFlow::Continue(()),
    )
    .unwrap();
    let words: Vec<String> = told.iter().map(|(_, fault)| fault.to_string()).collect();
    words.iter().for_each(|words| one_line(words));
    assert_eq!(
        words,
        [format!(
            r#"the resources' /ExtGState has no /A\u{{1b}}\"\\\u{{2067}}{}…"#,
            "n".repeat(33)
        )]
    );
}

/// A string or a name as long as a file may give, past the 64 bytes a
/// `Debug` shows, its end marked.
pub(crate) fn long() -> String {
    format!("{}STRING_END", "s".repeat(1990))
}

/// A stream's data, larger than any `Debug` shows, marked.
fn data() -> Vec<u8> {
    let mut data = b"0 0 10 10 re f ".repeat(546);
    data[..13].copy_from_slice(b"STREAM_MARKER");
    data
}

/// The most a `Debug` or a message below may print: a state prints its
/// numbers and its marks their places.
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

/// The `Debug` of what interpreting and encoding content gives (each event's
/// state, marks, kind and glyphs, the faults, the page encoded, a text piece,
/// and with `text-layout` a text page, its characters and the last 100 bytes of
/// a string laid out), over content whose resources' names, marked content's
/// tags and properties, strings and text are 2,000 bytes and whose form's data
/// is 8 KiB, is under 2 KiB and holds neither a string's end nor the data; so
/// is each fault's message. (A default appearance's is
/// `tests::a_default_appearances_debug_is_bounded`.)
#[test]
fn each_debug_and_message_is_bounded() {
    let long = long();
    let mut store = Store::default();
    let cs_id = store.put(Object::from(vec![
        Object::name("CalRGB"),
        Object::from(dict! {}),
    ]));
    let prop_id = store.put(Object::from(dict! {
        "Type" => Object::name("OCG"),
        "MCID" => 7,
        "ActualText" => Object::text(&long),
        "Long" => Object::text(&long),
    }));
    let form_id = store.put_stream(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
        },
        data(),
    );
    let (font, cs, pat, tag, prop, inline, missing, xobject) = (
        format!("F{long}"),
        format!("C{long}"),
        format!("P{long}"),
        format!("T{long}"),
        format!("R{long}"),
        format!("I{long}"),
        format!("M{long}"),
        format!("X{long}"),
    );
    let resources = Object::from(dict! {
        "Font" => dict! { font.as_str() => Std14::Helvetica.dict() },
        "ColorSpace" => dict! { cs.as_str() => cs_id },
        "Properties" => dict! { prop.as_str() => prop_id },
        "XObject" => dict! { xobject.as_str() => form_id },
    });

    let stream = format!(
        "/{cs} CS 0.1 0.2 0.3 /{pat} SCN \
         /{tag} /{prop} BDC \
         /{inline} << /Long ({long}) /ActualText ({long}) >> BDC \
         BT /{font} 12 Tf 10 20 Td ({long}) Tj ET \
         /{missing} gs /{xobject} Do EMC EMC"
    );
    let concat = Concat::new(&[stream.as_bytes()]);
    let fonts = Fonts::default();
    let mut faults = Vec::new();
    let mut debugs = Vec::new();
    interpret_with(
        store.as_streams(),
        &concat,
        Some(&resources),
        &fonts,
        Opts::default(),
        &mut Budget::default(),
        &mut faults,
        |ev| {
            debugs.push(("State", format!("{:?}", ev.state)));
            debugs.push(("Marks", format!("{:?}", ev.marks)));
            debugs.push(("Kind", format!("{:?}", ev.kind)));
            if let Kind::Text(show) = ev.kind {
                for g in show.glyphs() {
                    debugs.push(("Glyph", format!("{g:?}")));
                }
            }
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    assert!(
        faults
            .iter()
            .any(|(_, f)| matches!(f, Fault::MissingResource { .. }))
    );
    for (_, fault) in &faults {
        debugs.push(("Fault", format!("{fault:?}")));
        debugs.push(("Fault's message", fault.to_string()));
    }
    let encoded = encode(
        store.as_streams(),
        &concat,
        Some(&resources),
        &fonts,
        &mut Budget::default(),
    )
    .unwrap();
    debugs.push(("EncodedPage", format!("{encoded:?}")));
    // A form's header says whether it has resources, not what they hold.
    let form = dict! {
        "BBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
        "Resources" => dict! { "Font" => dict! { font.as_str() => Object::text(&long) } },
        "OC" => prop_id,
    };
    let header = crate::FormHeader::read(store.as_streams(), &form, Rules::Pdfium).unwrap();
    assert!(header.resources.is_some());
    let header = format!("{header:?}");
    assert!(header.contains("has_resources: true"), "{header}");
    debugs.push(("FormHeader", header));
    debugs.push((
        "TextPiece",
        format!("{:?}", TextPiece::Codes(long.as_bytes())),
    ));
    #[cfg(feature = "text-layout")]
    {
        let tp = crate::TextPage::extract(
            store.as_streams(),
            &concat,
            Some(&resources),
            &fonts,
            crate::TextPageOpts::default(),
            &mut Budget::default(),
        )
        .unwrap();
        debugs.push(("TextPage", format!("{tp:?}")));
        for ch in tp.chars() {
            debugs.push(("PageChar", format!("{ch:?}")));
        }
        // A line laid out prints its numbers, so the text's last 100 bytes.
        let laid = crate::layout_text(
            &Std14::Helvetica,
            &long[long.len() - 100..],
            crate::Rect::new(0.0, 0.0, 200.0, 50.0),
            &crate::TextBoxStyle::default(),
        )
        .unwrap();
        debugs.push(("LaidOut", format!("{laid:?}")));
    }

    for (what, shown) in &debugs {
        bounded(what, shown);
    }
}
