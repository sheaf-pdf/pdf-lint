//! Zero-cost-when-disabled diagnostic sink for recoverable PDF specification departures.
//!
//! Domain readers report non-fatal anomalies to a [`Sink<F>`] alongside a [`Place`] identifying
//! the indirect object and byte [`Span`]. Passing `&mut ()` disables collection (`wants() == false`)
//! so callers that only want parsed values pay zero diagnostic overhead while receiving identical
//! output.
//!
//! Note: [`parse::Sink`](crate::parse::Sink) is distinct because parser faults borrow directly from
//! the input slice at a [`Span`]; use [`parse::FaultSink`](crate::parse::FaultSink) to forward
//! owned [`parse::OwnedFault`](crate::parse::OwnedFault)s into a `fault::Sink`.

use std::fmt;
use std::ops::Range;

use crate::object::{ObjectId, Span};

/// Receives recoverable faults of type `F` at a [`Place`].
///
/// Implemented for `()` (drops all faults with `wants() == false`), `Vec<(Place, F)>`, and
/// `&mut S` (including `&mut dyn Sink<F>`). A single collector can implement `Sink<A>` and
/// `Sink<B>` to gather faults from multiple readers.
pub trait Sink<F> {
    /// Records `fault` at `at`.
    fn fault(&mut self, at: Place, fault: F);

    /// Returns `true` if the sink wants faults reported.
    ///
    /// Readers skip fault-only validation work when `wants()` returns `false`. Defaults to `true`.
    #[must_use]
    fn wants(&self) -> bool {
        true
    }
}

/// Discards all faults and disables fault-only checks (`wants() == false`).
impl<F> Sink<F> for () {
    #[inline]
    fn fault(&mut self, _: Place, _: F) {}

    #[inline]
    fn wants(&self) -> bool {
        false
    }
}

impl<F, S: Sink<F> + ?Sized> Sink<F> for &mut S {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        (**self).fault(at, fault);
    }

    #[inline]
    fn wants(&self) -> bool {
        (**self).wants()
    }
}

/// Appends each fault with its [`Place`] in emission order.
impl<F> Sink<F> for Vec<(Place, F)> {
    fn fault(&mut self, at: Place, fault: F) {
        self.push((at, fault));
    }
}

/// Zero-allocation [`Sink`] adapter that maps each incoming fault of type `A`, with its [`Place`],
/// into a `B` at a place of its own (or drops it when `map` returns `None`) while preserving the
/// inner sink's [`Sink::wants`] short-circuit.
pub struct MapSink<'a, S: ?Sized, F> {
    inner: &'a mut S,
    map: F,
}

impl<S: fmt::Debug + ?Sized, F> fmt::Debug for MapSink<'_, S, F> {
    /// Omits the mapping closure, which does not implement `Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapSink")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

/// Wraps `sink` with a mapping function `map`, which takes each fault with the place it's told
/// at and gives the fault `sink` is told and where, or none to drop it: so a reader that hands
/// its reads to another's (such as [`access`](crate::access)'s) tells its own faults, at its
/// own places. `map` is skipped entirely when `sink.wants()` is `false`.
///
/// ```
/// use pdf_objects::ObjectId;
/// use pdf_objects::access::Fault;
/// use pdf_objects::fault::{Place, Sink, map_sink};
///
/// #[derive(Debug, PartialEq)]
/// enum Mine {
///     Damaged(ObjectId),
/// }
///
/// let mut told: Vec<(Place, Mine)> = Vec::new();
/// let font = ObjectId::new(4, 0);
/// let mut mapped = map_sink(&mut told, |_at: Place, fault: Fault| match fault {
///     Fault::Damaged { id } => Some((Place::new(Some(font), None), Mine::Damaged(id))),
///     _ => None,
/// });
/// let damaged = ObjectId::new(9, 0);
/// mapped.fault(Place::new(Some(damaged), None), Fault::Damaged { id: damaged });
/// assert_eq!(told, [(Place::new(Some(font), None), Mine::Damaged(damaged))]);
/// ```
#[must_use]
pub fn map_sink<S: ?Sized, F>(sink: &mut S, map: F) -> MapSink<'_, S, F> {
    MapSink { inner: sink, map }
}

