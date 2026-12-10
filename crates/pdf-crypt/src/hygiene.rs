//! What the crate's messages and `Debug`s print: each message one line for
//! a person, a name it quotes escaped and cut ([`quote`](crate::quote)),
//! and each value's `Debug` bounded, giving no key, password or plaintext.

use crate::fuzz::one_line;
use crate::{
    CryptFilter, Dictionary, Encoding, Error, Fault, Handler, Ivs, Method, Password, Permissions,
    Prohibition, Protection, Refused, Unusable,
};

/// A name a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 40
/// bytes, with `é` across the 40th.
const WORD: &[u8] = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné and on".as_bytes();

/// [`WORD`] as a message quotes it: each of those escaped as `{:?}`
/// escapes them, and cut before `é`, `…` after.
fn quoted() -> String {
    format!(r#"\u{{1b}}[2J\r\n\"\\\u{{202e}}{}…"#, "n".repeat(28))
}

/// Each refusal, fault and error is one line; another handler's name and a
/// crypt filter's quote [`WORD`] escaped and cut, a dictionary that names
/// it refused so too; and a password's own words never say it back.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let other = Refused::OtherHandler {
        name: WORD.to_vec(),
    };
    let said = format!("its security handler is /{}, not /Standard", quoted());
    assert_eq!(other.to_string(), said);
    let method = Fault::Method {
        name: WORD.to_vec(),
    };
    let said = format!(
        "its crypt filter's method or name, /{}, isn't one",
        quoted()
    );
    assert_eq!(method.to_string(), said);
    let dictionary = Dictionary {
        filter: WORD.to_vec(),
        ..Dictionary::default()
    };
    let refused = Handler::open(&dictionary, b"id", &[]).unwrap_err();
    assert_eq!(refused, other);

    let mut words: Vec<String> = [
        other,
        Refused::Version { v: 6, r: 7 },
        Refused::Malformed("its /O isn't a string".to_string()),
        Refused::Password,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let faults = [
        Fault::Short { len: 3 },
        Fault::PartBlock { extra: 2 },
        Fault::Padding,
        method.clone(),
        Fault::Key { len: 5 },
        Fault::Perms,
        Fault::Unconfirmed,
    ];
    words.extend(faults.iter().map(ToString::to_string));
    let error = Error {
        data: Some(b"\x1b[2J DECRYPTED\r\n".to_vec()),
        fault: method,
    };
    words.push(error.to_string());
    // A password's words say where it's wrong, never its text.
    let typed = "sesame\u{1b}[2J\r\n\u{202e}open";
    let unusable = Password(typed).prepared().unwrap_err();
    assert_eq!(
        unusable,
        Unusable::Prohibited {
            at: 6,
            why: Prohibition::Control
        }
    );
    words.extend(
        [
            unusable,
            Unusable::Bidi,
            Unusable::TooLong { len: 128 },
            Unusable::Vanished,
            Unusable::Empty,
            Unusable::Unprepared(Encoding::Verbatim),
            Unusable::Ambiguous { at: 2 },
            Unusable::TypedTooLong { len: 9, most: 8 },
            Unusable::NoPassword,
            Unusable::Shared,
        ]
        .iter()
        .map(ToString::to_string),
    );
    for words in &words {
        one_line(words);
        assert!(
            !words.contains("sesame") && !words.contains("DECRYPTED"),
            "{words}"
        );
    }
    let unprepared = Unusable::Unprepared(Encoding::Verbatim).to_string();
    assert_eq!(
        unprepared,
        "the password is in bytes as given, not prepared for a new file"
    );
}

/// A string as long as a file may give, past the 64 bytes a `Debug`
/// shows, its end marked.
fn long() -> Vec<u8> {
    let mut long = vec![b's'; 2000];
    long[1990..].copy_from_slice(b"STRING_END");
    long
}

/// The most a `Debug` or a message below may print.
const MOST: usize = 2048;

/// Whether `shown`, a value's `Debug` or message, is under [`MOST`] bytes
/// and holds neither a stream's plaintext, a long string's end, nor the
/// password.
fn bounded(shown: &str) -> bool {
    shown.len() < MOST
        && !shown.contains("STREAM_MARKER")
        && !shown.contains("STRING_END")
        && !shown.contains("sesame")
}

