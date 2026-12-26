//! A signed file's bytes, as a caller gives them.

use std::sync::Arc;

use crate::{Error, FileError, SignedFile};

/// Bytes in memory give any range they have, whole, and an error of any
/// other, however far or backwards it runs; and what's asked of a file is
/// asked of any, `dyn` among them.
#[test]
fn bytes_in_memory_are_a_file() {
    let bytes: &[u8] = b"%PDF-1.7";
    let file: &dyn SignedFile = &Whole(bytes);
    for file in [file, &Whole(&[])] {
        let len = file.len();
        assert_eq!(file.is_empty(), len == 0);
        assert_eq!(&*file.read_at(0..len).unwrap(), &bytes[..len as usize]);
        assert_eq!(&*file.read_at(len..len).unwrap(), b"");
        #[expect(clippy::reversed_empty_ranges, reason = "a range that runs backwards")]
        for range in [0..len + 1, len + 1..len + 1, 1..0, 0..u64::MAX, u64::MAX..0] {
            let said = file.read_at(range.clone()).unwrap_err();
            let words = format!("the file has no bytes {} to {}", range.start, range.end);
            assert_eq!(said, FileError::new(words.as_str()));
            assert_eq!(Error::from(said).to_string(), words);
        }
    }
    assert_eq!(&*file.read_at(1..4).unwrap(), b"PDF");
}

/// What holds bytes, and what points to a file, are files as they are, of the
/// same bytes: a caller can add none of these itself.
#[test]
fn what_holds_or_points_to_a_file_is_one() {
    fn read<F: SignedFile + ?Sized>(file: &F) {
        assert_eq!((file.len(), file.is_empty()), (8, false));
        assert_eq!(&*file.read_at(1..4).unwrap(), b"PDF");
        assert!(file.read_at(4..9).is_err());
    }
    let bytes: &[u8] = b"%PDF-1.7";
    read(bytes);
    read(&bytes);
    read(&bytes.to_vec());
    read(&Arc::<[u8]>::from(bytes));
    read(&Box::<[u8]>::from(bytes));
    read(&Arc::new(Whole(bytes)));
    let boxed: Box<dyn SignedFile> = Box::new(Whole(bytes));
    read(&boxed);
}

/// A file of its own type over bytes, as a caller's is.
struct Whole<'a>(&'a [u8]);

impl SignedFile for Whole<'_> {
    fn len(&self) -> u64 {
        SignedFile::len(self.0)
    }

    fn read_at(
        &self,
        range: std::ops::Range<u64>,
    ) -> Result<std::borrow::Cow<'_, [u8]>, FileError> {
        self.0.read_at(range)
    }
}
