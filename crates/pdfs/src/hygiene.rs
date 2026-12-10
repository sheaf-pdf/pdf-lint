//! What the crate's messages say: each error's message one line for a
//! person, a lower crate's in its words, what they quote of a file escaped
//! and cut. Each `Debug` is bounded, a password never in it (the tests of
//! reading, writing, text and embedding, each `..._is_bounded`).

use crate::Error;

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

/// The crate's own errors say its words, one line; a lower crate's error
/// is said in that crate's words, an image's filter named in ESC, CR, LF,
/// `"`, `\` and a right-to-left override quoted escaped and cut, and so
/// is a backend's refusal of it.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    let own = [
        Error::NoCatalog,
        Error::HasMetadata,
        Error::NoPageTree,
        Error::NotRead,
        Error::NotTheBase,
        Error::SameFile,
    ];
    #[allow(unused_mut)]
    let mut said: Vec<String> = own
        .iter()
        .map(|e| pdf_objects::chain(e).to_string())
        .collect();
    #[cfg(feature = "images")]
    {
        let word = b"\x1b[2J\r\n\"\\\xE2\x80\xAEnnnnnnnnnnnnnnnnnnnnnnnnnnnn\xC3\xA9 and on";
        let quoted = format!("\\u{{1b}}[2J\\r\\n\\\"\\\\\\u{{202e}}{}…", "n".repeat(28));
        let unsupported = || pdf_images::Error::UnsupportedFilter {
            filter: word.to_vec(),
        };
        let error = Error::Images(unsupported());
        assert_eq!(
            error.to_string(),
            format!("unsupported image filter /{quoted}")
        );
        said.push(error.to_string());
        #[cfg(feature = "raster")]
        {
            use crate::{BackendError, Refusal};
            let backend = [
                BackendError::Locked,
                BackendError::PageOutOfBounds {
                    page_index: 2,
                    page_count: 1,
                },
                BackendError::Unsupported("a custom viewport"),
                BackendError::refused(Refusal::Format, unsupported()),
                BackendError::custom(unsupported()),
            ];
            for error in &backend {
                let words = pdf_objects::chain(error).to_string();
                if matches!(
                    error,
                    BackendError::Refused { .. } | BackendError::Backend(_)
                ) {
                    assert!(words.ends_with(&format!("/{quoted}")), "{words}");
                }
                said.push(words);
            }
        }
    }
    for words in &said {
        one_line(words);
    }
}
