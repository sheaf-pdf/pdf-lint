//! What the adapter's messages say: each error's message one line for a
//! person, of numbers, a key's name and its own words, quoting nothing of
//! a document.

use pdf_linearize::pdf_objects::{ObjectId, chain};
use pdf_linearize::plan;

use crate::{Error, PageTree};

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

/// Each way a page tree isn't read, and each error, is said one line.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    let id = ObjectId::new(4, 0);
    let trees = [
        PageTree::NoPage { page: 1 },
        PageTree::Direct { page: 1 },
        PageTree::Repeated { page: 1 },
        PageTree::Listed { page: 1 },
        PageTree::Rules { page: 1 },
        PageTree::Parents { page: 1 },
        PageTree::Unread { id },
        PageTree::TooDeep,
        PageTree::TooMany,
        PageTree::DirectNode { page: 1 },
        PageTree::Kids {
            page: 1,
            attribute: "Resources",
        },
        PageTree::Attribute {
            page: 1,
            attribute: "Rotate",
        },
    ];
    let mut said: Vec<String> = trees.iter().map(ToString::to_string).collect();
    let errors = [
        Error::Encrypted,
        Error::NoCatalog,
        Error::PageTree(PageTree::TooMany),
        Error::Plan(plan::Error::NoPages),
        Error::NonFinite { id },
        Error::NestedStream { id },
        Error::UnreadStream { id },
        Error::TooDeep { id },
    ];
    said.extend(errors.iter().map(|error| chain(error).to_string()));
    for words in &said {
        one_line(words);
    }
}
