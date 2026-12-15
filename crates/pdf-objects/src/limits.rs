//! Resource limits by what each is for: the caller's [`Bounds`], the live [`Budget`] each call
//! spends, and the family-wide constants [`HOPS`], [`LOOP_HOPS`], [`WORK_BYTES`] and
//! [`NUMBERS`].
//!
//! Every limit in the crate family is one of four kinds, and only the first is the caller's to
//! set:
//!
//! 1. **Hostile input ([`Bounds`], one [`Budget`] per call):** wherever a file's bytes drive the
//!    cost (decompression, reference chains, work that multiplies, decoded images, functions,
//!    and font programs), on every path that reads file data. Each cap of this kind bounds one
//!    of three things: what one stream or decoded item may come to ([`Bounds::stream_bytes`]),
//!    what one call may decode or allocate for file data in all ([`Bounds::memory`]), and how
//!    many steps one call may take over items the file drives ([`Bounds::work`]). A call makes
//!    one [`Budget`] from its [`Bounds`] and hands it down through every crate it reaches, so no
//!    crate keeps a cap of this kind of its own but for what parsing one object builds: the
//!    parser stops there at its own [`parse::Limits`](crate::parse::Limits) (2^25 values in one
//!    object by default, which can hold some 8 GiB at the worst), which the family's readers
//!    parse under as it is, as pdf-content-streams reads an operand as an object under a
//!    constant of its own; neither is lowered by a caller's [`Bounds`], and the objects a
//!    reading keeps aren't counted against them. The defaults ([`Bounds::DEFAULT`]) sit far
//!    above anything a real file reaches; they're settable only because hosts differ.
//! 2. **A rule of the API (constant):** what a caller may ask for, documented where it's asked
//!    for, such as the most pixels a render draws in one call.
//! 3. **Where PDFium or ISO 32000 stops (constant):** documented beside the rules it belongs to,
//!    such as the page tree's 1,024 levels; changing one would make `Rules::Pdfium` stop reading
//!    as PDFium does.
//! 4. **What an engine or the stack can't do (constant):** kept local to the code it protects,
//!    such as how deep a recursive reader goes ([`parse::NESTING`](crate::parse::NESTING)) or how
//!    many references a chain followed reference by reference passes through ([`HOPS`]).
//!
//! A [`Budget`] refuses a charge past its limit and leaves what it has used unchanged
//! ([`BudgetExhausted`]); only a release saturates. Behavioral modes are never limits: they're
//! options of the readers that take them.
//!
//! A stream's data is asked for within a budget here, for every reader of the family that uses
//! it ([`decoded`], [`decoded_standard`], [`decoded_charged`]): within what one stream may come
//! to ([`Budget::stream_limit`]), more than that distrusted, and what it's past told apart
//! ([`Refused`]), the stream's `stream_bytes`, which refuses it alone, or the call's memory.
//!
//! ```
//! use pdf_objects::limits::{Bounds, BudgetExhausted};
//!
//! // A host with less memory to give, set in a constant.
//! const SMALL: Bounds = Bounds::DEFAULT.with_memory(64 << 20).with_stream_bytes(16 << 20);
//!
//! let mut budget = SMALL.budget();
//! // One stream may decode to at most `stream_bytes`, and no more than what's left.
//! assert_eq!(budget.stream_limit(), 16 << 20);
//! budget.charge_memory(60 << 20).unwrap();
//! assert_eq!(budget.stream_limit(), 4 << 20);
//! // A charge past the limit is refused, and what's used stays as it was.
//! assert!(matches!(budget.charge_memory(5 << 20), Err(BudgetExhausted::Memory { .. })));
//! assert_eq!(budget.memory_used(), 60 << 20);
//! ```

use std::borrow::Cow;

use crate::{DecodedStream, ObjectId, Streams, Unreadable, Why};

/// How many indirect references a chain followed reference by reference passes through, at the
/// most, across the family: a number of ours (kind 4), past which a chain is
/// [`Why::Capped`], a loop told apart as the file's damage ([`LOOP_HOPS`]).
/// [`access`](crate::access) follows every chain through it, as does each reader of the family
/// that walks a chain itself.
pub const HOPS: usize = 32;

/// How many indirect references a chain is read through, at the most, to tell a loop from a chain
/// past [`HOPS`]: one that meets a reference again within them is a loop, the file's damage,
/// however long; one that goes on past [`HOPS`] and does neither within them is the reader's cap.
/// A number of ours (kind 4), as [`HOPS`] is: a read reads at most this many objects of a chain,
/// those past [`HOPS`] only to tell which.
pub const LOOP_HOPS: usize = 1024;

/// How many bytes scanned, rather than kept, count as one unit of [`Bounds::work`]: content
/// interpreted, re-read, or searched for an inline image's end.
pub const WORK_BYTES: u64 = 64;

/// ISO 32000-1's limit on the indirect objects a file holds, 8,388,607 (Annex C), which
/// ISO 32000-2 doesn't keep: where ISO 32000 stops (kind 3). The family's writer numbers
/// what it writes below it, so that a written file's cross-reference section, which lists every
/// number from 0, has at most that many rows. A file may hold objects above it all the same, so
/// a reader that numbers objects of its own beside a file's numbers them above it and asks the
/// file for each number it tries
/// ([`Overlay::searching_from`](crate::store::Overlay::searching_from)).
pub const NUMBERS: u32 = 8_388_607;

