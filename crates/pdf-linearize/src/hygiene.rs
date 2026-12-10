//! What the crate's messages and `Debug`s print of a file: each finding's
//! and error's message one line for a person, a hint stream's key quoted
//! escaped (pdf-objects' [`fault::quote`](pdf_objects::fault::quote)) and
//! held to its first 15 bytes, and the rest numbers and the crate's own
//! words. A `Debug` of facts gives the hint data by its length
//! (`check::tests::the_hint_data_is_never_in_a_debug`).

use pdf_objects::ObjectId;

use crate::check::{Finding, KeyName};
use crate::fuzz::one_line;
use crate::{hint, layout, plan};

/// A word a file might give a message to quote: ESC and a terminal's
/// sequence, CR, LF, `"`, `\`, a right-to-left override, and past 15
/// bytes.
const WORD: &[u8] = b"\x1b[2J\r\n\"\\\xE2\x80\xAEnnnnnnnnnnnnnnnnnnnnnnnnnnnn\xC3\xA9 and on";

/// A hint stream's key, given [`WORD`], is said one line in each finding
/// that names it: its first 15 bytes, escaped as `{:?}` escapes them, and
/// `…` where it was cut. Every other finding and error says numbers and the
/// crate's own words.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    let key = KeyName::new(WORD);
    let quoted = "/\\u{1b}[2J\\r\\n\\\"\\\\\\u{202e}nnnn…";
    assert_eq!(key.to_string(), quoted);
    let named = [
        Finding::HintKeyValue { key },
        Finding::HintKeyIndirect { key },
        Finding::HintKeyOther { key },
    ];
    let mut said = Vec::new();
    for finding in &named {
        let words = finding.to_string();
        assert!(words.contains(quoted), "{words}");
        said.push(words);
    }
    let id = ObjectId::new(4, 0);
    let planned = [
        plan::Error::NoPages,
        plan::Error::PageRepeated(id),
        plan::Error::FirstPagePast { index: 3, pages: 2 },
        plan::Error::TooManyPages { pages: 9, limit: 8 },
    ];
    said.extend(planned.iter().map(ToString::to_string));
    let hinted = [
        hint::Error::PastEnd {
            what: "a page's length",
            bit: 9,
            bits: 8,
        },
        hint::Error::Width {
            what: "a page's length",
            width: 33,
        },
    ];
    said.extend(hinted.iter().map(ToString::to_string));
    let laid: layout::Error<std::convert::Infallible> = layout::Error::Unsettled;
    said.push(laid.to_string());
    for words in &said {
        one_line(words);
    }
}

/// A finding that names a key of 2,000 bytes prints it, in its words and
/// its `Debug`, held to the 15 bytes a key name holds.
#[test]
fn each_debug_and_message_is_bounded() {
    let long = format!("{}STRING_END", "s".repeat(1990));
    let finding = Finding::HintKeyOther {
        key: KeyName::new(long.as_bytes()),
    };
    for shown in [format!("{finding:?}"), finding.to_string()] {
        assert!(shown.len() < 2048, "{} bytes: {shown}", shown.len());
        assert!(!shown.contains("STRING_END"), "{shown}");
    }
}
