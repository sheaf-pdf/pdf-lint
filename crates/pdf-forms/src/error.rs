//! Hard errors returned when reading an interactive form.

use pdf_objects::limits::BudgetExhausted;
use pdf_objects::{ObjectId, Unreadable, Why};

use crate::limits::Cap;

/// Why reading a form, a field, or a widget failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// One of `pdf-annots`' constants was passed while a widget was read.
    #[error("exceeded cap on {0}")]
    Limit(Cap),
    /// What the read reaches or keeps is past what's left of the caller's
    /// budget: a unit of work each field and widget of the tree and each item
    /// of a value, of its options or of its selected indexes, and of memory
    /// what's kept of them and what a field's font decompresses to.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object or stream could not be read for a caller-level reason (locked
    /// encryption, reader cap, detached handle, or I/O failure).
    #[error("{0}")]
    Unreadable(#[from] Unreadable),
}

impl From<pdf_annots::Error> for Error {
    fn from(err: pdf_annots::Error) -> Self {
        match err {
            pdf_annots::Error::Limit(cap) => Self::Limit(Cap::Annots(cap)),
            pdf_annots::Error::Budget(spent) => Self::Budget(spent),
            pdf_annots::Error::Unreadable(u) => Self::Unreadable(u),
            // `pdf_annots::Error` is non-exhaustive: a kind added later is a cap
            // or a read failure this crate can't name yet.
            other => Self::unnamed(&other),
        }
    }
}

impl Error {
    /// An error of a crate below this one of a kind added after this crate was
    /// written, which it can't name: told as a read that a cap stopped
    /// ([`Why::Capped`]), with what the error says, and each of its sources
    /// ([`chain`](pdf_objects::chain)).
    pub(crate) fn unnamed(error: &dyn std::error::Error) -> Error {
        Error::Unreadable(Unreadable::new(
            ObjectId::new(0, 0),
            Why::Capped,
            pdf_objects::chain(error).to_string(),
        ))
    }
}
