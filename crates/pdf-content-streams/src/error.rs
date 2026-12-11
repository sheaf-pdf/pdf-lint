//! What stops content being read: what's wrong, and where.

/// Content that can't be read: what's wrong, and where it starts, an
/// offset into the bytes read. Read from a page's streams joined, it's
/// into the joined bytes, which [`Concat::pos`](crate::Concat::pos) maps
/// back to a stream and a place in it.
///
/// Exhaustive on purpose: a place and a kind are the whole of it, taken
/// apart by its fields, and what more there is to say joins [`ErrorKind`],
/// which is `#[non_exhaustive]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{kind} at byte {at}")]
pub struct Error {
    /// Where what's wrong starts: a string's, an array's or a
    /// dictionary's first byte, an inline image's `BI`, or the first
    /// operand past the cap; and in marked content
    /// ([`marked`](fn@crate::marked)), an `EMC` that ends none, a `BMC` or
    /// `BDC` past a cap, or the first operand of the first range still
    /// open at the end.
    pub at: usize,
    /// What's wrong.
    pub kind: ErrorKind,
}

/// What's wrong with content that can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A literal string whose `)` never comes.
    #[error("a string that doesn't end")]
    String,
    /// A hex string whose `>` never comes.
    #[error("a hex string that doesn't end")]
    HexString,
    /// An array whose `]` never comes.
    #[error("an array that doesn't end")]
    Array,
    /// A dictionary whose `>>` never comes.
    #[error("a dictionary that doesn't end")]
    Dict,
    /// An inline image whose `ID`, data or `EI` never comes: its
    /// dictionary doesn't end, its data runs past the content, or no `EI`
    /// follows it.
    #[error("an inline image that doesn't end")]
    InlineImage,
    /// Arrays and dictionaries, or marked content, nested past
    /// [`DEPTH`](crate::DEPTH); or arrays and dictionaries
    /// nested deeper than PDFium reads ([`tokens`](fn@crate::tokens)), where
    /// it's the innermost's first byte.
    #[error("arrays, dictionaries or marked content nested too deep")]
    Depth,
    /// More operands before an operator than
    /// [`OPERANDS`](crate::OPERANDS).
    #[error("too many operands for one operator")]
    Operands,
    /// An inline image's data past the budget's
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes).
    #[error("an inline image too large")]
    InlineImageSize,
    /// Finding inline images' data's ends past what's left of the
    /// reading's budget's work
    /// ([`Tokens`](crate::Tokens)): decoding an image's data, or reading in
    /// vain past its end, or both.
    #[error("too much read to find inline images' ends")]
    ImageEnds,
    /// Marked content, `BMC` or `BDC`, that no `EMC` ends.
    #[error("marked content that doesn't end")]
    Marked,
    /// An `EMC` with no marked content open to end.
    #[error("an EMC that ends no marked content")]
    Emc,
    /// Marked content holding more than what's left of the budget's memory
    /// lets it hold ([`MarkedNest::step`](crate::MarkedNest::step)): its
    /// ranges, and the values of the property lists written in it.
    #[error("too much marked content")]
    MarkedSize,
}

crate::kinds::kinds! {
    ErrorKind {
        String => "string",
        HexString => "hex-string",
        Array => "array",
        Dict => "dict",
        InlineImage => "inline-image",
        Depth => "depth",
        Operands => "operands",
        InlineImageSize => "inline-image-size",
        ImageEnds => "image-ends",
        Marked => "marked",
        Emc => "emc",
        MarkedSize => "marked-size",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind's name is its variant's in kebab case, and no two are
    /// alike.
    #[test]
    fn each_kind_is_named_as_its_variant() {
        crate::kinds::assert_named(ErrorKind::ALL, ErrorKind::name);
        assert_eq!(ErrorKind::ALL.len(), 12);
        assert_eq!(ErrorKind::InlineImageSize.name(), "inline-image-size");
    }
}
