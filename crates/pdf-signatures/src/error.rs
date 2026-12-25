//! Hard errors returned when reading a file's signatures.

use pdf_objects::Unreadable;
use pdf_objects::limits::BudgetExhausted;

use crate::file::FileError;

/// Why a read failed. A signature that doesn't read for the file's own damage
/// is no error: it's listed, and told as a [`Fault`](crate::Fault).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// What the read reaches or keeps is past what's left of the caller's
    /// budget: a unit of work each field, each entry of a dictionary looked
    /// through, each element of an array, each revision looked at for a
    /// range's end, each byte of a signature's value parsed, and each 64 of a
    /// file hashed, and of memory what's kept.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object didn't read for a reason that's the caller's (a password it
    /// takes, a reader's cap, the byte source): so a locked file is never
    /// told as one with no signature. Its words and its `source()` are the
    /// resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    /// The file didn't give bytes of its own that were asked of it
    /// ([`SignedFile::read_at`](crate::SignedFile::read_at)): a disk that
    /// failed, say, and never that the signature is wrong.
    #[error(transparent)]
    File(#[from] FileError),
}