/// The `Debug` of each of the crate's public types that holds a file's
/// data (an encryption dictionary's names and strings, a crypt filter's,
/// a method's name), and of each error and fault, and of those that hold a
/// key or a password, built from a stream of 8 KiB of plaintext and names
/// and strings of 2,000 bytes, is under 2 KiB and holds neither the
/// plaintext, a string's end, nor the password; so is the message of each
/// that has one.
#[test]
fn each_debug_and_message_is_bounded() {
    let long = long();
    let mut plaintext = vec![b'd'; 8192];
    plaintext[..13].copy_from_slice(b"STREAM_MARKER");
    let password = Password("sesame").prepared().unwrap();
    let protection = Protection::new(&password);
    let (created, mut dictionary) = Handler::create(&protection).unwrap();
    let ivs = Ivs::new();
    let stream = created
        .encrypt_stream((4, 0), &plaintext, None, &ivs)
        .unwrap();
    // Every name and string as long as a file may make it; a crypt
    // filter's name changes no key.
    dictionary.crypt_filters[0].name.clone_from(&long);
    dictionary.stm_f = Some(long.clone());
    dictionary.str_f = Some(long.clone());
    let handler = Handler::open(&dictionary, b"", &Password("sesame").encodings()).unwrap();
    assert_eq!(
        handler.decrypt_stream((4, 0), &stream, None),
        Ok(plaintext.clone())
    );
    for string in [
        &mut dictionary.o,
        &mut dictionary.u,
        &mut dictionary.oe,
        &mut dictionary.ue,
        &mut dictionary.perms,
    ] {
        *string = Some(long.clone());
    }
    dictionary.filter.clone_from(&long);
    let filter = CryptFilter {
        name: long.clone(),
        method: Some(long.clone()),
    };
    let unknown = Method::Unknown(long.clone());
    let refused = Handler::open(&dictionary, b"", &[]).unwrap_err();
    assert!(
        matches!(refused, Refused::OtherHandler { .. }),
        "{refused:?}"
    );
    let error = handler
        .decrypt_stream((4, 0), &stream, Some(&unknown))
        .unwrap_err();
    let fault = error.fault.clone();
    let wrong = Error {
        data: Some(plaintext.clone()),
        fault: Fault::Padding,
    };
    let unusable = Password("sesame\u{1b}").prepared().unwrap_err();
    let debugs: Vec<(&str, String)> = vec![
        ("Dictionary", format!("{dictionary:?}")),
        ("CryptFilter", format!("{filter:?}")),
        ("Method", format!("{unknown:?}")),
        ("Handler", format!("{handler:?}")),
        ("Refused", format!("{refused:?}")),
        ("Fault", format!("{fault:?}")),
        ("Error", format!("{error:?}")),
        ("Error", format!("{wrong:?}")),
        ("Unusable", format!("{unusable:?}")),
        ("Encoded", format!("{password:?}")),
        ("Password", format!("{:?}", Password("sesame"))),
        ("Protection", format!("{protection:?}")),
        ("Ivs", format!("{ivs:?}")),
        ("KeyCheck", format!("{:?}", handler.key_check())),
        (
            "Permissions",
            format!("{:?}", (Permissions::PRINT | Permissions::COPY)),
        ),
    ];
    let over: Vec<&(&str, String)> = debugs.iter().filter(|(_, shown)| !bounded(shown)).collect();
    assert!(over.is_empty(), "{over:?}");
    // A name or a string prints its first 64 bytes, escaped, then its
    // length.
    let name = format!("b\"{}\"...(2000 bytes)", "s".repeat(64));
    let said = format!("CryptFilter {{ name: {name}, method: Some({name}) }}");
    assert_eq!(format!("{filter:?}"), said);
    assert_eq!(format!("{fault:?}"), format!("Method {{ name: {name} }}"));
    let messages: Vec<(&str, String)> = vec![
        ("Refused", refused.to_string()),
        ("Fault", fault.to_string()),
        ("Error", error.to_string()),
        ("Error", wrong.to_string()),
        ("Unusable", unusable.to_string()),
        (
            "Permissions",
            (Permissions::PRINT | Permissions::COPY).to_string(),
        ),
    ];
    let over: Vec<&(&str, String)> = messages.iter().filter(|(_, said)| !bounded(said)).collect();
    assert!(over.is_empty(), "{over:?}");
    for (_, said) in &messages {
        one_line(said);
    }
}
