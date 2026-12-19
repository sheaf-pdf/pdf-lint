//! A closure (Technical Note #5177): what a subset of a font that keeps a
//! set of glyphs keeps of its charstrings. The glyphs are run on the machine
//! once each, with each `seac`'s components (Appendix C), and the machine
//! tells the closure's [`Marker`] each call it runs, which marks the
//! subroutine called and, for a global subroutine's own local calls, the
//! Font DICT whose numbering they're in; and each mask's width, which a
//! subroutine's own masks keep one of. Its sets are bits in `u64` words,
//! charged before they're made.

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use super::{NoOutline, Outline, SubrRef, Summaries};
use crate::error::{Error, Refusal};
use crate::fault::{Fault, Sink};
use crate::font::Font;
use crate::limits::{Budget, Exhausted};

#[cfg(test)]
mod tests;

/// Where a call's number is written in the program that makes it: the
/// number token right before the call operator (ruling the number
/// rewritable), by its first byte's offset from the program's first byte,
/// and its length, its form's (§3.2: 1, 2, 3 or 5 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Site {
    /// The token's first byte, from the program's.
    pub(crate) at: usize,
    /// Its length in bytes.
    pub(crate) len: u8,
}

/// What a run tells of the subroutines it calls, for a closure: which
/// glyph's run begins, each call the machine runs, by the program that makes
/// it and where its number is written, the width in bytes of each mask, in
/// the program it's in, and where a program that ended with bytes left
/// ends. Each hook does nothing unless its implementor says otherwise; the
/// two that take the budget may charge it, and fail where it runs out,
/// which ends the run with the error.
pub(crate) trait Marker {
    /// Glyph `gid`'s run begins: an asked glyph's, or a `seac`'s
    /// component's, whose program is the `None` the other hooks name.
    fn glyph(&mut self, gid: u16) {
        let _ = gid;
    }

    /// A call run: of `callee`, by the program `caller`, a subroutine, or
    /// the glyph's own program where `None`, its number written at `site`
    /// in it. The one place a call is told, before a summary of the
    /// callee's run is taken or the callee is run.
    ///
    /// # Errors
    ///
    /// [`Exhausted`] where what it keeps of the call can't be charged.
    fn call(
        &mut self,
        caller: Option<SubrRef>,
        callee: SubrRef,
        site: Site,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let _ = (caller, callee, site, budget);
        Ok(())
    }

    /// A mask of `bytes` bytes, as the stems declared before it need
    /// (§4.3), about to be read in the program `program`, a subroutine, or
    /// the glyph's own program where `None`: a refusal where it can't be
    /// read so.
    fn mask(&mut self, program: Option<SubrRef>, bytes: usize) -> Result<(), Refusal> {
        let _ = (program, bytes);
        Ok(())
    }

    /// The program `program`, a subroutine, or the glyph's own where `None`,
    /// ended at its own `endchar` or `return` with bytes left after it, the
    /// first at offset `at` from its first byte: bytes no run reads.
    ///
    /// # Errors
    ///
    /// [`Exhausted`] where what it keeps of the end can't be charged.
    fn ended(
        &mut self,
        program: Option<SubrRef>,
        at: usize,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        let _ = (program, at, budget);
        Ok(())
    }

    /// The glyph running ended at a `seac`'s `endchar` (Appendix C), whose
    /// components the closure runs next: a refusal where what the marker is
    /// for can't keep one, which the closure makes at the `endchar`.
    fn seac(&mut self) -> Result<(), Refusal> {
        Ok(())
    }
}

/// Lends a marker to a run, which gives it back with all it marked.
impl<T: Marker + ?Sized> Marker for &mut T {
    fn glyph(&mut self, gid: u16) {
        (**self).glyph(gid);
    }

    fn call(
        &mut self,
        caller: Option<SubrRef>,
        callee: SubrRef,
        site: Site,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        (**self).call(caller, callee, site, budget)
    }

    fn mask(&mut self, program: Option<SubrRef>, bytes: usize) -> Result<(), Refusal> {
        (**self).mask(program, bytes)
    }

    fn ended(
        &mut self,
        program: Option<SubrRef>,
        at: usize,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        (**self).ended(program, at, budget)
    }

    fn seac(&mut self) -> Result<(), Refusal> {
        (**self).seac()
    }
}

