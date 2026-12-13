//! What the crate's messages and `Debug`s print of a file: each message one
//! line for a person, what it quotes escaped and cut
//! ([`quote`](pdf_objects::fault::quote)), and each value's `Debug`
//! bounded, a stream's data by its length.

use pdf_fixtures::fixture::{self, Body, Xref};
use pdf_objects::dict;
use pdf_objects::object::{Name, Object, ObjectId};
use pdf_objects::streams::Unfiltered;

use crate::fuzz::one_line;
use crate::read::{self, Fault, Options, Prefix, Reading, Segments, Undecoded, WithReading};
use crate::source::{Encryption, Unread, Unsupported};
use crate::write;

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40
/// bytes, with `é` across the 40th.
const WORD: &[u8] = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on".as_bytes();

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, and cut before `é`, `…` after.
fn quoted() -> String {
    format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}…"#, "n".repeat(28))
}

/// A catalog and its pages, then `objects`, numbered from 3, in a file
/// whose trailer is given `extra` beside its `/Root`.
fn file(objects: Vec<Body>, extra: &[(&str, Object)]) -> Vec<u8> {
    let mut bodies = vec![
        (
            1,
            Body::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Body::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => Vec::<Object>::new(),
                "Count" => 0,
            }),
        ),
    ];
    bodies.extend((3..).zip(objects));
    let mut trailer = dict! { "Root" => Object::reference(1) };
    for (key, value) in extra {
        trailer.set(*key, value.clone());
    }
    fixture::file("1.7", &bodies, trailer, Xref::Table)
}

/// A file whose encryption dictionary names `handler` as its security
/// handler.
fn handled_by(handler: &[u8]) -> Vec<u8> {
    let encrypt = dict! {
        "Filter" => Object::name(handler.to_vec()),
        "V" => 2,
        "R" => 3,
        "O" => Object::bytes([0; 32]),
        "U" => Object::bytes([0; 32]),
        "P" => -4,
    };
    let id = Object::bytes(*b"0123456789abcdef");
    let extra = [
        ("Encrypt", Object::reference(3)),
        ("ID", Object::from(vec![id.clone(), id])),
    ];
    file(vec![Body::from(encrypt)], &extra)
}