/// The caller's bounds on what reading a hostile file may cost: the only limits the family's
/// readers take from a caller. pdf-objects' parser, which they parse each object with, has its
/// own, which a caller using it alone sets ([`parse::Limits`](crate::parse::Limits)).
///
/// A call makes one [`Budget`] from them ([`Bounds::budget`]) and spends it through every crate
/// it reaches. A reading's cache of decoded streams keeps at most [`Bounds::memory`] bytes in
/// all, in its own scope, apart from any call's. Callers start from [`Bounds::DEFAULT`] and
/// change a field with the `const` setters ([`Bounds::with_stream_bytes`],
/// [`Bounds::with_memory`], [`Bounds::with_work`]), or on a copy (`bounds.memory = 64 << 20`).
/// Not exhaustive, as other bounds may come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Bounds {
    /// How many bytes one stream or one decoded item may come to (`256 MiB` by default). Past
    /// it, that one item is refused, as it would be alone, and the rest still reads.
    pub stream_bytes: usize,
    /// How many bytes one call may decode or allocate for file data in all (`2 GiB` by
    /// default, within a 32-bit `usize`). A reading's cache of decoded streams keeps at most as
    /// many. What parsing one object builds is the parser's to bound
    /// ([`parse::Limits`](crate::parse::Limits)), not this.
    pub memory: usize,
    /// How many steps one call may take over items the file drives (`2^30` by default): one
    /// unit an operator, a glyph, a charstring instruction, a tree node, an annotation, a field,
    /// or a hint entry, and one every [`WORK_BYTES`] bytes scanned.
    pub work: u64,
}

impl Bounds {
    /// The bounds a call reads under unless it's given others: `256 MiB` a stream, `2 GiB` of
    /// memory, and `2^30` units of work.
    pub const DEFAULT: Bounds = Bounds {
        stream_bytes: 256 << 20,
        memory: 2 << 30,
        work: 1 << 30,
    };

    /// Returns a copy with `stream_bytes` set.
    #[must_use]
    pub const fn with_stream_bytes(mut self, stream_bytes: usize) -> Bounds {
        self.stream_bytes = stream_bytes;
        self
    }

    /// Returns a copy with `memory` set.
    #[must_use]
    pub const fn with_memory(mut self, memory: usize) -> Bounds {
        self.memory = memory;
        self
    }

    /// Returns a copy with `work` set.
    #[must_use]
    pub const fn with_work(mut self, work: u64) -> Bounds {
        self.work = work;
        self
    }

    /// A fresh [`Budget`] for one call under these bounds.
    #[must_use]
    pub const fn budget(&self) -> Budget {
        Budget::from_bounds(self)
    }
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds::DEFAULT
    }
}

const fn min_usize(a: usize, b: usize) -> usize {
    if a < b { a } else { b }
}

/// What one call has spent of its [`Bounds`]: bytes decoded or allocated for file data, and
/// units of work.
///
/// One is made per call ([`Bounds::budget`]) and handed down as `&mut Budget` through every crate
/// the call reaches, so what they spend together stays under one ceiling. A host that wants one
/// budget across calls, such as one drawing a page in tiles, passes the same one to each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    stream_bytes: usize,
    memory_limit: usize,
    memory_used: usize,
    work_limit: u64,
    work_used: u64,
    /// Why it gives no more decodes ([`Budget::failed_past`]).
    failed_past: Option<BudgetExhausted>,
}

impl Budget {
    /// A fresh [`Budget`] under `bounds` ([`Bounds::budget`]).
    #[must_use]
    pub const fn from_bounds(bounds: &Bounds) -> Budget {
        Budget {
            stream_bytes: bounds.stream_bytes,
            memory_limit: bounds.memory,
            memory_used: 0,
            work_limit: bounds.work,
            work_used: 0,
            failed_past: None,
        }
    }

    /// A [`Budget`] that never runs out: `usize::MAX` bytes a stream and in all, and `u64::MAX`
    /// units of work.
    #[must_use]
    pub const fn unlimited() -> Budget {
        Budget {
            stream_bytes: usize::MAX,
            memory_limit: usize::MAX,
            memory_used: 0,
            work_limit: u64::MAX,
            work_used: 0,
            failed_past: None,
        }
    }

    /// Moves the budget out, for something that runs past the call that hands it over, such as an
    /// iterator, to own and give back, and leaves one with nothing to spend in its place: what's
    /// charged to it meanwhile is refused, so nothing is spent twice. Giving it back is assigning
    /// it again.
    ///
    /// ```
    /// use pdf_objects::limits::{Bounds, Budget};
    ///
    /// let mut budget = Bounds::DEFAULT.with_work(10).budget();
    /// let mut lent = budget.take();
    /// assert!(budget.charge_work(1).is_err());
    /// lent.charge_work(4).unwrap();
    /// budget = lent;
    /// assert_eq!(budget.work_remaining(), 6);
    /// ```
    #[must_use = "the budget taken is what's left to spend: give it back"]
    pub fn take(&mut self) -> Budget {
        std::mem::replace(
            self,
            Budget {
                stream_bytes: 0,
                memory_limit: 0,
                memory_used: 0,
                work_limit: 0,
                work_used: 0,
                failed_past: None,
            },
        )
    }

