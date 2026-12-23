//! Hard errors returned when reading, writing or flattening annotations.

use pdf_objects::limits::BudgetExhausted;
use pdf_objects::{ObjectId, Unreadable, Why};

use crate::limits::Cap;

/// Why reading or resolving annotations, destinations, or actions failed, or
/// why a plan couldn't be written into a store.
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
    /// An error of `pdf-semantics`, reading a destination, an action, or what
    /// a page inherits up its `/Parent`s, of a kind this crate doesn't name:
    /// its words and its `source()` are that error's. Of
    /// [`pdf_semantics::Error`]'s arms this crate makes those of the three
    /// reads it makes alone, `Dest`, `Action` and `Pages`.
    #[error(transparent)]
    Semantics(pdf_semantics::Error),
    /// The object a plan was to be written into as a page holds no
    /// dictionary, or none that reads: none at that number, another kind of
    /// object (a reference to a page's among them, as the target is the
    /// dictionary's own object), or one the file damaged
    /// ([`BuiltAnnot::apply`](crate::BuiltAnnot::apply),
    /// [`FlattenPlan::apply`](crate::FlattenPlan::apply)).
    #[error("{0} R is no page's dictionary")]
    NoPage(ObjectId),
}

impl Error {
    /// Whether it's of the one annotation it was met reading, which the rest
    /// of a page is read without: a constant passed, or an object that
    /// doesn't read for one of the reasons named here, the reading's own
    /// bounds among them, which cut one object off and leave the others. A
    /// password and the byte source, which any other object would meet too,
    /// are the call's, as is the budget run out, and so is any reason added
    /// since, which nothing here says is an annotation's own.
    pub(crate) const fn is_one_annotation_s(&self) -> bool {
        match self {
            Self::Limit(_) => true,
            Self::Unreadable(unreadable) => matches!(
                unreadable.why,
                Why::Damaged | Why::Limit | Why::Bounds | Why::Capped | Why::Filter | Why::Detached
            ),
            _ => false,
        }
    }
}

impl From<pdf_semantics::action::Error> for Error {
    fn from(err: pdf_semantics::action::Error) -> Self {
        match err {
            pdf_semantics::action::Error::TooLong => Self::Limit(Cap::ActionChain),
            pdf_semantics::action::Error::Budget(spent) => Self::Budget(spent),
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

impl From<pdf_semantics::pages::Error> for Error {
    fn from(err: pdf_semantics::pages::Error) -> Self {
        match err {
            pdf_semantics::pages::Error::TooDeep => Self::Limit(Cap::PageDepth),
            pdf_semantics::pages::Error::Unreadable(u) => Self::Unreadable(u),
            other => Self::Semantics(other.into()),
        }
    }
}