impl<A, B, S, F> Sink<A> for MapSink<'_, S, F>
where
    S: Sink<B> + ?Sized,
    F: FnMut(Place, A) -> Option<(Place, B)>,
{
    #[inline]
    fn fault(&mut self, at: Place, fault: A) {
        if self.inner.wants()
            && let Some((at, mapped)) = (self.map)(at, fault)
        {
            self.inner.fault(at, mapped);
        }
    }

    #[inline]
    fn wants(&self) -> bool {
        self.inner.wants()
    }
}

/// Byte range inside a decoded PDF stream's payload (such as a page content stream, Form XObject
/// stream, inline image within a content stream, or decoded XMP metadata packet).
///
/// Distinct from [`Span`], which strictly identifies outer-file byte offsets (`Span::stream() ==
/// None`) or decoded object-stream (`/Type /ObjStm`) member offsets (`Span::stream() == Some(id)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecodedSpan {
    stream: Option<ObjectId>,
    start: usize,
    end: usize,
}

impl DecodedSpan {
    /// Creates a [`DecodedSpan`] covering `start..end` inside the decoded bytes of `stream` (or
    /// an unnumbered/joined decoded buffer when `stream` is `None`).
    ///
    /// Debug-asserts `start <= end`; use [`DecodedSpan::try_new`] when offsets come from
    /// untrusted arithmetic.
    #[must_use]
    pub const fn new(stream: Option<ObjectId>, start: usize, end: usize) -> DecodedSpan {
        debug_assert!(start <= end, "DecodedSpan::new requires start <= end");
        DecodedSpan { stream, start, end }
    }

    /// Creates a [`DecodedSpan`] if `start <= end`, returning `None` otherwise.
    #[must_use]
    pub const fn try_new(
        stream: Option<ObjectId>,
        start: usize,
        end: usize,
    ) -> Option<DecodedSpan> {
        if start <= end {
            Some(DecodedSpan { stream, start, end })
        } else {
            None
        }
    }

    /// Indirect stream [`ObjectId`] whose decoded payload holds this range, if known.
    #[must_use]
    #[inline]
    pub const fn stream(&self) -> Option<ObjectId> {
        self.stream
    }

    /// Byte offset of the first byte in the decoded stream.
    #[must_use]
    #[inline]
    pub const fn start(&self) -> usize {
        self.start
    }

    /// Byte offset one past the last byte in the decoded stream.
    #[must_use]
    #[inline]
    pub const fn end(&self) -> usize {
        self.end
    }

    /// `self.start()..self.end()` as a [`Range`].
    #[must_use]
    #[inline]
    pub const fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Length of the decoded range in bytes.
    #[must_use]
    #[inline]
    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Returns `true` if the range covers zero bytes.
    #[must_use]
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// Slices `decoded` at `self.range()`, returning `None` if out of bounds.
    #[must_use]
    #[inline]
    pub fn slice_in<'a>(&self, decoded: &'a [u8]) -> Option<&'a [u8]> {
        decoded.get(self.start..self.end)
    }
}

/// Flat internal storage for [`Place`]'s mutually exclusive source [`Span`] or [`DecodedSpan`],
/// keeping `size_of::<Place>() <= 48` on 64-bit targets.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Location {
    None,
    Source {
        stream: Option<ObjectId>,
        start: usize,
        end: usize,
    },
    Decoded {
        stream: Option<ObjectId>,
        start: usize,
        end: usize,
    },
}

