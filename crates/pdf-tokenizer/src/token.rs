//! A token: what kind it is, whether it closed, where it starts, and the
//! bytes it was written as.

use core::fmt::{self, Write as _};
use core::ops::Range;

/// What a token is. The kinds are lexical only: `obj`, `R`, `true` and
/// `stream` are all [`Kind::Keyword`], and `3 0 R` is three tokens with
/// spaces between them.
///
/// A kind is only a tag, one byte (`#[repr(u8)]`), so a table can be
/// indexed by it (`kind as usize`). Every token's bytes are in
/// [`Token::bytes`], whatever its kind, [`Kind::Junk`] included; whether a
/// string closed is in [`Token::closed`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A run of white-space bytes: by PDFium's rules, 0x80 and 0xFF among
    /// them ([`Rules`](crate::Rules)). From the iterator, a maximal run: the
    /// byte after it isn't white-space. From [`eol`](crate::Tokenizer::eol)
    /// one end of line, and from [`space_byte`](crate::Tokenizer::space_byte)
    /// one byte, whatever comes after.
    Space,
    /// `%` and what follows it, up to but not including an end of line.
    Comment,
    /// A run of regular bytes that is an integer: digits, with an optional
    /// sign (`17`, `+17`, `-98`). It may be too large for any integer type.
    /// By PDFium's rules, any run of digits and signs (`--5`, `5-3`, `+`).
    Integer,
    /// A run of regular bytes that is a real: digits and one point, with an
    /// optional sign (`34.5`, `-.002`, `4.`). By PDFium's rules, any run of
    /// digits, signs and points with a point among them (`1.2.3`, `.`).
    Real,
    /// `/` and the regular bytes after it, `#xx` escapes as written. `/`
    /// alone is the empty name.
    Name,
    /// A literal string, `(` to the `)` that balances it, escapes as
    /// written (ISO 32000-2, 7.3.4.2). It's unclosed ([`Token::closed`]
    /// false) when the input ends first, and then runs to the end of the
    /// input.
    LiteralString,
    /// A hexadecimal string, `<` to `>` (ISO 32000-2, 7.3.4.3). It's
    /// unclosed ([`Token::closed`] false) when a byte that is neither a hex
    /// digit nor white-space comes before `>`, and then ends before that
    /// byte, or when the input ends first. By PDFium's rules it runs to its
    /// `>` over any byte, and is unclosed only when the input ends first.
    HexString,
    /// `[`.
    ArrayOpen,
    /// `]`.
    ArrayClose,
    /// `<<`.
    DictOpen,
    /// `>>`.
    DictClose,
    /// `{`, which PostScript calculator functions use.
    BraceOpen,
    /// `}`.
    BraceClose,
    /// Any other run of regular bytes: `obj`, `R`, `true`, `null`,
    /// `stream`, a content stream's operators, `1e5`, and bytes that are no
    /// syntax at all.
    Keyword,
    /// A `)` with no string open, or a `>` that isn't part of `>>`.
    Junk,
    /// Bytes a caller measured as a stream's or an inline image's data, with
    /// [`Tokenizer::data`](crate::Tokenizer::data) or
    /// [`Tokenizer::data_until`](crate::Tokenizer::data_until). The iterator
    /// never yields it: it's a kind so that a `Vec<Token>` can hold a whole
    /// file, its streams' data included, and the tokens still join back
    /// into it.
    Data,
}

impl Kind {
    /// Every kind, in the order of their discriminants: `ALL[kind as usize]`
    /// is `kind`. So a table with an entry a kind is `[T; Kind::ALL.len()]`,
    /// indexed by `kind as usize`.
    pub const ALL: &[Kind] = &[
        Kind::Space,
        Kind::Comment,
        Kind::Integer,
        Kind::Real,
        Kind::Name,
        Kind::LiteralString,
        Kind::HexString,
        Kind::ArrayOpen,
        Kind::ArrayClose,
        Kind::DictOpen,
        Kind::DictClose,
        Kind::BraceOpen,
        Kind::BraceClose,
        Kind::Keyword,
        Kind::Junk,
        Kind::Data,
    ];
}

