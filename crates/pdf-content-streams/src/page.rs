//! A page's content as one: the logical concatenation of its `/Contents`
//! streams. A marked range or a `q` may open in one stream and close in
//! the next, so a page's streams are read as PDFium reads them, joined
//! with a space between each ([`Concat`]), and what's found is mapped back
//! to a stream and a place in it ([`Pos`], [`SpanAcross`]). ISO 32000-2
//! reads an array of streams as one stream with white-space between each
//! (7.7.3.3, Table 31's `/Contents`).
//!
//! The streams are the caller's to read and decode: [`Join`] joins them
//! as they're decoded, within the call's
//! [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes), each decoded straight
//! into the joined bytes when the decoder appends to a buffer, or given by
//! a reader of the file through pdf-objects' [`Streams`]
//! ([`Join::push_from`]), a page's `/Contents` whole as PDFium or ISO
//! 32000-2 reads it ([`Join::push_contents`]). A stream whose data doesn't decode for the
//! file's own reason may be joined as one of no data, and said
//! ([`Join::push_or_empty`], [`Concat::undecoded`]). Which streams a
//! page's `/Contents` names, with nothing decoded, is [`contents`]'s to
//! say: the list the join is made from.

use std::borrow::Cow;
use std::fmt;
use std::iter::FusedIterator;
use std::ops::Range;

use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::{Object, ObjectId, Resolve, Rules, Streams, Triage, Unreadable, Value, access};

use crate::inline::ResCx;
use crate::limits::ReadAs;
use crate::operations::Operations;
use crate::tokens::{Tokens, tokens};
use crate::unprinted::Len;

/// The most bytes a place in a page's content can count to: a [`Pos`]'s
/// 32 bits.
const PLACES: usize = u32::MAX as usize;

/// A place in a page's content: a byte in one of its streams. The end of
/// a stream is the place after its last byte.
///
/// Exhaustive on purpose: a stream and a byte are a place, built by a
/// literal and taken apart by its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    /// The stream, by its index among the page's: the order they were
    /// given in, an empty one counted.
    pub stream: u32,
    /// The byte in that stream, from its start.
    pub at: u32,
}

/// Part of a page's content, which may start in one stream and end in
/// another: from `start` up to `end`.
///
/// Exhaustive on purpose: its two ends are the whole of it, built by a
/// literal and taken apart by its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpanAcross {
    /// Where it starts.
    pub start: Pos,
    /// Where it ends: the place after its last byte.
    pub end: Pos,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "stream {} byte {}", self.stream, self.at)
    }
}

impl fmt::Display for SpanAcross {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} to {}", self.start, self.end)
    }
}

/// Streams as one: their bytes joined, a space between each, as PDFium
/// joins a page's. A token can still run from one into the next, as in
/// PDFium, when a string or an inline image does. Offsets are into the
/// joined bytes. A place in them ([`Pos`]) counts in 32 bits, which
/// [`Join`] keeps within, refusing past 4 GiB whatever the `stream_bytes`
/// says; streams of more than 4 GiB together, joined by [`Concat::new`],
/// which has no cap, give places past it as `u32::MAX`.
#[derive(Clone)]
pub struct Concat<'a> {
    bytes: Cow<'a, [u8]>,
    /// Where each stream starts.
    starts: Box<[usize]>,
    /// The streams joined as no data, as their data doesn't decode.
    undecoded: Vec<Unreadable>,
}

impl fmt::Debug for Concat<'_> {
    /// The joined bytes' length, and where each stream starts; not the
    /// bytes, which are content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Concat")
            .field("bytes", &Len(self.bytes.len()))
            .field("starts", &self.starts)
            .field("undecoded", &self.undecoded.len())
            .finish()
    }
}

