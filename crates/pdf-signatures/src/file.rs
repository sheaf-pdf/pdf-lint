//! A signed file as this crate asks for it: its bytes by range, and where its
//! header and its revisions are, each the caller's to give.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

/// A file's bytes, for what a signature says of them: a length, and any range
/// of them.
///
/// The crate opens no file. Bytes in memory are one (`[u8]`, `Vec<u8>`), and
/// so is one behind a pointer; a caller that reads a large file by position
/// gives a type of its own, so the file is never held whole. They're to be the bytes the signatures were read from:
/// every place the crate looks at is one its objects say
/// ([`pdf_objects::Object::at`]).
pub trait SignedFile {
    /// How many bytes it has.
    #[must_use]
    fn len(&self) -> u64;

    /// Whether it has none.
    #[must_use]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes in `range`, all of them. The crate asks for none past
    /// [`len`](Self::len), nor for a range that ends before it starts.
    ///
    /// # Errors
    ///
    /// [`FileError`] where it doesn't give them all.
    fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError>;
}

impl SignedFile for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }

    fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
        let place = |at| usize::try_from(at).ok();
        (place(range.start).zip(place(range.end)))
            .and_then(|(start, end)| self.get(start..end))
            .map(Cow::Borrowed)
            .ok_or_else(|| {
                let Range { start, end } = range;
                FileError::new(format!("the file has no bytes {start} to {end}"))
            })
    }
}

impl SignedFile for Vec<u8> {
    fn len(&self) -> u64 {
        SignedFile::len(&self[..])
    }

    fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
        self[..].read_at(range)
    }
}

/// A file behind a pointer, `$t<F>`, reads as `F` does.
macro_rules! forward {
    ($($t:ty),*) => {$(
        impl<F: SignedFile + ?Sized> SignedFile for $t {
            fn len(&self) -> u64 {
                (**self).len()
            }

            fn is_empty(&self) -> bool {
                (**self).is_empty()
            }

            fn read_at(&self, range: Range<u64>) -> Result<Cow<'_, [u8]>, FileError> {
                (**self).read_at(range)
            }
        }
    )*};
}

forward!(&F, Box<F>, Arc<F>);

/// The bytes of `file` in `range`, held to being as many as were asked for: a
/// caller's file that gives others, saying nothing, isn't read as if it had.
pub(crate) fn read<F: SignedFile + ?Sized>(
    file: &F,
    range: Range<u64>,
) -> Result<Cow<'_, [u8]>, FileError> {
    let asked = range.end - range.start;
    let bytes = file.read_at(range)?;
    if bytes.len() as u64 != asked {
        let words = format!(
            "the file gave {} bytes of the {asked} asked for",
            bytes.len()
        );
        return Err(FileError::new(words));
    }
    Ok(bytes)
}

/// Why a [`SignedFile`] didn't give the bytes asked of it, in its own words.
///
/// It holds a message and not what failed, so that an [`Error`](crate::Error)
/// is a value to clone and compare: a caller that needs its own error keeps it
/// in its [`SignedFile`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct FileError {
    message: Box<str>,
}

impl FileError {
    /// A failure `message` says: one line, for a person.
    #[must_use]
    pub fn new(message: impl Into<Box<str>>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Where a file's header is and its revisions end, as its reader found them.
///
/// The default is of a file whose header is its first byte and whose
/// revisions the reader doesn't know, as one read by scanning it for objects:
/// of its ends only its own can then be told.
///
/// Exhaustive on purpose: its caller makes it. `Debug` prints the revisions as
/// their count.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Layout<'a> {
    /// The byte its header, `%PDF-`, starts at: the offsets a file writes
    /// count from there (ISO 32000-2, 7.5.2), and some that signed one with
    /// bytes before it counted from the first byte. 0 where it has none.
    pub header: u64,
    /// Where each of its revisions ends (7.5.6), the first first; none for
    /// one whose end the reader didn't find, so that an index here is the
    /// reader's own.
    pub revisions: &'a [Option<RevisionEnd>],
}

impl fmt::Debug for Layout<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Layout")
            .field("header", &self.header)
            .field("revisions", &self.revisions.len())
            .finish()
    }
}

/// Where a revision ends (ISO 32000-2, 7.5.5), counted from the file's first
/// byte: at its end-of-file mark, or past the line end after it, which are the
/// same end. Exhaustive on purpose, as [`Layout`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RevisionEnd {
    /// Past the five bytes of its `%%EOF`.
    pub eof: u64,
    /// Past the CR LF, CR or LF right after them; `eof` where none follows.
    pub line: u64,
}
