//! Image stream codec adapters (`DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, `JPXDecode`).

pub(crate) mod ccitt;
pub(crate) mod dct;
pub(crate) mod jbig2;
pub(crate) mod jpx;

use std::fmt;

/// A decoder's error in its own words, one line for a person: its
/// `Display`, the white space around it trimmed, and each character inside
/// it that Rust's `{:?}` escapes escaped so, as `pdf_objects::fault::quote`
/// escapes a file's text, but `"`, `'` and `\`, which are the decoder's
/// words: a control or format character (a line break, and a character that
/// turns the text's direction, among them), a line or paragraph separator,
/// and a space but U+0020. A decoder's words may end in a line break, as
/// zune-jpeg's I/O errors do.
pub(crate) fn words(error: &impl fmt::Display) -> String {
    let said = error.to_string();
    let mut words = String::with_capacity(said.len());
    for c in said.trim().chars() {
        if !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1 {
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
    /// the text inside them escaped, and every other character a quote
    /// escapes but its quotation marks and backslash: one that shows
    /// nothing, joins or hyphenates, a tag, a space but U+0020; other words
    /// are kept as they are.
    #[test]
    fn a_decoders_words_are_one_line() {
        assert_eq!(
            words(&"Not enough bytes, expected 1 but found 0\n"),
            "Not enough bytes, expected 1 but found 0"
        );
        assert_eq!(words(&"a\r\nb\u{202e}c"), "a\\r\\nb\\u{202e}c");
        assert_eq!(words(&"\"quoted\" é, it's a\\b"), "\"quoted\" é, it's a\\b");
        assert_eq!(
            words(&"a\u{200b}b\u{feff}c\u{ad}d\u{2060}e\u{e0041}f\u{a0}g"),
            "a\\u{200b}b\\u{feff}c\\u{ad}d\\u{2060}e\\u{e0041}f\\u{a0}g"
        );
    }
}
