//! Where a subset's kept programs call their subroutines, and where they
//! end: the [`Sites`] marker, which the closure's runs tell each call with
//! the place of its number token (Technical Note #5177, §4.7: the number
//! written right before `callsubr` or `callgsubr`) and each program that
//! ends with bytes left; and the [`Grouped`] table it becomes, the sites
//! sorted by program and each subroutine's static call count.
//!
//! **Once a program.** A Type 2 program has no branch and a call's number
//! is written in it, so every run of a program meets the same calls, in
//! the same order, up to its end; a subroutine's masks are read at one
//! width (the closure refuses two), so its tokens are the same each run. A
//! run that succeeds reaches its program's own end, or a call whose
//! subroutine ended the glyph, after which only the program's own last
//! operator may be left: so a program's first run meets every call any run
//! of it meets. A site is kept only at or past its program's `next`, the
//! byte past the last one kept, so a second run, or a run a recursion
//! starts inside the first, keeps nothing more. A call a summary is taken
//! for is told too, as its site is in the program that makes it; the calls
//! inside the summarised run were kept by the run that made the summary.

use alloc::vec::Vec;
use core::mem::size_of;

use crate::charstring::{Marker, Site, SubrRef};
use crate::error::{Error, Refusal};
use crate::font::Font;
use crate::limits::{Budget, Exhausted};

/// What a site is: a call of a global subroutine, of a local one, or a
/// program's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A `callgsubr`'s number.
    Global,
    /// A `callsubr`'s number.
    Local,
    /// Where a program that ended at its own `endchar` or `return` has bytes
    /// left, which no run reads.
    End,
}

/// A site kept: a call's number token, or a program's end, in a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Recorded {
    /// The program it's in, by its place in [`Sites`]' numbering.
    pub(super) program: u32,
    /// The subroutine a call calls, its place in its INDEX; 0 for an end.
    pub(super) index: u16,
    /// Its first byte, from its program's.
    pub(super) at: u16,
    /// A local call's Private DICT, whose Local Subrs it calls; 0 else.
    pub(super) fd: u8,
    /// Its token's length; 0 for an end.
    pub(super) len: u8,
    /// What it is.
    pub(super) kind: Kind,
}

impl Recorded {
    /// No site: what a table is filled with before its sites are placed.
    const NONE: Recorded = Recorded {
        program: 0,
        index: 0,
        at: 0,
        fd: 0,
        len: 0,
        kind: Kind::End,
    };

    /// The subroutine a call calls; `None` for an end.
    pub(super) const fn callee(&self) -> Option<SubrRef> {
        match self.kind {
            Kind::Global => Some(SubrRef::Global { index: self.index }),
            Kind::Local => Some(SubrRef::Local {
                fd: self.fd,
                index: self.index,
            }),
            Kind::End => None,
        }
    }
}

/// What a program's row keeps: the byte past its last site kept, and the
/// first glyph whose run reached it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Row {
    /// The byte past its last site kept: a site before it was kept by an
    /// earlier run.
    next: u16,
    /// The first glyph whose run reached it, one more; 0 where none has.
    first: u16,
}

/// The Font DICTs a subset's glyphs take, a bit each: those whose Local
/// Subrs alone the glyphs' runs may call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Taken([u64; 4]);

impl Taken {
    /// Takes Font DICT `fd`.
    pub(super) fn insert(&mut self, fd: u8) {
        if let Some(word) = self.0.get_mut(usize::from(fd) / 64) {
            *word |= 1 << (fd % 64);
        }
    }

    /// Whether Font DICT `fd` is taken.
    pub(super) fn contains(&self, fd: usize) -> bool {
        (self.0.get(fd / 64)).is_some_and(|word| word >> (fd % 64) & 1 == 1)
    }
}

/// The programs of a font a subset's runs may reach, numbered: its glyphs'
/// from 0, by GID, then its global subroutines', then the local
/// subroutines of each Private DICT a glyph kept takes, in turn: none of
/// another's, whose Local Subrs no run calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Programs {
    /// Where the global subroutines' numbers begin: the glyph count.
    globals: u32,
    /// Where each Private DICT's local subroutines' numbers begin, and one
    /// more: where they end. A Private DICT no glyph kept takes has none.
    locals: Vec<u32>,
}

