//! Hard errors returned when rasterization cannot proceed.

use pdf_objects::Unreadable;
use pdf_objects::limits::BudgetExhausted;

use crate::limits::LimitKind;

/// Hard failure returned by [`crate::Renderer`], [`crate::render_page`],
/// [`crate::render_page_with`], [`crate::render_content`], [`crate::Pixmap`], or
/// [`crate::Viewport::resolve`].
///
/// An error of a crate below is that error: its words and its `source()`
/// are the error's it holds, so pdf-objects' `chain` writes each cause once.
/// It's kept whole, under an arm named for its crate, as pdfs' error keeps
/// each crate's: what pdf-gfx, pdf-annots or pdf-forms say of the budget,
/// or of an object that doesn't read, is in that crate's error
/// ([`Error::Gfx`] with [`pdf_gfx::Error::Budget`] or
/// [`pdf_gfx::Error::Unreadable`]), and this crate's own [`Error::Budget`]
/// and [`Error::Unreadable`] are what the render reads and spends itself.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An object or stream the render can't go without didn't read, as the
    /// resolver says why ([`Why`](pdf_objects::Why)): for a reason that's the
    /// caller's or the reader's own (past the reading's bounds or a constant
    /// cap, behind a password, bytes the source didn't give, a detached
    /// handle), an object in an object stream through a filter the reader
    /// doesn't take, or a pattern, soft mask or appearance whose data is
    /// past the budget's `stream_bytes`, or a page's content whose streams
    /// join past it, which names the stream the join stopped at (a Type 3
    /// glyph's is pdf-gfx's, [`Error::Gfx`]). Stream data the file broke, or
    /// through a filter the reader doesn't take, is gone without, told as a
    /// fault, as is a page's content stream whose own object is in an object
    /// stream through one, and an image, a mesh or an output intent's profile
    /// past `stream_bytes`. Its words and its `source()` are the resolver's, or
    /// the render's own where it's the render that stopped at the limit.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// Requested viewport dimensions, DPI, or tile bounds were invalid (e.g.
    /// zero width/height, non-finite DPI, or singular matrix).
    #[error("invalid viewport: {0}")]
    InvalidViewport(&'static str),
    /// Caller-supplied pixel buffer length did not match `width * height * 4`.
    #[error("pixmap buffer length {actual} does not match expected {expected} bytes")]
    BufferLength {
        /// Actual byte slice length supplied.
        actual: usize,
        /// Expected `width * height * 4` byte length.
        expected: usize,
    },
    /// A constant the render stops at ([`crate::MAX_PIXELS`],
    /// [`crate::LAYER_DEPTH`], or a side past what the engine draws).
    #[error("rasterization exceeded resource limit: {0}")]
    Limit(LimitKind),
    /// The render's budget ran out on what the rasterizer spends itself: the
    /// streams it decodes, its offscreen layers, pattern cells and shadings,
    /// the outlines of the text it draws, and each nested content stream.
    /// What the crates it calls spend of the same budget runs out as their
    /// errors say (such as [`Error::Gfx`] with [`pdf_gfx::Error::Budget`]).
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// Rasterization was cooperatively aborted via [`crate::RenderOpts::stop`].
    #[error("rasterization cancelled")]
    Cancelled,
    /// Page-tree inspection failed (pdf-semantics').
    #[error(transparent)]
    Pages(#[from] pdf_semantics::pages::Error),
    /// The document's layers didn't read, or whether something is on one that's
    /// shown couldn't be told (pdf-semantics').
    #[error(transparent)]
    OptionalContent(#[from] pdf_semantics::ocg::Error),
    /// Content-stream or Form XObject interpretation failed (pdf-gfx's).
    #[error(transparent)]
    Gfx(#[from] pdf_gfx::Error),
    /// Annotation reading failed due to an unreadable object or hard cap
    /// (pdf-annots').
    #[error(transparent)]
    Annot(#[from] pdf_annots::Error),
    /// Form tree reading failed due to an unreadable object or hard cap
    /// (pdf-forms').
    #[error(transparent)]
    Form(#[from] pdf_forms::Error),
    /// Internal software rasterizer panicked inside a `catch_unwind` guard.
    #[error("internal 2D rasterizer error")]
    RasterizerPanic,
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use pdf_objects::{ObjectId, Why, chain};

    use super::*;

    /// An error of a crate below is that error: its words, once, and its
    /// `source()`, so its chain is the one it holds.
    #[test]
    fn an_error_of_a_crate_below_is_that_error() {
        let id = ObjectId::new(7, 0);
        let unreadable = Unreadable::new(id, Why::Locked, "7 0 R takes a password");
        let form = pdf_gfx::Error::FormStream {
            form: id,
            source: unreadable.clone(),
        };
        let held: [(Error, &dyn std::error::Error); 5] = [
            (Error::from(unreadable.clone()), &unreadable),
            (Error::from(form.clone()), &form),
            (
                Error::from(pdf_semantics::pages::Error::Unreadable(unreadable.clone())),
                &unreadable,
            ),
            (
                Error::from(pdf_annots::Error::Unreadable(unreadable.clone())),
                &unreadable,
            ),
            (
                Error::from(pdf_forms::Error::Unreadable(unreadable.clone())),
                &unreadable,
            ),
        ];
        for (error, inner) in &held {
            assert_eq!(error.to_string(), inner.to_string());
            assert_eq!(chain(error).to_string(), chain(*inner).to_string());
            assert_eq!(
                error.source().map(ToString::to_string),
                inner.source().map(ToString::to_string)
            );
        }
        assert_eq!(
            chain(&held[1].0).to_string(),
            "form XObject 7 0 stream failed to decode: 7 0 R takes a password"
        );
    }
}
