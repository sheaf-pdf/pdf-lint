//! Domain-neutral resource bounds ([`Bounds`]) and cumulative live accounting ([`Budget`]).
//!
//! [`Bounds`] holds **resource caps only**—never behavioral modes—so upper crates can share one
//! canonical set of universal limits (`nesting`, `hops`, `stream_bytes`, `memory_budget`, `items`,
//! `work`) alongside their own domain-unique caps rather than duplicating fields or nesting
//! diamond copies of lower-crate `Limits`.
//!
//! [`Budget`] tracks cumulative byte and work/fuel consumption across nested calls (for example,
//! content interpretation calling into font loading, form appearance synthesis, and image
//! decoding).

use crate::parse;

/// Default maximum indirect reference hops followed for a single object lookup ([`Bounds::hops`]).
pub const DEFAULT_HOPS: usize = 32;

/// Default maximum decompressed bytes permitted for a single stream ([`Bounds::stream_bytes`],
/// 256 MiB).
pub const DEFAULT_STREAM_BYTES: usize = 256 << 20;

/// Default cumulative memory budget across a session or operation ([`Bounds::memory_budget`],
/// 1 GiB).
pub const DEFAULT_MEMORY_BUDGET: usize = 1 << 30;

/// Default maximum items, tree nodes, fields, or annotations visited in one operation
/// ([`Bounds::items`]).
pub const DEFAULT_ITEMS: usize = 1_000_000;

/// Default maximum abstract work/fuel units across an operation ([`Bounds::work`]).
pub const DEFAULT_WORK: u64 = 1 << 24;

/// Shared, domain-neutral resource bounds enforced across the PDF crate family.
///
/// Holds resource caps only—never behavioral modes. Callers typically start from
/// [`Bounds::DEFAULT`] and adjust specific fields, or combine two sets with [`Bounds::narrower`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Bounds {
    /// Maximum nesting depth for recursive containers, trees, form/layer stacks, or chains
    /// (`256` by default).
    pub nesting: usize,
    /// Maximum indirect reference hops followed for a single lookup (`32` by default).
    pub hops: usize,
    /// Maximum decompressed bytes permitted for a single stream (`256 MiB` by default).
    pub stream_bytes: usize,
    /// Maximum cumulative decoded/retained bytes across a session or operation (`1 GiB` by
    /// default).
    pub memory_budget: usize,
    /// Maximum items, tree nodes, fields, annotations, or entries visited in one operation
    /// (`1_000_000` by default).
    pub items: usize,
    /// Maximum abstract work/fuel units (interpreter operators, glyph instructions, PostScript
    /// operations, or traversal steps; `16_777_216` by default).
    pub work: u64,
}

impl Bounds {
    /// Default bounds suitable for untrusted real-world PDFs.
    pub const DEFAULT: Bounds = Bounds {
        nesting: parse::NESTING,
        hops: DEFAULT_HOPS,
        stream_bytes: DEFAULT_STREAM_BYTES,
        memory_budget: DEFAULT_MEMORY_BUDGET,
        items: DEFAULT_ITEMS,
        work: DEFAULT_WORK,
    };

    /// Returns the componentwise minimum of `self` and `other`.
    ///
    /// Destructures every field exhaustively so adding a new field to [`Bounds`] requires
    /// updating this method at compile time.
    #[must_use]
    pub const fn narrower(self, other: Bounds) -> Bounds {
        let Bounds {
            nesting: a_nesting,
            hops: a_hops,
            stream_bytes: a_stream_bytes,
            memory_budget: a_memory_budget,
            items: a_items,
            work: a_work,
        } = self;
        let Bounds {
            nesting: b_nesting,
            hops: b_hops,
            stream_bytes: b_stream_bytes,
            memory_budget: b_memory_budget,
            items: b_items,
            work: b_work,
        } = other;
        Bounds {
            nesting: min_usize(a_nesting, b_nesting),
            hops: min_usize(a_hops, b_hops),
            stream_bytes: min_usize(a_stream_bytes, b_stream_bytes),
            memory_budget: min_usize(a_memory_budget, b_memory_budget),
            items: min_usize(a_items, b_items),
            work: min_u64(a_work, b_work),
        }
    }