/// A token: its kind, whether it closed, where it starts, and its bytes as
/// written.
///
/// Its `Debug` output is bounded: [`Kind::Data`] prints its byte length rather
/// than stream contents, and every other kind prints up to its first 64 bytes
/// escaped as `b"..."` followed by `...(N bytes)`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Token<'a> {
    /// What it is.
    pub kind: Kind,
    /// Whether it's whole: false only for a literal or hexadecimal string
    /// whose closing delimiter didn't come, which then runs to where its
    /// kind says ([`Kind::LiteralString`], [`Kind::HexString`]). Every
    /// other token is closed.
    pub closed: bool,
    /// The offset of its first byte in the input.
    pub start: usize,
    /// Its bytes as written: a slice of the input.
    pub bytes: &'a [u8],
}

impl Token<'_> {
    /// The offset just past its last byte.
    #[inline]
    #[must_use]
    pub const fn end(&self) -> usize {
        self.start + self.bytes.len()
    }

    /// Where it is in the input.
    #[inline]
    #[must_use]
    pub const fn range(&self) -> Range<usize> {
        self.start..self.end()
    }

    /// Whether it's the keyword `word`: a [`Kind::Keyword`] whose bytes are
    /// `word`, as `obj`, `R`, `endstream` and a content stream's operators
    /// are. A token of any other kind isn't, whatever its bytes.
    #[inline]
    #[must_use]
    pub fn is_keyword(&self, word: &[u8]) -> bool {
        self.kind == Kind::Keyword && self.bytes == word
    }
}

impl fmt::Debug for Token<'_> {
    /// Bounded output: prints [`Kind::Data`] as a byte length (stream payloads
    /// have no bound) and any other kind escaped up to its first 64 bytes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Token");
        s.field("kind", &self.kind)
            .field("closed", &self.closed)
            .field("start", &self.start);
        match self.kind {
            Kind::Data => s.field("bytes", &format_args!("{} bytes", self.bytes.len())),
            _ => s.field("bytes", &CappedBytes(self.bytes)),
        };
        s.finish()
    }
}

/// First 64 bytes of a token's slice formatted as `b"..."` with ASCII escapes,
/// followed by `...(N bytes)` when truncated.
struct CappedBytes<'a>(&'a [u8]);

