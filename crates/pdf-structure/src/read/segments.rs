//! A file's bytes held as several shared buffers read one after another
//! ([`Segments`]).

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::ops::Range;
use std::sync::Arc;

use super::ByteSource;
use super::reading::past;

/// Shared buffers read one after another as one file's bytes, with no copy
/// of any: a file's bytes and what was written after them, say, each held by
/// its own `Arc<[u8]>`.
///
/// A read within one buffer borrows it; a read across a boundary copies just
/// the bytes asked for. Empty buffers are dropped. One buffer alone is read
/// as bytes in memory ([`ByteSource::whole`]); more than one is read by
/// position, a window at a time, as a file is.
///
/// `Debug` prints the number of buffers and their total length, never bytes.
///
/// ```
/// use std::sync::Arc;
/// use pdf_structure::read::{ByteSource, Segments};
///
/// let head: Arc<[u8]> = Arc::from(&b"%PDF-1.7\n"[..]);
/// let tail: Arc<[u8]> = Arc::from(&b"%%EOF\n"[..]);
/// let segments = Segments::new(vec![head, tail]);
/// assert_eq!(segments.len(), 15);
/// // A read within one buffer borrows it; one across two is copied.
/// assert_eq!(&*segments.read_at(5..8).unwrap(), b"1.7");
/// assert_eq!(&*segments.read_at(7..11).unwrap(), b"7\n%%");
/// assert!(segments.read_at(10..16).is_err());
/// ```
#[derive(Clone, Default)]
pub struct Segments {
    parts: Vec<Arc<[u8]>>,
    /// Where each buffer starts in the whole.
    starts: Vec<usize>,
    len: usize,
}

impl fmt::Debug for Segments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Segments")
            .field("buffers", &self.parts.len())
            .field("len", &self.len)
            .finish()
    }
}

impl Segments {
    /// `buffers` in order, as one file's bytes.
    ///
    /// # Panics
    ///
    /// Where their lengths come to more than `usize::MAX`, which buffers
    /// held in memory can't.
    #[must_use]
    pub fn new(buffers: Vec<Arc<[u8]>>) -> Self {
        let parts: Vec<Arc<[u8]>> = buffers.into_iter().filter(|p| !p.is_empty()).collect();
        let mut starts = Vec::with_capacity(parts.len());
        let mut len = 0_usize;
        for part in &parts {
            starts.push(len);
            len = len
                .checked_add(part.len())
                .expect("buffers in memory come to no more than usize::MAX bytes");
        }
        Self { parts, starts, len }
    }

    /// The buffers, in order, the empty ones dropped.
    #[must_use]
    pub fn buffers(&self) -> &[Arc<[u8]>] {
        &self.parts
    }
}

impl From<Vec<Arc<[u8]>>> for Segments {
    fn from(buffers: Vec<Arc<[u8]>>) -> Self {
        Self::new(buffers)
    }
}

impl ByteSource for Segments {
    fn len(&self) -> usize {
        self.len
    }

    fn whole(&self) -> Option<&[u8]> {
        match self.parts.as_slice() {
            [] => Some(&[]),
            [one] => Some(one),
            _ => None,
        }
    }

    fn read_at(&self, range: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
        let Range { start, end } = range;
        if start > end || end > self.len {
            return Err(past(start, end, self.len));
        }
        if start == end {
            return Ok(Cow::Borrowed(&[]));
        }
        // The buffer `start` is in: the last that starts at or before it.
        let mut i = self.starts.partition_point(|&s| s <= start) - 1;
        let first = &self.parts[i][start - self.starts[i]..];
        if first.len() >= end - start {
            return Ok(Cow::Borrowed(&first[..end - start]));
        }
        let mut out = Vec::with_capacity(end - start);
        out.extend_from_slice(first);
        while out.len() < end - start {
            i += 1;
            let part = &self.parts[i];
            let take = part.len().min(end - start - out.len());
            out.extend_from_slice(&part[..take]);
        }
        Ok(Cow::Owned(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arc(bytes: &[u8]) -> Arc<[u8]> {
        Arc::from(bytes)
    }

    #[test]
    fn segments_read_as_their_bytes_joined() {
        let whole: Vec<u8> = (0..=255).collect();
        // Every split into three (empty parts among them) reads every range
        // as the joined bytes do.
        for a in [0, 1, 7, 128, 255, 256] {
            for b in [a, a + 1, 200, 256] {
                let b = b.clamp(a, 256);
                let parts =
                    Segments::new(vec![arc(&whole[..a]), arc(&whole[a..b]), arc(&whole[b..])]);
                assert_eq!(parts.len(), 256);
                for start in [
                    0,
                    1,
                    a.saturating_sub(1),
                    a,
                    b.saturating_sub(1),
                    b,
                    255,
                    256,
                ] {
                    for end in [start, start + 1, a, b, a + 3, 256] {
                        let end = end.clamp(start, 256);
                        let got = parts.read_at(start..end).unwrap();
                        assert_eq!(&*got, &whole[start..end], "{a}/{b}: {start}..{end}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_read_within_one_buffer_borrows_and_across_two_copies() {
        let parts = Segments::new(vec![arc(b"abcd"), arc(b""), arc(b"efgh")]);
        assert_eq!(parts.buffers().len(), 2);
        assert!(matches!(
            parts.read_at(1..4).unwrap(),
            Cow::Borrowed(b"bcd")
        ));
        assert!(matches!(
            parts.read_at(4..8).unwrap(),
            Cow::Borrowed(b"efgh")
        ));
        assert!(matches!(parts.read_at(3..5).unwrap(), Cow::Owned(v) if v == b"de"));
        assert!(matches!(parts.read_at(8..8).unwrap(), Cow::Borrowed(b"")));
        assert!(parts.whole().is_none());
    }

    #[test]
    fn a_read_past_the_end_is_an_error_not_a_short_read() {
        let parts = Segments::new(vec![arc(b"abcd"), arc(b"efgh")]);
        for range in [0..9, 8..9, 9..9, 7..usize::MAX] {
            let err = parts.read_at(range).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        }
        #[allow(clippy::reversed_empty_ranges)]
        let backwards = parts.read_at(5..2);
        assert!(backwards.is_err());
        assert!(b"abcd"[..].read_at(2..5).is_err());
        assert!(vec![1_u8, 2].read_at(0..3).is_err());
    }

    #[test]
    fn one_buffer_or_none_is_bytes_in_memory() {
        assert_eq!(
            Segments::new(vec![arc(b"abcd"), arc(b"")]).whole(),
            Some(&b"abcd"[..])
        );
        let none = Segments::default();
        assert!(none.is_empty());
        assert_eq!(none.whole(), Some(&[][..]));
        assert_eq!(&*none.read_at(0..0).unwrap(), b"");
        // Behind a pointer a source reads as itself.
        let boxed: Box<dyn ByteSource> = Box::new(arc(b"abcd"));
        assert_eq!(boxed.whole(), Some(&b"abcd"[..]));
        assert_eq!(&*boxed.read_at(1..3).unwrap(), b"bc");
    }

    #[test]
    fn debug_gives_counts_not_bytes() {
        let parts = Segments::new(vec![arc(b"secret-bytes"), arc(b"more")]);
        let words = format!("{parts:?}");
        assert_eq!(words, "Segments { buffers: 2, len: 16 }");
    }
}
