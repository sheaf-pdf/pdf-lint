//! What the crate's messages and `Debug`s print of a file: each message one
//! line for a person, what it quotes escaped and cut ([`fault::quote`]),
//! and each value's `Debug` bounded, a stream's data by its length.

use std::borrow::Cow;

use crate::access;
use crate::fault::{Place, quote};
use crate::fuzz::one_line;
use crate::limits::BudgetExhausted;
use crate::object::{Data, Name, Object, ObjectId, SmallBytes, Span, Str, Stream};
use crate::parse::{self, Body, ErrorKind, OwnedFault, Parser};
use crate::serialize;
use crate::store::{ObjectStore, Overlay, Stored};
use crate::streams::{
    DecodedStream, FilterChainError, FilterPredictor, FilterStep, FilterTail, ParsedFilterChain,
    StandardFilter, StreamStatus, Unfiltered,
};
use crate::text;
use crate::{Rules, Unreadable, Why, dict};

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40
/// bytes, with `é` across the 40th.
const WORD: &[u8] = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on".as_bytes();

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, and cut before `é`, `…` after.
fn quoted() -> String {
    format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}…"#, "n".repeat(28))
}

/// What `access` says of an encrypted string under `key`, which it can't
/// read without its password.
fn locked_under(key: &[u8]) -> Unreadable {
    let mut dict = crate::object::Dict::new();
    let encrypted = Str::encrypted(SmallBytes::from_slice(b"cipher"));
    dict.push(
        key,
        Object::new(crate::object::Value::String(encrypted, None)),
    );
    let nothing = std::collections::BTreeMap::<ObjectId, Object>::new();
    let read = access::byte_string_for_with(&nothing, &dict, None, key, Rules::Iso, &mut ());
    read.expect_err("an encrypted string is locked")
}

/// Each message that quotes the file, given [`WORD`], is one line, and
/// quotes it escaped and cut: the parser's faults, borrowed and owned, and
/// its errors; and the reasons a stream's filters aren't taken. So are the
/// faults and errors the parser finds in a file that holds such words.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    assert_eq!(quote(WORD).to_string(), quoted());
    let word = || SmallBytes::from_slice(WORD);
    let filter = WORD.to_vec();
    let faults = [
        parse::Fault::Name {
            written: WORD,
            stray: true,
            nul: true,
        },
        parse::Fault::SignedObjectId { written: WORD },
        parse::Fault::Number { written: WORD },
        parse::Fault::OutOfRange { written: WORD },
        parse::Fault::HexString { written: WORD },
        parse::Fault::StringCr { written: WORD },
        parse::Fault::Long { written: WORD },
    ];
    let mut said: Vec<String> = Vec::new();
    for fault in faults {
        let words = fault.to_string();
        assert_eq!(fault.into_owned().to_string(), words, "{fault:?}");
        said.push(words);
    }
    let errors = [
        ErrorKind::Reference {
            at: 0,
            number: word(),
            generation: word(),
        },
        ErrorKind::Keyword {
            at: 0,
            word: word(),
        },
    ];
    said.extend(errors.iter().map(ToString::to_string));
    let unfiltered = [
        Unfiltered::Unsupported {
            filter: filter.clone(),
        },
        Unfiltered::Unwanted {
            filter: filter.clone(),
        },
        Unfiltered::Parameters {
            filter: filter.clone(),
            why: Box::new(Unfiltered::Key {
                key: filter.clone(),
            }),
        },
        Unfiltered::Key { key: filter },
    ];
    said.extend(unfiltered.iter().map(ToString::to_string));
    said.push(locked_under(WORD).to_string());
    for words in &said {
        one_line(words);
        assert!(words.contains(&quoted()), "{words}");
    }
    // A delimiter where a value should be is quoted as `{:?}` quotes it.
    let token = ErrorKind::Token {
        at: 7,
        bytes: SmallBytes::from_slice(b"]"),
    };
    assert_eq!(
        token.to_string(),
        r#""]" at byte 7, where a value should be"#
    );

    // What the parser finds in a file: a name past 40 bytes; a string
    // with a CR in it, under PDFium's rules; and a keyword that's no value.
    let said = |file: &[u8], rules: Rules| {
        let mut kept: Vec<(Span, parse::Fault<'_>)> = Vec::new();
        let read = Parser::at(file, 0).rules(rules).value(&mut kept);
        assert!(read.is_ok(), "{read:?}");
        let words: Vec<String> = kept.iter().map(|(_, fault)| fault.to_string()).collect();
        words.iter().for_each(|words| one_line(words));
        words
    };
    let file = [&b"/A\x1b\"\\\xe2\x80\xae"[..], &[b'n'; 40], b"#z"].concat();
    let name = format!(
        r#"the name /A\u{{1b}}\"\\\u{{202e}}{}… has a # without two hex digits after it, which readers read differently"#,
        "n".repeat(32)
    );
    assert_eq!(said(&file, Rules::Iso), [name]);
    let cr =
        r"the string (a\rb) has a CR written in it, read as written, where ISO 32000-2 reads LF";
    assert_eq!(said(b"(a\rb)", Rules::Pdfium), [cr]);
    let error = Parser::at(b"\"\x1bword", 0).value(&mut ()).unwrap_err();
    assert_eq!(
        error.to_string(),
        r#"`\"\u{1b}word` at byte 0, where a value should be"#
    );
}