    /// How many bytes one stream or decoded item may come to ([`Bounds::stream_bytes`]).
    #[must_use]
    #[inline]
    pub const fn stream_bytes(&self) -> usize {
        self.stream_bytes
    }

    /// How many bytes the call may charge in all ([`Bounds::memory`]).
    #[must_use]
    #[inline]
    pub const fn memory_limit(&self) -> usize {
        self.memory_limit
    }

    /// How many bytes are charged now.
    #[must_use]
    #[inline]
    pub const fn memory_used(&self) -> usize {
        self.memory_used
    }

    /// How many bytes are left before [`Self::charge_memory`] refuses.
    #[must_use]
    #[inline]
    pub const fn memory_remaining(&self) -> usize {
        self.memory_limit.saturating_sub(self.memory_used)
    }

    /// How many units of work the call may charge in all ([`Bounds::work`]).
    #[must_use]
    #[inline]
    pub const fn work_limit(&self) -> u64 {
        self.work_limit
    }

    /// How many units of work are charged now.
    #[must_use]
    #[inline]
    pub const fn work_used(&self) -> u64 {
        self.work_used
    }

    /// How many units of work are left before [`Self::charge_work`] refuses.
    #[must_use]
    #[inline]
    pub const fn work_remaining(&self) -> u64 {
        self.work_limit.saturating_sub(self.work_used)
    }

    /// How many bytes the next stream or decoded item may come to: the lesser of
    /// [`Self::stream_bytes`] and [`Self::memory_remaining`]. An item cut at the first is refused
    /// alone; at the second, the call has run out.
    #[must_use]
    #[inline]
    pub const fn stream_limit(&self) -> usize {
        min_usize(self.stream_bytes, self.memory_remaining())
    }

    /// Charges `bytes` against the call's memory.
    ///
    /// # Errors
    ///
    /// [`BudgetExhausted::Memory`] where `self.memory_used() + bytes` would pass
    /// `self.memory_limit()` (or overflow); what's used is left as it was.
    #[inline]
    pub fn charge_memory(&mut self, bytes: usize) -> Result<(), BudgetExhausted> {
        match self.memory_used.checked_add(bytes) {
            Some(next) if next <= self.memory_limit => {
                self.memory_used = next;
                Ok(())
            }
            _ => Err(BudgetExhausted::Memory {
                used: self.memory_used,
                requested: bytes,
                limit: self.memory_limit,
            }),
        }
    }

    /// Gives back `bytes` charged for a buffer let go or a cache entry evicted, down to zero at
    /// the least.
    #[inline]
    pub fn release_memory(&mut self, bytes: usize) {
        self.memory_used = self.memory_used.saturating_sub(bytes);
    }

    /// Charges `units` of work.
    ///
    /// # Errors
    ///
    /// [`BudgetExhausted::Work`] where `self.work_used() + units` would pass
    /// `self.work_limit()` (or overflow); what's used is left as it was.
    #[inline]
    pub fn charge_work(&mut self, units: u64) -> Result<(), BudgetExhausted> {
        match self.work_used.checked_add(units) {
            Some(next) if next <= self.work_limit => {
                self.work_used = next;
                Ok(())
            }
            _ => Err(BudgetExhausted::Work {
                used: self.work_used,
                requested: units,
                limit: self.work_limit,
            }),
        }
    }

    /// Charges the work a decode that failed did ([`Unreadable::spent`]): a unit each
    /// [`WORK_BYTES`] bytes it wrote, through every filter of its chain. It's charged whatever's
    /// told of the failure, a sink wanting it or not, since the decode was done either way; and
    /// by the reader that asked for the data and goes without it, as a decode that gives its data
    /// is charged by the reader that keeps it. Past what's left of the work it's refused, what's
    /// used left as it was, and from then the budget gives no more decodes
    /// ([`Budget::failed_past`]): what a file's failed decodes cost ends at the work, however
    /// often it names them.
    ///
    /// ```
    /// use pdf_objects::limits::{Bounds, BudgetExhausted};
    /// use pdf_objects::{ObjectId, Unreadable, Why};
    ///
    /// let failed = Unreadable::new(ObjectId::new(4, 0), Why::Damaged, "4 0 R doesn't decode");
    /// let mut budget = Bounds::DEFAULT.with_work(100).budget();
    /// budget.charge_failed(&failed.clone().with_spent(64 * 60)).unwrap();
    /// assert_eq!(budget.work_used(), 60);
    /// let refused = budget.charge_failed(&failed.with_spent(64 * 41));
    /// let past = BudgetExhausted::Work { used: 60, requested: 41, limit: 100 };
    /// assert_eq!(refused, Err(past));
    /// assert_eq!((budget.work_used(), budget.failed_past()), (60, Some(past)));
    /// ```
    ///
    /// # Errors
    ///
    /// [`BudgetExhausted::Work`] where the work is past what's left.
    pub fn charge_failed(&mut self, unreadable: &Unreadable) -> Result<(), BudgetExhausted> {
        let units = (unreadable.spent() as u64).div_ceil(WORK_BYTES);
        let charged = self.charge_work(units);
        if let Err(exhausted) = charged {
            self.failed_past = Some(exhausted);
        }
        charged
    }

    /// Why the budget gives no more decodes: the charge for a failed decode's work it refused
    /// ([`Budget::charge_failed`]); none until it refuses one. A reader that decodes within the
    /// budget asks this first ([`decoded`], pdf-content-streams' joins), so that a file whose
    /// streams fail isn't decoded again and again once their work is past what's left.
    #[must_use]
    pub const fn failed_past(&self) -> Option<BudgetExhausted> {
        self.failed_past
    }
}

