//! A name from the file, as a message quotes it ([`quote`]).

use std::fmt;

/// The most of a name's bytes a message quotes: 40.
const MAX_BYTES: usize = 40;

/// `bytes`, a name from the file, as a message quotes it ([`Quoted`]).
pub(crate) fn quote(bytes: &[u8]) -> Quoted<'_> {
    Quoted(bytes)
}

/// A name from the file as a message quotes it: its first 40 bytes, cut
/// before a character they would split, with `…` after them where there's
/// more; a byte that isn't UTF-8 as U+FFFD; and escaped as Rust's `{:?}`
/// escapes a `str`, without its quotation marks, so that no control,
/// format or direction-changing character reaches a message, and `"` and
/// `\` are escaped.
///
/// It's pdf-objects' `fault::quote`, which the family's other crates quote
/// a file through, written again: pdf-crypt takes no crate of the family,
/// pdf-objects among them, so that any reader can take it alone.
/// pdf-structure, which takes both, has a test that holds the two to the
/// same words.
pub(crate) struct Quoted<'a>(&'a [u8]);

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cut = self.0.len() > MAX_BYTES;
        let shown = match cut {
            true => &self.0[..boundary(self.0, MAX_BYTES)],
            false => self.0,
        };
        let escaped = format!("{:?}", String::from_utf8_lossy(shown));
        f.write_str(&escaped[1..escaped.len() - 1])?;
        if cut {
            f.write_str("…")?;
        }
        Ok(())
    }
}

/// Where `bytes`, longer than `max`, are cut: at `max`, or before the
/// character that starts below it and ends past it. Bytes that aren't
/// UTF-8 at the cut stay below it, to be read as U+FFFD.
fn boundary(bytes: &[u8], max: usize) -> usize {
    let Some(open) = bytes[..max]
        .utf8_chunks()
        .last()
        .map(|chunk| chunk.invalid())
        .filter(|invalid| !invalid.is_empty())
    else {
        return max;
    };
    let start = max - open.len();
    match std::str::from_utf8(&bytes[start..]) {
        Ok(_) => start,
        Err(e) if e.valid_up_to() > 0 => start,
        Err(_) => max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name is quoted as it's written where `{:?}` writes it so; the
    /// rest escaped, a byte that isn't UTF-8 as U+FFFD; and past 40 bytes
    /// cut before the character it would split, `…` after it.
    #[test]
    fn a_name_is_quoted_escaped_and_cut_at_a_character() {
        let said = |bytes: &[u8]| quote(bytes).to_string();
        assert_eq!(said(b"Adobe.PubSec"), "Adobe.PubSec");
        assert_eq!(said(b""), "");
        assert_eq!(said("Éclair日本".as_bytes()), "Éclair日本");
        assert_eq!(said(b"a\"b\\c"), r#"a\"b\\c"#);
        assert_eq!(said(b"\x1b[2J\r\n\t"), r"\u{1b}[2J\r\n\t");
        assert_eq!(said("a\u{202E}b".as_bytes()), r"a\u{202e}b");
        assert_eq!(said(b"Odd\xff"), "Odd\u{FFFD}");
        // 40 bytes whole; 41 cut at 40.
        let forty = "n".repeat(40);
        assert_eq!(said(forty.as_bytes()), forty);
        assert_eq!(said(format!("{forty}m").as_bytes()), format!("{forty}…"));
        // é across the 40th byte: cut before it.
        let across = format!("{}é and on", "n".repeat(39));
        assert_eq!(said(across.as_bytes()), format!("{}…", "n".repeat(39)));
        // A byte that isn't UTF-8 at the cut stays, as U+FFFD.
        let broken = [&[b'n'; 39][..], b"\xff\xff"].concat();
        assert_eq!(said(&broken), format!("{}\u{FFFD}…", "n".repeat(39)));
        // A character's first bytes at the cut, the data ending inside it.
        let short = [&[b'n'; 39][..], b"\xe2\x82"].concat();
        assert_eq!(said(&short), format!("{}\u{FFFD}…", "n".repeat(39)));
    }
}