impl Programs {
    /// The number of `program`, a subroutine, or glyph `gid`'s own where
    /// `None`; `None` for a local subroutine of a Private DICT not taken,
    /// or past its INDEX.
    fn of(&self, program: Option<SubrRef>, gid: u16) -> Option<usize> {
        let number = match program {
            None => u32::from(gid),
            Some(SubrRef::Global { index }) => self.globals + u32::from(index),
            Some(SubrRef::Local { fd, index }) => {
                let fd = usize::from(fd);
                let (start, end) = (*self.locals.get(fd)?, *self.locals.get(fd + 1)?);
                Some(start + u32::from(index)).filter(|&number| number < end)?
            }
        };
        Some(number as usize)
    }

    /// How many local subroutines of Private DICT `fd` are numbered: its
    /// INDEX's count where a glyph kept takes it, and else none.
    pub(super) fn locals(&self, fd: usize) -> usize {
        match (self.locals.get(fd), self.locals.get(fd + 1)) {
            (Some(&start), Some(&end)) => (end - start) as usize,
            _ => 0,
        }
    }

    /// How many programs there are.
    fn count(&self) -> usize {
        self.locals.last().map_or(0, |&end| end as usize)
    }

    /// The number of subroutine `subr`.
    pub(super) fn subr(&self, subr: SubrRef) -> Option<usize> {
        self.of(Some(subr), 0)
    }

    /// Where the subroutines' numbers begin.
    const fn first_subr(&self) -> usize {
        self.globals as usize
    }
}

/// The sites a closure's runs tell, kept once a program, each charged to
/// the working memory before it's kept: a [`Marker`] whose hooks charge
/// and may fail. Its `Debug` gives its counts.
pub(super) struct Sites {
    /// The programs' numbering.
    programs: Programs,
    /// Each program's row.
    rows: Vec<Row>,
    /// The sites kept, in the order they were told.
    table: Vec<Recorded>,
    /// The Private DICTs whose Local Subrs a global subroutine's own
    /// program called, a bit each.
    into: [u64; 4],
    /// The glyph running.
    glyph: u16,
    /// Whether the subset is keyed by CIDs, which refuses a `seac`.
    by_cid: bool,
    /// The bytes of working memory charged for it.
    held: usize,
}

impl core::fmt::Debug for Sites {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Sites")
            .field("programs", &self.rows.len())
            .field("sites", &self.table.len())
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

/// The bytes a site takes in the table.
pub(super) const SITE: usize = size_of::<Recorded>();

/// The bytes a program's row takes: its `next` and its first glyph.
pub(super) const ROW: usize = size_of::<Row>();

/// The fewest sites the table makes room for when it first grows.
pub(super) const FIRST: usize = 16;

impl Sites {
    /// The sites of `font`'s programs, none yet: the rows of its glyphs,
    /// its global subroutines and the local subroutines of each Private
    /// DICT `taken`, charged, 4 bytes a program and 4 a Private DICT's
    /// numbering, and a unit of work for each 8 bytes of them, their
    /// zeroing. For a subset keyed by CIDs where `by_cid`, whose glyphs have
    /// no names a `seac`'s components could be found by.
    pub(super) fn new(
        font: &Font<'_>,
        by_cid: bool,
        taken: Taken,
        budget: &mut Budget,
    ) -> Result<Sites, Error> {
        let glyphs = font.glyph_count() as u32;
        let globals = font.global_subrs().index().len() as u32;
        let fds = font.fd_count();
        let local = |fd: usize| match taken.contains(fd) {
            true => local_count(font, fd),
            false => 0,
        };
        let bytes = ROW * (font.glyph_count() + globals as usize)
            + size_of::<u32>() * (fds + 1)
            + (0..fds).map(|fd| ROW * local(fd)).sum::<usize>();
        budget.charge_working(bytes)?;
        budget.charge_work(bytes.div_ceil(8) as u64)?;
        // A glyph count, a global count and 256 local counts, each a Card16:
        // their sum is far within a `u32`.
        let mut locals = Vec::with_capacity(fds + 1);
        let mut next = glyphs + globals;
        for fd in 0..fds {
            locals.push(next);
            next += local(fd) as u32;
        }
        locals.push(next);
        let mut rows = Vec::with_capacity(next as usize);
        rows.resize(next as usize, Row::default());
        Ok(Sites {
            programs: Programs {
                globals: glyphs,
                locals,
            },
            rows,
            table: Vec::new(),
            into: [0; 4],
            glyph: 0,
            by_cid,
            held: bytes,
        })
    }

