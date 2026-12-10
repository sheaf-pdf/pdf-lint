//! What a finding shows of the file's text, and how the text report writes
//! it.
//!
//! A name, a dictionary's key, a string, a word of content, a key the path
//! steps through and a name or number tree's entry are shown by their first
//! [`TOKEN`] bytes, cut at a whole character, or a whole code unit of a
//! string's encoding, and marked `…` where there are more ([`word`],
//! [`string`]), in the JSON and the text report alike.
//!
//! The text report writes each line through [`Escaping`], which writes a
//! character of Unicode's General_Category Cc, Cf, Zl or Zp as `\u{..}`: a
//! control character (C0, DEL and C1, a line break among them), a format
//! character (a mark, embedding, override or isolate that turns the text's
//! direction among them), and a line or a paragraph separator. So the
//! file's text never writes to a terminal that shows the report, nor starts
//! a line of its own, nor turns the line around. `\` and `"` are left as
//! they are, so a string reads as the file wrote it, and so is every other
//! character, letters, marks and spaces of any script among them. The JSON
//! report is escaped by JSON's own rules instead.

use std::borrow::Cow;
use std::fmt::{self, Write as _};

use unicode_properties::{GeneralCategory, UnicodeGeneralCategory as _};

use super::TOKEN;
use crate::text;

/// Whether the text report writes `c` escaped: whether it's of
/// General_Category Cc, Cf, Zl or Zp.
pub(crate) fn escapes(c: char) -> bool {
    !matches!(c, ' '..='~')
        && matches!(
            c.general_category(),
            GeneralCategory::Control
                | GeneralCategory::Format
                | GeneralCategory::LineSeparator
                | GeneralCategory::ParagraphSeparator
        )
}

/// `text` as the text report writes what a file gives it, as
/// [`Finding`](super::Finding)'s and [`Report`](super::Report)'s `Display`
/// write it: each character of Unicode's General_Category Cc (a control
/// character, C0, DEL and C1), Cf (a format character, a mark, embedding,
/// override or isolate that turns the text's direction among them), Zl or
/// Zp (a line or a paragraph separator) written `\u{..}`, its code point in
/// hex, as Rust's `char::escape_unicode` writes it; every other character
/// as it is, `\` and `"` among them. Borrowed where there's nothing to
/// escape.
///
/// ```
/// use pdf_lint::check::escaped;
///
/// assert_eq!(escaped("A\u{1b}[31mRED"), "A\\u{1b}[31mRED");
/// assert_eq!(escaped("a\r\nb\u{202e}"), "a\\u{d}\\u{a}b\\u{202e}");
/// assert_eq!(escaped("(a\\b \"é\")"), "(a\\b \"é\")");
/// ```
#[must_use]
pub fn escaped(text: &str) -> Cow<'_, str> {
    if !text.contains(escapes) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let _ = Escaping(&mut out).write_str(text);
    Cow::Owned(out)
}

/// A writer that passes what it's written on to the one it holds, as
/// [`escaped`] gives it.
pub(crate) struct Escaping<W>(pub(crate) W);

impl<W: fmt::Write> fmt::Write for Escaping<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut rest = s;
        while let Some((at, c)) = rest.char_indices().find(|&(_, c)| escapes(c)) {
            self.0.write_str(&rest[..at])?;
            write!(self.0, "{}", c.escape_unicode())?;
            rest = &rest[at + c.len_utf8()..];
        }
        self.0.write_str(rest)
    }
}

/// `text` as the text report shows a finding's value and key: whole where
/// it's [`SHOWN`](super::SHOWN) characters or fewer, else its first 79 and
/// `…`, [`SHOWN`](super::SHOWN) in all.
pub(super) fn cut_to_shown(text: &str) -> Cow<'_, str> {
    match text.char_indices().nth(super::SHOWN - 1) {
        Some((cut, _)) if text.chars().count() > super::SHOWN => {
            Cow::Owned(format!("{}…", &text[..cut]))
        }
        _ => Cow::Borrowed(text),
    }
}