impl Default for Budget {
    fn default() -> Budget {
        Bounds::DEFAULT.budget()
    }
}

/// A charge a [`Budget`] refused ([`Budget::charge_memory`], [`Budget::charge_work`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum BudgetExhausted {
    /// The call's memory ran out.
    #[error("memory budget exceeded ({used} + {requested} > {limit} bytes)")]
    Memory {
        /// Bytes already charged.
        used: usize,
        /// Bytes asked for.
        requested: usize,
        /// The call's memory ([`Bounds::memory`]).
        limit: usize,
    },
    /// The call's work ran out.
    #[error("work budget exceeded ({used} + {requested} > {limit} units)")]
    Work {
        /// Units already charged.
        used: u64,
        /// Units asked for.
        requested: u64,
        /// The call's work ([`Bounds::work`]).
        limit: u64,
    },
}

impl Budget {
    /// What's run out where an item asked for within [`Self::stream_limit`] comes to more: the
    /// call's memory, where what's left of it was the lesser of the two, or as much, at least a
    /// byte more than what's left asked for ([`BudgetExhausted::Memory`]); none where the item is
    /// past [`Self::stream_bytes`] alone, which refuses that item alone and leaves the call to
    /// read on, nor where nothing can be past what's left (`usize::MAX` bytes, as an unlimited
    /// budget has). So a budget whose memory is no more than its `stream_bytes` from the start
    /// answers with the memory for the first item past them. A reader that decodes or joins an
    /// item itself, within that limit, tells the two apart by this, as [`decoded`] does a stream.
    ///
    /// ```
    /// use pdf_objects::limits::{Bounds, BudgetExhausted};
    ///
    /// let mut budget = Bounds::DEFAULT.with_stream_bytes(64).with_memory(100).budget();
    /// assert_eq!(budget.past_memory(), None);
    /// budget.charge_memory(40).unwrap();
    /// assert_eq!(
    ///     budget.past_memory(),
    ///     Some(BudgetExhausted::Memory { used: 40, requested: 61, limit: 100 })
    /// );
    /// // Nothing is past an unlimited budget's memory.
    /// assert_eq!(pdf_objects::limits::Budget::unlimited().past_memory(), None);
    /// ```
    #[must_use]
    pub const fn past_memory(&self) -> Option<BudgetExhausted> {
        let room = self.memory_remaining();
        // No item comes to more than `usize::MAX` bytes.
        if room > self.stream_bytes || room == usize::MAX {
            return None;
        }
        Some(BudgetExhausted::Memory {
            used: self.memory_used,
            requested: room.saturating_add(1),
            limit: self.memory_limit,
        })
    }
}

/// Why stream data asked for within a [`Budget`]'s [`Budget::stream_limit`] isn't given
/// ([`decoded`], [`decoded_standard`], [`decoded_charged`]), or why a stream a reader asked for
/// itself is refused where it came to more ([`Refused::past`]): the stream alone, as its reader
/// says why; or the call's budget, run out.
///
/// Exhaustive on purpose: each caller maps both arms to its own error, keeping that error's
/// shape (a budget's running out its own `Budget`, a stream past the budget's `stream_bytes`
/// its own refusal of one item), so an arm added later should fail to build at each of them,
/// not fall to a wildcard that would make a cap, or nothing, of it.
///
/// Another type than [`serialize::Refused`](crate::serialize::Refused), why an object isn't
/// written; each is named by its module.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
pub enum Refused {
    /// The stream alone doesn't read, as its [`Unreadable`] says why: past the budget's
    /// [`stream_bytes`](Budget::stream_bytes) it's [`Why::Limit`], in the reader's words, or
    /// `"{id} R decodes past {stream_bytes} bytes"` where what gave it gave more than it was
    /// asked for; for any other reason, the reader's. The rest of the call reads on, or not, as
    /// the caller's use of the stream says ([`Unreadable::goes_without`]).
    #[error(transparent)]
    Unreadable(Unreadable),
    /// The call's budget ran out: its memory, where what's left of it was the lesser of the
    /// limit's two and the stream came to more ([`Budget::past_memory`]); or its work, where what
    /// a failed decode spent is past what's left ([`Budget::charge_failed`]), from when it gives
    /// no more decodes ([`Budget::failed_past`]).
    #[error(transparent)]
    Budget(BudgetExhausted),
}

