//! What the crate's messages and `Debug`s print of the data it decodes:
//! each message one line for a person, holding none of the data's bytes,
//! and each value's `Debug` bounded, the data by its length.

use crate::fuzz::backends;
use crate::{
    Encoder, Error, Fault, Faults, Filter, Layout, Level, Prediction, Predictor, Prefix, Row,
    Unencodable, decode, decode_prefix_into, encode,
};

/// Data a file might give a filter: ESC and a terminal's sequence, CR, LF,
/// `"`, `\`, a right-to-left override, and past 40 bytes, with `é` across
/// the 40th, a marker after.
const WORD: &[u8] = "\u{1b}[2J\r\n\"\\\u{202e}nnnnnnnnnnnnnnnnnnnnnnnnnnnné MARKED".as_bytes();

/// Panics unless `words` are one line for a person: no control character
/// (a line break among them), no line or paragraph separator, and no
/// character that turns the text's direction.
fn one_line(words: &str) {
    let stray = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
            )
            || ('\u{202A}'..='\u{202E}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
    };
    assert!(!words.contains(stray), "{words:?}");
}

/// Each fault's message, an error's and the encoder's, is one line and
/// says a byte as a number, never as itself; so are those of [`WORD`]
/// decoded by each filter, which quote none of it.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    assert_eq!(WORD.len(), 48);
    let faults = [
        Fault::Byte { at: 3, byte: 0x1b },
        Fault::NoEnd,
        Fault::BrokenEnd { at: 1 },
        Fault::InGroup { at: 2 },
        Fault::Overflow { at: 3 },
        Fault::LoneByte { at: 4 },
        Fault::Code { at: 5 },
        Fault::TableFull { at: 6 },
        Fault::Header,
        Fault::Corrupt { at: 7 },
        Fault::Truncated,
        Fault::Checksum,
        Fault::RowTag { row: 1, tag: b'\n' },
        Fault::PartialRow { missing: 2 },
        Fault::Parameters,
        Fault::Limit,
        Fault::AsNext { at: 8 },
        Fault::Refused,
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    assert_eq!(said[0], "byte 0x1b at 3 isn't one it takes");
    let listed: Vec<(usize, Fault)> = faults.iter().copied().enumerate().collect();
    said.push(Faults(listed.clone()).to_string());
    said.push(
        Error {
            data: WORD.to_vec(),
            faults: listed,
        }
        .to_string(),
    );
    said.push(Unencodable::Parameters.to_string());
    said.push(Unencodable::PartialRow { missing: 3 }.to_string());
    let png = Predictor::Png(Layout {
        colors: 1,
        bits_per_component: 8,
        columns: 5,
    });
    for backend in backends() {
        for filter in [
            Filter::AsciiHex,
            Filter::Ascii85,
            Filter::Lzw {
                early_change: true,
                predictor: png,
            },
            Filter::Flate { predictor: png },
            Filter::RunLength,
        ] {
            let error = decode(WORD, &[filter], 1 << 16, backend).unwrap_err();
            said.push(error.to_string());
        }
        let encoder = Encoder::Flate {
            level: Level::DEFAULT,
            predictor: Prediction::Png(
                Layout {
                    colors: 1,
                    bits_per_component: 8,
                    columns: 5,
                },
                Row::Up,
            ),
        };
        let mut out = Vec::new();
        let refused = encode(WORD, &[encoder], backend, &mut out).unwrap_err();
        said.push(refused.to_string());
    }
    for words in &said {
        one_line(words);
        assert!(
            !words.contains("nnnn") && !words.contains("MARKED"),
            "{words}"
        );
    }
}

/// The `Debug` of each of the crate's public types that holds what a
/// filter decoded, and of each error and fault, built from 8 KiB of data
/// and every fault, is under 1 KiB and holds none of the data; so is the
/// message of each that has one.
#[test]
fn each_debug_and_message_is_bounded() {
    let mut data = vec![b'd'; 8192];
    data[..13].copy_from_slice(b"STREAM_MARKER");
    let faults: Vec<(usize, Fault)> =
        vec![(0, Fault::Checksum), (1, Fault::RowTag { row: 3, tag: 9 })];
    let error = Error {
        data: data.clone(),
        faults: faults.clone(),
    };
    let mut shown: Vec<(&str, String)> = vec![
        ("Error", format!("{error:?}")),
        ("Error", error.to_string()),
        ("Faults", format!("{:?}", Faults(faults.clone()))),
        ("Faults", Faults(faults).to_string()),
        ("Fault", format!("{:?}", Fault::Byte { at: 1, byte: 0xff })),
        (
            "Unencodable",
            format!("{:?}", Unencodable::PartialRow { missing: 4 }),
        ),
        (
            "Unencodable",
            Unencodable::PartialRow { missing: 4 }.to_string(),
        ),
    ];
    for backend in backends() {
        let mut out = Vec::new();
        let hex: Vec<u8> = data
            .iter()
            .flat_map(|byte| format!("{byte:02x}").into_bytes())
            .collect();
        let (prefix, decoded): (Prefix, _) =
            decode_prefix_into(&hex, Filter::AsciiHex, 1 << 16, backend, &mut out);
        assert!(out.starts_with(b"STREAM_MARKER"), "{decoded:?}");
        shown.push(("Prefix", format!("{prefix:?}")));
        shown.push(("Faults", format!("{decoded:?}")));
        let cut = decode(&hex, &[Filter::AsciiHex], 100, backend).unwrap_err();
        shown.push(("Error", format!("{cut:?}")));
        shown.push(("Error", cut.to_string()));
    }
    let over: Vec<&(&str, String)> = (shown.iter())
        .filter(|(_, shown)| shown.len() >= 1024 || shown.contains("STREAM_MARKER"))
        .collect();
    assert!(over.is_empty(), "{over:?}");
    for (_, shown) in &shown {
        one_line(shown);
    }
}
