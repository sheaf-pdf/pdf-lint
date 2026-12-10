//! Image stream codec adapters (`DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, `JPXDecode`).

pub(crate) mod ccitt;
pub(crate) mod dct;
pub(crate) mod jbig2;
pub(crate) mod jpx;

use std::fmt;

/// A decoder's error in its own words, one line for a person: its
/// `Display`, the white space around it trimmed, and a control character, a
/// line or paragraph separator or a character that turns the text's
/// direction inside it escaped as `{:?}` escapes it. A decoder's words may
/// end in a line break, as zune-jpeg's I/O errors do.
pub(crate) fn words(error: &impl fmt::Display) -> String {
    let said = error.to_string();
    let mut words = String::with_capacity(said.len());
    for c in said.trim().chars() {
        let stray = c.is_control()
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
            )
            || ('\u{202A}'..='\u{202E}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c);
        if stray {
            words.extend(c.escape_debug());
        } else {
            words.push(c);
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::words;

    /// A decoder's words are trimmed, and what would break the line or turn
    /// the text inside them escaped; other words are kept as they are.
    #[test]
    fn a_decoders_words_are_one_line() {
        assert_eq!(
            words(&"Not enough bytes, expected 1 but found 0\n"),
            "Not enough bytes, expected 1 but found 0"
        );
        assert_eq!(words(&"a\r\nb\u{202e}c"), "a\\r\\nb\\u{202e}c");
        assert_eq!(words(&"\"quoted\" é"), "\"quoted\" é");
    }
}