    /// Keeps `site`, its unit of work charged and, where the table grows,
    /// [`SITE`] bytes a site of its new capacity, which doubles, charged
    /// whole: while it moves, its old block and its new one are both held,
    /// and the old one is given back once it's moved.
    fn keep(&mut self, site: Recorded, budget: &mut Budget) -> Result<(), Exhausted> {
        budget.charge_work(1)?;
        let (len, capacity) = (self.table.len(), self.table.capacity());
        if len == capacity {
            let grown = (2 * capacity).max(FIRST);
            let [old, new] = [capacity, grown].map(|count| count * SITE);
            budget.charge_working(new)?;
            self.table.reserve_exact(grown - len);
            budget.release_working(old);
            self.held = self.held + new - old;
        }
        self.table.push(site);
        Ok(())
    }

    /// Whether a site at `at` of program `number` is past its `next`, and
    /// so new; then its `next` is set past `end`.
    fn new_at(&mut self, number: usize, at: usize, end: usize) -> bool {
        let Some(row) = self.rows.get_mut(number) else {
            return false;
        };
        if at < usize::from(row.next) {
            return false;
        }
        // A program the machine runs is 65,535 bytes at the most.
        row.next = u16::try_from(end).unwrap_or(u16::MAX);
        true
    }

    /// The sites grouped by program, in each in the order its run met them,
    /// each subroutine's static call count beside them: a counting sort,
    /// linear, its tables charged before they're made (4 bytes a program
    /// for where each program's sites end, [`SITE`] bytes a site, and 4
    /// bytes a subroutine for its count) and a unit of work a program and a
    /// site; the table as it was told given back.
    pub(super) fn group(self, budget: &mut Budget) -> Result<Grouped, Error> {
        let Sites {
            programs,
            rows,
            table,
            into,
            held,
            ..
        } = self;
        let count = programs.count();
        let subrs = count - programs.first_subr();
        let sites = table.len();
        let bytes = size_of::<u32>() * (count + subrs) + SITE * sites;
        budget.charge_working(bytes)?;
        budget.charge_work((count + sites) as u64)?;
        // Each program's count of sites, then where its sites begin, then,
        // once each is placed in order, where they end: so `ends[p]` is
        // where program `p`'s sites end, and `ends[p - 1]` (0 for the first)
        // where they begin.
        let mut ends: Vec<u32> = alloc::vec![0; count];
        let mut counts: Vec<u32> = alloc::vec![0; subrs];
        for site in &table {
            if let Some(n) = ends.get_mut(site.program as usize) {
                *n += 1;
            }
            let callee = site.callee().and_then(|callee| programs.subr(callee));
            let first = programs.first_subr();
            if let Some(n) = callee.and_then(|callee| counts.get_mut(callee - first)) {
                *n += 1;
            }
        }
        let mut at = 0;
        for n in &mut ends {
            at += *n;
            *n = at - *n;
        }
        let mut sorted = Vec::with_capacity(sites);
        sorted.resize(sites, Recorded::NONE);
        for site in &table {
            if let Some(n) = ends.get_mut(site.program as usize)
                && let Some(slot) = sorted.get_mut(*n as usize)
            {
                *slot = *site;
                *n += 1;
            }
        }
        let table_bytes = SITE * table.capacity();
        drop(table);
        budget.release_working(table_bytes);
        Ok(Grouped {
            programs,
            rows,
            sites: sorted,
            ends,
            counts,
            into,
            held: held - table_bytes + bytes,
        })
    }
}

/// How many local subroutines Private DICT `fd` of `font` has.
pub(super) fn local_count(font: &Font<'_>, fd: usize) -> usize {
    let private = font.private(fd);
    let local = private.and_then(|private| private.local_subrs());
    local.map_or(0, |local| local.index().len())
}

impl Marker for Sites {
    fn glyph(&mut self, gid: u16) {
        self.glyph = gid;
    }