/// Marks nothing: a glyph's analysis alone, [`Font::glyph`]'s.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NoMarker;

impl Marker for NoMarker {}

/// What a set of glyphs keeps of a font's charstrings, as
/// [`Font::closure`] finds it: the glyphs and their `seac`s' components,
/// and the subroutines their programs call, global and each Private DICT's
/// local ones, by their places in their INDEXes, each a set of bits.
///
/// It holds the working memory its sets take ([`Closure::held`]), charged
/// to the budget of the call that made it, until [`Closure::release`] gives
/// it back. Its lookups are a bit's test or an iteration of a set's words.
/// Its `Debug` gives counts, never its sets.
#[derive(PartialEq, Eq)]
#[must_use = "a closure holds working memory charged to its budget until `Closure::release`"]
pub struct Closure {
    /// The glyphs, a bit each.
    glyphs: Vec<u64>,
    /// The global subroutines called, a bit each.
    global: Vec<u64>,
    /// The global subroutines whose own programs make local calls for two
    /// Private DICTs, a bit each.
    shared: Vec<u64>,
    /// Each global subroutine's masks' width in bytes, one more, or 0
    /// where none of its own was read.
    global_widths: Vec<u8>,
    /// Each Private DICT's local subroutines, by its index.
    local: Vec<Locals>,
    /// The bytes of working memory it holds.
    held: usize,
}

/// One Private DICT's local subroutines in a closure.
#[derive(Debug, PartialEq, Eq)]
struct Locals {
    /// Those called, a bit each.
    marked: Vec<u64>,
    /// Each one's masks' width in bytes, one more, or 0 where none of its
    /// own was read.
    widths: Vec<u8>,
}

/// The sets a closure is made of while its glyphs run: the [`Closure`]'s,
/// and the tables it needs only then; and a marker `M` of the caller's,
/// told each hook after the closure's own marking.
struct Marks<M> {
    /// The [`Closure`]'s sets.
    kept: Closure,
    /// The glyphs whose `endchar` is a `seac`, a bit each.
    composites: Vec<u64>,
    /// The global subroutines whose own local calls were made, a bit each.
    recorded: Vec<u64>,
    /// The Private DICT each global subroutine's own local calls were first
    /// made for, where they were.
    firsts: Vec<u8>,
    /// The caller's marker, told each hook after the closure's.
    then: M,
}

/// The words `bits` bits take.
const fn words(bits: usize) -> usize {
    bits.div_ceil(64)
}

/// Whether bit `bit` of `words` is set; `false` past them.
fn test(words: &[u64], bit: usize) -> bool {
    (words.get(bit / 64)).is_some_and(|word| word >> (bit % 64) & 1 == 1)
}

/// Sets bit `bit` of `words`, which the caller has sized for it.
fn set(words: &mut [u64], bit: usize) {
    if let Some(word) = words.get_mut(bit / 64) {
        *word |= 1 << (bit % 64);
    }
}

/// The bits set in `words`, ascending.
fn ones(words: &[u64]) -> impl Iterator<Item = u16> + '_ {
    words.iter().enumerate().flat_map(|(i, &word)| {
        let mut word = word;
        core::iter::from_fn(move || {
            if word == 0 {
                return None;
            }
            let bit = word.trailing_zeros() as usize;
            word &= word - 1;
            // A set's bits are a glyph's or a subroutine's, each below 2^16.
            u16::try_from(i * 64 + bit).ok()
        })
    })
}

/// How many bits of `words` are set.
fn count(words: &[u64]) -> usize {
    words.iter().map(|word| word.count_ones() as usize).sum()
}

/// What a closure of `font` takes, in bytes: what the [`Closure`] keeps, and
/// what it needs only while its glyphs run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The bytes the closure keeps: its sets of glyphs and of global
    /// subroutines called and shared, and each Private DICT's of local
    /// subroutines called; a byte a subroutine for its masks' width; and
    /// the table of the Private DICTs' sets.
    pub(crate) kept: usize,
    /// The bytes it needs only while its glyphs run: a set of the glyphs
    /// that are `seac`s and one of the global subroutines whose local calls
    /// are recorded, and a byte a global subroutine for the Private DICT
    /// they were first made for.
    pub(crate) running: usize,
}

