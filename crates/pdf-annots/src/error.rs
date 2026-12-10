//! Hard errors returned when reading or flattening annotations.

use pdf_objects::Unreadable;
use pdf_objects::limits::BudgetExhausted;

use crate::limits::Cap;

/// Why reading or resolving annotations, destinations, or actions failed.
///
/// An error of `pdf-semantics` keeps its name where this crate names its
/// kind: a constant passed is [`Limit`](Self::Limit), the budget run out
/// [`Budget`](Self::Budget), and an object that doesn't read
/// [`Unreadable`](Self::Unreadable). Any other is kept as it is
/// ([`Semantics`](Self::Semantics)).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// One of pdf-semantics' constants was passed.
    #[error("exceeded cap on {0}")]
    Limit(Cap),
    /// What the read keeps, or the entries it reads, past what's left of the
    /// caller's budget: a unit of work each entry of a page's `/Annots`, and
    /// what's kept of each annotation in bytes of memory.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object or stream could not be read for a caller-level reason (locked
    /// encryption, reader cap, detached handle, or I/O failure). Its words and
    /// its `source()` are the resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// An error of `pdf-semantics`, reading a destination or an action, of a
    /// kind this crate doesn't name: its words and its `source()` are that
    /// error's. Of [`pdf_semantics::Error`]'s arms this crate makes those of
    /// the two reads it makes alone, `Dest` and `Action`.
    #[error(transparent)]
    Semantics(pdf_semantics::Error),
}

impl From<pdf_semantics::action::Error> for Error {
    fn from(err: pdf_semantics::action::Error) -> Self {
        match err {
            pdf_semantics::action::Error::TooLong => Self::Limit(Cap::ActionChain),
            pdf_semantics::action::Error::Unreadable(u) => Self::Unreadable(u),
            other => Self::Semantics(other.into()),
        }
    }
}

impl From<pdf_semantics::dest::Error> for Error {
    fn from(err: pdf_semantics::dest::Error) -> Self {
        match err {
            pdf_semantics::dest::Error::TooManyDests => Self::Limit(Cap::DestTree),
            pdf_semantics::dest::Error::Budget(spent) => Self::Budget(spent),
            pdf_semantics::dest::Error::Unreadable(u) => Self::Unreadable(u),
            other => Self::Semantics(other.into()),
        }
    }
}
