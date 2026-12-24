//! What a signature's `/ByteRange` leaves out of the file, and where it ends.

use pdf_objects::limits::Budget;
use pdf_objects::{Dict, Object};

use crate::error::Error;
use crate::file::{FileError, Layout, SignedFile};
use crate::signature::Signature;

/// The most pairs of a `/ByteRange` that are read: a signer writes two.
const PAIRS: usize = 8;

/// The end-of-file mark (ISO 32000-2, 7.5.5).
const EOF_MARK: &[u8] = b"%%EOF";

/// What a signature's `/ByteRange` leaves out, and where it ends
/// ([`Signature::shape`]): each its own answer, as a range can do the one and
/// not the other.
///
/// **It says nothing of the bytes themselves:** a range of the right shape
/// can be over bytes that were changed since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Shape {
    /// Whether what it leaves out is `/Contents`, and that alone.
    pub gap: Gap,
    /// Where the last of its bytes is. Not what it covers: a range that ends
    /// with a revision can leave out anything before
    /// ([`covers`](Self::covers)).
    pub end: End,
    /// What both count its offsets from.
    pub origin: Origin,
}

impl Shape {
    /// What the range covers whole, every byte of it from its
    /// [`Origin`] but the signature's own `/Contents`: only where the gap is
    /// exact and the range ends where the file or a revision of it does. None
    /// otherwise, whatever else it covers.
    #[must_use]
    pub const fn covers(&self) -> Option<Covered> {
        match (self.gap, self.end) {
            (Gap::Exact, End::File) => Some(Covered::File),
            (Gap::Exact, End::Revision(index)) => Some(Covered::Revision(index)),
            _ => None,
        }
    }
}

/// What a `/ByteRange` covers whole ([`Shape::covers`]), from its
/// [`Origin`]: bytes before the header aren't covered by one that counts from
/// the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Covered {
    /// The file as it is.
    File,
    /// The file as a revision left it, by the revision's index in
    /// [`Layout::revisions`]: what a later one wrote isn't covered.
    Revision(usize),
}

/// What the offsets of a `/ByteRange` count from, which matters where bytes
/// come before the file's header. A range can fit by one and not the other,
/// so an answer holds by the one it names, and two answers are of the same
/// bytes only where they name the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The header, as every offset a file writes does (ISO 32000-2, 7.5.2).
    /// It's this one where the header is the file's first byte.
    Header,
    /// The file's first byte, with bytes before the header.
    Start,
}

/// What a `/ByteRange` leaves out, against where `/Contents` is (ISO
/// 32000-2, 12.8.1 and 12.8.3.3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Gap {
    /// `/Contents`, its delimiters among it, and not a byte more: the range
    /// is two pairs, the first from its [`Origin`]. The value is the one
    /// written in the signature's own dictionary, so a dictionary a later
    /// update wrote again elsewhere, its value with it, isn't exact by the
    /// range it copied.
    Exact,
    /// Something else.
    Wrong(GapFault),
    /// It can't be told.
    Unknown(Unplaced),
}

/// How what a `/ByteRange` leaves out isn't `/Contents` alone, the first
/// that's found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum GapFault {
    /// It isn't two pairs that name a byte each, so it leaves out nothing
    /// between its bytes, or more than one thing.
    #[error("the /ByteRange isn't two runs of bytes")]
    Pairs,
    /// Its first pair starts after the start of the file.
    #[error("the /ByteRange doesn't start where the file does")]
    Start,
    /// Its second pair starts before its first ends.
    #[error("the /ByteRange overlaps itself or runs backwards")]
    Order,
    /// `/Contents` is in an object stream: it has a place in the stream's
    /// decoded data and none in the file, whatever its numbers fit.
    #[error("the signature's /Contents is in an object stream")]
    Compressed,
    /// `/Contents` is a reference, where it's to be direct (12.8.1): an
    /// update could put another object there, or another dictionary name this
    /// one.
    #[error("the signature's /Contents is a reference")]
    NotDirect,
    /// What it leaves out isn't where `/Contents` is, or is a byte or more
    /// longer or shorter.
    #[error("the /ByteRange leaves out something other than /Contents")]
    Contents,
}

/// Where the last byte a `/ByteRange` names is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum End {
    /// The file's end; or the end-of-file mark that ends the file, the line
    /// end after it left out.
    File,
    /// The end of the revision of this index in [`Layout::revisions`], which
    /// isn't the file's: past its end-of-file mark, the line end after it
    /// taken or left.
    Revision(usize),
    /// An end-of-file mark that ends no revision the reader found. It's never
    /// the same as [`Revision`](Self::Revision): the bytes up to there were
    /// a file, maybe, and what they said isn't known.
    StrayEnd,
    /// Any other byte of the file; or none is named.
    Elsewhere,
    /// Past the file's end: the file was cut short, or the range was never
    /// its own.
    PastEnd,
    /// It can't be told.
    Unknown(Unplaced),
}