impl Layout {
    /// The layout of a closure of `font`.
    pub(crate) fn of(font: &Font<'_>) -> Layout {
        let glyphs = font.glyph_count();
        let globals = font.global_subrs().index().len();
        let mut kept = 8 * (words(glyphs) + 2 * words(globals)) + globals;
        for fd in 0..font.fd_count() {
            let locals = local_count(font, fd);
            kept += 8 * words(locals) + locals + size_of::<Locals>();
        }
        let running = 8 * (words(glyphs) + words(globals)) + globals;
        Layout { kept, running }
    }

    /// All it takes, at once.
    pub(crate) const fn bytes(self) -> usize {
        self.kept + self.running
    }

    /// Its units of work: one for each eight bytes, a word's, the time its
    /// zeroing takes.
    pub(crate) const fn work(self) -> u64 {
        self.bytes().div_ceil(8) as u64
    }
}

/// How many local subroutines Private DICT `fd` of `font` has.
fn local_count(font: &Font<'_>, fd: usize) -> usize {
    let private = font.private(fd);
    let local = private.and_then(|private| private.local_subrs());
    local.map_or(0, |local| local.index().len())
}

impl Closure {
    /// [`Font::closure`]'s closure of `asked` in `font`, glyphs in the order
    /// they're asked: its glyphs' summaries shared among them, and given back
    /// when it's made or refused.
    pub(crate) fn of<A: Iterator<Item = u16> + Clone, S: Sink<Fault>>(
        font: &Font<'_>,
        asked: A,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Closure, Error> {
        let mut summaries = Summaries::new();
        let closure = Closure::with::<NoOutline, _, S>(font, asked, &mut summaries, budget, faults);
        summaries.release(budget);
        closure
    }

    /// The closure of `asked` in `font`, each glyph run telling a listener
    /// `O` of its own what it runs, with `summaries`, which the caller gives
    /// back.
    pub(crate) fn with<O: Outline + Default, A: Iterator<Item = u16> + Clone, S: Sink<Fault>>(
        font: &Font<'_>,
        asked: A,
        summaries: &mut Summaries,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Closure, Error> {
        Closure::marked::<O, A, S, _>(font, asked, NoMarker, summaries, budget, faults)
    }

    /// [`Closure::with`]'s closure, its runs telling `marker` each hook
    /// after the closure's own marking: which glyph's run begins, each call
    /// with its site, each mask and each program's end. `marker`'s charges
    /// are its own: the closure's are as [`Closure::with`]'s, unit for unit.
    pub(crate) fn marked<
        O: Outline + Default,
        A: Iterator<Item = u16> + Clone,
        S: Sink<Fault>,
        M: Marker,
    >(
        font: &Font<'_>,
        asked: A,
        marker: M,
        summaries: &mut Summaries,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Closure, Error> {
        let found = font.charstring_type();
        if found != 2 {
            return Err(Error::CharstringType { found });
        }
        let glyphs = font.glyph_count();
        if let Some(glyph) = asked.clone().find(|&gid| usize::from(gid) >= glyphs) {
            return Err(Error::NoSuchGlyph { glyph, glyphs });
        }
        let layout = Layout::of(font);
        budget.charge_working(layout.bytes())?;
        if let Err(exhausted) = budget.charge_work(layout.work()) {
            budget.release_working(layout.bytes());
            return Err(exhausted.into());
        }
        let mut marks = Marks::new(font, layout, marker);
        match marks.visit::<O, S>(font, asked, summaries, budget, faults) {
            Ok(()) => {
                budget.release_working(layout.running);
                Ok(marks.kept)
            }
            Err(error) => {
                budget.release_working(layout.bytes());
                Err(error)
            }
        }
    }

    /// The glyphs, by GID, ascending: those asked and their `seac`s'
    /// components.
    pub fn glyphs(&self) -> impl Iterator<Item = u16> + '_ {
        ones(&self.glyphs)
    }

    /// Whether glyph `gid` is one of [`Closure::glyphs`].
    #[must_use]
    pub fn contains(&self, gid: u16) -> bool {
        test(&self.glyphs, usize::from(gid))
    }

    /// The global subroutines the glyphs' programs call, by their places in
    /// the Global Subr INDEX ([`SubrRef::Global`]'s `index`), ascending.
    pub fn global_subrs(&self) -> impl Iterator<Item = u16> + '_ {
        ones(&self.global)
    }

    /// The local subroutines of Private DICT `fd`
    /// ([`Font::private`](crate::Font::private)) the glyphs' programs call,
    /// by their places in its Local Subr INDEX ([`SubrRef::Local`]'s
    /// `index`), ascending: a global subroutine's local calls among them,
    /// in the Private DICT of the glyph that ran it. None for an `fd` past
    /// [`Font::fd_count`](crate::Font::fd_count).
    pub fn local_subrs(&self, fd: usize) -> impl Iterator<Item = u16> + '_ {
        let marked = self.local.get(fd).map(|locals| locals.marked.as_slice());
        ones(marked.unwrap_or(&[]))
    }