/// Location of a reported fault: an optional enclosing [`ObjectId`] paired with either an
/// outer-file / object-stream [`Span`] ([`Place::at`]) or a [`DecodedSpan`] within a decoded
/// stream payload ([`Place::decoded`]).
///
/// The source and decoded positions are mutually exclusive and share compact storage (`<= 48`
/// bytes on 64-bit targets).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Place {
    /// Enclosing indirect object, or `None` when reading an unnumbered direct value.
    pub object: Option<ObjectId>,
    location: Location,
}

/// Formats [`Place`] by its public accessors rather than exposing the compact internal enum.
impl fmt::Debug for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Place");
        s.field("object", &self.object);
        match self.location {
            Location::None => {
                s.field("at", &Option::<Span>::None);
            }
            Location::Source { .. } => {
                s.field("at", &self.at());
            }
            Location::Decoded { .. } => {
                s.field("decoded", &self.decoded());
            }
        }
        s.finish()
    }
}

impl Place {
    /// Creates a [`Place`] from an optional [`ObjectId`] and outer-file/object-stream [`Span`].
    #[must_use]
    pub const fn new(object: Option<ObjectId>, at: Option<Span>) -> Place {
        let location = match at {
            Some(span) => Location::Source {
                stream: span.stream(),
                start: span.start(),
                end: span.end(),
            },
            None => Location::None,
        };
        Place { object, location }
    }

    /// Creates a [`Place`] located at byte range `start..end` inside the decoded payload of
    /// `stream` (`at()` is `None`, and `object` is set to `stream`).
    #[must_use]
    pub const fn in_decoded(stream: Option<ObjectId>, start: usize, end: usize) -> Place {
        let span = DecodedSpan::new(stream, start, end);
        Place {
            object: stream,
            location: Location::Decoded {
                stream: span.stream,
                start: span.start,
                end: span.end,
            },
        }
    }

    /// Outer-file or object-stream byte [`Span`] of the offending token or value, if this fault is
    /// located in raw PDF syntax.
    #[must_use]
    #[inline]
    pub const fn at(&self) -> Option<Span> {
        match self.location {
            Location::Source { stream, start, end } => Some(Span::new(stream, start, end)),
            Location::None | Location::Decoded { .. } => None,
        }
    }

    /// Byte range inside a decoded stream payload (e.g., content stream, inline image, XMP
    /// packet), when this fault lies in decoded bytes rather than raw outer-file syntax.
    #[must_use]
    #[inline]
    pub const fn decoded(&self) -> Option<DecodedSpan> {
        match self.location {
            Location::Decoded { stream, start, end } => Some(DecodedSpan::new(stream, start, end)),
            Location::None | Location::Source { .. } => None,
        }
    }

    /// Returns this [`Place`] attributed to indirect object `object`, preserving its source or
    /// decoded span.
    #[must_use]
    pub const fn in_object(self, object: ObjectId) -> Place {
        Place {
            object: Some(object),
            location: self.location,
        }
    }

    /// Replaces this [`Place`]'s position with outer-file / object-stream span `at`.
    #[must_use]
    pub const fn with_at(mut self, at: Span) -> Place {
        self.location = Location::Source {
            stream: at.stream(),
            start: at.start(),
            end: at.end(),
        };
        self
    }

    /// Replaces this [`Place`]'s position with decoded-stream range `decoded`.
    #[must_use]
    pub const fn with_decoded(mut self, decoded: DecodedSpan) -> Place {
        self.location = Location::Decoded {
            stream: decoded.stream,
            start: decoded.start,
            end: decoded.end,
        };
        self
    }
}

impl From<Span> for Place {
    fn from(at: Span) -> Place {
        Place::new(None, Some(at))
    }
}

impl From<DecodedSpan> for Place {
    fn from(decoded: DecodedSpan) -> Place {
        Place {
            object: decoded.stream(),
            location: Location::Decoded {
                stream: decoded.stream,
                start: decoded.start,
                end: decoded.end,
            },
        }
    }
}