/// Why a signature's [`Gap`] or [`End`] can't be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Unplaced {
    /// Its dictionary doesn't read.
    #[error("the signature doesn't read")]
    Unreadable,
    /// It has no `/ByteRange`, or one that isn't an array of integers written
    /// in it.
    #[error("the signature has no /ByteRange")]
    NoRange,
    /// Its `/ByteRange` isn't pairs of an offset and a length, neither below
    /// 0, eight pairs at the most.
    #[error("the /ByteRange isn't pairs of an offset and a length")]
    BadRange,
    /// It has no `/Contents`, or one that's no string.
    #[error("the signature has no /Contents")]
    NoContents,
    /// Its dictionary has the entry twice, whose value the standard leaves
    /// undefined (ISO 32000-2, 7.3.7): another reader may take the other.
    #[error("the signature has its /ByteRange or its /Contents twice")]
    Twice,
    /// Its `/Contents` wasn't read from a file, or was changed since
    /// ([`Object::at`]).
    #[error("the signature's /Contents has no place in the file")]
    NoPlace,
}

impl Signature<'_> {
    /// Whether its `/ByteRange` leaves out its `/Contents` and nothing else,
    /// and where it ends, in `file`, the file it was read from, whose header
    /// and revisions `layout` places.
    ///
    /// Where bytes come before the header it's the shape by the
    /// [`Origin`] whose gap is exact, which one alone can be; else by the
    /// header. [`shape_at`](Self::shape_at) asks of one.
    ///
    /// ```
    /// use pdf_signatures::pdf_objects::limits::Budget;
    /// use pdf_signatures::{Covered, Error, Layout, Signature, SignedFile};
    ///
    /// /// Whether `signature` is over all of `file` but its own value, so that
    /// /// nothing was added since: not whether what it's over is as it was
    /// /// signed, which only its digest says.
    /// fn covers_all<F: SignedFile + ?Sized>(
    ///     signature: &Signature<'_>,
    ///     file: &F,
    ///     layout: &Layout<'_>,
    /// ) -> Result<bool, Error> {
    ///     let shape = signature.shape(file, layout, &mut Budget::default())?;
    ///     Ok(shape.covers() == Some(Covered::File))
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the revisions are past what's left of the
    /// budget, and [`Error::File`] where the file doesn't give the few bytes
    /// about the range's end.
    pub fn shape<F: SignedFile + ?Sized>(
        &self,
        file: &F,
        layout: &Layout<'_>,
        budget: &mut Budget,
    ) -> Result<Shape, Error> {
        let exact = |base| self.gap(base) == Gap::Exact;
        let origin = if !exact(layout.header) && exact(0) {
            Origin::Start
        } else {
            Origin::Header
        };
        self.shape_at(origin, file, layout, budget)
    }

    /// Its [`shape`](Self::shape) with its offsets counted from `origin`:
    /// what to ask beside another answer that holds by that one. In a file
    /// whose header is its first byte both origins are
    /// [`Origin::Header`].
    ///
    /// # Errors
    ///
    /// As [`shape`](Self::shape)'s.
    pub fn shape_at<F: SignedFile + ?Sized>(
        &self,
        origin: Origin,
        file: &F,
        layout: &Layout<'_>,
        budget: &mut Budget,
    ) -> Result<Shape, Error> {
        let (origin, base) = match origin {
            Origin::Start if layout.header > 0 => (Origin::Start, 0),
            _ => (Origin::Header, layout.header),
        };
        budget.charge_work(1)?;
        Ok(Shape {
            gap: self.gap(base),
            end: self.end(base, file, layout, budget)?,
            origin,
        })
    }

    /// Its `/ByteRange`'s pairs of an offset and a length.
    fn pairs(&self) -> Result<Vec<(u64, u64)>, Unplaced> {
        let read = self.read.ok_or(Unplaced::Unreadable)?;
        let range = read.range.ok_or(Unplaced::NoRange)?;
        if read.range_twice {
            return Err(Unplaced::Twice);
        }
        let (pairs, odd) = range.as_chunks::<2>();
        if !odd.is_empty() || pairs.is_empty() || pairs.len() > PAIRS {
            return Err(Unplaced::BadRange);
        }
        let number = |n: &Object| n.as_integer().and_then(|n| u64::try_from(n).ok());
        (pairs.iter())
            .map(|[offset, length]| number(offset).zip(number(length)))
            .collect::<Option<_>>()
            .ok_or(Unplaced::BadRange)
    }

    /// What its range leaves out, its offsets counted from the byte `base`.
    fn gap(&self, base: u64) -> Gap {
        let pairs = match self.pairs() {
            Ok(pairs) => pairs,
            Err(Unplaced::BadRange) => return Gap::Wrong(GapFault::Pairs),
            Err(why) => return Gap::Unknown(why),
        };
        let [(first, length @ 1..), (second, 1..)] = pairs[..] else {
            return Gap::Wrong(GapFault::Pairs);
        };
        if first != 0 {
            return Gap::Wrong(GapFault::Start);
        }
        if second < length {
            return Gap::Wrong(GapFault::Order);
        }
        let contents = match self.read.map(|read| read.contents_at) {
            Some(Ok(contents)) => contents,
            Some(Err(gap)) => return gap,
            None => return Gap::Unknown(Unplaced::Unreadable),
        };
        // Past 2⁶⁴ is past any file, so nothing that's in one.
        let left_out = (base.checked_add(length)).zip(base.checked_add(second));
        if left_out == Some(contents) {
            Gap::Exact
        } else {
            Gap::Wrong(GapFault::Contents)
        }
    }

    /// Where its range ends, its offsets counted from the byte `base`.
    fn end<F: SignedFile + ?Sized>(
        &self,
        base: u64,
        file: &F,
        layout: &Layout<'_>,
        budget: &mut Budget,
    ) -> Result<End, Error> {
        let pairs = match self.pairs() {
            Ok(pairs) => pairs,
            Err(why) => return Ok(End::Unknown(why)),
        };
        // A pair of no length names no byte, wherever it says it is.
        let mut at = None;
        for (offset, length) in pairs.into_iter().filter(|&(_, length)| length > 0) {
            let end = (base.checked_add(offset)).and_then(|start| start.checked_add(length));
            let Some(end) = end else {
                return Ok(End::PastEnd);
            };
            at = at.max(Some(end));
        }
        let Some(at) = at else {
            return Ok(End::Elsewhere);
        };
        let len = file.len();
        if at >= len {
            return Ok(if at == len { End::File } else { End::PastEnd });
        }
        budget.charge_work(layout.revisions.len() as u64)?;
        // Of two that end at one place, the later is all that's there.
        let revision = (layout.revisions.iter())
            .rposition(|end| end.is_some_and(|end| (end.eof..=end.line).contains(&at)));
        if let Some(index) = revision {
            let whole = layout.revisions[index].is_some_and(|end| end.line == len);
            return Ok(if whole {
                End::File
            } else {
                End::Revision(index)
            });
        }
        Ok(match mark_at(file, len, at)? {
            Some(line) if line == len => End::File,
            Some(_) => End::StrayEnd,
            None => End::Elsewhere,
        })
    }
}