    /// Keeps the call's site where it's new in its program; and, where it's
    /// the first call of the callee, the glyph running as the first to
    /// reach it; and where a global subroutine calls a local one, the
    /// Private DICT it's called for.
    fn call(
        &mut self,
        caller: Option<SubrRef>,
        callee: SubrRef,
        site: Site,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let (index, fd, kind) = match callee {
            SubrRef::Global { index } => (index, 0, Kind::Global),
            SubrRef::Local { fd, index } => {
                if let Some(SubrRef::Global { .. }) = caller
                    && let Some(word) = self.into.get_mut(usize::from(fd) / 64)
                {
                    *word |= 1 << (fd % 64);
                }
                (index, fd, Kind::Local)
            }
        };
        let first = self.glyph.saturating_add(1);
        // Every program a run reaches is numbered: a run calls the Local
        // Subrs of its glyph's Private DICT alone, which the subset takes.
        let callee_number = self.programs.subr(callee);
        debug_assert!(callee_number.is_some(), "{callee:?}, of no glyph kept");
        let reached = callee_number.and_then(|callee| self.rows.get_mut(callee));
        if let Some(row) = reached.filter(|row| row.first == 0) {
            row.first = first;
        }
        let number = self.programs.of(caller, self.glyph);
        debug_assert!(number.is_some(), "{caller:?}, of no glyph kept");
        let Some(number) = number else {
            return Ok(());
        };
        let end = site.at + usize::from(site.len);
        if !self.new_at(number, site.at, end) {
            return Ok(());
        }
        let recorded = Recorded {
            program: number as u32,
            index,
            // Before `next`, which a program of 65,535 bytes at the most
            // holds.
            at: u16::try_from(site.at).unwrap_or(u16::MAX),
            fd,
            len: site.len,
            kind,
        };
        self.keep(recorded, budget)
    }

    /// Keeps the program's end where it's new: past every call it makes.
    fn ended(
        &mut self,
        program: Option<SubrRef>,
        at: usize,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let number = self.programs.of(program, self.glyph);
        debug_assert!(number.is_some(), "{program:?}, of no glyph kept");
        let Some(number) = number else {
            return Ok(());
        };
        if !self.new_at(number, at, at + 1) {
            return Ok(());
        }
        let recorded = Recorded {
            program: number as u32,
            at: u16::try_from(at).unwrap_or(u16::MAX),
            ..Recorded::NONE
        };
        self.keep(recorded, budget)
    }

    /// Refuses a `seac` where the subset is keyed by CIDs: its components
    /// are found by the names a CIDFont's glyphs haven't.
    fn seac(&mut self) -> Result<(), Refusal> {
        match self.by_cid {
            true => Err(Refusal::SeacInCidFont),
            false => Ok(()),
        }
    }
}

/// The sites a closure's runs kept, grouped by program, and each
/// subroutine's static call count: the calls of it the kept programs make.
/// Its `Debug` gives its counts.
pub(super) struct Grouped {
    /// The programs' numbering.
    pub(super) programs: Programs,
    /// Each program's row.
    rows: Vec<Row>,
    /// The sites, by program, in each in the order its run met them: by
    /// their places.
    sites: Vec<Recorded>,
    /// Where each program's sites end in `sites`; the program before's end
    /// is where they begin.
    ends: Vec<u32>,
    /// Each subroutine's static call count, by its number less the first
    /// subroutine's.
    counts: Vec<u32>,
    /// The Private DICTs whose Local Subrs a global subroutine called.
    into: [u64; 4],
    /// The bytes of working memory charged for it.
    held: usize,
}

impl core::fmt::Debug for Grouped {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Grouped")
            .field("programs", &self.rows.len())
            .field("sites", &self.sites.len())
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

impl Grouped {
    /// The sites of program `number`, in its order.
    pub(super) fn of(&self, number: usize) -> &[Recorded] {
        let end = self.ends.get(number).map_or(0, |&end| end as usize);
        let start = match number.checked_sub(1) {
            Some(before) => self.ends.get(before).map_or(end, |&start| start as usize),
            None => 0,
        };
        self.sites.get(start..end).unwrap_or_default()
    }

    /// Subroutine `subr`'s static call count.
    pub(super) fn count(&self, subr: SubrRef) -> u32 {
        let number = self.programs.subr(subr);
        let first = self.programs.first_subr();
        let count = number.and_then(|number| self.counts.get(number.checked_sub(first)?));
        count.copied().unwrap_or(0)
    }

    /// The first glyph whose run reached subroutine `subr`.
    pub(super) fn first(&self, subr: SubrRef) -> u16 {
        let row = self.programs.subr(subr).and_then(|n| self.rows.get(n));
        row.map_or(0, |row| row.first.saturating_sub(1))
    }

    /// Whether a global subroutine's own program called the Local Subrs of
    /// Private DICT `fd`.
    pub(super) fn called_into(&self, fd: usize) -> bool {
        (self.into.get(fd / 64)).is_some_and(|word| word >> (fd % 64) & 1 == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A site's and a row's sizes, which the charges are in.
    #[test]
    fn a_site_and_a_row_are_their_charges() {
        assert_eq!(SITE, 12);
        assert_eq!(ROW, 4);
    }
}
