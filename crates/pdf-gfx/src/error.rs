//! Errors returned by content interpretation and re-encoding.

use pdf_objects::limits::BudgetExhausted;
use pdf_objects::{ObjectId, Unreadable};

use crate::limits::Cap;

/// Why an operator in [`encode`](crate::encode) cannot be re-encoded without
/// risking a different parse on read-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unwritable {
    /// A line-moving text operator moved the text line outside finite
    /// fixed-point `f32` representation.
    #[error("text line position exceeded representable fixed-point range")]
    Line,
    /// An inline image declares `/L` or `/Length` unequal to its parsed data
    /// length, so placing new operators after `EI` could shift where an
    /// `/L`-aware reader ends the image.
    #[error("inline image /L disagrees with its parsed data length")]
    InlineLength,
    /// An inline image produced no stream in PDFium
    /// ([`ImageStream::Missing`](pdf_content_streams::ImageStream::Missing)),
    /// or its stream end shifts when written out (for example, when a filter
    /// peeks past `EI` or a Form XObject without `/Resources` is drawn under
    /// conflicting inherited color-space component counts).
    #[error("inline image has no valid stream end")]
    InlineStream,
    /// A `BI` operator begins no inline image because a non-`ID` keyword
    /// appeared where a dictionary key was expected, so rewriting subsequent
    /// operators could turn it into an inline image on read-back.
    #[error("lone BI operator begins no inline image")]
    LoneBi,
}

/// Why [`interpret`](crate::interpret) or [`encode`](crate::encode) stopped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A content stream failed to lex or hit a `pdf-content-streams` cap in
    /// the page (`form: None`) or in a Form XObject (`form: Some(id)`). Its
    /// words say where; why is its `source()`.
    #[error("content stream {} failed to lex", fmt_form(*.form))]
    Content {
        /// The Form XObject stream being read, or `None` for the page's own
        /// content.
        form: Option<ObjectId>,
        /// Underlying `pdf-content-streams` error.
        #[source]
        error: pdf_content_streams::Error,
    },
    /// A Form XObject's stream decodes past the budget's
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes)
    /// ([`Why::Limit`](pdf_objects::Why::Limit)): with larger ones it may be
    /// read. Its words say which form; why is its `source()`. A form whose
    /// stream the file broke is no error: it's gone without
    /// ([`Refused::Unread`](crate::Refused::Unread)).
    #[error("form XObject {form} stream failed to decode")]
    FormStream {
        /// Object ID of the Form XObject.
        form: ObjectId,
        /// Underlying stream decode failure.
        #[source]
        source: Unreadable,
    },
    /// Re-encoding refused a page whose
    /// [`Concat::undecoded`](pdf_content_streams::Concat::undecoded) list is
    /// non-empty, preventing silent loss of undecoded page streams. Why the
    /// stream wasn't decoded is its `source()`.
    #[error("page content has an undecoded stream")]
    PageStream(#[source] Unreadable),
    /// Re-encoding refused content containing an inline image whose byte length
    /// was sized under a color-space cap
    /// ([`InlineImage::capped`](pdf_content_streams::InlineImage::capped)).
    #[error("content {} contains an inline image sized under a color-space cap at byte {}", fmt_form(*.form), .at)]
    CappedInlineImage {
        /// Form XObject containing the capped inline image, or `None` for the
        /// page's own content.
        form: Option<ObjectId>,
        /// Start byte offset of the inline image in that stream.
        at: usize,
    },
    /// Re-encoding refused an operator that cannot be written back safely.
    #[error("{why} at byte {at} in content {}", fmt_form(*.form))]
    Unwritable {
        /// Form XObject containing the operator, or `None` for the page's own
        /// content.
        form: Option<ObjectId>,
        /// Byte offset of the operator in that stream.
        at: usize,
        /// Reason the operator cannot be re-encoded.
        why: Unwritable,
    },
    /// Saved graphics states or open marked-content sequences passed their
    /// constant ([`STATES`](crate::STATES), [`MARKED`](crate::MARKED)).
    #[error("exceeded cap on {0}")]
    Limit(Cap),
    /// The call's budget ran out: its work, on operators, glyphs, path
    /// segments and content interpreted, or its memory, on what's decompressed
    /// and held (as [`interpret`](crate::interpret) says). The caller's budget
    /// running out, never the content's fault, so that with more it may be
    /// read.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// Placed coordinates or matrix products overflowed finite `f32` geometry.
    #[error("placed geometry exceeded finite f32 range")]
    NotFinite,
    /// An object or stream could not be read for a caller-level reason (locked
    /// encryption, reader cap, detached handle, or I/O failure): the
    /// `Unreadable`, its words and its `source()`.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// pdf-fonts stopped reading a font, or drawing its glyphs, for a reason
    /// it names beside its budget running out ([`Error::Budget`]) and what
    /// doesn't read ([`Error::Unreadable`]), which are given as those: its
    /// error, its words and its `source()`. pdf-fonts names no other today.
    #[error(transparent)]
    Font(pdf_fonts::Error),
}

fn fmt_form(form: Option<ObjectId>) -> String {
    match form {
        Some(id) => format!("of form {id}"),
        None => "of page".to_string(),
    }
}