/// A word as a finding shows it: its first [`TOKEN`] bytes, read as UTF-8,
/// a byte that isn't read as U+FFFD; and where there are more, `…` after
/// them, a character the cut would split left out before it, as
/// pdf-content-streams' faults show what's written. So a finding never shows
/// half a character the word was written with. A name and a dictionary's
/// key are shown so too, in a value and in a path.
pub(super) fn word(written: &[u8]) -> String {
    let mut shown = String::new();
    push_word(&mut shown, written);
    shown
}

/// [`word`], written at the end of `out`.
pub(super) fn push_word(out: &mut String, written: &[u8]) {
    if written.len() <= TOKEN {
        out.push_str(&String::from_utf8_lossy(written));
        return;
    }
    out.push_str(&String::from_utf8_lossy(&written[..cut(written)]));
    out.push('…');
}

/// Where [`word`] cuts a word of more than [`TOKEN`] bytes: at [`TOKEN`],
/// or before it, where a character written with a byte past it starts.
/// Where the bytes at the cut are no character's, it's at [`TOKEN`], and
/// they're each U+FFFD, as everywhere else.
fn cut(written: &[u8]) -> usize {
    // A character the cut splits ends the first bytes unfinished: what
    // reading them as UTF-8 finds at their end, not a byte that's wrong.
    let last = written[..TOKEN].utf8_chunks().last();
    let Some(open) = last.map(|chunk| chunk.invalid()).filter(|i| !i.is_empty()) else {
        return TOKEN;
    };
    let start = TOKEN - open.len();
    match std::str::from_utf8(&written[start..]) {
        // The character starts there and ends past the cut.
        Ok(_) => start,
        Err(e) if e.valid_up_to() > 0 => start,
        Err(_) => TOKEN,
    }
}

/// A string's bytes as a finding shows them, read as a text string (ISO
/// 32000-2, 7.9.2.2): its first [`TOKEN`] bytes, cut on a whole code unit
/// of its encoding, and `…` after them where there are more. In UTF-16BE,
/// an even number of bytes, a high surrogate whose low one the cut leaves
/// out left out with it; in UTF-8, a whole character, as [`word`] cuts; in
/// PDFDocEncoding, a byte a character.
pub(super) fn string(bytes: &[u8]) -> String {
    if bytes.len() <= TOKEN {
        return text::decode(bytes).text;
    }
    let end = match bytes {
        [0xFE, 0xFF, ..] => utf16_cut(bytes),
        [0xEF, 0xBB, 0xBF, ..] => cut(bytes),
        _ => TOKEN,
    };
    let mut shown = text::decode(&bytes[..end]).text;
    shown.push('…');
    shown
}