impl Refused {
    /// Why stream `id`, asked for within `budget`'s [`Budget::stream_limit`], isn't given where
    /// it came to more: the budget's memory, where what's left of it was the lesser, or as much,
    /// and could be past ([`Budget::past_memory`]: never an unlimited budget's); else the stream
    /// past the budget's `stream_bytes` alone, as
    /// `unreadable` says ([`Why::Limit`], what gave it said so), or in the family's words where
    /// none's given, what gave it having given more than it was asked for. A reader that joins
    /// streams within that limit, or decodes one itself, says why it stopped by this.
    ///
    /// ```
    /// use pdf_objects::limits::{Bounds, Refused};
    /// use pdf_objects::{ObjectId, Why};
    ///
    /// let mut budget = Bounds::DEFAULT.with_stream_bytes(64).with_memory(100).budget();
    /// let id = ObjectId::new(7, 0);
    /// let Refused::Unreadable(past) = Refused::past(&budget, id, None) else {
    ///     panic!("past the stream's limit alone");
    /// };
    /// assert_eq!((past.why, &*past.message), (Why::Limit, "7 0 R decodes past 64 bytes"));
    /// budget.charge_memory(50).unwrap();
    /// assert!(matches!(Refused::past(&budget, id, None), Refused::Budget(_)));
    /// ```
    #[must_use]
    pub fn past(budget: &Budget, id: ObjectId, unreadable: Option<Unreadable>) -> Refused {
        if let Some(exhausted) = budget.past_memory() {
            return Refused::Budget(exhausted);
        }
        Refused::Unreadable(unreadable.unwrap_or_else(|| {
            let cap = budget.stream_bytes();
            Unreadable::new(id, Why::Limit, format!("{id} R decodes past {cap} bytes"))
        }))
    }
}

/// Stream `id`'s data, asked of `streams` within `budget`'s [`Budget::stream_limit`] (the lesser
/// of its `stream_bytes` and what's left of its memory), what gave it distrusted: more than it
/// was asked for is past that limit, whatever it says. What it gives isn't charged: the caller
/// charges what it keeps, or gives the data to what charges it as it holds it; [`decoded_charged`]
/// charges it to the budget's memory. What a decode that failed did is charged to the work
/// ([`Budget::charge_failed`]), whatever the caller makes of the failure, and once that's past
/// what's left nothing more is decoded ([`Budget::failed_past`]).
///
/// ```
/// use pdf_objects::limits::{self, Bounds, Refused};
/// use pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams, resolve_fn};
///
/// let nothing = resolve_fn(|_: ObjectId| None::<&Object>);
/// let streams = WithStreams::new(nothing, |id: ObjectId, _: usize| match id.number {
///     4 => Ok(b"0 0 m".to_vec()),
///     5 => Ok(vec![0; 100]),
///     _ => Err(Unreadable::new(id, Why::Damaged, "it doesn't decode")),
/// });
/// let mut budget = Bounds::DEFAULT.with_stream_bytes(64).with_memory(100).budget();
/// let given = limits::decoded(&streams, ObjectId::new(4, 0), &mut budget).unwrap();
/// assert_eq!((&*given, budget.memory_used()), (&b"0 0 m"[..], 0));
/// let past = limits::decoded(&streams, ObjectId::new(5, 0), &mut budget);
/// let Err(Refused::Unreadable(past)) = past else {
///     panic!("past the stream's limit");
/// };
/// assert_eq!(past.why, Why::Limit);
/// // Past what's left of the memory, which is less than a stream may come to, the call's run out.
/// budget.charge_memory(50).unwrap();
/// let refused = limits::decoded(&streams, ObjectId::new(5, 0), &mut budget);
/// assert!(matches!(refused, Err(Refused::Budget(_))));
/// ```
///
/// # Errors
///
/// [`Refused::Budget`] past what's left of the budget's memory where that's the lesser of the
/// two, and where a failed decode's work is past what's left of the budget's, or was before
/// ([`Budget::failed_past`]); [`Refused::Unreadable`] past its `stream_bytes` ([`Why::Limit`]),
/// and with every other [`Unreadable`] `streams` give.
pub fn decoded<'s, S: Streams + ?Sized>(
    streams: &'s S,
    id: ObjectId,
    budget: &mut Budget,
) -> Result<Cow<'s, [u8]>, Refused> {
    if let Some(exhausted) = budget.failed_past() {
        return Err(Refused::Budget(exhausted));
    }
    let limit = budget.stream_limit();
    match streams.decoded(id, limit) {
        // What gave it is distrusted: past the limit is past it.
        Ok(data) if data.len() > limit => Err(Refused::past(budget, id, None)),
        Ok(data) => Ok(data),
        Err(unreadable) => Err(refused(budget, id, unreadable)),
    }
}

/// Stream `id`'s data through its leading standard filters, and the filters left
/// ([`Streams::decoded_standard`]), asked of `streams` within `budget`'s
/// [`Budget::stream_limit`] as [`decoded`] asks a stream's data, more than that distrusted; what it
/// gives not charged, and what a failed decode did charged to the work.
///
/// # Errors
///
/// As [`decoded`] refuses.
pub fn decoded_standard<'s, S: Streams + ?Sized>(
    streams: &'s S,
    id: ObjectId,
    budget: &mut Budget,
) -> Result<DecodedStream<'s>, Refused> {
    if let Some(exhausted) = budget.failed_past() {
        return Err(Refused::Budget(exhausted));
    }
    let limit = budget.stream_limit();
    match streams.decoded_standard(id, limit) {
        Ok(decoded) if decoded.data.len() > limit => Err(Refused::past(budget, id, None)),
        Ok(decoded) => Ok(decoded),
        Err(unreadable) => Err(refused(budget, id, unreadable)),
    }
}

/// Stream `id`'s data, asked as [`decoded`] asks it, charged to `budget`'s memory, for the caller
/// to give back once it lets the data go ([`Budget::release_memory`]). Within what's left of the
/// memory, which the data was asked within, the charge can't be refused.
///
/// # Errors
///
/// As [`decoded`] refuses.
pub fn decoded_charged<'s, S: Streams + ?Sized>(
    streams: &'s S,
    id: ObjectId,
    budget: &mut Budget,
) -> Result<Cow<'s, [u8]>, Refused> {
    let data = decoded(streams, id, budget)?;
    budget.charge_memory(data.len()).map_err(Refused::Budget)?;
    Ok(data)
}

