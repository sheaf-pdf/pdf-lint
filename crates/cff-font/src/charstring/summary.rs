//! Summaries of subroutine runs (Technical Note #5177, §4.7): what makes a
//! glyph's analysis linear in what it reads, not in the paths through its
//! subroutines.
//!
//! A naive reading runs a subroutine each time it's called, so subroutines
//! that each call the next eight times cost eight to the power of their
//! levels. The machine runs a subroutine once for each state it's entered
//! in, and the second time the same state calls it, it takes what the first
//! run left, a [`Summary`], without running it again.
//!
//! **What a run depends on, its [`Key`]:** the subroutine, and the Private
//! DICT of the glyph that runs it (whose Local Subrs a local call, a global
//! subroutine's among them, calls); how many arguments the stack held when
//! it was entered; what of §3.1's organisation the glyph has read (the
//! hints' and paths' order, which the faults of their order read, and
//! whether the width is decided); and, where the run met a hint or mask
//! operator, itself or in a run it made, the stem hints declared, which a
//! mask's bytes and the stems' limit read. Every piece of state a fault or
//! a refusal of the run reads is in it, but one: whether the glyph has
//! read its first `hintmask` or moveto, after which a stem hint operator,
//! or a mask with two numbers or more before it, is refused. That one the
//! summary keeps, so that a run before either and a run after are one key.
//!
//! **Which runs are summarised, the pure ones:** those that run no
//! arithmetic, storage or conditional operator (§§4.4-4.6), no `endchar`,
//! decide no width, and make no run that isn't pure. A pure run reads how
//! many arguments the stack holds and never their values: an operator that
//! clears the stack takes them as coordinates, which the analysis doesn't
//! read, and a call's number is the number written just before it, the
//! run's own. So what it leaves is the stack it was entered with, or
//! nothing where it cleared it, with the numbers it wrote itself on top;
//! the same every time its key is. The runs that aren't pure are run every
//! time, a unit of work a byte: a width is decided once a glyph and an
//! `endchar` ends it, and a value computed at run time is the glyph's, not
//! the bytes'.
//!
//! **What a summary keeps:** whether the run cleared the stack, the numbers
//! it left, the stem hints and the organisation after it, and how deep its
//! own calls nested, so that a call it's taken for is made only where the
//! run's calls would nest within the limit, and is run, to the refusal,
//! where they wouldn't; whether it met a stem hint operator or a mask with
//! two numbers or more before it, so that it's run, to the refusal, once
//! the glyph has read its first `hintmask` or moveto; and whether it met a
//! `hintmask` or a moveto itself. A run's faults are given once, the first time it
//! runs. A summary is charged to the working memory before it's kept, and
//! all of them are given back when the call that made them ends.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use super::{Fixed, SubrRef};
use crate::limits::{Budget, Exhausted};

/// What a subroutine's run depends on, packed in a `u64`: from the low
/// bits, the stem hints declared and one, or 0 where the key is one without
/// them (8 bits); the stack's length when it's entered (6); the phase, what
/// of §3.1's organisation the glyph has read (5); the Private DICT of the
/// glyph that runs it (8); whether the subroutine is global (1); and its
/// place in its INDEX (16).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Key(u64);

impl Key {
    /// The key of a run of `subr` by a glyph of Private DICT `fd`, entered
    /// with `depth` arguments on the stack in `phase`, without its stems.
    pub(super) fn new(subr: SubrRef, fd: u8, depth: usize, phase: u8) -> Key {
        let (global, index) = match subr {
            SubrRef::Local { index, .. } => (0, index),
            SubrRef::Global { index } => (1, index),
        };
        // The stack holds 48 at the most, and a phase is five bits.
        let depth = (depth as u64) & 0x3F;
        let phase = u64::from(phase) & 0x1F;
        Key((depth << 8)
            | (phase << 14)
            | (u64::from(fd) << 19)
            | (global << 27)
            | (u64::from(index) << 28))
    }

    /// The same key with `stems` stem hints declared: 96 at the most.
    const fn with_stems(self, stems: usize) -> Key {
        Key((self.0 & !0xFF) | ((stems as u64 & 0x7F) + 1))
    }
}

/// What a pure run left, kept under its key: its numbers, in the
/// [`Summaries`]' table, and what it made of the glyph's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Summary {
    /// Where its numbers begin in the table of numbers left.
    start: usize,
    /// How many numbers it left: the stack's 48 at the most.
    left: u8,
    /// Whether it cleared the stack: then the stack after it is its numbers
    /// alone, and otherwise the stack it was entered with and its numbers.
    pub(super) cleared: bool,
    /// The stem hints declared after it, where it met a hint or mask
    /// operator, itself or in a run it made.
    pub(super) stems: Option<u8>,
    /// The phase after it.
    pub(super) phase: u8,
    /// How deep its own calls nested, 0 where it made none.
    pub(super) height: u8,
    /// Whether it met a stem hint operator, or a mask with two numbers or
    /// more before it: what a glyph is refused at after its first
    /// `hintmask` or moveto, where the summary isn't taken and the run is
    /// made again, to the refusal.
    pub(super) declares: bool,
    /// Whether it met a `hintmask` or a moveto, after which the stems are
    /// all declared.
    pub(super) settles: bool,
}

impl Summary {
    /// A pure run's summary: whether it `cleared` the stack, the `stems`
    /// declared after it where it met a hint, the `phase` after it, and how
    /// deep its calls nested, its `height`.
    pub(super) const fn new(cleared: bool, stems: Option<u8>, phase: u8, height: u8) -> Summary {
        Summary {
            start: 0,
            left: 0,
            cleared,
            stems,
            phase,
            height,
            declares: false,
            settles: false,
        }
    }