    /// The global subroutines, of [`Closure::global_subrs`], whose own
    /// programs make local calls for glyphs of two Private DICTs or more,
    /// ascending: a local call's number in one is of each of their Local
    /// Subr INDEXes, which a subsetter renumbering each Private DICT's
    /// local subroutines on its own may give two numbers.
    pub fn shared_global_subrs(&self) -> impl Iterator<Item = u16> + '_ {
        ones(&self.shared)
    }

    /// The bytes of working memory it holds, which [`Font::closure`]
    /// charged to its budget and holds charged until [`Closure::release`]
    /// gives them back.
    #[must_use]
    pub const fn held(&self) -> usize {
        self.held
    }

    /// Drops the closure and gives `budget` back the working memory it
    /// holds, [`Closure::held`]: `budget` is the one [`Font::closure`]
    /// charged, or one that stands for it.
    pub fn release(self, budget: &mut Budget) {
        budget.release_working(self.held);
    }

    /// The width in bytes subroutine `subr`'s own masks were read at, where
    /// the closure read one.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) fn mask_bytes(&self, subr: SubrRef) -> Option<u8> {
        let width = match subr {
            SubrRef::Global { index } => self.global_widths.get(usize::from(index)),
            SubrRef::Local { fd, index } => (self.local.get(usize::from(fd)))
                .and_then(|locals| locals.widths.get(usize::from(index))),
        };
        width.and_then(|width| width.checked_sub(1))
    }
}

/// Its counts: glyphs, global subroutines, shared ones, local ones of all
/// the Private DICTs, those whose masks were read, and the memory it holds.
impl fmt::Debug for Closure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let local = self.local.iter();
        let masked = |widths: &[u8]| widths.iter().filter(|&&width| width != 0).count();
        f.debug_struct("Closure")
            .field("glyphs", &count(&self.glyphs))
            .field("global_subrs", &count(&self.global))
            .field("shared_global_subrs", &count(&self.shared))
            .field(
                "local_subrs",
                &local.clone().map(|l| count(&l.marked)).sum::<usize>(),
            )
            .field(
                "masked_subrs",
                &(masked(&self.global_widths) + local.map(|l| masked(&l.widths)).sum::<usize>()),
            )
            .field("held", &self.held)
            .finish()
    }
}

impl<M: Marker> Marks<M> {
    /// The sets of a closure of `font`, empty, of `layout`, which the caller
    /// has charged, telling `then` each hook after its own.
    fn new(font: &Font<'_>, layout: Layout, then: M) -> Marks<M> {
        let glyphs = words(font.glyph_count());
        let globals = font.global_subrs().index().len();
        let fds = font.fd_count();
        let mut local = Vec::with_capacity(fds);
        for fd in 0..fds {
            let locals = local_count(font, fd);
            local.push(Locals {
                marked: vec![0; words(locals)],
                widths: vec![0; locals],
            });
        }
        Marks {
            kept: Closure {
                glyphs: vec![0; glyphs],
                global: vec![0; words(globals)],
                shared: vec![0; words(globals)],
                global_widths: vec![0; globals],
                local,
                held: layout.kept,
            },
            composites: vec![0; glyphs],
            recorded: vec![0; words(globals)],
            firsts: vec![0; globals],
            then,
        }
    }

