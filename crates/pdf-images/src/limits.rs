//! What decoding an image spends of the call's [`Budget`].
//!
//! Each buffer a decode makes of an image's bytes is one item: the stream as its standard
//! filters leave it, the samples, an alpha channel, the `RGBA8` pixels, a codec's working planes,
//! and what a fax decode holds beside its rows. An item comes to no more than the budget's
//! [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes), past which the image is refused
//! alone ([`Error::TooLarge`]), and is charged to its memory as it's made, past what's left of
//! which the budget runs out ([`Error::Budget`]). What a codec will make is checked to fit before
//! it's decoded, and charged as it's made.

use pdf_objects::Why;
use pdf_objects::limits::{Budget, BudgetExhausted, Refused};

use crate::error::Error;

/// What `bytes` of an item are past: the budget's `stream_bytes`, or what's left of its memory.
pub(crate) fn past(budget: &Budget, bytes: u64) -> Error {
    let max = budget.stream_bytes() as u64;
    if bytes > max {
        Error::TooLarge { bytes, max }
    } else {
        Error::Budget(BudgetExhausted::Memory {
            used: budget.memory_used(),
            requested: usize::try_from(bytes).unwrap_or(usize::MAX),
            limit: budget.memory_limit(),
        })
    }
}

/// What an item asked for within the budget's [`Budget::stream_limit`] and found longer is past:
/// what's left of its memory where that's the less, or as much ([`Budget::past_memory`]), else its
/// `stream_bytes`, a byte more than which it's taken to come to.
pub(crate) fn past_stream(budget: &Budget) -> Error {
    match budget.past_memory() {
        Some(exhausted) => Error::Budget(exhausted),
        None => past(budget, (budget.stream_bytes() as u64).saturating_add(1)),
    }
}

/// What a stream of the image's, asked for within the budget's [`Budget::stream_limit`]
/// ([`limits::decoded`](pdf_objects::limits::decoded)), refused is to the image: past the budget's
/// `stream_bytes` ([`Why::Limit`]), one of its buffers past what one may come to, the image
/// refused alone ([`Error::TooLarge`]); past what's left of its memory, the budget's running out;
/// for any other reason, the reader's, the image's [`Error::Unreadable`].
pub(crate) fn refused(budget: &Budget, refused: Refused) -> Error {
    match refused {
        Refused::Budget(exhausted) => Error::Budget(exhausted),
        Refused::Unreadable(unreadable) if unreadable.why == Why::Limit => {
            past(budget, (budget.stream_bytes() as u64).saturating_add(1))
        }
        Refused::Unreadable(unreadable) => Error::Unreadable(unreadable),
    }
}

/// `bytes` as a `usize`, where they'd fit as one item within what's left of `budget`, without
/// charging them: for what a codec makes once it's run.
pub(crate) fn fits(bytes: u64, budget: &Budget) -> Result<usize, Error> {
    match usize::try_from(bytes) {
        Ok(n) if n <= budget.stream_bytes() && n <= budget.memory_remaining() => Ok(n),
        _ => Err(past(budget, bytes)),
    }
}

/// `bytes` as a `usize`, charged to `budget` as one item: for a buffer about to be made.
pub(crate) fn charge(bytes: u64, budget: &mut Budget) -> Result<usize, Error> {
    let n = fits(bytes, budget)?;
    budget.charge_memory(n)?;
    Ok(n)
}