    /// The summary of a run that `declares` stems, by a stem hint operator
    /// or a mask with two numbers or more before it, and that `settles`
    /// them, by a `hintmask` or a moveto.
    pub(super) const fn with_stems_order(mut self, declares: bool, settles: bool) -> Summary {
        self.declares = declares;
        self.settles = settles;
        self
    }
}

/// The bytes a node of the map may take at the most: an internal node's
/// parent link, its place in its parent and its length, its eleven keys and
/// values, and its twelve links to the nodes below it. `alloc`'s `BTreeMap`
/// keeps up to eleven entries a node, and each node but the root at least
/// five once it's split, so a map of n entries has at most 1 + (n − 1) / 5
/// nodes.
const NODE: usize =
    2 * size_of::<usize>() + 11 * size_of::<(Key, Summary)>() + 12 * size_of::<usize>();

/// What each summary but the first is charged for its share of the map: a
/// fifth of a node, rounded up. The first is charged a node, the root's.
/// So the map's nodes, at most 1 + (n − 1) / 5 of them, are never more than
/// its summaries were charged.
pub(crate) const ENTRY: usize = NODE.div_ceil(5);

/// The bytes the first summary kept is charged, its map's root node.
pub(crate) const ROOT: usize = NODE;

/// The summaries of one call's runs, [`Font::glyph`](crate::Font::glyph)'s
/// or [`Font::closure`](crate::Font::closure)'s: a map from each key to its
/// summary, and a table of the numbers they left, each charged to the
/// working memory before it's kept and given back by
/// [`Summaries::release`]. Its `Debug` gives its counts, as the map and the
/// table are as large as a font makes them.
#[derive(Default)]
pub(crate) struct Summaries {
    /// Each run's summary, by its key: a tree, so a lookup is a logarithm
    /// of how many there are, whatever keys a font chooses.
    map: BTreeMap<Key, Summary>,
    /// The numbers the runs left, each summary's in a run of them.
    values: Vec<Fixed>,
    /// The bytes of working memory charged for them.
    held: usize,
    /// How many calls a summary was taken for.
    #[cfg(any(test, cff_font_fuzzing))]
    reused: u64,
}

impl Summaries {
    /// None yet.
    pub(crate) const fn new() -> Summaries {
        Summaries {
            map: BTreeMap::new(),
            values: Vec::new(),
            held: 0,
            #[cfg(any(test, cff_font_fuzzing))]
            reused: 0,
        }
    }

    /// The summary of a run under `key`, `stems` stem hints declared: the
    /// one kept without its stems, where the run met no hint, or else the
    /// one kept with them; and the numbers it left.
    pub(super) fn find(&self, key: Key, stems: usize) -> Option<(Summary, &[Fixed])> {
        let found = (self.map.get(&key)).or_else(|| self.map.get(&key.with_stems(stems)));
        let summary = *found?;
        let values = self
            .values
            .get(summary.start..summary.start + usize::from(summary.left))?;
        Some((summary, values))
    }

    /// Counts a call a summary was taken for.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(super) const fn taken(&mut self) {
        self.reused += 1;
    }

    /// Keeps `summary`, which left `values`, under `key`, with `stems` stem
    /// hints declared where the run met a hint (`None` where it met none);
    /// the map's share charged first, and where the table grows, 4 bytes a
    /// number of its new capacity, which doubles, whole: while it moves, its
    /// old block and its new one are both held, and the old one is given
    /// back once it's moved. A key kept already is kept as it is.
    ///
    /// # Errors
    ///
    /// [`Exhausted::Working`] where the working memory can't hold it: then
    /// nothing more is charged or kept.
    pub(super) fn keep(
        &mut self,
        key: Key,
        stems: Option<usize>,
        summary: Summary,
        values: &[Fixed],
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let key = match stems {
            Some(stems) => key.with_stems(stems),
            None => key,
        };
        if self.map.contains_key(&key) {
            return Ok(());
        }
        let Ok(left) = u8::try_from(values.len()) else {
            return Ok(());
        };
        let share = if self.map.is_empty() { ROOT } else { ENTRY };
        let (len, capacity) = (self.values.len(), self.values.capacity());
        if len + values.len() > capacity {
            let grown = (len + values.len()).max(2 * capacity).max(16);
            let [old, new] = [capacity, grown].map(|count| count * size_of::<Fixed>());
            budget.charge_working(share + new)?;
            self.values.reserve_exact(grown - len);
            budget.release_working(old);
            self.held += share + new - old;
        } else {
            budget.charge_working(share)?;
            self.held += share;
        }
        self.values.extend_from_slice(values);
        let summary = Summary {
            start: len,
            left,
            ..summary
        };
        self.map.insert(key, summary);
        Ok(())
    }

    /// Gives `budget` back the working memory the summaries were charged,
    /// and drops them.
    pub(crate) fn release(self, budget: &mut Budget) {
        budget.release_working(self.held);
    }

    /// How many summaries are kept.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// The bytes of working memory they were charged.
    #[cfg(test)]
    pub(crate) const fn held(&self) -> usize {
        self.held
    }

    /// How many calls a summary was taken for.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) const fn reused(&self) -> u64 {
        self.reused
    }
}

impl fmt::Debug for Summaries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Summaries")
            .field("summaries", &self.map.len())
            .field("values", &self.values.len())
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