impl fmt::Debug for CappedBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("b\"")?;
        let shown = self.0.len().min(64);
        for &b in &self.0[..shown] {
            for esc in core::ascii::escape_default(b) {
                f.write_char(char::from(esc))?;
            }
        }
        f.write_str("\"")?;
        if self.0.len() > shown {
            write!(f, "...({} bytes)", self.0.len())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use core::mem::size_of;
    use core::ops::Range;
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::{Kind, Token};
    use crate::{Tokenizer, decode};

    /// A kind is one byte, so a table can be indexed by it, and a token is
    /// four words: the kind and `closed` share the first.
    #[test]
    fn a_kind_is_one_byte_and_a_token_four_words() {
        assert_eq!(size_of::<Kind>(), 1);
        assert_eq!(size_of::<Token<'_>>(), 4 * size_of::<usize>());
        assert_eq!(Kind::Space as usize, 0);
        assert_eq!(Kind::Data as usize, 15);
    }

    /// Where a token ends, and its range, are known at compile time.
    #[test]
    fn a_tokens_end_and_range_are_known_at_compile_time() {
        const TOKEN: Token<'static> = Token {
            kind: Kind::Keyword,
            closed: true,
            start: 2,
            bytes: b"obj",
        };
        const END: usize = TOKEN.end();
        const RANGE: Range<usize> = TOKEN.range();
        assert_eq!((END, RANGE), (5, 2..5));
    }

    /// `Kind::ALL` is every kind, each at the index of its discriminant, so
    /// a table indexed by `kind as usize` has an entry a kind; `Data`, the
    /// last variant, is its last.
    #[test]
    fn all_lists_every_kind_in_order() {
        for (i, &kind) in Kind::ALL.iter().enumerate() {
            assert_eq!(kind as usize, i, "{kind:?}");
        }
        assert_eq!(Kind::ALL.last(), Some(&Kind::Data));
    }

    /// A token is the keyword `word` by its kind and its bytes together: not
    /// a token of any other kind with the same bytes, and not a keyword of
    /// other bytes, a prefix or an extension of `word` included.
    #[test]
    fn a_keyword_is_its_kind_and_its_bytes_together() {
        for &kind in Kind::ALL {
            let token = Token {
                kind,
                closed: true,
                start: 0,
                bytes: b"obj",
            };
            assert_eq!(token.is_keyword(b"obj"), kind == Kind::Keyword, "{kind:?}");
            assert!(!token.is_keyword(b"ob"), "{kind:?}");
            assert!(!token.is_keyword(b"objx"), "{kind:?}");
            assert!(!token.is_keyword(b""), "{kind:?}");
        }
        // From the tokenizer: the keyword among a name, a string and junk of
        // the same bytes.
        let input = b"1 0 obj /obj (obj) obj) objx";
        let words: Vec<_> = Tokenizer::new(input)
            .filter(|t| t.is_keyword(b"obj"))
            .map(|t| t.start)
            .collect();
        assert_eq!(words, [4, 19]);
        assert_eq!(
            Tokenizer::new(b"endobj")
                .next()
                .map(|t| t.is_keyword(b"obj")),
            Some(false)
        );
    }

    /// `Token`'s `Debug` prints escaped bytes up to 64 bytes and prints
    /// `Kind::Data` as a byte length; every public tokenizer/decoder view stays
    /// within a small size bound on large inputs.
    #[test]
    fn debug_output_is_bounded_and_hides_stream_data() {
        let kw = Token {
            kind: Kind::Keyword,
            closed: true,
            start: 4,
            bytes: b"obj",
        };
        assert_eq!(
            format!("{kw:?}"),
            r#"Token { kind: Keyword, closed: true, start: 4, bytes: b"obj" }"#
        );

        let esc = Token {
            kind: Kind::LiteralString,
            closed: true,
            start: 0,
            bytes: b"(\x1b\r\n\0)",
        };
        let esc_dbg = format!("{esc:?}");
        assert!(esc_dbg.contains(r#"b"(\x1b\r\n\x00)""#), "{esc_dbg}");
        assert!(!esc_dbg.contains('\x1b') && !esc_dbg.contains('\n'));

        let long_str = vec![b'A'; 4096];
        let long_tok = Token {
            kind: Kind::LiteralString,
            closed: false,
            start: 0,
            bytes: &long_str,
        };
        let long_dbg = format!("{long_tok:?}");
        assert!(long_dbg.len() < 200, "{long_dbg}");
        assert!(long_dbg.contains("...(4096 bytes)"), "{long_dbg}");

        let mut payload = vec![b'X'; 8192];
        payload[100..124].copy_from_slice(b"STREAM_MARKER_DO_NOT_LOG");
        let data_tok = Token {
            kind: Kind::Data,
            closed: true,
            start: 12,
            bytes: &payload,
        };
        let data_dbg = format!("{data_tok:?}");
        assert_eq!(
            data_dbg,
            "Token { kind: Data, closed: true, start: 12, bytes: 8192 bytes }"
        );
        assert!(!data_dbg.contains("STREAM_MARKER_DO_NOT_LOG"));

        let tokenizer = Tokenizer::new(&payload);
        let pieces = decode::literal(&payload);
        let bytes = decode::literal(&payload).bytes();
        let pdfium_bytes = decode::pdfium::literal(&payload);
        for dbg in [
            format!("{tokenizer:?}"),
            format!("{pieces:?}"),
            format!("{bytes:?}"),
            format!("{pdfium_bytes:?}"),
        ] {
            assert!(dbg.len() < 256, "{dbg}");
            assert!(!dbg.contains("STREAM_MARKER_DO_NOT_LOG"), "{dbg}");
        }
    }
}