/// A string as long as a file may give, past the 64 bytes a `Debug`
/// shows, its end marked.
fn long() -> Vec<u8> {
    let mut long = vec![b's'; 2000];
    long[1990..].copy_from_slice(b"STRING_END");
    long
}

/// A stream's data, larger than any `Debug` shows, marked.
fn data() -> Vec<u8> {
    let mut data = vec![b'd'; 8192];
    data[..13].copy_from_slice(b"STREAM_MARKER");
    data
}

/// The most a `Debug` or a message below may print: a dictionary prints in
/// full, its names and strings bounded, and a filter's tail holds two.
const MOST: usize = 2048;

/// Whether `shown`, a value's `Debug` or message, is under [`MOST`] bytes
/// and holds neither the stream's data nor the long string's end.
fn bounded(shown: &str) -> bool {
    shown.len() < MOST && !shown.contains("STREAM_MARKER") && !shown.contains("STRING_END")
}

/// The `Debug` of each of the crate's public types that holds a file's
/// data (an object and its parts, a stream's data decoded, a text string
/// decoded, a filter's name and parameters, a store of objects and its view
/// as a resolver), and of each error and fault,
/// built from a stream of 8 KiB and a string and a name of 2,000 bytes, is
/// under 2 KiB and holds neither the stream's data nor the string's end;
/// so is the message of each that has one.
#[test]
fn each_debug_and_message_is_bounded() {
    let (long, data) = (long(), data());
    let name = Name::from(long.clone());
    let string = Object::bytes(long.clone());
    let dict = dict! {
        name.clone() => string.clone(),
        "Filter" => Object::name("FlateDecode"),
        "Secret" => Object::new(crate::Value::String(Str::encrypted(long.clone()), None)),
        "Ref" => Object::reference(7),
    };
    let stream = Stream::new(dict.clone(), data.clone());
    let object = Object::from(stream.clone()).with_span(Span::new(None, 5, 100));
    let entry = &dict.entries()[0];
    let text = text::decode(&long);
    let pdfium = text::pdfium::decode(&long);
    let step = FilterStep::new(name.clone(), Some(dict.clone()));
    let tail = FilterTail::new(step.clone(), vec![step.clone()]);
    let chain = ParsedFilterChain {
        standard: vec![StandardFilter::Flate {
            predictor: FilterPredictor::None,
        }],
        tail: Some(tail.clone()),
    };
    let decoded = DecodedStream::new(Cow::Borrowed(&data[..]), Some(tail.clone()))
        .with_status(StreamStatus::Partial);
    let id = ObjectId::new(7, 0);
    let file = [
        &b"1 0 obj\n<< /Length 8192 >>\nstream\n"[..],
        &data,
        b"\nendstream\nendobj\n",
    ]
    .concat();
    let mut parser = Parser::at(&file, 0);
    let header = parser.header(&mut ()).unwrap();
    let Ok(Body::Stream(head)) = parser.body(header, &mut ()) else {
        panic!("a stream");
    };
    let fault = parse::Fault::Long { written: &long };
    let owned: OwnedFault = fault.into_owned();
    let error = parse::Error::new(ErrorKind::Keyword {
        at: 3,
        word: SmallBytes::from_slice(&long),
    });
    let unfiltered = Unfiltered::Parameters {
        filter: long.clone(),
        why: Box::new(Unfiltered::Key { key: long.clone() }),
    };
    let chain_error: FilterChainError<Unreadable> =
        FilterChainError::Unfiltered(unfiltered.clone());
    let unreadable = Unreadable::new(id, Why::Damaged, "7 0 R doesn't read");
    let refused: serialize::Refused<String> = serialize::Refused::Encrypt {
        id,
        why: "a cipher's words".to_string(),
    };
    let mut budget = crate::limits::Bounds::DEFAULT.budget();
    let exhausted: BudgetExhausted = budget.charge_memory(usize::MAX).unwrap_err();
    let reached = access::Reached {
        object: &object,
        owner: Some(id),
        hops: 1,
    };
    // `access`' own errors: a string it can't read without its password, its
    // key quoted; a chain past the cap.
    let locked = locked_under(&long);
    let past = u32::try_from(crate::limits::HOPS).unwrap() + 1;
    let links = (1..=past).map(|n| (ObjectId::new(n, 0), Object::reference(n + 1)));
    let links = std::collections::BTreeMap::from_iter(links);
    let capped = access::follow(&links, &Object::reference(1)).unwrap_err();
    let base = std::collections::BTreeMap::from([(id, object.clone())]);
    let mut overlay = Overlay::new(&base, id.number);
    overlay.add(object.clone());
    overlay.put(id, Object::from(dict.clone()));
    let debugs: Vec<(&str, String)> = vec![
        ("Object", format!("{object:?}")),
        ("Value", format!("{:?}", object.value())),
        ("Dict", format!("{dict:?}")),
        ("Entry", format!("{entry:?}")),
        ("Stream", format!("{stream:?}")),
        ("Data", format!("{:?}", Data::Bytes(data.clone()))),
        ("Str", format!("{:?}", Str::bytes(long.clone()))),
        ("Name", format!("{name:?}")),
        ("SmallBytes", format!("{:?}", SmallBytes::from_slice(&long))),
        ("text::Text", format!("{text:?}")),
        ("text::pdfium::Text", format!("{pdfium:?}")),
        ("DecodedStream", format!("{decoded:?}")),
        ("FilterStep", format!("{step:?}")),
        ("FilterTail", format!("{tail:?}")),
        ("ParsedFilterChain", format!("{chain:?}")),
        ("StreamHead", format!("{head:?}")),
        ("Parser", format!("{parser:?}")),
        ("Reached", format!("{reached:?}")),
        ("store::Overlay", format!("{overlay:?}")),
        ("store::Stored", format!("{:?}", Stored::new(&overlay))),
        (
            "Place",
            format!("{:?}", Place::from(Span::new(Some(id), 0, 9))),
        ),
        ("parse::Fault", format!("{fault:?}")),
        ("OwnedFault", format!("{owned:?}")),
        ("parse::Error", format!("{error:?}")),
        ("Unfiltered", format!("{unfiltered:?}")),
        ("FilterChainError", format!("{chain_error:?}")),
        (
            "access::Fault",
            format!("{:?}", access::Fault::Damaged { id }),
        ),
        ("access::Fault", format!("{:?}", access::Fault::Loop { id })),
        (
            "access::FaultKind",
            format!("{:?}", access::Fault::Loop { id }.kind()),
        ),
        ("Unreadable", format!("{unreadable:?}")),
        ("Unreadable", format!("{locked:?}")),
        ("Unreadable", format!("{capped:?}")),
        (
            "serialize::Error",
            format!("{:?}", serialize::Error::Data { id: Some(id) }),
        ),
        ("serialize::Refused", format!("{refused:?}")),
        (
            "text::Unencodable",
            format!("{:?}", text::Unencodable::Character('\u{1b}')),
        ),
        ("BudgetExhausted", format!("{exhausted:?}")),
        ("Quoted", format!("{:?}", quote(&long))),
    ];
    let over: Vec<&(&str, String)> = debugs.iter().filter(|(_, shown)| !bounded(shown)).collect();
    assert!(over.is_empty(), "{over:?}");
    // A name or a string held as bytes or text prints as a `Name` or a
    // `Str` does.
    let name = format!("/{}...(2000 bytes)", "s".repeat(64));
    let said = format!("Parameters {{ filter: {name}, why: Key {{ key: {name} }} }}");
    assert_eq!(format!("{unfiltered:?}"), said);
    let string = format!("{:?}...(2000 bytes)", "s".repeat(64));
    let said = format!("Text {{ text: {string}, encoding: PdfDoc, languages: [], quirks: [] }}");
    assert_eq!(format!("{text:?}"), said);
    let messages: Vec<(&str, String)> = vec![
        ("parse::Fault", fault.to_string()),
        ("OwnedFault", owned.to_string()),
        ("parse::Error", error.to_string()),
        ("Unfiltered", unfiltered.to_string()),
        ("FilterChainError", chain_error.to_string()),
        ("access::Fault", access::Fault::Damaged { id }.to_string()),
        ("access::Fault", access::Fault::Loop { id }.to_string()),
        ("Unreadable", unreadable.to_string()),
        ("Unreadable", locked.to_string()),
        ("Unreadable", capped.to_string()),
        (
            "serialize::Error",
            serialize::Error::Data { id: Some(id) }.to_string(),
        ),
        ("serialize::Refused", refused.to_string()),
        (
            "text::Unencodable",
            text::Unencodable::Character('\u{1b}').to_string(),
        ),
        ("BudgetExhausted", exhausted.to_string()),
        ("Quoted", quote(&long).to_string()),
    ];
    let over: Vec<&(&str, String)> = messages.iter().filter(|(_, said)| !bounded(said)).collect();
    assert!(over.is_empty(), "{over:?}");
    for (_, said) in &messages {
        one_line(said);
    }
}