/// Default maximum raw input bytes inspected when quoting file bytes in diagnostic `Display`
/// messages ([`quote`]).
pub const QUOTE_MAX_BYTES: usize = 40;

/// Bounded, control-character-escaped `Display` wrapper for quoting raw PDF file bytes (keys,
/// names, operators, or words) in single-line human-readable error and fault messages.
///
/// Construct with [`quote`] (40-byte cap) or [`quote_max`]:
/// - Truncates inputs longer than `max_bytes` before any valid UTF-8 character that would be
///   split across the cut, appending `…`;
/// - Decodes invalid UTF-8 bytes as `U+FFFD`;
/// - Formats using Rust `str`'s `Debug` escaping without outer quotation marks, so non-ASCII
///   scripts remain readable while control, newline, and bidirectional format characters are
///   escaped (e.g., `\n`, `\r`, `\u{1b}`, `\u{202e}`).
#[derive(Clone, Copy)]
pub struct Quoted<'a> {
    bytes: &'a [u8],
    max_bytes: usize,
}

/// Quotes `bytes` for single-line `Display` messages, capped at [`QUOTE_MAX_BYTES`] (`40`) bytes
/// and escaped so no control or format characters reach output.
#[must_use]
pub const fn quote(bytes: &[u8]) -> Quoted<'_> {
    Quoted {
        bytes,
        max_bytes: QUOTE_MAX_BYTES,
    }
}

/// Quotes `bytes` for single-line `Display` messages, capped at `max_bytes` raw input bytes and
/// escaped so no control or format characters reach output.
#[must_use]
pub const fn quote_max(bytes: &[u8], max_bytes: usize) -> Quoted<'_> {
    Quoted { bytes, max_bytes }
}

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (slice, truncated) = if self.bytes.len() <= self.max_bytes {
            (self.bytes, false)
        } else {
            let end = cut_utf8_boundary(self.bytes, self.max_bytes);
            (&self.bytes[..end], true)
        };
        if slice
            .iter()
            .all(|&b| (0x20..=0x7E).contains(&b) && b != b'"' && b != b'\\')
        {
            // Fast path: printable ASCII without `"` or `\` formats identically under `str::Debug`
            // without outer quotes and needs zero allocation.
            if let Ok(s) = core::str::from_utf8(slice) {
                f.write_str(s)?;
            }
        } else {
            let lossy = String::from_utf8_lossy(slice);
            let escaped = format!("{:?}", lossy.as_ref());
            let inner = escaped
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(&escaped);
            f.write_str(inner)?;
        }
        if truncated {
            f.write_str("…")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Quoted<'_> {
    /// Bounded and escaped: formats identically to `Display` wrapped in quotes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"")?;
        fmt::Display::fmt(self, f)?;
        f.write_str("\"")
    }
}