impl<'a> Concat<'a> {
    /// `streams` as one; one stream is borrowed as it is. There's no cap
    /// here: a page's streams decoded under one are joined by [`Join`].
    #[must_use]
    pub fn new(streams: &[&'a [u8]]) -> Concat<'a> {
        if let [one] = streams {
            return Concat {
                bytes: Cow::Borrowed(one),
                starts: Box::new([0]),
                undecoded: Vec::new(),
            };
        }
        let mut join = Join::uncapped();
        for stream in streams {
            // Nothing is past no cap.
            let _ = join.push(stream);
        }
        join.finish()
    }

    /// The streams' bytes, joined.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The streams joined as no data, as their data doesn't decode for the
    /// file's own reason ([`Join::push_or_empty`]), each with why, in the
    /// order they were joined; none for streams joined as they are. PDFium
    /// reads such a stream's data as written, so what it draws there isn't
    /// in the joined bytes.
    #[must_use]
    pub fn undecoded(&self) -> &[Unreadable] {
        &self.undecoded
    }

    /// How many streams there are.
    #[must_use]
    pub fn stream_count(&self) -> usize {
        self.starts.len()
    }

    /// Stream `i`'s bytes. Panics if there's no stream `i`.
    #[must_use]
    pub fn stream(&self, i: usize) -> &[u8] {
        &self.bytes[self.range(i)]
    }

    /// Where stream `i` is in the joined bytes. Panics if there's no
    /// stream `i`.
    #[must_use]
    pub fn range(&self, i: usize) -> Range<usize> {
        let end = self
            .starts
            .get(i + 1)
            .map_or(self.bytes.len(), |next| next - 1);
        self.starts[i]..end
    }

    /// Where offset `at` is: past a stream's last byte, the space after it
    /// is that stream's end.
    #[must_use]
    pub fn pos(&self, at: usize) -> Pos {
        let stream = self
            .starts
            .partition_point(|&start| start <= at)
            .saturating_sub(1);
        let start = self.starts.get(stream).copied().unwrap_or(0);
        Pos {
            stream: small(stream),
            at: small(at - start),
        }
    }

    /// Where `pos` is in the joined bytes; None past its stream's end, or
    /// past the last stream.
    #[must_use]
    pub fn offset(&self, pos: Pos) -> Option<usize> {
        let stream = usize::try_from(pos.stream).ok()?;
        let range = (stream < self.starts.len()).then(|| self.range(stream))?;
        let at = range.start.checked_add(usize::try_from(pos.at).ok()?)?;
        (at <= range.end).then_some(at)
    }

    /// Where `span` is in the joined bytes; None when either end is
    /// nowhere, or the end is before the start.
    #[must_use]
    pub fn offsets(&self, span: SpanAcross) -> Option<Range<usize>> {
        let (start, end) = (self.offset(span.start)?, self.offset(span.end)?);
        (start <= end).then_some(start..end)
    }

    /// Where `range` is.
    #[must_use]
    pub fn span(&self, range: Range<usize>) -> SpanAcross {
        SpanAcross {
            start: self.pos(range.start),
            end: self.pos(range.end),
        }
    }

    /// The joined bytes' tokens ([`tokens`](fn@crate::tokens)), at offsets
    /// into them. With a sink ([`Tokens::with_sink`]), a string, a
    /// comment or an inline image that runs from one stream into the next
    /// is told too ([`Fault::Across`](crate::fault::Fault::Across)).
    pub fn tokens<'s, 'r>(&'s self, res: &'r ResCx, budget: Budget) -> Tokens<'s, 'r> {
        // Where each stream after the first starts.
        let joins = self.starts.get(1..).unwrap_or_default();
        tokens(&self.bytes, res, budget).joined(joins)
    }

    /// The joined bytes' operations ([`operations`](fn@crate::operations)),
    /// at offsets into them, which [`pos`](Concat::pos) and
    /// [`span`](Concat::span) map back to the streams. With a sink
    /// ([`Operations::with_sink`]), a string, a comment or an inline image
    /// that runs from one stream into the next is told too
    /// ([`Fault::Across`](crate::fault::Fault::Across)).
    pub fn operations<'s, 'r>(&'s self, res: &'r ResCx, budget: Budget) -> Operations<'s, 'r> {
        Operations::new(self.tokens(res, budget))
    }

    /// The joined bytes' tokens, read as `how` says, spending `budget`.
    pub(crate) fn tokens_as<'s, 'r>(
        &'s self,
        res: &'r ResCx,
        how: ReadAs,
        budget: Budget,
    ) -> Tokens<'s, 'r> {
        (self.tokens(res, budget).caps(how.caps)).coded_ends(how.ends)
    }

    /// The joined bytes' operations, read as `how` says, spending `budget`.
    pub(crate) fn operations_as<'s, 'r>(
        &'s self,
        res: &'r ResCx,
        how: ReadAs,
        budget: Budget,
    ) -> Operations<'s, 'r> {
        Operations::new(self.tokens_as(res, how, budget))
    }

    /// What `read` makes of the joined bytes' operations, read as `how`
    /// says, `budget` lent to them, and what's left of it given back
    /// whatever `read` gives.
    pub(crate) fn lend<'s, 'r, T>(
        &'s self,
        res: &'r ResCx,
        how: ReadAs,
        budget: &mut Budget,
        read: impl FnOnce(&mut Operations<'s, 'r>) -> T,
    ) -> T {
        let mut operations = self.operations_as(res, how, budget.take());
        let read = read(&mut operations);
        *budget = operations.into_budget();
        read
    }
}

fn small(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Streams joined as they're read, a space between each, under
/// the call's [`stream_bytes`](Bounds::stream_bytes): the joined bytes, the
/// spaces among them, are one item, and never
/// more. Stream `i` is the `i`th pushed, an empty one counted, as PDFium
/// joins an empty stream too, its space and all, so a [`Pos`]'s stream is
/// the index of the stream the caller gave.
///
/// A join caps and doesn't charge: it charges no budget's memory for the
/// bytes it joins. Whoever holds the joined content while the call goes on
/// charges it, once, and gives it back when it lets it go, as pdf-gfx's
/// interpreter charges the content it's given while it runs; a call that
/// returns the content to its caller charges nothing for it, since the
/// caller holds it. A join within what's left of a budget's memory
/// ([`Join::for_budget`]) never holds more than that charge would allow.
/// What a stream's decode did where it failed is the decode's, not the
/// content's: a join that asks for a stream's data charges that to the work
/// of the budget it's given ([`Join::push_from`]), as the reader that asks
/// for a stream and goes without it does.
///
/// ```
/// use pdf_content_streams::pdf_objects::limits::Bounds;
/// use pdf_content_streams::{Join, Pos};
///
/// let mut join = Join::new(&Bounds::DEFAULT);
/// join.push(b"q 1 0 0 rg").unwrap();
/// // A decoder that appends to a buffer decodes straight into the join.
/// join.push_with(|out, room| {
///     let decoded = b"0 0 9 9 re f Q";
///     if decoded.len() > room {
///         return Err("past the room");
///     }
///     out.extend_from_slice(decoded);
///     Ok(())
/// })
/// .unwrap();
/// let page = join.finish();
/// assert_eq!(page.bytes(), b"q 1 0 0 rg 0 0 9 9 re f Q");
/// assert_eq!(page.pos(13), Pos { stream: 1, at: 2 });
/// ```
#[derive(Clone)]
pub struct Join {
    bytes: Vec<u8>,
    starts: Vec<usize>,
    cap: usize,
    undecoded: Vec<Unreadable>,
}

impl fmt::Debug for Join {
    /// The joined bytes' length, where each stream starts and the cap; not
    /// the bytes, which are content.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Join")
            .field("bytes", &Len(self.bytes.len()))
            .field("starts", &self.starts)
            .field("cap", &self.cap)
            .field("undecoded", &self.undecoded.len())
            .finish()
    }
}

impl Join {
    /// None yet, within `bounds`' [`stream_bytes`](Bounds::stream_bytes),
    /// and under 4 GiB, past which a place in them can't be counted
    /// ([`Pos`]).
    #[must_use]
    pub fn new(bounds: &Bounds) -> Join {
        Join {
            bytes: Vec::new(),
            starts: Vec::new(),
            cap: bounds.stream_bytes.min(PLACES),
            undecoded: Vec::new(),
        }
    }

    /// None yet, within what `budget` allows one stream as it stands
    /// ([`Budget::stream_limit`]: its `stream_bytes`, or what's left of its
    /// memory where that's less), and under 4 GiB, as [`Join::new`] is. The
    /// join charges the budget nothing: whoever holds the joined bytes charges
    /// them ([`Join`]).
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::limits::Bounds;
    /// use pdf_content_streams::Join;
    ///
    /// let mut budget = Bounds::DEFAULT.with_stream_bytes(64).with_memory(16).budget();
    /// assert_eq!(Join::for_budget(&budget).room(), 16);
    /// budget.charge_memory(10).unwrap();
    /// let mut join = Join::for_budget(&budget);
    /// assert_eq!(join.room(), 6);
    /// join.push(b"q Q").unwrap();
    /// assert!(join.push(b"0 g").is_err());
    /// ```
    #[must_use]
    pub fn for_budget(budget: &Budget) -> Join {
        Join {
            bytes: Vec::new(),
            starts: Vec::new(),
            cap: budget.stream_limit().min(PLACES),
            undecoded: Vec::new(),
        }
    }

    fn uncapped() -> Join {
        Join {
            bytes: Vec::new(),
            starts: Vec::new(),
            cap: usize::MAX,
            undecoded: Vec::new(),
        }
    }

    /// The bytes another stream may add, after the space before it.
    #[must_use]
    pub fn room(&self) -> usize {
        self.cap.saturating_sub(self.with(0))
    }

    /// `stream` added, a space before it if it isn't the first; refused
    /// past the cap, with nothing added.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] where it, and the space before it, would take the joined
    /// bytes past the cap.
    pub fn push(&mut self, stream: &[u8]) -> Result<(), TooLarge> {
        if self.with(stream.len()) > self.cap {
            return Err(self.too_large());
        }
        if !self.starts.is_empty() {
            self.bytes.push(b' ');
        }
        self.starts.push(self.bytes.len());
        self.bytes.extend_from_slice(stream);
        Ok(())
    }

    /// A stream added by `decode`, which appends it to the joined bytes it's
    /// given, as pdf-filters' `decode_into` does, up to the room it's given
    /// ([`Join::room`]); the space before it written first. A stream that
    /// decodes to nothing is a stream, its space and its start kept, as
    /// [`Join::push`] keeps one. Refused past the cap, or when `decode`
    /// fails or writes past its room: the joined bytes then cut back to
    /// where they were, the space too, and no stream added.
    ///
    /// `decode` may only append: the bytes before its room are the
    /// streams joined so far. Panics if it leaves fewer than it was given.
    ///
    /// # Errors
    ///
    /// [`Pushed::TooLarge`] past the cap, and [`Pushed::Decode`] with
    /// `decode`'s error.
    pub fn push_with<E>(
        &mut self,
        decode: impl FnOnce(&mut Vec<u8>, usize) -> Result<(), E>,
    ) -> Result<(), Pushed<E>> {
        if self.with(0) > self.cap {
            return Err(Pushed::TooLarge(self.too_large()));
        }
        let mark = self.bytes.len();
        if !self.starts.is_empty() {
            self.bytes.push(b' ');
        }
        let start = self.bytes.len();
        let decoded = decode(&mut self.bytes, self.cap - start);
        assert!(
            self.bytes.len() >= start,
            "a decoder given to Join::push_with cut into the streams joined before it"
        );
        let refused = match decoded {
            Err(e) => Pushed::Decode(e),
            Ok(()) if self.bytes.len() > self.cap => Pushed::TooLarge(self.too_large()),
            Ok(()) => {
                self.starts.push(start);
                return Ok(());
            }
        };
        self.bytes.truncate(mark);
        Err(refused)
    }

    /// Stream `id`'s data added, as `streams` gives it, a reader of a
    /// file's or any other ([`Streams`]), asked for no more than the room
    /// left ([`Join::room`]); the space before it written first, and a
    /// stream of no data a stream, as [`Join::push`] adds them.
    ///
    /// The data is what `streams` decodes, by its own reading. A reader
    /// that decodes LZW by qpdf's reading stops at a code past the table,
    /// where PDFium reads on, so a page read that way may hold less than
    /// PDFium draws.
    ///
    /// Where its decode fails, what it wrote first is charged to `budget`'s
    /// work, a unit each [`WORK_BYTES`](pdf_objects::limits::WORK_BYTES)
    /// ([`Budget::charge_failed`]), whatever the caller makes of the
    /// failure; once that's past what's left, the budget gives no more
    /// decodes ([`Budget::failed_past`]), and the join asks for none.
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::{
    ///     Object, ObjectId, Unreadable, Why, WithStreams, resolve_fn,
    /// };
    /// use pdf_content_streams::pdf_objects::limits::{Bounds, Budget};
    /// use pdf_content_streams::{Join, Pushed};
    ///
    /// // A page's two streams, and a third that doesn't decode.
    /// let nothing = resolve_fn(|_: ObjectId| None::<&Object>);
    /// let streams = WithStreams::new(nothing, |id: ObjectId, _: usize| match id.number {
    ///     4 => Ok(b"q 1 0 0 rg".to_vec()),
    ///     5 => Ok(b"0 0 9 9 re f Q".to_vec()),
    ///     _ => Err(Unreadable::new(id, Why::Damaged, "it doesn't decode").with_spent(640)),
    /// });
    /// let (mut join, mut budget) = (Join::new(&Bounds::DEFAULT), Budget::default());
    /// join.push_from(&streams, ObjectId::new(4, 0), &mut budget).unwrap();
    /// join.push_from(&streams, ObjectId::new(5, 0), &mut budget).unwrap();
    /// let refused = join.push_from(&streams, ObjectId::new(6, 0), &mut budget);
    /// assert!(matches!(refused, Err(Pushed::Decode(e)) if e.why == Why::Damaged));
    /// assert_eq!(budget.work_used(), 10);
    /// let page = join.finish();
    /// assert_eq!(page.bytes(), b"q 1 0 0 rg 0 0 9 9 re f Q");
    /// assert_eq!(page.stream_count(), 2);
    /// ```
    ///
    /// # Errors
    ///
    /// [`Pushed::TooLarge`] past the cap, without asking for the data where
    /// the space before it is past it; and where `streams` says the data
    /// is past the room ([`Why::Limit`]), or gives more than it was asked
    /// for, whatever it says. [`Pushed::Budget`] where what a failed decode
    /// wrote is past what's left of `budget`'s work, or was before.
    /// [`Pushed::Decode`] with any other [`Unreadable`] it gives.
    ///
    /// [`Why::Limit`]: pdf_objects::Why::Limit
    pub fn push_from<S: Streams + ?Sized>(
        &mut self,
        streams: &S,
        id: ObjectId,
        budget: &mut Budget,
    ) -> Result<(), Pushed<Unreadable>> {
        if self.with(0) > self.cap {
            return Err(Pushed::TooLarge(self.too_large()));
        }
        if let Some(exhausted) = budget.failed_past() {
            return Err(Pushed::Budget(exhausted));
        }
        match streams.decoded(id, self.room()) {
            // Data longer than the room is past the cap, which `push`
            // refuses, whatever gave it.
            Ok(data) => self.push(&data).map_err(Pushed::TooLarge),
            Err(e) => {
                budget.charge_failed(&e).map_err(Pushed::Budget)?;
                match e.triage() {
                    Triage::Limit(_) => Err(Pushed::TooLarge(self.too_large())),
                    Triage::Damaged(e) | Triage::Propagate(e) => Err(Pushed::Decode(e)),
                }
            }
        }
    }

    /// Stream `id`'s data added, as [`Join::push_from`] adds it; or, where
    /// it doesn't decode for the file's own reason, damaged or through
    /// filters the reader doesn't take ([`Why::Damaged`], [`Why::Filter`]),
    /// a stream of no data in its place, and why kept
    /// ([`Concat::undecoded`]).
    ///
    /// PDFium, as of chromium/8152, reads such a stream's data as written
    /// instead, or as far as the filters before the one it doesn't take
    /// decode it. A [`Streams`] gives data decoded alone, so what PDFium
    /// draws of it isn't joined here, and the caller is told it isn't.
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::{
    ///     Object, ObjectId, Unreadable, Why, WithStreams, resolve_fn,
    /// };
    /// use pdf_content_streams::pdf_objects::limits::Bounds;
    /// use pdf_content_streams::Join;
    ///
    /// // A page's two streams, and between them one whose filter isn't read.
    /// let nothing = resolve_fn(|_: ObjectId| None::<&Object>);
    /// let streams = WithStreams::new(nothing, |id: ObjectId, _: usize| match id.number {
    ///     4 => Ok(b"0 0 m".to_vec()),
    ///     6 => Ok(b"9 9 l S".to_vec()),
    ///     _ => Err(Unreadable::new(id, Why::Filter, "its filter isn't one the reader decodes")),
    /// });
    /// let (mut join, mut budget) = (Join::new(&Bounds::DEFAULT), Bounds::DEFAULT.budget());
    /// for number in [4, 5, 6] {
    ///     join.push_or_empty(&streams, ObjectId::new(number, 0), &mut budget).unwrap();
    /// }
    /// let page = join.finish();
    /// assert_eq!(page.bytes(), b"0 0 m  9 9 l S");
    /// assert_eq!(page.stream_count(), 3);
    /// assert_eq!(page.undecoded()[0].id, ObjectId::new(5, 0));
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Join::push_from`] refuses, but for a stream that doesn't decode
    /// for the file's own reason: [`Pushed::TooLarge`] past the cap, the
    /// space before a stream of no data among it, [`Pushed::Budget`] past
    /// the work, and [`Pushed::Decode`] where its data doesn't read for the
    /// reader's own reason.
    ///
    /// [`Why::Damaged`]: pdf_objects::Why::Damaged
    /// [`Why::Filter`]: pdf_objects::Why::Filter
    pub fn push_or_empty<S: Streams + ?Sized>(
        &mut self,
        streams: &S,
        id: ObjectId,
        budget: &mut Budget,
    ) -> Result<(), Pushed<Unreadable>> {
        match self.push_from(streams, id, budget) {
            Err(Pushed::Decode(e)) => self.push_without(e),
            pushed => pushed,
        }
    }

    /// A stream of no data in place of one that doesn't read for the file's
    /// own reason, damaged or through filters the reader doesn't take
    /// ([`Unreadable::goes_without`]), and why kept
    /// ([`Concat::undecoded`]), as [`Join::push_or_empty`] keeps a stream
    /// whose data doesn't decode so: for a reader of [`contents`] that goes
    /// without an element whose own object doesn't read so, an object in an
    /// object stream through a filter it doesn't take, as it goes without a
    /// stream's data.
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::limits::Bounds;
    /// use pdf_content_streams::pdf_objects::{ObjectId, Unreadable, Why};
    /// use pdf_content_streams::{Join, Pushed};
    ///
    /// let mut join = Join::new(&Bounds::DEFAULT);
    /// join.push(b"0 0 m").unwrap();
    /// let filtered = Unreadable::new(ObjectId::new(5, 0), Why::Filter, "its object stream isn't read");
    /// join.push_without(filtered).unwrap();
    /// // A reason that's the caller's is given back.
    /// let locked = Unreadable::new(ObjectId::new(6, 0), Why::Locked, "no password");
    /// assert!(matches!(join.push_without(locked), Err(Pushed::Decode(e)) if e.why == Why::Locked));
    /// let page = join.finish();
    /// assert_eq!((page.bytes(), page.stream_count()), (&b"0 0 m "[..], 2));
    /// assert_eq!(page.undecoded()[0].id, ObjectId::new(5, 0));
    /// ```
    ///
    /// # Errors
    ///
    /// [`Pushed::Decode`] with `unreadable` where it doesn't read for the
    /// reader's own reason, nothing pushed; [`Pushed::TooLarge`] where the
    /// space before the stream of no data is past the cap.
    pub fn push_without(&mut self, unreadable: Unreadable) -> Result<(), Pushed<Unreadable>> {
        if !unreadable.goes_without() {
            return Err(Pushed::Decode(unreadable));
        }
        self.push(&[]).map_err(Pushed::TooLarge)?;
        self.undecoded.push(unreadable);
        Ok(())
    }

    /// A page's `/Contents` added, as PDFium reads it, as of chromium/8152:
    /// `contents` is its value as written in the page's dictionary, and
    /// `objects` give the file's objects and its streams' data, a reader of
    /// the file's or any other. A stream is added as [`Join::push_or_empty`]
    /// adds it: one whose data doesn't decode for the file's own reason is a
    /// stream of no data, and said ([`Concat::undecoded`]), where PDFium reads
    /// its data as written, the one way this reads otherwise. An array's
    /// elements are added in order (ISO 32000-2, 7.7.3.3), each a stream of
    /// the joined bytes, so a [`Pos`]'s stream is the element's index.
    ///
    /// The streams are the ones [`contents`] lists under `rules`, and what
    /// isn't a stream is read as PDFium reads it. Under [`Rules::Pdfium`] a
    /// reference is followed once, as PDFium's reader names an object, so one
    /// that names another reference names no stream; under [`Rules::Iso`] a
    /// chain of references is followed to its end (ISO 32000-2, 7.3.10). A
    /// `/Contents` that's neither a stream nor an array adds nothing, nor does
    /// an empty array: the page has no content. An element that's no stream,
    /// an array among them, adds an empty stream, its place kept. A reference
    /// to nothing is null, and so is one to an object that doesn't read for
    /// the file's own damage ([`Why::Damaged`]), and one on a loop of
    /// references. An element, or `/Contents` itself, whose own object is in
    /// an object stream through a filter the reader doesn't take
    /// ([`Why::Filter`]) is gone without as a stream whose data doesn't decode
    /// is: a stream of no data, and said ([`Join::push_without`]), where PDFium
    /// finds no object there and draws the rest. A stream written in place,
    /// which only a document built in memory can hold, has no number to ask
    /// its data by, and is no stream here.
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::{
    ///     Object, ObjectId, Rules, Unreadable, Why, WithStreams, dict, resolve_fn,
    /// };
    /// use pdf_content_streams::pdf_objects::limits::{Bounds, Budget};
    /// use pdf_content_streams::Join;
    ///
    /// // Streams 4 and 5, and 6 a dictionary, which is no stream.
    /// let stream = Object::stream(dict! {});
    /// let other = Object::from(dict! { "A" => 1 });
    /// let objects = resolve_fn(|id: ObjectId| match id.number {
    ///     4 | 5 => Some(&stream),
    ///     6 => Some(&other),
    ///     _ => None,
    /// });
    /// let file = WithStreams::new(objects, |id: ObjectId, _: usize| match id.number {
    ///     4 => Ok(b"0 0 m 9 9 l".to_vec()),
    ///     5 => Ok(b"S".to_vec()),
    ///     _ => Err(Unreadable::new(id, Why::Damaged, "no stream")),
    /// });
    /// let contents = Object::from(vec![Object::reference(4), Object::reference(6), Object::reference(5)]);
    /// let mut join = Join::new(&Bounds::DEFAULT);
    /// join.push_contents(file, &contents, Rules::Pdfium, &mut Budget::default()).unwrap();
    /// let page = join.finish();
    /// assert_eq!(page.bytes(), b"0 0 m 9 9 l  S");
    /// assert_eq!(page.stream_count(), 3);
    /// assert_eq!(page.stream(1), b"");
    /// ```
    ///
    /// # Errors
    ///
    /// [`Pushed::Decode`] with the [`Unreadable`] `objects` give where
    /// `/Contents` or an element doesn't read for the reader's own reason, as
    /// [`contents`] gives it and [`Join::push_without`] refuses it: never read
    /// as no stream. Under [`Rules::Iso`], that's a chain of references past
    /// [`HOPS`](pdf_objects::limits::HOPS) too ([`Why::Capped`]). And for each stream, what
    /// [`Join::push_or_empty`] refuses, what a failed decode wrote charged
    /// to `budget`'s work as it charges it. The streams added before it stay
    /// joined.
    ///
    /// [`Why::Capped`]: pdf_objects::Why::Capped
    /// [`Why::Damaged`]: pdf_objects::Why::Damaged
    /// [`Why::Filter`]: pdf_objects::Why::Filter
    pub fn push_contents<'o, O: Resolve<'o> + Streams>(
        &mut self,
        objects: O,
        contents: &'o Object,
        rules: Rules,
        budget: &mut Budget,
    ) -> Result<(), Pushed<Unreadable>> {
        // The list reads the objects alone, and the join their data.
        let listed: &dyn Resolve<'o> = &objects;
        for element in self::contents(listed, contents, rules) {
            match element {
                Ok(Some(id)) => self.push_or_empty(&objects, id, budget)?,
                Ok(None) => self.push(&[]).map_err(Pushed::TooLarge)?,
                // An element, or `/Contents` itself, whose own object the file
                // broke so, in an object stream through a filter the reader
                // doesn't take, is gone without as a stream whose data is.
                Err(unreadable) => self.push_without(unreadable)?,
            }
        }
        Ok(())
    }

    /// The streams joined.
    #[must_use]
    pub fn finish(self) -> Concat<'static> {
        Concat {
            bytes: Cow::Owned(self.bytes),
            starts: self.starts.into(),
            undecoded: self.undecoded,
        }
    }

    /// What `len` more bytes would make the joined bytes, a space before
    /// them.
    fn with(&self, len: usize) -> usize {
        self.bytes
            .len()
            .saturating_add(usize::from(!self.starts.is_empty()))
            .saturating_add(len)
    }

    fn too_large(&self) -> TooLarge {
        TooLarge { cap: self.cap }
    }
}

/// What `value`, as written where a stream or an array of them is, names
/// under `rules`: the object a reference leads to and the number of the last
/// reference followed, else the value itself, written in place. PDFium takes
/// a reference once ([`access::direct`]), so a reference to another
/// reference names none; ISO 32000-2 follows a chain of them to its end
/// (7.3.10; [`access::follow_with`]), so one on a loop names none, and one
/// past [`HOPS`](pdf_objects::limits::HOPS) is the `Err`. A reference to
/// nothing, or to an object that doesn't read for the file's own damage,
/// names none under either. What names none is no stream, as what names
/// something else is. Nothing is told: the lister tells no fault.
fn named<'o, O: Resolve<'o>>(
    objects: &O,
    value: &'o Object,
    rules: Rules,
) -> Result<Option<(&'o Object, Option<ObjectId>)>, Unreadable> {
    let objects: &dyn Resolve<'o> = objects;
    let reached = if rules == Rules::Iso {
        access::follow_with(objects, value, None, &mut ())?
    } else {
        access::direct(objects, value)?
    };
    Ok(reached.map(|reached| (reached.object, reached.owner)))
}

/// The streams a page's `/Contents` names, in order, as PDFium reads it, as
/// of chromium/8152, or ISO 32000-2, by `rules`: `contents` is its value as
/// written in the page's dictionary, and `objects` give the file's objects.
/// Nothing is decoded, and nothing kept: it's the list
/// [`Join::push_contents`] joins, for a reader that joins the streams itself
/// ([`Join::push_or_empty`]), or wants their numbers alone.
///
/// Each item is an element: the number of the stream it names, or none
/// where it names no stream, which a join reads as an empty one, its place
/// kept. A `/Contents` that's a stream is the one element; one that's
/// neither a stream nor an array, or names nothing, has none, as an empty
/// array has. A reference is followed once under [`Rules::Pdfium`], and
/// through its chain under [`Rules::Iso`] (7.3.10), a reference to nothing,
/// to an object the file damaged ([`Why::Damaged`]) or on a loop names no
/// stream, and a stream written in place has no number, as
/// [`Join::push_contents`] says of each.
///
/// An element that doesn't read for any reason but the file's damage, as the
/// read triage has it ([`Unreadable::triage`]): past a limit, the reading's
/// bounds or a cap, behind a password, through a filter the reader doesn't
/// take, not given or detached ([`Why::Limit`], [`Why::Bounds`],
/// [`Why::Capped`], [`Why::Locked`], [`Why::Filter`], [`Why::Source`],
/// [`Why::Detached`]), and under [`Rules::Iso`] a chain of references past
/// [`HOPS`](pdf_objects::limits::HOPS), is an `Err` item, never read as no stream, and the
/// elements after it are still given: whether to stop there, or go without
/// it ([`Join::push_without`]), is the caller's, as [`Join::push_contents`]
/// goes without one through a filter it doesn't take and stops at the rest. A
/// `/Contents` that doesn't read so is one `Err` item, and the last.
///
/// The list is as long as the array is written, which the file's reading
/// bounds: it has no cap of its own, tells no fault, and spends no budget.
///
/// ```
/// use pdf_content_streams::pdf_objects::{Object, ObjectId, Rules, dict, resolve_fn};
/// use pdf_content_streams::contents;
///
/// // Streams 4 and 5, and 6 a dictionary, which is no stream.
/// let stream = Object::stream(dict! {});
/// let other = Object::from(dict! { "A" => 1 });
/// let objects = resolve_fn(|id: ObjectId| match id.number {
///     4 | 5 => Some(&stream),
///     6 => Some(&other),
///     _ => None,
/// });
/// let written = Object::from(vec![Object::reference(4), Object::reference(6), Object::reference(5)]);
/// let listed: Vec<_> = contents(&objects, &written, Rules::Iso).map(Result::unwrap).collect();
/// assert_eq!(listed, [Some(ObjectId::new(4, 0)), None, Some(ObjectId::new(5, 0))]);
/// ```
///
/// [`Why::Damaged`]: pdf_objects::Why::Damaged
/// [`Why::Limit`]: pdf_objects::Why::Limit
/// [`Why::Bounds`]: pdf_objects::Why::Bounds
/// [`Why::Capped`]: pdf_objects::Why::Capped
/// [`Why::Locked`]: pdf_objects::Why::Locked
/// [`Why::Filter`]: pdf_objects::Why::Filter
/// [`Why::Source`]: pdf_objects::Why::Source
/// [`Why::Detached`]: pdf_objects::Why::Detached
pub fn contents<'o, O: Resolve<'o>>(
    objects: O,
    contents: &'o Object,
    rules: Rules,
) -> Contents<'o, O> {
    let left = match named(&objects, contents, rules) {
        Err(unreadable) => Left::One(Some(Err(unreadable))),
        Ok(Some((object, id))) => match (object.value(), id) {
            (Value::Stream(_), Some(id)) => Left::One(Some(Ok(Some(id)))),
            (Value::Array(elements), _) => Left::Elements(elements.iter()),
            _ => Left::One(None),
        },
        Ok(None) => Left::One(None),
    };
    Contents {
        objects,
        left,
        rules,
    }
}

/// The elements of a page's `/Contents`, each the stream it names or none
/// ([`contents`]).
#[must_use = "an iterator reads nothing until it's asked"]
pub struct Contents<'o, O> {
    objects: O,
    left: Left<'o>,
    rules: Rules,
}

/// What's left of a page's `/Contents` to give.
enum Left<'o> {
    /// A `/Contents` that isn't an array: the stream it is, why it doesn't
    /// read, or nothing.
    One(Option<Result<Option<ObjectId>, Unreadable>>),
    /// An array's elements, as written.
    Elements(std::slice::Iter<'o, Object>),
}

impl Left<'_> {
    /// How many elements are left to give.
    fn len(&self) -> usize {
        match self {
            Left::One(one) => usize::from(one.is_some()),
            Left::Elements(elements) => elements.len(),
        }
    }
}

impl<O> fmt::Debug for Contents<'_, O> {
    /// How many elements are left to give; not the elements, an array as
    /// long as the file wrote it, nor the resolver, which may be a whole
    /// document.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contents")
            .field("left", &self.left.len())
            .finish_non_exhaustive()
    }
}