    /// Derives [`parse::Limits`] from `self.nesting` while preserving [`parse::Limits::DEFAULT`]'s
    /// per-object value cap.
    #[must_use]
    pub const fn parser_limits(self) -> parse::Limits {
        parse::Limits::DEFAULT.with_nesting(self.nesting)
    }

    /// Initializes a fresh live [`Budget`] from `self.memory_budget` and `self.work`.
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

const fn min_u64(a: u64, b: u64) -> u64 {
    if a < b { a } else { b }
}

/// Live cumulative resource accumulator tracking decoded/retained bytes and abstract work/fuel
/// across nested calls.
///
/// Pass `&mut Budget` across cooperating readers (such as content interpretation, font loading,
/// form appearance synthesis, and image decoding) so their combined allocations and work remain
/// bounded under one caller ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    bytes_limit: usize,
    bytes_used: usize,
    work_limit: u64,
    work_used: u64,
}

impl Budget {
    /// Creates a live [`Budget`] with explicit cumulative byte and work ceilings.
    #[must_use]
    pub const fn new(bytes_limit: usize, work_limit: u64) -> Budget {
        Budget {
            bytes_limit,
            bytes_used: 0,
            work_limit,
            work_used: 0,
        }
    }

    /// Creates a live [`Budget`] initialized from `bounds.memory_budget` and `bounds.work`.
    #[must_use]
    pub const fn from_bounds(bounds: &Bounds) -> Budget {
        Budget::new(bounds.memory_budget, bounds.work)
    }

    /// Creates a live [`Budget`] with maximum possible ceilings (`usize::MAX` bytes and `u64::MAX`
    /// work units).
    #[must_use]
    pub const fn unlimited() -> Budget {
        Budget::new(usize::MAX, u64::MAX)
    }

    /// Configured cumulative byte ceiling.
    #[must_use]
    #[inline]
    pub const fn bytes_limit(&self) -> usize {
        self.bytes_limit
    }

    /// Cumulative bytes currently charged against this budget.
    #[must_use]
    #[inline]
    pub const fn bytes_used(&self) -> usize {
        self.bytes_used
    }

    /// Remaining bytes available before [`Self::charge_bytes`] fails.
    #[must_use]
    #[inline]
    pub const fn bytes_remaining(&self) -> usize {
        self.bytes_limit.saturating_sub(self.bytes_used)
    }

    /// Configured cumulative work/fuel ceiling.
    #[must_use]
    #[inline]
    pub const fn work_limit(&self) -> u64 {
        self.work_limit
    }

    /// Cumulative work/fuel units charged against this budget.
    #[must_use]
    #[inline]
    pub const fn work_used(&self) -> u64 {
        self.work_used
    }

    /// Remaining work/fuel units available before [`Self::charge_work`] fails.
    #[must_use]
    #[inline]
    pub const fn work_remaining(&self) -> u64 {
        self.work_limit.saturating_sub(self.work_used)
    }

    /// Returns the effective byte cap for decoding a single stream: the smaller of
    /// `per_stream_cap` and [`Self::bytes_remaining`].
    #[must_use]
    #[inline]
    pub const fn stream_limit(&self, per_stream_cap: usize) -> usize {
        min_usize(per_stream_cap, self.bytes_remaining())
    }

    /// Charges `bytes` against the cumulative byte budget.
    ///
    /// On failure, `bytes_used` is left unchanged and [`BudgetExhausted::Bytes`] is returned.
    ///
    /// # Errors
    ///
    /// Returns [`BudgetExhausted::Bytes`] when `self.bytes_used() + bytes > self.bytes_limit()`
    /// (including arithmetic overflow).
    #[inline]
    pub fn charge_bytes(&mut self, bytes: usize) -> Result<(), BudgetExhausted> {
        match self.bytes_used.checked_add(bytes) {
            Some(next) if next <= self.bytes_limit => {
                self.bytes_used = next;
                Ok(())
            }
            _ => Err(BudgetExhausted::Bytes {
                used: self.bytes_used,
                requested: bytes,
                limit: self.bytes_limit,
            }),
        }
    }

    /// Releases `bytes` previously charged for a temporary buffer or evicted cache entry,
    /// saturating at zero.
    #[inline]
    pub fn release_bytes(&mut self, bytes: usize) {
        self.bytes_used = self.bytes_used.saturating_sub(bytes);
    }

