//! What a page's interpretation spends, and the nestings it stops at.
//!
//! [`interpret`](crate::interpret), [`encode`](fn@crate::encode) and
//! [`TextPage::extract`](crate::TextPage) spend the call's
//! [`Budget`](pdf_objects::limits::Budget), across the page's content and every
//! form it draws, so that a fan-out of forms (`Do` drawing `Do`) or a font that
//! decompresses to a bomb ends within what the caller gave:
//!
//! - of its work, a unit each operator, each glyph placed and each path segment
//!   painted or clipped, and a unit each
//!   [`WORK_BYTES`](pdf_objects::limits::WORK_BYTES) of content interpreted, a
//!   form's content charged again each time it's drawn;
//! - of its memory, in bytes, what it holds while it runs, the page's content
//!   and each form's stream the first time it's drawn, given back as it
//!   returns, each font's streams and glyph outlines (pdf-fonts'), and
//!   the path segments held at once, the path being built and the clip, charged
//!   as they reach a new peak; and what the call keeps, charged as it's kept,
//!   however few bytes of content drew it: each glyph's box held for a clip of
//!   text, the note of each glyph whose outline is charged, what
//!   [`encode`](fn@crate::encode) writes, and each glyph, character and line a
//!   text page lays out, as a visitor of [`interpret`](crate::interpret)
//!   charges what it keeps through [`Event::budget`](crate::Event::budget);
//! - and what reading the content and its resources spends, as
//!   pdf-content-streams' lexing and its color spaces' sizing do.
//!
//! Running out of either is [`Error::Budget`](crate::Error::Budget). A form's
//! stream past the budget's
//! [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes) is refused alone,
//! as [`Error::FormStream`](crate::Error::FormStream) with
//! [`Why::Limit`](pdf_objects::Why::Limit). One the file broke is gone without
//! instead ([`Refused::Unread`](crate::Refused::Unread)).
//!
//! What nests stops at a constant: a form drawn
//! [`FORM_DEPTH`](pdf_content_streams::FORM_DEPTH) deep, PDFium's, is refused
//! ([`Refused::Depth`](crate::Refused::Depth)), and saved graphics states and
//! open marked-content sequences stop at [`STATES`] and [`MARKED`]
//! ([`Error::Limit`](crate::Error::Limit)).

/// The most `q` saves active at once within one content stream: past it,
/// [`Error::Limit`](crate::Error::Limit) with [`Cap::States`]. A number of ours
/// (kind 4, as [`pdf_objects::limits`] has the kinds); real content nests a
/// few.
pub const STATES: usize = 256;

/// The most marked-content sequences (`BMC`/`BDC`) open at once across the page
/// and the forms drawn inside them: past it,
/// [`Error::Limit`](crate::Error::Limit) with [`Cap::Marked`]. A number of ours
/// (kind 4); real content nests a few.
pub const MARKED: usize = 256;

/// Which constant ended an interpretation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cap {
    /// `q` saves active at once passed [`STATES`].
    States,
    /// Open `BMC`/`BDC` sequences passed [`MARKED`].
    Marked,
}

impl std::fmt::Display for Cap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Cap::States => f.write_str("saved graphics states"),
            Cap::Marked => f.write_str("nested marked-content sequences"),
        }
    }
}