impl<'o, O: Resolve<'o>> Iterator for Contents<'o, O> {
    type Item = Result<Option<ObjectId>, Unreadable>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.left {
            Left::One(one) => one.take(),
            Left::Elements(elements) => {
                let (element, objects) = (elements.next()?, &self.objects);
                // A stream written in place has no number.
                Some(
                    named(objects, element, self.rules).map(|named| match named {
                        Some((object, id)) if matches!(object.value(), Value::Stream(_)) => id,
                        _ => None,
                    }),
                )
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left.len(), Some(self.left.len()))
    }
}

impl<'o, O: Resolve<'o>> ExactSizeIterator for Contents<'o, O> {}

impl<'o, O: Resolve<'o>> FusedIterator for Contents<'o, O> {}

/// Streams joined past the call's [`stream_bytes`](Bounds::stream_bytes),
/// or 4 GiB.
///
/// Exhaustive on purpose: the cap is the whole of what it says, taken apart
/// by its field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("its streams decode to more than {cap} bytes")]
pub struct TooLarge {
    /// The cap: the most the joined bytes may be.
    pub cap: usize,
}

/// Why [`Join::push_with`] or [`Join::push_from`] added no stream. Each arm is
/// its error's alone, its words and its `source()`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Pushed<E> {
    /// The stream, or the space before it, past the cap.
    #[error(transparent)]
    TooLarge(#[from] TooLarge),
    /// The decoder's error. It has no `From`, which would overlap
    /// [`TooLarge`]'s where `E` is that.
    #[error(transparent)]
    Decode(E),
    /// The call's work, which what a failed decode wrote is charged to, is
    /// past what's left, or was before ([`Budget::failed_past`]): the call's
    /// budget run out, nothing more decoded ([`Join::push_from`]).
    #[error(transparent)]
    Budget(BudgetExhausted),
}
