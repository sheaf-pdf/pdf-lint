//! What the crate's messages and `Debug`s print of a file: each fault's
//! and error's message one line for a person, quoting none of a file's
//! text, and each value's `Debug` bounded, a font's text, its names and a
//! program's bytes never whole (each kind's own test, in `tests`, holds its
//! values to [`bounded`]).

use pdf_objects::limits::Bounds;
use pdf_objects::{ObjectId, Unreadable, Why, chain};

use crate::{Error, Fault};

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

/// Each fault's and error's message, and embedding's, is one line and
/// quotes none of a file: a key's name, an object's number, a table's tag,
/// a glyph's number. A fault holds no more than an object's number, so
/// reading a font says nothing more.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    let id = ObjectId::new(4, 0);
    let faults = [
        Fault::Subtype,
        Fault::NoWidths,
        Fault::WidthsLength,
        Fault::FirstChar,
        Fault::NotANumber,
        Fault::Encoding,
        Fault::Differences,
        Fault::DescendantFonts,
        Fault::W,
        Fault::W2,
        Fault::CMap,
        Fault::UseCMap,
        Fault::TooManyCMaps,
        Fault::ToUnicode,
        Fault::PredefinedUnknown,
        Fault::PredefinedNotBuilt,
        Fault::ProgramMalformed,
        Fault::ProgramCapped,
        Fault::Chained,
        Fault::Damaged { id },
    ];
    let mut said: Vec<String> = faults.iter().map(ToString::to_string).collect();
    let unreadable = Unreadable::new(id, Why::Locked, "4 0 R doesn't read");
    let exhausted = Bounds::DEFAULT
        .budget()
        .charge_bytes(usize::MAX)
        .unwrap_err();
    for error in [Error::Budget(exhausted), Error::Unreadable(unreadable)] {
        said.push(chain(&error).to_string());
        bounded("Error", &format!("{error:?}"));
    }
    for fault in &faults {
        bounded("Fault", &format!("{fault:?}"));
    }
    #[cfg(feature = "embed")]
    {
        use crate::embed::{self, Embedding, Outlines, Unmapped};
        let embedding = [
            embed::Error::NotSfnt,
            embed::Error::Directory,
            embed::Error::Malformed { table: "cvt " },
            embed::Error::Index { index: 2, faces: 1 },
            embed::Error::Outlines(Outlines::Cff2),
            embed::Error::Restricted(Embedding::of(2)),
            embed::Error::Glyph { glyph: 9, count: 4 },
            embed::Error::Subset("a glyph's outline doesn't read"),
        ];
        said.extend(embedding.iter().map(ToString::to_string));
        said.push(
            Unmapped {
                at: 3,
                character: '\u{1b}',
            }
            .to_string(),
        );
    }
    for words in &said {
        one_line(words);
    }
}

/// A string or a name as long as a file may give, past the 64 bytes a
/// `Debug` shows, its end marked.
pub(crate) fn long() -> String {
    format!("{}STRING_END", "s".repeat(1990))
}

/// The most a `Debug` may print: a font prints its kind and counts, what's
/// shown its strings' places and fonts.
const MOST: usize = 2048;

/// That `shown`, what `what` prints, is under [`MOST`] bytes and holds no
/// long string's end; and holds something.
pub(crate) fn bounded(what: &str, shown: &str) {
    assert!(!shown.is_empty(), "{what} prints nothing");
    assert!(shown.len() < MOST, "{what}: {} bytes: {shown}", shown.len());
    assert!(
        !shown.contains("STRING_END"),
        "{what} prints a long string whole: {shown}"
    );
}