    /// Runs each glyph of `asked` not yet run, and each of its `seac`'s
    /// components not yet run, each telling a listener `O` of its own what
    /// it runs, with `summaries`: a component that's a `seac` itself is
    /// refused, at its glyph's `endchar`, as is a `seac` the caller's
    /// marker refuses ([`Marker::seac`]).
    fn visit<O: Outline + Default, S: Sink<Fault>>(
        &mut self,
        font: &Font<'_>,
        asked: impl Iterator<Item = u16>,
        summaries: &mut Summaries,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        for gid in asked {
            if test(&self.kept.glyphs, usize::from(gid)) {
                continue;
            }
            set(&mut self.kept.glyphs, usize::from(gid));
            self.glyph(gid);
            let run = font.run(gid, O::default(), &mut *self, summaries, budget, faults)?;
            let Some(seac) = run.seac else {
                continue;
            };
            self.then.seac().map_err(|why| seac.refuse(why))?;
            set(&mut self.composites, usize::from(gid));
            for component in [seac.components.base, seac.components.accent] {
                let nested = Refusal::SeacNested { component };
                if test(&self.composites, usize::from(component)) {
                    return Err(seac.refuse(nested));
                }
                if test(&self.kept.glyphs, usize::from(component)) {
                    continue;
                }
                set(&mut self.kept.glyphs, usize::from(component));
                self.glyph(component);
                let outline = O::default();
                let run = font.run(component, outline, &mut *self, summaries, budget, faults)?;
                if run.seac.is_some() {
                    return Err(seac.refuse(nested));
                }
            }
        }
        Ok(())
    }
}

impl<M: Marker> Marker for Marks<M> {
    /// Tells the caller's marker.
    fn glyph(&mut self, gid: u16) {
        self.then.glyph(gid);
    }

    /// Marks the subroutine called; and, where a global subroutine's own
    /// program makes a local call, records the Private DICT it's made for,
    /// a second one marking the global subroutine shared. Then tells the
    /// caller's marker, which may fail.
    fn call(
        &mut self,
        caller: Option<SubrRef>,
        callee: SubrRef,
        site: Site,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        match callee {
            SubrRef::Global { index } => set(&mut self.kept.global, usize::from(index)),
            SubrRef::Local { fd, index } => {
                if let Some(locals) = self.kept.local.get_mut(usize::from(fd)) {
                    set(&mut locals.marked, usize::from(index));
                }
                if let Some(SubrRef::Global { index: by }) = caller {
                    let by = usize::from(by);
                    if !test(&self.recorded, by) {
                        set(&mut self.recorded, by);
                        if let Some(first) = self.firsts.get_mut(by) {
                            *first = fd;
                        }
                    } else if self.firsts.get(by) != Some(&fd) {
                        set(&mut self.kept.shared, by);
                    }
                }
            }
        }
        self.then.call(caller, callee, site, budget)
    }

    /// Keeps the width of a subroutine's own masks, the first read, and
    /// refuses another ([`Refusal::MaskWidths`]); a glyph's own masks are
    /// read once, its program run once. Then tells the caller's marker.
    fn mask(&mut self, program: Option<SubrRef>, bytes: usize) -> Result<(), Refusal> {
        self.width(program, bytes)?;
        self.then.mask(program, bytes)
    }

    /// Tells the caller's marker.
    fn ended(
        &mut self,
        program: Option<SubrRef>,
        at: usize,
        budget: &mut Budget,
    ) -> Result<(), Exhausted> {
        self.then.ended(program, at, budget)
    }

    /// Tells the caller's marker.
    fn seac(&mut self) -> Result<(), Refusal> {
        self.then.seac()
    }
}

impl<M> Marks<M> {
    /// [`Marker::mask`]'s keeping of a subroutine's masks' width.
    fn width(&mut self, program: Option<SubrRef>, bytes: usize) -> Result<(), Refusal> {
        let width = match program {
            None => return Ok(()),
            Some(SubrRef::Global { index }) => self.kept.global_widths.get_mut(usize::from(index)),
            Some(SubrRef::Local { fd, index }) => (self.kept.local.get_mut(usize::from(fd)))
                .and_then(|locals| locals.widths.get_mut(usize::from(index))),
        };
        let Some(width) = width else {
            return Ok(());
        };
        // A mask is 12 bytes at the most, 96 stems'.
        let then = u8::try_from(bytes).unwrap_or(u8::MAX - 1);
        match *width {
            0 => {
                *width = then + 1;
                Ok(())
            }
            kept if kept == then + 1 => Ok(()),
            kept => Err(Refusal::MaskWidths {
                first: kept - 1,
                then,
            }),
        }
    }
}
