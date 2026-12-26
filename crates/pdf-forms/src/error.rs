//! Hard errors returned when reading an interactive form, or writing to one.

use pdf_objects::limits::BudgetExhausted;
use pdf_objects::{ObjectId, Unreadable};

use crate::limits::Cap;

/// Why reading a form, a field, or a widget failed, or why a font couldn't
/// be put in a form's default resources.
///
/// An error of a crate below keeps its name where this crate names its kind:
/// a constant of `pdf-annots` passed is [`Limit`](Self::Limit), the budget
/// run out [`Budget`](Self::Budget), and an object that doesn't read
/// [`Unreadable`](Self::Unreadable). Any other is kept as it is
/// ([`Annots`](Self::Annots), [`Fonts`](Self::Fonts)).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// One of the constants [`Cap`] names was passed.
    #[error("exceeded cap on {0}")]
    Limit(Cap),
    /// What the read reaches or keeps is past what's left of the caller's
    /// budget: a unit of work each field and widget of the tree, each item
    /// of a value, of its options or of its selected indexes, each element of
    /// the form's `/CO` and of a page's `/Annots`, and each action gone
    /// through; and of memory what's kept of them and what a field's font
    /// decompresses to. The XFA's packets spend it too (`xfa`), as their
    /// readers say.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object or stream could not be read for a caller-level reason (locked
    /// encryption, reader cap, detached handle, or I/O failure). Its words and
    /// its `source()` are the resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// An error of `pdf-annots`, reading a widget or, as it wraps one, a
    /// field's actions, of a kind this crate doesn't name: its words and its
    /// `source()` are that error's.
    #[error(transparent)]
    Annots(pdf_annots::Error),
    /// An error of `pdf-fonts`, reading a field's font, of a kind this crate
    /// doesn't name: its words and its `source()` are that error's.
    #[error(transparent)]
    Fonts(pdf_fonts::Error),
    /// The object a font was to be put in the form of, as the document's
    /// catalog, holds no dictionary, or none that reads: none at that number,
    /// another kind of object (a reference to the catalog among them, as the
    /// target is the dictionary's own object), or one the file damaged
    /// ([`default_resources::register`](crate::default_resources::register)).
    #[error("{0} R is no catalog's dictionary")]
    NoCatalog(ObjectId),
}

impl From<pdf_annots::Error> for Error {
    fn from(err: pdf_annots::Error) -> Self {
        match err {
            pdf_annots::Error::Limit(cap) => Self::Limit(Cap::Annots(cap)),
            pdf_annots::Error::Budget(spent) => Self::Budget(spent),
            pdf_annots::Error::Unreadable(u) => Self::Unreadable(u),
            other => Self::Annots(other),
        }
    }
}

impl From<pdf_fonts::Error> for Error {
    fn from(err: pdf_fonts::Error) -> Self {
        match err {
            pdf_fonts::Error::Budget(spent) => Self::Budget(spent),
            pdf_fonts::Error::Unreadable(u) => Self::Unreadable(u),
            other => Self::Fonts(other),
        }
    }
}