/// Why stream `id`'s data, asked for within `budget`'s stream limit, wasn't given, as
/// `unreadable` says, what its decode spent charged ([`Budget::charge_failed`]): the call's
/// work, where that's past what's left; past the limit ([`Why::Limit`]) as [`Refused::past`]
/// tells it; the rest the reader's.
fn refused(budget: &mut Budget, id: ObjectId, unreadable: Unreadable) -> Refused {
    if let Err(exhausted) = budget.charge_failed(&unreadable) {
        return Refused::Budget(exhausted);
    }
    match unreadable.why {
        Why::Limit => Refused::past(budget, id, Some(unreadable)),
        _ => Refused::Unreadable(unreadable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defaults, and each `const` setter changing its field alone, in
    /// a `const` as a caller outside the crate sets them.
    #[test]
    fn bounds_default_and_const_setters() {
        assert_eq!(Bounds::default(), Bounds::DEFAULT);
        assert_eq!(Bounds::DEFAULT.stream_bytes, 256 << 20);
        assert_eq!(Bounds::DEFAULT.memory, 2 << 30);
        assert_eq!(Bounds::DEFAULT.work, 1 << 30);
        const SET: Bounds = Bounds::DEFAULT
            .with_stream_bytes(1)
            .with_memory(2)
            .with_work(3);
        assert_eq!((SET.stream_bytes, SET.memory, SET.work), (1, 2, 3));
        let only = |bounds: Bounds| {
            let d = Bounds::DEFAULT;
            [
                bounds.stream_bytes != d.stream_bytes,
                bounds.memory != d.memory,
                bounds.work != d.work,
            ]
        };
        assert_eq!(
            only(Bounds::DEFAULT.with_stream_bytes(1)),
            [true, false, false]
        );
        assert_eq!(only(Bounds::DEFAULT.with_memory(1)), [false, true, false]);
        assert_eq!(only(Bounds::DEFAULT.with_work(1)), [false, false, true]);
        let budget = SET.budget();
        assert_eq!(budget, Budget::from_bounds(&SET));
        assert_eq!(
            (
                budget.stream_bytes(),
                budget.memory_limit(),
                budget.work_limit()
            ),
            (1, 2, 3)
        );
        assert_eq!(Budget::default(), Bounds::DEFAULT.budget());
        assert_eq!(HOPS, 32);
        assert_eq!(WORK_BYTES, 64);
    }

    /// A stream may come to `stream_bytes` while the call has more left
    /// than that, and to what's left once it hasn't.
    #[test]
    fn a_streams_limit_is_the_lesser_of_stream_bytes_and_whats_left() {
        let mut budget = Bounds::DEFAULT
            .with_stream_bytes(40)
            .with_memory(100)
            .budget();
        assert_eq!(budget.stream_bytes(), 40);
        assert_eq!(budget.stream_limit(), 40);
        budget.charge_memory(60).unwrap();
        assert_eq!(budget.stream_limit(), 40);
        budget.charge_memory(25).unwrap();
        assert_eq!(budget.stream_limit(), 15);
        budget.charge_memory(15).unwrap();
        assert_eq!(budget.stream_limit(), 0);
        assert_eq!(budget.stream_bytes(), 40);
        budget.release_memory(70);
        assert_eq!(budget.stream_limit(), 40);
        let unlimited = Budget::unlimited();
        assert_eq!(unlimited.stream_limit(), usize::MAX);
    }

    #[test]
    fn budget_tracks_bytes_work_release_and_overflow() {
        let mut budget = Bounds::DEFAULT.with_memory(100).with_work(10).budget();
        assert_eq!(budget.memory_limit(), 100);
        assert_eq!(budget.memory_used(), 0);
        assert_eq!(budget.memory_remaining(), 100);

        budget.charge_memory(60).unwrap();
        assert_eq!(budget.memory_used(), 60);
        assert_eq!(budget.memory_remaining(), 40);

        // A refused charge leaves what's used as it was, and says why.
        let err = budget.charge_memory(41).unwrap_err();
        assert_eq!(
            err,
            BudgetExhausted::Memory {
                used: 60,
                requested: 41,
                limit: 100,
            }
        );
        assert_eq!(
            err.to_string(),
            "memory budget exceeded (60 + 41 > 100 bytes)"
        );
        assert_eq!(budget.memory_used(), 60);

        // One that would overflow is refused, not wrapped.
        assert!(matches!(
            budget.charge_memory(usize::MAX),
            Err(BudgetExhausted::Memory { used: 60, .. })
        ));
        assert_eq!(budget.memory_used(), 60);

        // A charge up to the limit exactly is taken.
        budget.charge_memory(40).unwrap();
        assert_eq!(budget.memory_remaining(), 0);

        // A release gives back headroom, and saturates at 0.
        budget.release_memory(75);
        assert_eq!(budget.memory_used(), 25);
        budget.release_memory(1000);
        assert_eq!(budget.memory_used(), 0);

        // Work is charged as bytes are.
        budget.charge_work(10).unwrap();
        assert_eq!(budget.work_used(), 10);
        assert_eq!(budget.work_remaining(), 0);
        let err = budget.charge_work(1).unwrap_err();
        assert_eq!(
            err,
            BudgetExhausted::Work {
                used: 10,
                requested: 1,
                limit: 10,
            }
        );
        assert_eq!(err.to_string(), "work budget exceeded (10 + 1 > 10 units)");
        assert_eq!(budget.work_used(), 10);
        assert!(matches!(
            budget.charge_work(u64::MAX),
            Err(BudgetExhausted::Work { used: 10, .. })
        ));
        assert_eq!(budget.work_used(), 10);

        let unlimited = Budget::unlimited();
        assert_eq!(unlimited.memory_remaining(), usize::MAX);
        assert_eq!(unlimited.work_remaining(), u64::MAX);
    }

    /// What an item past the stream limit is past: the memory where what's
    /// left of it is no more than `stream_bytes`, equal among it, at a byte
    /// more than what's left; else `stream_bytes` alone.
    #[test]
    fn an_item_past_the_limit_is_past_the_memory_where_thats_the_lesser_or_as_much() {
        let mut budget = Bounds::DEFAULT
            .with_stream_bytes(40)
            .with_memory(100)
            .budget();
        assert_eq!(budget.past_memory(), None);
        budget.charge_memory(59).unwrap();
        assert_eq!(budget.past_memory(), None);
        budget.charge_memory(1).unwrap();
        assert_eq!(
            budget.past_memory(),
            Some(BudgetExhausted::Memory {
                used: 60,
                requested: 41,
                limit: 100,
            })
        );
        budget.charge_memory(40).unwrap();
        assert_eq!(
            budget.past_memory(),
            Some(BudgetExhausted::Memory {
                used: 100,
                requested: 1,
                limit: 100,
            })
        );
        // A budget whose memory is as much as its stream limit from the
        // start answers with the memory; an unlimited one, whose memory
        // nothing can be past, never does.
        let even = Bounds::DEFAULT
            .with_stream_bytes(40)
            .with_memory(40)
            .budget();
        assert_eq!(
            even.past_memory(),
            Some(BudgetExhausted::Memory {
                used: 0,
                requested: 41,
                limit: 40,
            })
        );
        let unlimited = Budget::unlimited();
        assert_eq!(unlimited.past_memory(), None);
        let id = ObjectId::new(7, 0);
        let past = Unreadable::new(id, Why::Limit, "7 0 R is past its limit");
        assert_eq!(
            Refused::past(&unlimited, id, Some(past.clone())),
            Refused::Unreadable(past)
        );
    }

    /// Objects 1 to 6 as streams whose data `data` gives: 1 the six bytes
    /// "abcdef", 2 more than it's asked for, 3 past its limit as the reader
    /// says, 4 damaged, 5 locked, 6 a standard filter's data and an image's
    /// filter left.
    fn streams() -> impl Streams {
        use crate::{FilterStep, FilterTail};
        struct Given;
        impl Streams for Given {
            fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
                let why = |why| Err(Unreadable::new(id, why, format!("{id} R: {why:?}")));
                match id.number {
                    1 => match limit {
                        6.. => Ok(Cow::Borrowed(b"abcdef")),
                        _ => why(Why::Limit),
                    },
                    2 => Ok(Cow::Owned(vec![0; limit.saturating_add(1)])),
                    3 => why(Why::Limit),
                    4 => why(Why::Damaged),
                    _ => why(Why::Locked),
                }
            }

            fn decoded_standard(
                &self,
                id: ObjectId,
                limit: usize,
            ) -> Result<DecodedStream<'_>, Unreadable> {
                match id.number {
                    6 => {
                        let dct = FilterStep::new(&b"DCTDecode"[..], None);
                        let tail = FilterTail::new(dct, Vec::new());
                        Ok(DecodedStream::new(Cow::Borrowed(b"ab"), Some(tail)))
                    }
                    _ => self
                        .decoded(id, limit)
                        .map(|data| DecodedStream::new(data, None)),
                }
            }
        }
        Given
    }

    /// A stream is asked for within the budget's stream limit, more than
    /// that distrusted, and what it's past told apart: `stream_bytes` the
    /// stream's alone, in the reader's words where it said so, else the
    /// family's; what's left of the memory the call's. Nothing is charged
    /// but by `decoded_charged`, its data's length.
    #[test]
    fn a_stream_is_asked_within_the_limit_and_what_its_past_told_apart() {
        let streams = streams();
        let id = |n| ObjectId::new(n, 0);
        let mut budget = Bounds::DEFAULT
            .with_stream_bytes(8)
            .with_memory(100)
            .budget();
        assert_eq!(&*decoded(&streams, id(1), &mut budget).unwrap(), b"abcdef");
        assert_eq!(budget.memory_used(), 0);
        let past = |refused: Result<_, Refused>| match refused {
            Err(Refused::Unreadable(unreadable)) if unreadable.why == Why::Limit => {
                unreadable.message.to_string()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            past(decoded(&streams, id(2), &mut budget)),
            "2 0 R decodes past 8 bytes"
        );
        assert_eq!(past(decoded(&streams, id(3), &mut budget)), "3 0 R: Limit");
        let why = |refused: Result<Cow<'_, [u8]>, Refused>| match refused {
            Err(Refused::Unreadable(unreadable)) => unreadable.why,
            other => panic!("{other:?}"),
        };
        assert_eq!(why(decoded(&streams, id(4), &mut budget)), Why::Damaged);
        assert_eq!(why(decoded(&streams, id(5), &mut budget)), Why::Locked);
        let standard = decoded_standard(&streams, id(6), &mut budget).unwrap();
        assert_eq!(&*standard.data, b"ab");
        assert!(standard.tail.is_some());
        assert!(matches!(
            decoded_standard(&streams, id(2), &mut budget),
            Err(Refused::Unreadable(Unreadable {
                why: Why::Limit,
                ..
            }))
        ));

        // Charged, its length, given back by the caller.
        assert_eq!(
            &*decoded_charged(&streams, id(1), &mut budget).unwrap(),
            b"abcdef"
        );
        assert_eq!(budget.memory_used(), 6);
        assert!(decoded_charged(&streams, id(4), &mut budget).is_err());
        assert_eq!(budget.memory_used(), 6);

        // What's left of the memory the lesser: the call's run out, a byte
        // more than what's left asked for, nothing more charged.
        budget.charge_memory(89).unwrap();
        assert_eq!(budget.stream_limit(), 5);
        let exhausted = BudgetExhausted::Memory {
            used: 95,
            requested: 6,
            limit: 100,
        };
        for n in [1, 2, 3] {
            assert_eq!(
                decoded_charged(&streams, id(n), &mut budget),
                Err(Refused::Budget(exhausted)),
                "{n}"
            );
        }
        assert_eq!(budget.memory_used(), 95);
        // A reason of the reader's own stays its own.
        assert_eq!(why(decoded(&streams, id(5), &mut budget)), Why::Locked);
    }

    /// What a failed decode wrote is charged to the work, a unit each
    /// `WORK_BYTES`, whatever it failed for, as the call's own where it's
    /// past what's left; and from then the budget gives no decode, the
    /// stream not asked for: a file that names failing streams again and
    /// again is decoded no more once their work's spent. Data given is
    /// charged no work.
    #[test]
    fn a_failed_decodes_work_is_charged_and_past_it_nothing_is_decoded() {
        use std::cell::Cell;

        /// Stream 1 gives eight bytes; 2 is damaged after writing 640; 3
        /// is past its limit after writing what it was asked for; each
        /// asking counted.
        struct Spending(Cell<u32>);
        impl Streams for Spending {
            fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
                self.0.set(self.0.get() + 1);
                let failed = |why| Unreadable::new(id, why, "failed");
                match id.number {
                    1 => Ok(Cow::Borrowed(b"abcdefgh")),
                    2 => Err(failed(Why::Damaged).with_spent(640)),
                    _ => Err(failed(Why::Limit).with_spent(limit)),
                }
            }
        }
        let id = |n| ObjectId::new(n, 0);
        let streams = Spending(Cell::new(0));
        let mut budget = Bounds::DEFAULT
            .with_stream_bytes(1 << 10)
            .with_work(30)
            .budget();
        assert!(decoded(&streams, id(1), &mut budget).is_ok());
        assert_eq!(budget.work_used(), 0);
        let why = |refused| match refused {
            Err(Refused::Unreadable(unreadable)) => unreadable.why,
            other => panic!("{other:?}"),
        };
        assert_eq!(why(decoded(&streams, id(2), &mut budget)), Why::Damaged);
        assert_eq!(budget.work_used(), 10);
        assert_eq!(why(decoded(&streams, id(2), &mut budget)), Why::Damaged);
        assert_eq!(budget.work_used(), 20);
        // 1,024 bytes are 16 units, past the 10 left; refused, nothing
        // more charged, and every decode after refused unasked.
        let past = BudgetExhausted::Work {
            used: 20,
            requested: 16,
            limit: 30,
        };
        let refused = decoded(&streams, id(3), &mut budget);
        assert_eq!(refused, Err(Refused::Budget(past)));
        assert_eq!(budget.failed_past(), Some(past));
        assert_eq!(streams.0.get(), 4);
        for n in [1, 2, 3] {
            assert!(matches!(
                decoded(&streams, id(n), &mut budget),
                Err(Refused::Budget(BudgetExhausted::Work { used: 20, .. }))
            ));
            assert!(decoded_standard(&streams, id(n), &mut budget).is_err());
        }
        assert_eq!(streams.0.get(), 4, "nothing asked once it's past");
        assert_eq!(budget.work_used(), 20);
    }

    /// A budget taken is the whole of it, what's spent included, and what's
    /// left in its place refuses every charge until it's given back.
    #[test]
    fn a_budget_taken_leaves_nothing_to_spend_until_its_given_back() {
        let mut budget = Bounds::DEFAULT
            .with_stream_bytes(8)
            .with_memory(100)
            .with_work(10)
            .budget();
        budget.charge_memory(30).unwrap();
        budget.charge_work(3).unwrap();
        let whole = budget.clone();
        let mut lent = budget.take();
        assert_eq!(lent, whole);
        assert_eq!(budget.stream_limit(), 0);
        assert!(budget.charge_memory(1).is_err());
        assert!(budget.charge_work(1).is_err());
        assert_eq!((budget.memory_used(), budget.work_used()), (0, 0));
        lent.charge_work(2).unwrap();
        budget = lent;
        assert_eq!(budget.work_remaining(), 5);
        assert_eq!(budget.memory_remaining(), 70);
        assert_eq!(budget.stream_limit(), 8);
    }
}
