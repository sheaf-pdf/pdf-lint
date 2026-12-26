//! Non-fatal ISO 32000-2 departures reported while reading signatures.

use std::fmt;

use pdf_objects::ObjectId;

/// Recoverable specification departure reported to a
/// [`pdf_objects::fault::Sink`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fault {
    /// A chain of indirect references met one of its references again: a
    /// loop, which names no object. (A chain longer than pdf-objects' `HOPS`
    /// is an `Unreadable` error, `Why::Capped`.)
    ReferenceLoop,
    /// An indirect object could not be parsed (`Why::Damaged`).
    DamagedObject(ObjectId),
    /// An entry, or an element of one, hasn't the type ISO 32000-2 gives it.
    WrongType {
        /// The entry's key.
        key: &'static str,
    },
    /// An entry has the type ISO 32000-2 gives it and not a value it gives it:
    /// a `/P` past 1 to 3, an `/Action` of none of the three, a right by
    /// another name; or is required and isn't there.
    BadValue {
        /// The entry's key.
        key: &'static str,
    },
    /// An entry is a reference to no object, or to `null`: it's read as
    /// absent (ISO 32000-2, 7.3.10).
    NamesNothing {
        /// The entry's key.
        key: &'static str,
    },
    /// A value in a signature dictionary is a reference, where all of them
    /// are to be direct (ISO 32000-2, 12.8.1): a later update can put another
    /// object at that number and leave the signed bytes as they were.
    NotDirect {
        /// The entry's key.
        key: &'static str,
    },
    /// An entry that says what a signature permits, or what usage rights
    /// grant, is in its dictionary more than once, which leaves its value
    /// undefined (ISO 32000-2, 7.3.7): the signature permits nothing.
    Twice {
        /// The entry's key.
        key: &'static str,
    },
    /// A signature field's `/V`, or an entry of `/Perms`, is there and no
    /// signature dictionary, or one that doesn't read. It's a signature all
    /// the same ([`Signature::dict`](crate::Signature::dict) is none). An
    /// empty string in a `/V` isn't one, and is told as
    /// [`WrongType`](Self::WrongType) alone.
    UnreadableSignature,
    /// The form's `/SigFlags`, or a form that doesn't read, says the file has
    /// signatures, and none was found
    /// ([`Signatures::missing`](crate::Signatures::missing)).
    MissingSignatures,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReferenceLoop => f.write_str("indirect reference loop"),
            Self::DamagedObject(id) => write!(f, "object {id} is damaged"),
            Self::WrongType { key } => write!(f, "a signature's /{key} has an unexpected type"),
            Self::BadValue { key } => write!(f, "a signature's /{key} has no value it may have"),
            Self::NamesNothing { key } => write!(f, "/{key} is a reference to no object"),
            Self::NotDirect { key } => {
                write!(f, "a signature dictionary's /{key} is a reference")
            }
            Self::Twice { key } => {
                write!(f, "a signature's /{key} is there more than once")
            }
            Self::UnreadableSignature => f.write_str("a signature doesn't read"),
            Self::MissingSignatures => {
                f.write_str("the form says the file has signatures, and none was found")
            }
        }
    }
}