/// Where [`string`] cuts a UTF-16BE string of more than [`TOKEN`] bytes, its
/// mark first: after its last whole code unit, or before a high surrogate
/// there whose low one is past the cut.
fn utf16_cut(bytes: &[u8]) -> usize {
    let end = TOKEN & !1;
    let unit = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|u| u16::from_be_bytes([u[0], u[1]]))
    };
    let high = unit(end - 2).is_some_and(|u| (0xD800..0xDC00).contains(&u));
    let low = unit(end).is_some_and(|u| (0xDC00..0xE000).contains(&u));
    match high && low {
        true => end - 2,
        false => end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text report escapes General_Category Cc, Cf, Zl and Zp, each as
    /// `\u{..}`, and leaves every other character as it is: `\`, `"`, a
    /// letter of any script, a combining mark, a space that isn't ASCII's, a
    /// private use character, U+FFFD and an emoji.
    #[test]
    fn the_text_report_escapes_controls_format_characters_and_separators() {
        let escaped_alone = [
            ('\u{0}', "\\u{0}"),
            ('\t', "\\u{9}"),
            ('\n', "\\u{a}"),
            ('\r', "\\u{d}"),
            ('\u{1b}', "\\u{1b}"),
            ('\u{7f}', "\\u{7f}"),
            ('\u{85}', "\\u{85}"),
            ('\u{9b}', "\\u{9b}"),
            ('\u{ad}', "\\u{ad}"),
            ('\u{61c}', "\\u{61c}"),
            ('\u{200b}', "\\u{200b}"),
            ('\u{200e}', "\\u{200e}"),
            ('\u{200f}', "\\u{200f}"),
            ('\u{2028}', "\\u{2028}"),
            ('\u{2029}', "\\u{2029}"),
            ('\u{202a}', "\\u{202a}"),
            ('\u{202e}', "\\u{202e}"),
            ('\u{2066}', "\\u{2066}"),
            ('\u{2069}', "\\u{2069}"),
            ('\u{feff}', "\\u{feff}"),
            ('\u{e0001}', "\\u{e0001}"),
        ];
        for (c, written) in escaped_alone {
            assert!(escapes(c), "{c:?}");
            assert_eq!(escaped(&format!("a{c}b")), format!("a{written}b"));
        }
        for c in [
            ' ', '~', '\\', '"', 'é', 'ß', 'א', 'ก', 'क', '中', '\u{301}', '\u{a0}', '\u{2009}',
            '\u{3000}', '\u{e000}', '\u{fffd}', '🥔', '…',
        ] {
            assert!(!escapes(c), "{c:?}");
        }
        let plain = "(a\\b \"é\" ก) /Name";
        assert!(matches!(escaped(plain), Cow::Borrowed(text) if text == plain));
        // Escaped once is escaped: nothing in it escapes again.
        let once = escaped("\u{1b}[2J\r\n\u{202e}x").into_owned();
        assert_eq!(once, "\\u{1b}[2J\\u{d}\\u{a}\\u{202e}x");
        assert_eq!(escaped(&once), once);
    }

    /// The text report shows a value or a key of more than 80 characters
    /// by its first 79 and `…`, 80 in all, and one of 80 whole.
    #[test]
    fn a_value_or_key_is_shown_in_80_characters() {
        let whole = "é".repeat(80);
        assert_eq!(cut_to_shown(&whole), whole);
        let long = format!("{whole}b");
        assert_eq!(cut_to_shown(&long), format!("{}…", "é".repeat(79)));
    }

    /// A word is written at the end of what's there, as [`word`] gives it:
    /// a name's `/` before it, a path's steps.
    #[test]
    fn a_word_is_written_after_what_is_there() {
        let a = |n: usize| "a".repeat(n);
        let mut out = "/".to_string();
        push_word(&mut out, format!("{}€b", a(79)).as_bytes());
        assert_eq!(out, format!("/{}…", a(79)));
        push_word(&mut out, b"Key");
        assert_eq!(out, format!("/{}…Key", a(79)));
        assert_eq!(word(b"Key"), "Key");
    }

    /// A string past 80 bytes is shown as its first 80 bytes' text and `…`,
    /// cut on a whole code unit: in UTF-16BE, before a surrogate pair the
    /// cut would split, and a lone high surrogate at the cut kept, as the
    /// string has it; in UTF-8 before a character the cut would split; in
    /// PDFDocEncoding at 80. One of 80 bytes or fewer is shown whole.
    #[test]
    fn a_long_string_is_cut_at_a_whole_code_unit() {
        let utf16 = |text: &str| {
            let mut bytes = vec![0xFE, 0xFF];
            bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
            bytes
        };
        let a = |n: usize| "a".repeat(n);
        // 2 bytes of mark and 39 units: a pair at units 38 and 39.
        let split = utf16(&format!("{}😀b", a(38)));
        assert_eq!(string(&split), format!("{}…", a(38)));
        let kept = utf16(&format!("{}😀b", a(37)));
        assert_eq!(string(&kept), format!("{}😀…", a(37)));
        let mut lone = utf16(&a(38));
        lone.extend([0xD8, 0x3D, 0x00, 0x62]);
        assert_eq!(string(&lone), format!("{}\u{FFFD}…", a(38)));
        let whole = utf16(&format!("{}😀", a(37)));
        assert_eq!(string(&whole), format!("{}😀", a(37)));

        let utf8 = |text: &str| [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat();
        let split = utf8(&format!("{}€b", a(76)));
        assert_eq!(string(&split), format!("{}…", a(76)));
        let ends = utf8(&format!("{}€b", a(74)));
        assert_eq!(string(&ends), format!("{}€…", a(74)));

        let pdf_doc = [&a(79).into_bytes()[..], &[0xE9, b'b']].concat();
        assert_eq!(string(&pdf_doc), format!("{}é…", a(79)));
        assert_eq!(string(&pdf_doc[..80]), format!("{}é", a(79)));
    }
}
