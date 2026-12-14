//! Why a font isn't read.

use pdf_objects::Unreadable;
use pdf_objects::limits::BudgetExhausted;

/// What stops a font being read. What's wrong with its dictionary never does:
/// what can't be read of that is guessed, and said ([`FontApprox`](crate::FontApprox)).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// What its streams decompress to, drawing its glyphs costs, or a CFF program's
    /// keys keep, is past what's left of the memory of the budget it's read within:
    /// the caller's budget running out, never the font's fault, so that read within
    /// more it may read. A stream asked for past what's left is told as at least a
    /// byte more than that.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object or a stream a font reads doesn't read, for a reason that isn't
    /// the font's: anything but [`Why::Damaged`](pdf_objects::Why::Damaged), which is
    /// an object that isn't there or a stream whose decode fails before it gives a
    /// byte, and [`Why::Filter`](pdf_objects::Why::Filter), a stream whose filters the
    /// reader doesn't decode, each read as none. An object in an object stream through
    /// such filters, which is `Why::Filter` too, a locked file, a source that failed or
    /// a cap met, an object or a stream past a cap of what gives it, its reading's
    /// bounds ([`Why::Bounds`](pdf_objects::Why::Bounds)) or a constant
    /// ([`Why::Capped`](pdf_objects::Why::Capped)), or a stream past the budget's
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes) on its own
    /// ([`Why::Limit`](pdf_objects::Why::Limit)), is the caller's to know, not a font
    /// with no widths. It's the first that didn't read, and the whole answer: nothing
    /// is told to the sink after it, and no stream after it is decoded.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}