    /// Charges `units` against the cumulative work/fuel budget.
    ///
    /// On failure, `work_used` is left unchanged and [`BudgetExhausted::Work`] is returned.
    ///
    /// # Errors
    ///
    /// Returns [`BudgetExhausted::Work`] when `self.work_used() + units > self.work_limit()`
    /// (including arithmetic overflow).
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
}

impl Default for Budget {
    fn default() -> Budget {
        Budget::from_bounds(&Bounds::DEFAULT)
    }
}

/// Resource exhaustion error returned by [`Budget::charge_bytes`] and [`Budget::charge_work`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum BudgetExhausted {
    /// Cumulative memory budget exceeded.
    #[error("memory budget exceeded ({used} + {requested} > {limit} bytes)")]
    Bytes {
        /// Bytes already charged.
        used: usize,
        /// Additional bytes requested.
        requested: usize,
        /// Configured byte budget ceiling.
        limit: usize,
    },
    /// Cumulative work/fuel budget exceeded.
    #[error("work budget exceeded ({used} + {requested} > {limit} units)")]
    Work {
        /// Work units already charged.
        used: u64,
        /// Additional work units requested.
        requested: u64,
        /// Configured work budget ceiling.
        limit: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_defaults_and_narrower_take_componentwise_minimum() {
        assert_eq!(Bounds::default(), Bounds::DEFAULT);
        let mut a = Bounds::DEFAULT;
        a.nesting = 64;
        a.stream_bytes = 16 << 20;
        a.work = 4096;

        let mut b = Bounds::DEFAULT;
        b.hops = 8;
        b.memory_budget = 64 << 20;
        b.items = 10_000;

        let merged = a.narrower(b);
        assert_eq!(merged.nesting, 64);
        assert_eq!(merged.hops, 8);
        assert_eq!(merged.stream_bytes, 16 << 20);
        assert_eq!(merged.memory_budget, 64 << 20);
        assert_eq!(merged.items, 10_000);
        assert_eq!(merged.work, 4096);
        assert_eq!(merged, b.narrower(a));

        let parser = merged.parser_limits();
        assert_eq!(parser.nesting, 64);
        assert_eq!(parser.values, parse::Limits::DEFAULT.values);
    }

    #[test]
    fn budget_tracks_bytes_work_release_and_overflow() {
        let mut budget = Budget::new(100, 10);
        assert_eq!(budget.bytes_limit(), 100);
        assert_eq!(budget.bytes_used(), 0);
        assert_eq!(budget.bytes_remaining(), 100);
        assert_eq!(budget.stream_limit(256), 100);
        assert_eq!(budget.stream_limit(40), 40);

        budget.charge_bytes(60).unwrap();
        assert_eq!(budget.bytes_used(), 60);
        assert_eq!(budget.bytes_remaining(), 40);
        assert_eq!(budget.stream_limit(64), 40);

        // Exceeding leaves bytes_used intact.
        let err = budget.charge_bytes(41).unwrap_err();
        assert_eq!(
            err,
            BudgetExhausted::Bytes {
                used: 60,
                requested: 41,
                limit: 100,
            }
        );
        assert_eq!(
            err.to_string(),
            "memory budget exceeded (60 + 41 > 100 bytes)"
        );
        assert_eq!(budget.bytes_used(), 60);

        // Overflow is rejected cleanly without wrapping.
        assert!(matches!(
            budget.charge_bytes(usize::MAX),
            Err(BudgetExhausted::Bytes { used: 60, .. })
        ));
        assert_eq!(budget.bytes_used(), 60);

        // Releasing restores headroom and saturates at 0.
        budget.release_bytes(25);
        assert_eq!(budget.bytes_used(), 35);
        budget.release_bytes(1000);
        assert_eq!(budget.bytes_used(), 0);

        // Work accounting mirrors byte accounting.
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
        assert!(matches!(
            budget.charge_work(u64::MAX),
            Err(BudgetExhausted::Work { used: 10, .. })
        ));

        let unlim = Budget::unlimited();
        assert_eq!(unlim.bytes_remaining(), usize::MAX);
        assert_eq!(unlim.work_remaining(), u64::MAX);
    }
}