/// Each message that quotes the file, given [`WORD`], is one line, and
/// quotes it escaped and cut: a stream's own crypt filter, the keys taken
/// from an earlier trailer, a filter a stream's data isn't decoded by, and
/// another handler's name; so is every fault read from a file that holds
/// such words, in a name, a filter's name and a handler's.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let encrypted = Undecoded::Encrypted {
        filter: WORD.to_vec(),
    };
    let taken = Fault::Taken {
        keys: vec![b"Root".to_vec(), WORD.to_vec()],
    };
    let mut said = vec![encrypted.to_string(), taken.to_string()];

    // A name, a key and a filter's name in a file.
    let named = dict! {
        Name::from(WORD) => Object::name(WORD.to_vec()),
        "Filter" => Object::name(WORD.to_vec()),
    };
    let file = file(vec![Body::stream(named, b"data")], &[]);
    let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
    let undecoded = reading
        .decoded_within(ObjectId::new(3, 0), 1 << 16)
        .unwrap_err();
    assert!(
        matches!(
            undecoded,
            read::Error::Filters(Unfiltered::Unsupported { ref filter }) if filter == WORD
        ),
        "{undecoded:?}"
    );
    said.push(undecoded.to_string());
    let other = handled_by(WORD);
    let doc = read::document(&other, &Options::DEFAULT);
    let Encryption::Unsupported(refused) = doc.encryption() else {
        panic!("{:?}", doc.encryption());
    };
    said.push(refused.to_string());
    for words in &said {
        one_line(words);
        assert!(words.contains(&quoted()), "{words}");
    }
    let faults = doc.faults().iter().map(|(_, fault)| fault.to_string());
    let told: Vec<String> = faults
        .chain(reading.faults().iter().map(|(_, f)| f.to_string()))
        .collect();
    assert!(
        told.iter().any(|words| words.contains(&quoted())),
        "{told:?}"
    );
    for words in &told {
        one_line(words);
    }

    // A file's words that need no quoting are as they were.
    let words = Fault::Taken {
        keys: vec![b"Info".to_vec(), b"ID".to_vec()],
    };
    assert_eq!(
        words.to_string(),
        "the last trailer lacks /Info, /ID, which it's given from an earlier one"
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

/// The most a `Debug` or a message below may print: a document's or a
/// reading's prints each of its objects, dictionaries in full, their
/// names and strings bounded, and stream data by its length.
const MOST: usize = 8192;

/// Whether `shown`, a value's `Debug` or message, is under [`MOST`] bytes
/// and holds neither the stream's data nor the long string's end.
fn bounded(shown: &str) -> bool {
    shown.len() < MOST && !shown.contains("STREAM_MARKER") && !shown.contains("STRING_END")
}

/// The `Debug` of each of the crate's public types that holds a file's
/// data (a document, a reading, a record, a trailer, a revision, a filter
/// chain, a source of bytes), and of each error and fault, built from a
/// file of a stream of 8 KiB and strings and names of 2,000 bytes, is
/// under 8 KiB and holds neither the stream's data nor a string's end; so
/// is the message of each that has one.
#[test]
fn each_debug_and_message_is_bounded() {
    let (long, data) = (long(), data());
    let held = dict! {
        Name::from(long.clone()) => Object::bytes(long.clone()),
        "Name" => Object::name(long.clone()),
    };
    let filtered = dict! { "Filter" => Object::name(long.clone()) };
    let file = file(
        vec![
            Body::from(held),
            Body::stream(dict! {}, &data),
            Body::stream(filtered.clone(), b"data"),
        ],
        &[("Info", Object::reference(3))],
    );
    let reading = Reading::open(&file[..], &Options::DEFAULT).unwrap();
    assert_eq!(
        reading
            .decoded_within(ObjectId::new(4, 0), 1 << 16)
            .unwrap(),
        data
    );
    let unfiltered = reading
        .decoded_within(ObjectId::new(5, 0), 1 << 16)
        .unwrap_err();
    let unreadable = reading
        .decoded_within(ObjectId::new(3, 0), 1 << 16)
        .unwrap_err();
    let with = WithReading::new(&file[..], &Options::DEFAULT).unwrap();
    let mut doc = read::document(&file, &Options::DEFAULT);
    doc.set_metadata(Some(data.clone()));
    let (_, record) = doc.records().next().unwrap();
    let chain = read::filter_chain(&filtered, None, pdf_objects::Rules::Iso);
    let other = read::document(&handled_by(&long), &Options::DEFAULT);
    let refused: &Unsupported = match other.encryption() {
        Encryption::Unsupported(refused) => refused,
        encryption => panic!("{encryption:?}"),
    };
    let encrypted = Undecoded::Encrypted {
        filter: long.clone(),
    };
    let container = Unread::Container {
        stream: 5,
        why: encrypted.clone(),
    };
    let taken = Fault::Taken {
        keys: vec![b"Root".to_vec(), b"Info".to_vec()],
    };
    let unwritten = write::Error::Data {
        id: ObjectId::new(5, 0),
        why: pdf_objects::chain(&unfiltered).to_string(),
    };
    let segments = Segments::new(vec![std::sync::Arc::from(data.clone())]);
    let prefix = Prefix::new(file.clone(), 9);
    let debugs: Vec<(&str, String)> = vec![
        ("Document", format!("{doc:?}")),
        ("Reading", format!("{reading:?}")),
        ("WithReading", format!("{with:?}")),
        ("Record", format!("{record:?}")),
        ("Trailer", format!("{:?}", doc.trailer())),
        ("Revision", format!("{:?}", reading.revisions())),
        ("FilterChain", format!("{chain:?}")),
        ("Prefix", format!("{prefix:?}")),
        ("Segments", format!("{segments:?}")),
        ("Encryption", format!("{:?}", other.encryption())),
        ("Unsupported", format!("{refused:?}")),
        ("read::Error", format!("{unfiltered:?}")),
        ("read::Error", format!("{unreadable:?}")),
        ("Undecoded", format!("{encrypted:?}")),
        ("Unread", format!("{container:?}")),
        ("Fault", format!("{taken:?}")),
        ("Fault", format!("{:?}", doc.faults())),
        ("write::Error", format!("{unwritten:?}")),
    ];
    let over: Vec<(&str, usize)> = (debugs.iter())
        .filter(|(_, shown)| !bounded(shown))
        .map(|(what, shown)| (*what, shown.len()))
        .collect();
    assert!(over.is_empty(), "{over:?}");
    let mut messages: Vec<(&str, String)> = vec![
        ("Unsupported", refused.to_string()),
        ("read::Error", unfiltered.to_string()),
        ("read::Error", unreadable.to_string()),
        ("Undecoded", encrypted.to_string()),
        ("Unread", container.to_string()),
        ("Fault", taken.to_string()),
        ("write::Error", unwritten.to_string()),
    ];
    let faults = (doc.faults().iter()).chain(other.faults());
    messages.extend(faults.map(|(_, fault)| ("Fault", fault.to_string())));
    let over: Vec<&(&str, String)> = messages.iter().filter(|(_, said)| !bounded(said)).collect();
    assert!(over.is_empty(), "{over:?}");
    for (_, said) in &messages {
        one_line(said);
        assert!(said.len() < 1024, "{said}");
    }
    // A name the file gives prints as a `Name` does.
    let name = format!("/{}...(2000 bytes)", "s".repeat(64));
    assert_eq!(
        format!("{encrypted:?}"),
        format!("Encrypted {{ filter: {name} }}")
    );
}