/// Whether `dict` has `key` more than once.
pub(crate) fn twice(dict: &Dict, key: &str) -> bool {
    let held = dict.entries().iter().map(|entry| entry.key());
    held.filter(|&held| held == key.as_bytes()).nth(1).is_some()
}

/// Where the `/Contents` of the signature dictionary `dict` starts and ends
/// in the file, its delimiters included, `read` whether it's one that reads;
/// or what the gap is of one that has no such place.
pub(crate) fn contents_at(dict: &Dict, read: bool) -> Result<(u64, u64), Gap> {
    let raw = dict.get("Contents").filter(|_| read);
    let raw = raw.ok_or(Gap::Unknown(Unplaced::NoContents))?;
    if twice(dict, "Contents") {
        return Err(Gap::Unknown(Unplaced::Twice));
    }
    if raw.as_reference().is_some() {
        return Err(Gap::Wrong(GapFault::NotDirect));
    }
    // By PDFium's rules a name's bytes read as a string's, and it's none.
    if raw.as_bytes().is_none() {
        return Err(Gap::Unknown(Unplaced::NoContents));
    }
    let at = raw.at().ok_or(Gap::Unknown(Unplaced::NoPlace))?;
    if at.stream().is_some() {
        return Err(Gap::Wrong(GapFault::Compressed));
    }
    Ok((at.start() as u64, at.end() as u64))
}

/// Where the line of an end-of-file mark ends that ends at `at`, or whose
/// line does, in `file`, `len` bytes long: past the CR LF, CR or LF right
/// after it. None where there's no mark there.
fn mark_at<F: SignedFile + ?Sized>(file: &F, len: u64, at: u64) -> Result<Option<u64>, Error> {
    // A mark and a line end before it, and a line end after.
    let start = at.saturating_sub(EOF_MARK.len() as u64 + 2);
    let end = at.saturating_add(2).min(len);
    let bytes = file.read_at(start..end)?;
    if bytes.len() as u64 != end - start {
        let words = format!(
            "the file gave {} bytes of the {} asked for",
            bytes.len(),
            end - start
        );
        return Err(FileError::new(words).into());
    }
    let at = (at - start) as usize;
    Ok((0..=2.min(at)).find_map(|taken| {
        let (before, after) = bytes.split_at(at - taken);
        let line = match after {
            [b'\r', b'\n', ..] => 2,
            [b'\r' | b'\n', ..] => 1,
            _ => 0,
        };
        (before.ends_with(EOF_MARK) && taken <= line).then(|| start + (before.len() + line) as u64)
    }))
}