/// Returns the largest index `<= max_bytes` that does not split a valid UTF-8 character extending
/// past `max_bytes`. Genuinely invalid UTF-8 bytes at the boundary stay within `max_bytes` so
/// they render as `U+FFFD`.
fn cut_utf8_boundary(bytes: &[u8], max_bytes: usize) -> usize {
    if max_bytes == 0 || bytes.len() <= max_bytes {
        return bytes.len().min(max_bytes);
    }
    let Some(open) = bytes[..max_bytes]
        .utf8_chunks()
        .last()
        .map(|chunk| chunk.invalid())
        .filter(|inv| !inv.is_empty())
    else {
        return max_bytes;
    };
    let start = max_bytes - open.len();
    match core::str::from_utf8(&bytes[start..]) {
        Ok(_) => start,
        Err(e) if e.valid_up_to() > 0 => start,
        Err(_) => max_bytes,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Mark {
        One,
        Two,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Word(&'static str);

    fn at(number: u32, start: usize) -> Place {
        Place::new(
            Some(ObjectId::new(number, 0)),
            Some(Span::new(None, start, start + 1)),
        )
    }

    #[derive(Default)]
    struct Both {
        marks: Vec<(Place, Mark)>,
        words: Vec<(Place, Word)>,
        wants: bool,
    }

    impl Sink<Mark> for Both {
        fn fault(&mut self, at: Place, fault: Mark) {
            self.marks.push((at, fault));
        }

        fn wants(&self) -> bool {
            self.wants
        }
    }

    impl Sink<Word> for Both {
        fn fault(&mut self, at: Place, fault: Word) {
            self.words.push((at, fault));
        }
    }

    fn read<S: Sink<Mark> + ?Sized>(sink: &mut S) -> bool {
        let wanted = sink.wants();
        if wanted {
            sink.fault(at(1, 0), Mark::One);
            sink.fault(at(2, 5), Mark::Two);
        }
        wanted
    }

    #[test]
    fn nothing_wants_none_and_is_told_none() {
        assert!(!Sink::<Mark>::wants(&()));
        assert!(!read(&mut ()));
        Sink::fault(&mut (), at(1, 0), Mark::One);
        Sink::fault(&mut (), at(1, 0), Word("dropped"));
    }

    #[test]
    fn a_borrowed_sink_wants_what_it_wraps_and_tells_it() {
        for wants in [true, false] {
            let mut both = Both {
                wants,
                ..Both::default()
            };
            let mut borrowed = &mut both;
            assert_eq!(read(&mut borrowed), wants);
            let dynamic: &mut dyn Sink<Mark> = &mut both;
            assert_eq!(dynamic.wants(), wants);
            assert_eq!(read(dynamic), wants);
            let mut dynamic: &mut dyn Sink<Mark> = &mut both;
            assert_eq!(read(&mut dynamic), wants);
            let told = if wants { 6 } else { 0 };
            assert_eq!(both.marks.len(), told);
        }
        let mut unwanted: &mut dyn Sink<Mark> = &mut ();
        assert!(!read(&mut unwanted));
    }

    #[test]
    fn a_vec_keeps_each_with_its_place_in_order() {
        let mut kept: Vec<(Place, Mark)> = Vec::new();
        assert!(read(&mut kept));
        kept.fault(Place::new(None, None), Mark::One);
        assert_eq!(
            kept,
            vec![
                (at(1, 0), Mark::One),
                (at(2, 5), Mark::Two),
                (Place::new(None, None), Mark::One),
            ]
        );
        let mut words = Vec::new();
        Sink::fault(&mut words, at(3, 9), Word("three"));
        assert_eq!(words, vec![(at(3, 9), Word("three"))]);
    }

    #[test]
    fn one_sink_takes_two_readers_faults() {
        let mut both = Both::default();
        assert!(!Sink::<Mark>::wants(&both));
        assert!(Sink::<Word>::wants(&both));
        both.fault(at(1, 0), Mark::Two);
        both.fault(at(2, 0), Word("two"));
        {
            let words: &mut dyn Sink<Word> = &mut both;
            words.fault(at(3, 0), Word("three"));
        }
        both.wants = true;
        assert!(read(&mut both));
        assert_eq!(
            both.marks,
            vec![
                (at(1, 0), Mark::Two),
                (at(1, 0), Mark::One),
                (at(2, 5), Mark::Two),
            ]
        );
        assert_eq!(
            both.words,
            vec![(at(2, 0), Word("two")), (at(3, 0), Word("three"))]
        );
    }

    #[test]
    fn a_place_holds_its_object_and_bytes_and_orders() {
        #[cfg(target_pointer_width = "64")]
        assert!(
            size_of::<Place>() <= 48,
            "Place grew to {}",
            size_of::<Place>()
        );

        const NOWHERE: Place = Place::new(None, None);
        assert_eq!(
            (NOWHERE.object, NOWHERE.at(), NOWHERE.decoded()),
            (None, None, None)
        );
        let place = at(7, 3);
        assert_eq!(place.object, Some(ObjectId::new(7, 0)));
        assert_eq!(place.at(), Some(Span::new(None, 3, 4)));
        assert_eq!(place.decoded(), None);

        let set = BTreeSet::from([at(2, 5), NOWHERE, at(1, 0)]);
        assert_eq!(set.len(), 3);
        assert_eq!(set.first(), Some(&NOWHERE));

        let decoded = Place::in_decoded(Some(ObjectId::new(9, 0)), 10, 25);
        assert_eq!(decoded.object, Some(ObjectId::new(9, 0)));
        assert_eq!(decoded.at(), None);
        let dspan = decoded.decoded().unwrap();
        assert_eq!(dspan.stream(), Some(ObjectId::new(9, 0)));
        assert_eq!(dspan.range(), 10..25);
        assert_eq!(dspan.len(), 15);
        assert!(!dspan.is_empty());
        assert_eq!(dspan.slice_in(&[0u8; 30]).map(<[u8]>::len), Some(15));
        assert_eq!(DecodedSpan::try_new(None, 5, 3), None);
        assert_eq!(Place::from(dspan), decoded);
        assert!(format!("{decoded:?}").contains("decoded:"));

        let unnumbered = Place::in_decoded(None, 0, 4).in_object(ObjectId::new(5, 0));
        assert_eq!(unnumbered.object, Some(ObjectId::new(5, 0)));
        assert_eq!(unnumbered.at(), None);
        assert_eq!(unnumbered.decoded().unwrap().stream(), None);

        let replaced = unnumbered.with_at(Span::new(None, 1, 2));
        assert_eq!(replaced.at(), Some(Span::new(None, 1, 2)));
        assert_eq!(replaced.decoded(), None);
        let back = replaced.with_decoded(dspan);
        assert_eq!(back.at(), None);
        assert_eq!(back.decoded(), Some(dspan));
    }

    #[test]
    fn map_sink_short_circuits_when_unwanted_and_forwards_mapped_faults() {
        let mut called = 0usize;
        let mut noop = ();
        let mut dropped = map_sink(&mut noop, |at: Place, m: Mark| {
            called += 1;
            let word = match m {
                Mark::One => "one",
                Mark::Two => "two",
            };
            Some((at, Word(word)))
        });
        assert!(!dropped.wants());
        dropped.fault(at(1, 0), Mark::One);
        assert_eq!(called, 0);

        let mut kept: Vec<(Place, Word)> = Vec::new();
        {
            let mut mapped = map_sink(&mut kept, |at: Place, m: Mark| match m {
                Mark::One => Some((at, Word("one"))),
                Mark::Two => None,
            });
            assert!(mapped.wants());
            mapped.fault(at(1, 0), Mark::One);
            mapped.fault(at(2, 0), Mark::Two);
        }
        assert_eq!(kept, vec![(at(1, 0), Word("one"))]);
    }

    /// The map takes each fault with the place it's told at, and gives the place
    /// the sink is told it at: kept, moved to another object or span, or put in
    /// decoded data; each in the order told.
    #[test]
    fn map_sink_tells_each_fault_at_the_place_its_map_gives() {
        let mut kept: Vec<(Place, Word)> = Vec::new();
        let mut seen = Vec::new();
        {
            let mut mapped = map_sink(&mut kept, |place: Place, m: Mark| {
                seen.push(place);
                match m {
                    Mark::One => Some((place, Word("kept"))),
                    Mark::Two => Some((place.in_object(ObjectId::new(8, 0)), Word("moved"))),
                }
            });
            mapped.fault(at(1, 0), Mark::One);
            mapped.fault(at(2, 5), Mark::Two);
            mapped.fault(
                Place::in_decoded(Some(ObjectId::new(3, 0)), 4, 9),
                Mark::One,
            );
        }
        let decoded = Place::in_decoded(Some(ObjectId::new(3, 0)), 4, 9);
        assert_eq!(seen, [at(1, 0), at(2, 5), decoded]);
        let moved = Place::new(Some(ObjectId::new(8, 0)), Some(Span::new(None, 5, 6)));
        assert_eq!(
            kept,
            [
                (at(1, 0), Word("kept")),
                (moved, Word("moved")),
                (decoded, Word("kept")),
            ]
        );
    }

    #[test]
    fn quote_escapes_controls_and_cuts_at_utf8_boundaries() {
        assert_eq!(quote(b"Type").to_string(), "Type");
        assert_eq!(quote(b"it's ok").to_string(), "it's ok");
        assert_eq!(quote(b"a\"b\\c").to_string(), r#"a\"b\\c"#);
        assert_eq!(quote("日本語é".as_bytes()).to_string(), "日本語é");

        // Control and bidi format characters are escaped and produce one line.
        let hostile = "a\x1b[31m\r\n\t\0\u{202e}\u{200b}\u{0085}\x7fb";
        let q = quote(hostile.as_bytes()).to_string();
        assert!(!q.contains('\x1b'));
        assert!(!q.contains('\r'));
        assert!(!q.contains('\n'));
        assert!(!q.contains('\u{202e}'));
        assert!(!q.contains('\u{200b}'));
        assert!(!q.contains('\u{0085}'));
        assert!(!q.contains('\x7f'));
        assert!(q.contains(r"\u{1b}"));
        assert!(q.contains(r"\r\n\t\0"));
        assert!(q.contains(r"\u{202e}"));

        // Exact equivalence with `{lossy:?}` minus outer quotes for every single byte 0..=255.
        for b in 0..=u8::MAX {
            let slice = [b];
            let lossy = String::from_utf8_lossy(&slice);
            let dbg = format!("{:?}", lossy.as_ref());
            let want = dbg.strip_prefix('"').unwrap().strip_suffix('"').unwrap();
            assert_eq!(quote(&slice).to_string(), want, "byte {b:#04x}");
        }

        // Exact 40-byte ASCII is not truncated; 41-byte ASCII cuts to 40 + `…`.
        let exact = [b'a'; 40];
        assert_eq!(quote(&exact).to_string(), "a".repeat(40));
        let over = [b'a'; 41];
        assert_eq!(quote(&over).to_string(), format!("{}…", "a".repeat(40)));

        // Multi-byte UTF-8 character straddling byte 40 is excluded rather than split into U+FFFD.
        let mut split_euro = vec![b'x'; 39];
        split_euro.extend_from_slice("€".as_bytes()); // 3 bytes: 39..42
        assert_eq!(
            quote(&split_euro).to_string(),
            format!("{}…", "x".repeat(39))
        );

        // Invalid byte at 38 followed by valid UTF-8 starting at 39..42 keeps U+FFFD at 38 and cuts before 39.
        let mut inv_then_euro = vec![b'x'; 38];
        inv_then_euro.push(0xFF);
        inv_then_euro.extend_from_slice("€".as_bytes());
        assert_eq!(
            quote(&inv_then_euro).to_string(),
            format!("{}\u{FFFD}…", "x".repeat(38))
        );

        // Truly invalid byte at 39 followed by invalid byte at 40 stays U+FFFD + `…`.
        let mut all_inv = vec![b'x'; 39];
        all_inv.extend_from_slice(&[0xFF, 0xFE]);
        assert_eq!(
            quote(&all_inv).to_string(),
            format!("{}\u{FFFD}…", "x".repeat(39))
        );

        // `quote_max` supports custom caps and `Debug` stays bounded.
        assert_eq!(quote_max(b"abcdef", 3).to_string(), "abc…");
        assert_eq!(quote_max(b"abcdef", 0).to_string(), "…");
        assert!(format!("{:?}", quote(&vec![b'z'; 500])).len() < 80);
    }
}
