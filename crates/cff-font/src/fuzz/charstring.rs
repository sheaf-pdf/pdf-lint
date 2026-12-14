//! What the charstring fuzz bodies check: a glyph's analysis of any bytes,
//! read as a font set's or cut into programs and built as a font, and the
//! closure of the glyphs analysed, keep their promises, with the summaries
//! and without them ([`summarised`]); and the fixtures they begin from,
//! given in both forms.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::mem::{Discriminant, discriminant};

use super::{FONTS_WORK, HELD, Seed};
use crate::charstring::{
    Closure, Glyph, Heard, NoOutline, Operator as O, Recording, Run, SubrRef, Summaries, Width,
};
use crate::dict::Number;
use crate::fixture::charstring::{self as cs, T, program};
use crate::limits::{Caps, PDFIUM_SUBR_DEPTH};
use crate::{
    ARGUMENT_STACK, Budget, Error, Exhausted, Fault, Font, FontSet, Limits, Place, Refusal,
    STEM_HINTS, SUBR_DEPTH, Sink, Structure, TRANSIENT_ARRAY,
};

/// The work a charstring body gives the glyphs it analyses under one caps,
/// all of them together: each is analysed under what's left, and those after
/// the first it refuses are left, so that an input's time is bounded however
/// many glyphs it has and however much each costs. A body analyses under
/// two caps, and each glyph at most six times over (through three sinks, at
/// the work and memory it took, one unit short, and a byte of memory
/// short), and makes the closure of the glyphs it analysed under each caps
/// four times (through two sinks, at the work and memory it took, one unit
/// short, and a byte short), each under this work too, so its work is at
/// most twenty times this, past the font set's and its fonts' reads; and
/// [`programs`] holds the analysis with summaries to the one without under
/// each caps ([`summarised`]), four times [`SUMMARISED_WORK`] more.
///
/// It's set by the time an input made to spend it all takes in the
/// fuzzer's build, which checks every access and traces every comparison:
/// some 370 ns a unit of work where every other byte is a call. The worst
/// is a glyph that takes all but a little of it, read whole in every pass,
/// whose last call keeps a summary, so that the passes a byte short of the
/// memory it and its closure took run almost whole too: at 2^18 units it
/// took 2.0 s read as a font set and 2.1 s cut as [`programs`] reads it,
/// past a fifth of libFuzzer's 10 s timeout, the margin for a machine
/// several times slower; at this work, 1.0 s and 1.1 s. A subroutine DAG
/// whose leaf computes, a glyph calling it refused at this work in every
/// pass, takes 0.6 s and 0.7 s. At 2^22 units, the DAG cut as programs
/// took 17 s.
pub const CHARSTRINGS_WORK: u64 = 1 << 17;

/// How many glyphs [`charstrings`] analyses, from a GID the input chooses.
const GLYPHS: usize = 64;

/// The most work an analysis may take for a body to repeat it through a
/// `Vec` sink: a fault a unit is 40 bytes, so 10.5 MB of entries at the most.
/// It's at least [`CHARSTRINGS_WORK`], so every analysis is repeated so, and
/// the bound holds should that grow.
const VEC_WORK: u64 = 1 << 18;

/// The work [`summarised`] gives each way it runs a font's glyphs, all of
/// them and their closure together: with summaries, and without, by a
/// listener that draws, which keeps every operator it hears, so that the
/// run without them, a unit of work a byte of every call, is bounded
/// however its subroutines call each other. Half of [`CHARSTRINGS_WORK`],
/// each way under each caps.
pub(crate) const SUMMARISED_WORK: u64 = 1 << 16;

/// What a charstring body reached: how many glyphs it analysed whole, how
/// many of them state their width or are `seac`s, and the calls they ran,
/// local and global; how many closures it made whole, and how many of them
/// hold a shared global subroutine; and each kind of refusal it met, under
/// the default caps and under the caps the input chose, and of fault.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    /// Glyphs analysed without an error.
    pub glyphs: u64,
    /// Those whose charstring states its width ([`Width::Stated`]).
    pub widths: u64,
    /// Those whose `endchar` is a `seac`'s ([`Glyph::components`]).
    pub components: u64,
    /// The calls those glyphs ran: local, then global.
    pub calls: [u64; 2],
    /// Closures made without an error.
    pub closures: u64,
    /// Those that hold a shared global subroutine
    /// ([`Closure::shared_global_subrs`]).
    pub shared: u64,
    /// The fonts whose analysis took a summary and finished with summaries
    /// and without them, the same ([`summarised`]).
    pub summarised: u64,
    /// The analyses and closures that took working memory, held to it and
    /// refused for it a byte short.
    pub held: u64,
    /// Each kind of refusal met under the default caps.
    pub refusals: Vec<Discriminant<Refusal>>,
    /// Each kind of refusal met under the caps the input chose.
    pub capped: Vec<Discriminant<Refusal>>,
    /// Each kind of fault met.
    pub faults: Vec<Discriminant<Fault>>,
}

impl Reached {
    /// What `self` and `other` reached, together.
    pub fn merge(&mut self, other: &Reached) {
        self.glyphs += other.glyphs;
        self.widths += other.widths;
        self.components += other.components;
        self.calls[0] += other.calls[0];
        self.calls[1] += other.calls[1];
        self.closures += other.closures;
        self.shared += other.shared;
        self.summarised += other.summarised;
        self.held += other.held;
        for (all, more) in [
            (&mut self.refusals, &other.refusals),
            (&mut self.capped, &other.capped),
        ] {
            for kind in more {
                add(all, *kind);
            }
        }
        for kind in &other.faults {
            add(&mut self.faults, *kind);
        }
    }

    /// Whether `why`'s kind was met, under the caps the input chose where
    /// `capped`.
    #[must_use]
    pub fn refused(&self, why: &Refusal, capped: bool) -> bool {
        let kinds = if capped { &self.capped } else { &self.refusals };
        kinds.contains(&discriminant(why))
    }

    /// Whether `fault`'s kind was met.
    #[must_use]
    pub fn faulted(&self, fault: &Fault) -> bool {
        self.faults.contains(&discriminant(fault))
    }
}

/// Adds `kind` to `kinds` where it isn't there.
fn add<K: PartialEq>(kinds: &mut Vec<K>, kind: K) {
    if !kinds.contains(&kind) {
        kinds.push(kind);
    }
}

/// The caps the input chooses, each byte taken to the constant's range: the
/// argument stack's, the stem hints', the call depth's, a charstring's bytes
/// (0 to 255) and the transient array's; and of a drawing as PDFium draws,
/// the depth its calls nest to by the call depth's byte, and the numbers
/// and operators a glyph may have (1 to 256) by the bytes'.
pub(super) fn chosen([stack, stems, depth, bytes, transient]: [u8; 5]) -> Caps {
    Caps::DEFAULT
        .with_pdfium_subr_depth(usize::from(depth) % (PDFIUM_SUBR_DEPTH + 1))
        .with_pdfium_operations(u64::from(bytes) + 1)
        .with_argument_stack(usize::from(stack) % (ARGUMENT_STACK + 1))
        .with_stem_hints(usize::from(stems) % (STEM_HINTS + 1))
        .with_subr_depth(usize::from(depth) % (SUBR_DEPTH + 1))
        .with_charstring_bytes(usize::from(bytes))
        .with_transient_array(usize::from(transient) % (TRANSIENT_ARRAY + 1))
}

/// A glyph's analysis of any font set keeps its promises: the input read as
/// a font set, as [`container`](super::container) reads it, its first font
/// read under [`FONTS_WORK`], and [`GLYPHS`] of its glyphs, from a GID the
/// two bytes before the input's last five choose, analysed under the
/// default caps and under caps those five choose (each of the five set),
/// each under what's left of [`CHARSTRINGS_WORK`] ([`glyph`]): the same
/// answer and the same work through each sink, faults no more than the work
/// and each placed with its glyph inside the data, a refusal placed with its
/// glyph in the INDEX of the program it names, no working memory held once
/// it ends, the work and the memory it took met exactly, one unit short
/// refused and a byte of memory short refused; a glyph's width its Private
/// DICT's `defaultWidthX`, or a number with its `nominalWidthX`; and a
/// glyph read whole under the caps the input chose the one the default caps
/// read, where they read it whole, as a cap only refuses. And the closure
/// of the glyphs it analysed, under each caps, keeps its promises
/// ([`closure`]). Gives what it reached.
#[must_use]
pub fn charstrings(data: &[u8]) -> Reached {
    let mut reached = Reached::default();
    if FontSet::read(data, &mut Budget::default(), ()).is_err() {
        return reached;
    }
    let back = |i: usize| match data.len().checked_sub(i) {
        Some(at) => data[at],
        None => 0,
    };
    let caps = chosen([back(1), back(2), back(3), back(4), back(5)]);
    let first = u16::from_be_bytes([back(7), back(6)]);
    let mut read = Vec::new();
    for (caps, capped) in [(Caps::DEFAULT, false), (caps, true)] {
        let set = FontSet::read_with(data, caps, &mut Budget::default(), ());
        let set = set.expect("the set read once");
        let mut budget = Budget::new(Limits::DEFAULT.with_work(FONTS_WORK));
        let Ok(font) = set.font(0, &mut budget, ()) else {
            continue;
        };
        let count = font.glyph_count();
        let gids = (0..GLYPHS.min(count)).map(|k| (usize::from(first) + k) % count);
        let gids: Vec<u16> = gids.map(|gid| u16::try_from(gid).expect("a GID")).collect();
        let pass = Pass {
            caps,
            len: data.len(),
            capped,
        };
        let met = glyphs(&font, gids.iter().copied(), pass, &mut read, &mut reached);
        closure(&font, &gids, pass, &met, &mut reached);
    }
    reached
}

/// A glyph's analysis of any programs keeps the promises [`charstrings`]
/// holds it to: the input cut into a glyph's charstrings, local and global
/// subroutines and the caps (the cut form, [`Programs::cut`]), built into a
/// name-keyed font or a CIDFont of two Font DICTs, each taking the local
/// subroutines, its glyphs taking them in turn, and every glyph analysed
/// under the default caps and under the caps the input chose, each under
/// what's left of [`CHARSTRINGS_WORK`]. And the closure of every glyph
/// under each caps keeps its promises ([`closure`]), and the analysis
/// gives the same with its summaries as without them ([`summarised`]).
/// Gives what it reached.
#[must_use]
pub fn programs(data: &[u8]) -> Reached {
    let mut reached = Reached::default();
    let programs = Programs::uncut(data);
    let built = programs.font().build();
    let mut read = Vec::new();
    for (caps, capped) in [(Caps::DEFAULT, false), (chosen(programs.caps), true)] {
        let mut budget = Budget::default();
        let set = FontSet::read_with(&built.data, caps, &mut budget, ());
        let set = set.expect("a built font set reads");
        let font = set.font(0, &mut budget, ()).expect("a built font reads");
        let count = font.glyph_count();
        let gids = (0..count).map(|gid| u16::try_from(gid).expect("a GID"));
        let pass = Pass {
            caps,
            len: built.data.len(),
            capped,
        };
        let gids: Vec<u16> = gids.collect();
        let met = glyphs(&font, gids.iter().copied(), pass, &mut read, &mut reached);
        closure(&font, &gids, pass, &met, &mut reached);
        let agreed = summarised(&font);
        reached.summarised += u64::from(agreed.reused && agreed.finished);
    }
    reached
}

/// What [`summarised`] found of a font: whether its analysis took a
/// summary, and whether it finished every way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Agreed {
    /// Whether the analysis with summaries took one, a glyph's own or the
    /// closure's.
    pub(crate) reused: bool,
    /// Whether every glyph's analysis and the closure finished, with
    /// summaries and without them, within their work.
    pub(crate) finished: bool,
}

/// A sink that keeps each fault once, by its place's structure and offset,
/// the glyph left out: a set of (structure, offset, fault).
#[derive(Debug, Default, PartialEq, Eq)]
struct Distinct(BTreeMap<(u8, usize), Vec<Fault>>);

impl Sink<Fault> for Distinct {
    fn fault(&mut self, at: Place, fault: Fault) {
        let kinds = self.0.entry((at.structure as u8, at.offset)).or_default();
        if !kinds.contains(&fault) {
            kinds.push(fault);
        }
    }
}

/// What a listener that draws heard of glyph `gid`'s run, `whole` where it
/// ended without an error: each operator given no more arguments than the
/// stack holds, each mask a mask operator's of no more bytes than Appendix
/// B's stems need, and a run that ended, ended by `endchar`, written or
/// read as if written.
fn heard(recording: &Recording, whole: bool, gid: u16) {
    for heard in &recording.heard {
        match heard {
            Heard::Operator(_, arguments) => assert!(arguments.len() <= ARGUMENT_STACK),
            Heard::Mask(operator, bytes) => {
                assert!(matches!(operator, O::Hintmask | O::Cntrmask));
                assert!(bytes.len() <= STEM_HINTS.div_ceil(8));
            }
        }
    }
    if whole {
        let last = recording.heard.last();
        let ended = matches!(last, Some(Heard::Operator(O::Endchar, _)));
        assert!(ended, "glyph {gid}: {last:?}");
    }
}

/// Whether `result` failed for its work or its memory.
const fn exhausted<T>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(Error::Exhausted(_)))
}

/// The analysis of `font` gives the same with its summaries as without
/// them: each glyph analysed with them ([`NoOutline`]) and without, by a
/// listener that draws ([`Recording`]), each way under what's left of its
/// own [`SUMMARISED_WORK`], and then the closure of every glyph both ways,
/// under what's left. Where both finish: the same glyph, or the same error
/// where either fails for a reason other than its work; the same faults as
/// a set of (structure, offset, fault), the glyph left out, as a summarised
/// run's faults are given once, with the first glyph that ran it; no more
/// work with summaries than without, and none taken without; no memory
/// held after a glyph, nor after a closure's release; and no more
/// operators heard than the work without. Gives what it found.
pub(crate) fn summarised(font: &Font<'_>) -> Agreed {
    let count = font.glyph_count();
    let gids: Vec<u16> = (0..count)
        .map(|gid| u16::try_from(gid).expect("a GID"))
        .collect();
    let mut agreed = Agreed {
        reused: false,
        finished: true,
    };
    let mut left = [SUMMARISED_WORK; 2];
    for &gid in &gids {
        let mut budgets = left.map(|left| Budget::new(Limits::DEFAULT.with_work(left)));
        let mut faults = [Distinct::default(), Distinct::default()];
        let [with, without] = &mut budgets;
        let [with_faults, without_faults] = &mut faults;
        let summaries = font.analyse(gid, NoOutline, with, with_faults);
        let mut recording = Recording::default();
        let run = font.analyse(gid, &mut recording, without, without_faults);
        for (left, budget) in left.iter_mut().zip(&budgets) {
            assert_eq!(budget.working_used(), 0, "glyph {gid} holds nothing");
            *left -= budget.work_used();
        }
        let [with, without] = budgets.map(|budget| budget.work_used());
        assert!(recording.heard.len() as u64 <= without, "glyph {gid}");
        heard(&recording, run.is_ok(), gid);
        let taken = |run: &Result<Run, Error>| run.as_ref().map_or(0, |run| run.reused);
        assert_eq!(taken(&run), 0, "glyph {gid}: no summary for a drawing");
        if exhausted(&summaries) || exhausted(&run) {
            agreed.finished = false;
            continue;
        }
        agreed.reused |= taken(&summaries) > 0;
        let [with_faults, without_faults] = faults;
        let glyph = |run: Result<Run, Error>| run.map(|run| run.glyph);
        assert_eq!(glyph(summaries), glyph(run), "glyph {gid}");
        assert_eq!(with_faults, without_faults, "glyph {gid}'s faults");
        assert!(
            with <= without,
            "glyph {gid}: {with} units, {without} without"
        );
    }

    let mut budgets = left.map(|left| Budget::new(Limits::DEFAULT.with_work(left)));
    let mut faults = [Distinct::default(), Distinct::default()];
    let [with, without] = &mut budgets;
    let [with_faults, without_faults] = &mut faults;
    let mut summaries = Summaries::new();
    let made = Closure::with::<NoOutline, _, _>(
        font,
        gids.iter().copied(),
        &mut summaries,
        with,
        with_faults,
    );
    let reused = summaries.reused();
    summaries.release(with);
    let mut none = Summaries::new();
    let drawn = Closure::with::<Recording, _, _>(
        font,
        gids.iter().copied(),
        &mut none,
        without,
        without_faults,
    );
    assert_eq!(none.reused(), 0, "no summary for a drawing");
    none.release(without);
    for (budget, closure) in budgets.iter_mut().zip([&made, &drawn]) {
        let held = closure.as_ref().map_or(0, Closure::held);
        assert_eq!(
            budget.working_used(),
            held,
            "a closure holds its sets alone"
        );
    }
    if exhausted(&made) || exhausted(&drawn) {
        agreed.finished = false;
        return agreed;
    }
    agreed.reused |= reused > 0;
    let [with, without] = budgets.each_ref().map(Budget::work_used);
    assert_eq!(made, drawn, "the closure");
    let [with_faults, without_faults] = faults;
    assert_eq!(with_faults, without_faults, "the closure's faults");
    assert!(
        with <= without,
        "the closure: {with} units, {without} without"
    );
    agreed
}

/// One of a body's two passes over a font's glyphs: the caps the font was
/// read under, the data's length, and whether the input chose the caps.
#[derive(Clone, Copy)]
struct Pass {
    /// The caps.
    caps: Caps,
    /// The data's length in bytes.
    len: usize,
    /// Whether the input chose them; the default caps' pass is first.
    capped: bool,
}

/// [`charstrings`]' and [`programs`]' analysis of `gids` of `font` in `pass`,
/// each under what's left of [`CHARSTRINGS_WORK`], up to and with the first
/// its work refuses; `read`, each glyph the default caps' pass read, which
/// that pass gives and the other is held to. Gives each glyph's analysis,
/// up to the last its work reached.
fn glyphs(
    font: &Font<'_>,
    gids: impl Iterator<Item = u16>,
    pass: Pass,
    read: &mut Vec<Glyph>,
    reached: &mut Reached,
) -> Vec<(u16, Result<Glyph, Error>)> {
    let mut left = CHARSTRINGS_WORK;
    let mut met = Vec::new();
    for gid in gids {
        let (work, analysis) = glyph(font, gid, pass, left, read, reached);
        met.push((gid, analysis));
        match work {
            // Within what was left, as the budget holds it.
            Some(work) => left -= work,
            None => break,
        }
    }
    met
}

/// Analyses glyph `gid` of `font` with `faults`, on a budget of `limits`
/// that holds [`HELD`] bytes already, giving the budget back.
fn analyse<S: Sink<Fault>>(
    font: &Font<'_>,
    gid: u16,
    limits: Limits,
    mut faults: S,
) -> (Result<Run, Error>, Budget) {
    let mut budget = Budget::new(limits);
    budget.charge_working(HELD).expect("the limits hold it");
    let run = font.analyse(gid, NoOutline, &mut budget, &mut faults);
    (run, budget)
}

/// What the bodies hold of glyph `gid`'s analysis in `pass`, under `work`:
/// giving the work it took, or `None` where `work` refused it, and the
/// analysis.
fn glyph(
    font: &Font<'_>,
    gid: u16,
    pass: Pass,
    work: u64,
    read: &mut Vec<Glyph>,
    reached: &mut Reached,
) -> (Option<u64>, Result<Glyph, Error>) {
    let Pass { caps, len, capped } = pass;
    let limits = Limits::DEFAULT.with_work(work);
    let (quiet, budget) = analyse(font, gid, limits, ());
    let mut first: Option<(Place, Fault)> = None;
    let (one, one_budget) = analyse(font, gid, limits, &mut first);
    assert_eq!(one, quiet);
    assert_eq!(one_budget, budget, "the work moved with the sink");
    assert_eq!(
        budget.working_used(),
        HELD,
        "an analysis holds no memory once it ends"
    );
    let used = budget.work_used();
    if let Some((place, _)) = first {
        assert_eq!(place.glyph, Some(gid));
    }
    // Repeated into a `Vec` where its faults' entries are bounded small.
    if used <= VEC_WORK {
        let mut every: Vec<(Place, Fault)> = Vec::new();
        let (all, all_budget) = analyse(font, gid, limits, &mut every);
        assert_eq!(all, quiet);
        assert_eq!(all_budget, budget, "the work moved with the sink");
        assert_eq!(first, every.first().copied());
        assert!(
            every.len() as u64 <= used,
            "{} faults on {used} units",
            every.len()
        );
        for (place, fault) in &every {
            assert_eq!(place.glyph, Some(gid), "{place:?}");
            assert!(place.offset <= len, "{place:?}");
            add(&mut reached.faults, discriminant(fault));
        }
    }
    match &quiet {
        Ok(run) => {
            assert_eq!(run.glyph.gid(), gid);
            assert!(run.glyph.stems() <= caps.stem_hints.min(STEM_HINTS));
            // The width is the glyph's Private DICT's, or a number with it.
            let zero = Number::Integer(0);
            let (default, nominal) = match font.private_for(gid) {
                Some(private) => (private.default_width_x(), private.nominal_width_x()),
                None => (zero, zero),
            };
            match run.glyph.width() {
                Width::Default(width) => assert_eq!(width, default),
                Width::Stated { nominal: of, .. } => {
                    assert_eq!(of, nominal);
                    reached.widths += 1;
                }
            }
            // A cap only refuses: a glyph read under the input's caps is the
            // one the default caps read, where they read it (the work left
            // for it may differ, the glyphs before it refused sooner).
            match capped {
                false => read.push(run.glyph),
                true => {
                    if let Some(before) = read.iter().find(|glyph| glyph.gid() == gid) {
                        assert_eq!(before, &run.glyph, "glyph {gid} under {caps:?}");
                    }
                }
            }
            // Its components are glyphs of the font, by the charset.
            if let Some(components) = run.glyph.components() {
                assert!(!font.is_cid());
                for component in [components.base, components.accent] {
                    assert!(usize::from(component) < font.glyph_count());
                    assert!(font.charset().sid(component).is_some());
                }
                reached.components += 1;
            }
            reached.glyphs += 1;
            reached.calls[0] += run.calls[0];
            reached.calls[1] += run.calls[1];
        }
        Err(Error::Exhausted(_)) => return (None, quiet.map(|run| run.glyph)),
        Err(Error::Charstring {
            glyph,
            subr,
            place,
            why,
        }) => {
            assert_eq!(*glyph, gid);
            assert_eq!(place.glyph, Some(gid));
            assert!(place.offset <= len, "{place:?}");
            let structure = match subr {
                None => Structure::CharStringsIndex,
                Some(SubrRef::Local { fd, .. }) => {
                    assert_eq!(Some(*fd), font.fd_index(gid));
                    Structure::LocalSubrIndex
                }
                Some(SubrRef::Global { .. }) => Structure::GlobalSubrIndex,
            };
            assert_eq!(place.structure, structure, "{subr:?}");
            let kinds = if capped {
                &mut reached.capped
            } else {
                &mut reached.refusals
            };
            add(kinds, discriminant(why));
        }
        Err(Error::CharstringType { found }) => assert_eq!(*found, font.charstring_type()),
        Err(error) => panic!("{error:?}"),
    }

    // At the work and the memory it took it reads the same; one unit short,
    // it's refused; and where it took memory past what the budget held, a
    // byte short of it, it's refused for its memory, holding nothing after.
    let peak = budget.working_peak();
    let exact = limits.with_work(used).with_working(peak);
    let (exact_run, exact_budget) = analyse(font, gid, exact, ());
    assert_eq!(exact_run, quiet);
    assert_eq!(exact_budget.work_used(), used);
    if used > 0 {
        let (short, _) = analyse(font, gid, exact.with_work(used - 1), ());
        assert!(
            matches!(short, Err(Error::Exhausted(Exhausted::Work { .. }))),
            "{short:?}"
        );
    }
    if peak > HELD {
        let (short, short_budget) = analyse(font, gid, limits.with_working(peak - 1), ());
        assert!(
            matches!(short, Err(Error::Exhausted(Exhausted::Working { .. }))),
            "{short:?}"
        );
        assert_eq!(
            short_budget.working_used(),
            HELD,
            "a refused analysis holds nothing"
        );
        reached.held += 1;
    }
    (Some(used), quiet.map(|run| run.glyph))
}

/// The closure of `glyphs` of `font` with `faults`, on a budget of
/// `limits` that holds [`HELD`] bytes already, giving the budget back.
fn close<S: Sink<Fault>>(
    font: &Font<'_>,
    glyphs: &[u16],
    limits: Limits,
    faults: S,
) -> (Result<Closure, Error>, Budget) {
    let mut budget = Budget::new(limits);
    budget.charge_working(HELD).expect("the limits hold it");
    let closure = font.closure(glyphs, &mut budget, faults);
    (closure, budget)
}

/// What the bodies hold of the closure of `asked`, glyphs of `font`, in
/// `pass`, under [`CHARSTRINGS_WORK`], `met` the analysis in the pass of
/// each glyph asked, up to the last its work reached: the same closure
/// through each sink, its first fault placed with a glyph of the font
/// inside the data; the glyphs ascending, every one asked and each
/// component of a `seac` among them, and where every glyph asked was read
/// whole, no other; each subroutine within its INDEX, the shared global ones
/// among the global ones, none of a Private DICT past the font's; what it
/// holds charged and given back by `release`, and nothing held where it's
/// refused; a glyph's own analysis that's refused refusing the closure,
/// and a refusal of the closure's but its own two ([`Refusal::SeacNested`],
/// [`Refusal::MaskWidths`]) the glyph's own analysis', each placed as
/// [`glyph`] holds a glyph's; the work and the memory it took met exactly,
/// a closure the work refused refused at the same charge, one unit short
/// refused, and a byte short of its memory refused, holding nothing.
#[allow(clippy::too_many_lines)]
fn closure(
    font: &Font<'_>,
    asked: &[u16],
    pass: Pass,
    met: &[(u16, Result<Glyph, Error>)],
    reached: &mut Reached,
) {
    let Pass { len, capped, .. } = pass;
    let count = font.glyph_count();
    let limits = Limits::DEFAULT.with_work(CHARSTRINGS_WORK);
    let mut first: Option<(Place, Fault)> = None;
    let (made, mut budget) = close(font, asked, limits, &mut first);
    let used = budget.work_used();
    let peak = budget.working_peak();
    if let Some((place, _)) = first {
        let glyph = place.glyph.expect("a fault of a glyph's analysis");
        assert!(usize::from(glyph) < count, "{place:?}");
        assert!(place.offset <= len, "{place:?}");
    }
    let refused = |gid: u16| {
        let analysis = met.iter().find(|(of, _)| *of == gid);
        analysis.map(|(_, analysis)| analysis)
    };
    match &made {
        Ok(closure) => {
            assert_eq!(budget.working_used(), HELD + closure.held());
            let glyphs: Vec<u16> = closure.glyphs().collect();
            assert!(glyphs.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(asked.iter().all(|&gid| closure.contains(gid)));
            // Where every glyph asked was read whole, they and their
            // components, and no other.
            let whole: Option<Vec<&Glyph>> = asked
                .iter()
                .map(|gid| refused(*gid).and_then(|analysis| analysis.as_ref().ok()))
                .collect();
            if let Some(whole) = whole {
                let mut expected = asked.to_vec();
                for components in whole.iter().filter_map(|glyph| glyph.components()) {
                    expected.extend([components.base, components.accent]);
                }
                expected.sort_unstable();
                expected.dedup();
                assert_eq!(glyphs, expected, "every glyph asked, and no other");
            }
            for (gid, analysis) in met {
                assert!(closure.contains(*gid));
                match analysis {
                    Ok(glyph) => {
                        if let Some(components) = glyph.components() {
                            assert!(closure.contains(components.base));
                            assert!(closure.contains(components.accent));
                        }
                    }
                    Err(error) => assert!(
                        matches!(error, Error::Exhausted(_)),
                        "glyph {gid}: {error:?}, the closure whole"
                    ),
                }
            }
            // A subroutine's masks' width, kept where it's run and has a
            // mask, is a mask of Appendix B's stems at the most.
            let widest = STEM_HINTS.div_ceil(8);
            let width = |subr: SubrRef, marked: bool| {
                if let Some(bytes) = closure.mask_bytes(subr) {
                    assert!(marked && usize::from(bytes) <= widest, "{subr:?}");
                }
            };
            let globals = font.global_subrs().index().len();
            let global: Vec<u16> = closure.global_subrs().collect();
            assert!(global.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(global.iter().all(|&index| usize::from(index) < globals));
            for index in 0..u16::try_from(globals).expect("a Subr INDEX's count") {
                width(
                    SubrRef::Global { index },
                    global.binary_search(&index).is_ok(),
                );
            }
            let shared: Vec<u16> = closure.shared_global_subrs().collect();
            assert!(shared.iter().all(|index| global.contains(index)));
            for fd in 0..=font.fd_count() {
                let local: Vec<u16> = closure.local_subrs(fd).collect();
                assert!(local.windows(2).all(|pair| pair[0] < pair[1]));
                let subrs = font.private(fd).and_then(|private| private.local_subrs());
                let locals = subrs.map_or(0, |subrs| subrs.index().len());
                assert!(local.iter().all(|&index| usize::from(index) < locals));
                let Ok(fd) = u8::try_from(fd) else { continue };
                for index in 0..u16::try_from(locals).expect("a Subr INDEX's count") {
                    width(
                        SubrRef::Local { fd, index },
                        local.binary_search(&index).is_ok(),
                    );
                }
            }
            // A name-keyed font has one Private DICT.
            assert!(shared.is_empty() || font.is_cid(), "{shared:?}");
            reached.closures += 1;
            reached.shared += u64::from(!shared.is_empty());
        }
        Err(Error::Exhausted(_)) => assert_eq!(budget.working_used(), HELD),
        Err(
            error @ Error::Charstring {
                glyph,
                subr,
                place,
                why,
            },
        ) => {
            assert_eq!(
                budget.working_used(),
                HELD,
                "a refused closure holds nothing"
            );
            assert!(usize::from(*glyph) < count);
            assert_eq!(place.glyph, Some(*glyph));
            assert!(place.offset <= len, "{place:?}");
            let structure = match subr {
                None => Structure::CharStringsIndex,
                Some(SubrRef::Local { fd, .. }) => {
                    assert_eq!(Some(*fd), font.fd_index(*glyph));
                    Structure::LocalSubrIndex
                }
                Some(SubrRef::Global { .. }) => Structure::GlobalSubrIndex,
            };
            assert_eq!(place.structure, structure, "{subr:?}");
            match why {
                Refusal::SeacNested { component } => {
                    assert!(usize::from(*component) < count);
                    // Its glyph's own analysis reads it, naming the
                    // component.
                    if let Some(Ok(seac)) = refused(*glyph) {
                        let components = seac.components().expect("a seac");
                        assert!([components.base, components.accent].contains(component));
                    }
                }
                Refusal::MaskWidths { first, then } => {
                    assert_ne!(first, then);
                    assert!(subr.is_some(), "a subroutine's masks");
                    let widest = u8::try_from(STEM_HINTS.div_ceil(8)).expect("12");
                    assert!(*first <= widest && *then <= widest);
                }
                // The glyph's own analysis refuses it so, where the pass
                // reached it and its work didn't run out first.
                _ => match refused(*glyph) {
                    Some(Err(Error::Exhausted(_))) | None => {}
                    Some(analysis) => assert_eq!(analysis, &Err(error.clone())),
                },
            }
            let kinds = if capped {
                &mut reached.capped
            } else {
                &mut reached.refusals
            };
            add(kinds, discriminant(why));
        }
        Err(Error::CharstringType { found }) => assert_eq!(*found, font.charstring_type()),
        Err(error) => panic!("{error:?}"),
    }
    // A glyph's own analysis refused refuses the closure.
    if met
        .iter()
        .any(|(_, analysis)| matches!(analysis, Err(Error::Charstring { .. })))
    {
        assert!(made.is_err(), "a glyph refused, the closure whole");
    }

    // At the work it took it makes the same closure, or is refused the same
    // way: where the work refused it, at the same charge, the limit now the
    // work it took (a charge is taken or refused whole, so a closure may be
    // refused a unit or so short of its limit); one unit short, it's
    // refused, holding nothing.
    let exact_limits = limits.with_work(used).with_working(peak);
    let (exact, exact_budget) = close(font, asked, exact_limits, ());
    match (&made, &exact) {
        (
            Err(Error::Exhausted(Exhausted::Work {
                used: at,
                requested,
                ..
            })),
            Err(Error::Exhausted(Exhausted::Work {
                used: again,
                requested: then,
                limit,
            })),
        ) => assert_eq!((again, then, *limit), (at, requested, used)),
        _ => assert_eq!(exact, made),
    }
    assert_eq!(exact_budget.work_used(), used);
    if used > 0 {
        let (short, short_budget) = close(font, asked, exact_limits.with_work(used - 1), ());
        assert!(
            matches!(short, Err(Error::Exhausted(Exhausted::Work { .. }))),
            "{short:?}"
        );
        assert_eq!(short_budget.working_used(), HELD);
    }
    if peak > HELD {
        let (short, short_budget) = close(font, asked, limits.with_working(peak - 1), ());
        assert!(
            matches!(short, Err(Error::Exhausted(Exhausted::Working { .. }))),
            "{short:?}"
        );
        assert_eq!(
            short_budget.working_used(),
            HELD,
            "a refused closure holds nothing"
        );
        reached.held += 1;
    }
    if let Ok(closure) = made {
        closure.release(&mut budget);
        assert_eq!(budget.working_used(), HELD, "release gives it all back");
    }
}

/// A font of programs, the fixture both charstring bodies begin from:
/// written as a font set (with the caps and the first GID after it, which
/// [`charstrings`] reads from the input's end) and in [`programs`]' cut form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Programs {
    /// What it is, a file name's stem.
    pub(super) name: &'static str,
    /// Whether it's a CIDFont of two Font DICTs, or name-keyed.
    pub(super) cid: bool,
    /// The caps the bodies choose for it: the argument stack's, the stem
    /// hints', the call depth's, a charstring's bytes and the transient
    /// array's ([`chosen`]).
    pub(super) caps: [u8; 5],
    /// The glyphs' charstrings, 1 to 8 of them.
    pub(super) glyphs: Vec<Vec<u8>>,
    /// The local subroutines, 15 at the most.
    pub(super) local: Vec<Vec<u8>>,
    /// The global subroutines, 15 at the most.
    pub(super) global: Vec<Vec<u8>>,
    /// Whether its glyphs' analysis under the default caps departs from the
    /// Technical Note nowhere: no fault and no error.
    pub(super) clean: bool,
    /// Whether it's a seed in its font set's form too ([`super::seeds`]),
    /// which every fixture is but one another reader of the format can't
    /// read and the analysis reads whole: [`programs`]' alone.
    pub(super) set_seed: bool,
}

/// The caps the bodies choose where a fixture sets none small: the
/// constants, 48, 96, 10 and 32, but a charstring's bytes, 255, the most a
/// byte chooses.
const UNSET: [u8; 5] = [48, 96, 10, 255, 32];

impl Programs {
    /// A name-keyed fixture of `glyphs`, `local` and `global` subroutines,
    /// under the caps as they are.
    pub(super) fn new(
        name: &'static str,
        glyphs: &[&[T]],
        local: &[&[T]],
        global: &[&[T]],
    ) -> Programs {
        let programs = |programs: &[&[T]]| programs.iter().map(|p| program(p)).collect();
        Programs {
            name,
            cid: false,
            caps: UNSET,
            glyphs: programs(glyphs),
            local: programs(local),
            global: programs(global),
            clean: false,
            set_seed: true,
        }
    }

    /// The same, clean.
    pub(super) fn clean(self) -> Programs {
        Programs {
            clean: true,
            ..self
        }
    }

    /// The same, a CIDFont.
    pub(super) fn cid(self) -> Programs {
        Programs { cid: true, ..self }
    }

    /// The same, the bodies choosing `caps`.
    pub(super) fn caps(self, caps: [u8; 5]) -> Programs {
        Programs { caps, ..self }
    }

    /// The font it's built as.
    pub(super) fn font(&self) -> crate::fixture::Font {
        let (glyphs, local, global) =
            (self.glyphs.clone(), self.local.clone(), self.global.clone());
        match self.cid {
            true => cs::cid_font(glyphs, local, global),
            false => cs::font(glyphs, local, global),
        }
    }

    /// Its font set's bytes, and after them the first GID, 0, and the caps,
    /// last first, as [`charstrings`] reads them from the input's end.
    pub(super) fn set(&self) -> Vec<u8> {
        let mut data = self.font().build().data;
        data.extend([0, 0]);
        data.extend(self.caps.iter().rev());
        data
    }

    /// Its cut form, [`programs`]' input: a byte of flags (1, a CIDFont),
    /// the caps, the counts of glyphs less one, of local and of global
    /// subroutines, and then each program, a 16-bit big-endian length and
    /// its bytes.
    ///
    /// # Panics
    ///
    /// Where the counts or a length don't fit the form: a fixture is written
    /// to fit it.
    pub(super) fn cut(&self) -> Vec<u8> {
        let count = |n: usize, most: usize| {
            assert!(n <= most, "{}: {n} programs", self.name);
            u8::try_from(n).unwrap()
        };
        assert!(!self.glyphs.is_empty());
        let mut out = vec![u8::from(self.cid)];
        out.extend(self.caps);
        out.push(count(self.glyphs.len() - 1, 7));
        out.push(count(self.local.len(), 15));
        out.push(count(self.global.len(), 15));
        for program in self.glyphs.iter().chain(&self.local).chain(&self.global) {
            let length = u16::try_from(program.len()).expect("a program of 65,535 bytes at most");
            out.extend(length.to_be_bytes());
            out.extend(program);
        }
        out
    }

    /// The programs `data` writes in the cut form: of any bytes, a header's
    /// missing bytes 0, each count taken to the form's range, a program's
    /// length cut to what's left, and the programs past the data's end
    /// empty.
    pub(super) fn uncut(data: &[u8]) -> Programs {
        let byte = |i: usize| data.get(i).copied().unwrap_or(0);
        let mut rest = data.get(9..).unwrap_or(&[]);
        let mut next = || {
            let length = match rest {
                [high, low, ..] => usize::from(u16::from_be_bytes([*high, *low])),
                _ => 0,
            };
            let after = rest.get(2..).unwrap_or(&[]);
            let (program, left) = after.split_at(length.min(after.len()));
            rest = left;
            program.to_vec()
        };
        let glyphs = (0..1 + usize::from(byte(6) % 8)).map(|_| next()).collect();
        let local = (0..usize::from(byte(7) % 16)).map(|_| next()).collect();
        let global = (0..usize::from(byte(8) % 16)).map(|_| next()).collect();
        Programs {
            name: "",
            cid: byte(0) & 1 == 1,
            caps: [byte(1), byte(2), byte(3), byte(4), byte(5)],
            glyphs,
            local,
            global,
            clean: false,
            set_seed: false,
        }
    }
}

/// The fixtures of charstrings both bodies begin from, each at most 4,096
/// bytes in either form: a font for the hints and the masks, the calls of
/// each kind, each number form, `dotsection`, each line, curve and flex
/// operator at the counts its pattern takes, a CIDFont, §4.4-4.6's
/// operators, a width given at each of Note 4's operators, each of
/// §4.4-4.6's operators' value a width, calls nested 10 deep, and a glyph of
/// each cap's under caps set small, each clean;
/// each fault; each refusal, a call's number given each way a subsetter
/// can't rewrite among them; a subroutine DAG whose leaf computes, eight
/// levels of eight calls, made to spend a body's whole work; and a
/// charstring of a fault every two bytes, `get` repeated (each operator
/// that faults is escaped); and the fixtures of drawings
/// ([`outline::fixtures`](super::outline::fixtures)).
#[allow(clippy::too_many_lines)]
pub(super) fn fixtures() -> Vec<Programs> {
    use T::{Bits, N, Op, Raw};
    let end = Op(O::Endchar);
    let ret = Op(O::Return);
    let notdef: &[T] = &[Op(O::Endchar)];
    let one = |name, glyph: &[T]| Programs::new(name, &[notdef, glyph], &[], &[]);
    let mut out = Vec::new();

    // Clean: hints and masks, the first mask's implicit `vstem`s among them.
    let hinted: &[T] = &[
        N(10),
        N(20),
        N(30),
        N(40),
        Op(O::Hstemhm),
        N(50),
        N(60),
        Op(O::Vstemhm),
        Op(O::Hintmask),
        Raw(vec![0xE0]),
        N(0),
        N(0),
        Op(O::Rmoveto),
        N(100),
        N(0),
        Op(O::Rlineto),
        Op(O::Cntrmask),
        Raw(vec![0xA0]),
        N(0),
        N(100),
        Op(O::Rlineto),
        end.clone(),
    ];
    let implicit: &[T] = &[
        N(10),
        N(20),
        Op(O::Hstemhm),
        N(30),
        N(40),
        Op(O::Hintmask),
        Raw(vec![0xC0]),
        N(5),
        N(5),
        Op(O::Rmoveto),
        end.clone(),
    ];
    out.push(Programs::new("charstring-hints", &[notdef, hinted, implicit], &[], &[]).clean());

    // Clean: a call of each kind, a global subroutine's call of a local one,
    // and `endchar` in a subroutine.
    let local: [&[T]; 3] = [
        &[N(10), N(20), Op(O::Hstem), ret.clone()],
        &[
            N(0),
            N(0),
            Op(O::Rmoveto),
            N(50),
            N(0),
            Op(O::Rlineto),
            ret.clone(),
        ],
        &[
            N(0),
            N(0),
            Op(O::Rmoveto),
            N(0),
            N(50),
            Op(O::Rlineto),
            end.clone(),
        ],
    ];
    let global: [&[T]; 2] = [
        &[N(30), N(40), Op(O::Vstem), ret.clone()],
        &[N(-106), Op(O::Callsubr), ret.clone()],
    ];
    let calls: &[T] = &[
        N(-107),
        Op(O::Callsubr),
        N(-107),
        Op(O::Callgsubr),
        N(-106),
        Op(O::Callgsubr),
        end.clone(),
    ];
    let ends_in_a_subr: &[T] = &[N(-105), Op(O::Callsubr)];
    let glyphs = [notdef, calls, ends_in_a_subr];
    out.push(Programs::new("charstring-calls", &glyphs, &local, &global).clean());
    // The same as a CIDFont: each glyph's local calls its Font DICT's.
    let glyphs = [notdef, calls, ends_in_a_subr, calls];
    out.push(
        Programs::new("charstring-cid", &glyphs, &local, &global)
            .cid()
            .clean(),
    );
    // And with glyphs of both Font DICTs running the global subroutine
    // that makes a local call: a closure's shared global subroutine.
    let glyphs = [notdef, calls, calls];
    out.push(
        Programs::new("charstring-cid-shared", &glyphs, &local, &global)
            .cid()
            .clean(),
    );

    // Clean: `seac`s, by the default charset's names, ISOAdobe's, GID and
    // SID alike: `exclam`, code 33, glyph 2, drawn through a global call,
    // and `quotedbl`, code 34, glyph 3, hinted in a local one, each the
    // other's base and accent; one with a width and offsets, one with its
    // `endchar` in a subroutine.
    let base: &[T] = &[
        N(0),
        N(0),
        Op(O::Rmoveto),
        N(-107),
        Op(O::Callgsubr),
        end.clone(),
    ];
    let accent: &[T] = &[
        N(-106),
        Op(O::Callsubr),
        N(0),
        N(600),
        Op(O::Rmoveto),
        N(50),
        N(50),
        Op(O::Rlineto),
        end.clone(),
    ];
    let offset: &[T] = &[N(400), N(150), N(300), N(33), N(34), end.clone()];
    let in_a_subr: &[T] = &[N(-107), Op(O::Callsubr)];
    let space: &[T] = &[N(250), end.clone()];
    let local: [&[T]; 2] = [
        &[N(0), N(0), N(34), N(33), end.clone()],
        &[N(10), N(20), Op(O::Hstem), ret.clone()],
    ];
    let global: [&[T]; 1] = [&[N(0), N(100), Op(O::Rlineto), ret.clone()]];
    let glyphs = [notdef, space, base, accent, offset, in_a_subr];
    out.push(Programs::new("charstring-seac", &glyphs, &local, &global).clean());

    // Clean: each number form at its ends.
    let numbers: &[T] = &[
        N(-107),
        N(107),
        Op(O::Rmoveto),
        N(108),
        N(-1131),
        Op(O::Rlineto),
        N(-32_768),
        N(32_767),
        Op(O::Rlineto),
        Bits(0x0001_8000),
        Bits(-0x0002_4000),
        Op(O::Rlineto),
        end.clone(),
    ];
    out.push(one("charstring-numbers", numbers).clean());

    // Clean: `dotsection`, which leaves the stack.
    let dotsection: &[T] = &[
        N(0),
        N(0),
        Op(O::Rmoveto),
        Op(O::Dotsection),
        N(10),
        N(10),
        Op(O::Dotsection),
        Op(O::Rlineto),
        end.clone(),
    ];
    out.push(one("charstring-dotsection", dotsection).clean());

    // Clean: each line, curve and flex operator (§4.1) at each count its
    // pattern takes, or the first few of an unbounded one: the lines'
    // first segments horizontal and vertical, the curves with their
    // optional first or last argument and without.
    let moved = |segments: &[(O, i32)]| {
        let mut tokens = vec![N(0), N(0), Op(O::Rmoveto)];
        for &(operator, count) in segments {
            tokens.extend((1..=count).map(N));
            tokens.push(Op(operator));
        }
        tokens.push(end.clone());
        tokens
    };
    let lines = moved(&[
        (O::Hlineto, 1),
        (O::Hlineto, 2),
        (O::Hlineto, 3),
        (O::Hlineto, 4),
        (O::Vlineto, 1),
        (O::Vlineto, 2),
        (O::Vlineto, 3),
        (O::Vlineto, 4),
    ]);
    let curves = moved(&[
        (O::Rrcurveto, 6),
        (O::Rrcurveto, 12),
        (O::Rcurveline, 8),
        (O::Rcurveline, 14),
        (O::Rlinecurve, 8),
        (O::Rlinecurve, 10),
    ]);
    let aligned = moved(&[
        (O::Hhcurveto, 4),
        (O::Hhcurveto, 5),
        (O::Hhcurveto, 8),
        (O::Hhcurveto, 9),
        (O::Vvcurveto, 4),
        (O::Vvcurveto, 5),
        (O::Vvcurveto, 8),
        (O::Vvcurveto, 9),
    ]);
    let turning = moved(&[
        (O::Hvcurveto, 4),
        (O::Hvcurveto, 5),
        (O::Hvcurveto, 8),
        (O::Hvcurveto, 9),
        (O::Hvcurveto, 12),
        (O::Hvcurveto, 13),
        (O::Vhcurveto, 4),
        (O::Vhcurveto, 5),
        (O::Vhcurveto, 8),
        (O::Vhcurveto, 9),
        (O::Vhcurveto, 12),
        (O::Vhcurveto, 13),
    ]);
    let flexes = moved(&[(O::Flex, 13), (O::Hflex, 7), (O::Hflex1, 9), (O::Flex1, 11)]);
    let paths = [notdef, &lines, &curves, &aligned, &turning, &flexes];
    out.push(Programs::new("charstring-paths", &paths, &[], &[]).clean());

    // Clean: each of §4.4-4.6's operators, the stack empty again before
    // the path.
    let arithmetic: &[T] = &[
        N(1),
        N(2),
        Op(O::Add),
        N(3),
        Op(O::Mul),
        N(2),
        Op(O::Div),
        Op(O::Neg),
        Op(O::Abs),
        N(4),
        Op(O::Sqrt),
        Op(O::Sub),
        N(1),
        Op(O::And),
        N(0),
        Op(O::Or),
        Op(O::Not),
        N(0),
        Op(O::Eq),
        Op(O::Drop),
        N(5),
        N(0),
        Op(O::Put),
        N(0),
        Op(O::Get),
        Op(O::Dup),
        Op(O::Exch),
        N(7),
        N(1),
        Op(O::Index),
        N(4),
        N(1),
        Op(O::Roll),
        Op(O::Ifelse),
        Op(O::Drop),
        N(0),
        N(0),
        Op(O::Rmoveto),
        end.clone(),
    ];
    out.push(one("charstring-arithmetic", arithmetic).clean());

    // Clean: a width at each of Note 4's hint operators (a fraction at one),
    // a mask's implicit `vstem`s among them; at each moveto and `endchar`,
    // in a subroutine, and before `dotsection`.
    let hints_widths: [&[T]; 8] = [
        notdef,
        &[
            N(100),
            N(10),
            N(20),
            Op(O::Hstem),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
        &[
            N(-50),
            N(10),
            N(20),
            Op(O::Vstem),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
        &[
            N(7),
            N(10),
            N(20),
            Op(O::Hstemhm),
            N(5),
            N(5),
            Op(O::Hintmask),
            Raw(vec![0xC0]),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
        &[
            N(8),
            N(10),
            N(20),
            Op(O::Vstemhm),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
        &[
            N(9),
            N(10),
            N(20),
            Op(O::Hintmask),
            Raw(vec![0x80]),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
        &[
            N(12),
            N(10),
            N(20),
            N(30),
            N(40),
            Op(O::Cntrmask),
            Raw(vec![0xC0]),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
        &[Bits(0x0064_8000), N(10), N(20), Op(O::Hstem), end.clone()],
    ];
    out.push(Programs::new("charstring-widths-hints", &hints_widths, &[], &[]).clean());
    let in_a_subr: [&[T]; 1] = [&[N(190), N(0), N(0), Op(O::Rmoveto), ret.clone()]];
    let paths_widths: [&[T]; 7] = [
        notdef,
        &[N(150), N(0), N(0), Op(O::Rmoveto), end.clone()],
        &[N(160), N(5), Op(O::Hmoveto), end.clone()],
        &[N(170), N(5), Op(O::Vmoveto), end.clone()],
        &[N(180), end.clone()],
        &[
            N(-107),
            Op(O::Callsubr),
            N(10),
            N(0),
            Op(O::Rlineto),
            end.clone(),
        ],
        &[N(200), Op(O::Dotsection), N(5), Op(O::Hmoveto), end.clone()],
    ];
    out.push(Programs::new("charstring-widths-paths", &paths_widths, &in_a_subr, &[]).clean());
    // Clean: each of §4.4-4.6's operators' value a glyph's width, `random`
    // aside: products and quotients exact and rounded, each sign, and
    // `sqrt` of perfect squares (an outside reader's square root iterates
    // and may differ by a unit in the last place elsewhere).
    let width = |computed: &[T]| [computed, &[N(10), Op(O::Hmoveto), end.clone()]].concat();
    let valued: [[Vec<T>; 7]; 3] = [
        [
            width(&[N(3), N(4), Op(O::Add)]),
            width(&[N(3), N(10), Op(O::Sub)]),
            width(&[N(6), N(-7), Op(O::Mul)]),
            width(&[N(84), N(-2), Op(O::Div)]),
            width(&[N(10_000), Op(O::Sqrt)]),
            width(&[N(49), Op(O::Sqrt)]),
            width(&[N(7), Op(O::Neg)]),
        ],
        [
            width(&[Bits(3), Bits(0x8000), Op(O::Mul)]),
            width(&[Bits(-3), Bits(0x8000), Op(O::Mul)]),
            width(&[N(1), N(3), Op(O::Div)]),
            width(&[Bits(1), N(2), Op(O::Div)]),
            width(&[Bits(-1), N(2), Op(O::Div)]),
            width(&[N(-7), Op(O::Abs)]),
            width(&[N(10), N(20), N(2), N(1), Op(O::Ifelse)]),
        ],
        [
            width(&[
                N(1),
                N(2),
                Op(O::And),
                N(0),
                Op(O::Or),
                Op(O::Not),
                N(0),
                Op(O::Eq),
            ]),
            width(&[N(5), N(6), Op(O::Drop)]),
            width(&[N(5), Op(O::Dup), Op(O::Mul)]),
            width(&[N(3), N(10), Op(O::Exch), Op(O::Sub)]),
            width(&[N(3), N(4), N(1), Op(O::Index), Op(O::Mul), Op(O::Sub)]),
            width(&[
                N(1),
                N(2),
                N(3),
                N(3),
                N(1),
                Op(O::Roll),
                Op(O::Sub),
                Op(O::Sub),
            ]),
            width(&[N(42), N(3), Op(O::Put), N(3), Op(O::Get)]),
        ],
    ];
    for (name, glyphs) in [
        "charstring-widths-arithmetic",
        "charstring-widths-rounding",
        "charstring-widths-stack",
    ]
    .into_iter()
    .zip(&valued)
    {
        let glyphs: Vec<&[T]> = [notdef]
            .into_iter()
            .chain(glyphs.iter().map(Vec::as_slice))
            .collect();
        out.push(Programs::new(name, &glyphs, &[], &[]).clean());
    }

    // Clean: calls nested 10 deep, as deep as calls may nest.
    let chain: Vec<Vec<T>> = (0..10)
        .map(|i| match i {
            9 => vec![N(0), N(0), Op(O::Rmoveto), ret.clone()],
            _ => vec![N(i + 1 - 107), Op(O::Callsubr), ret.clone()],
        })
        .collect();
    let chain: Vec<&[T]> = chain.iter().map(Vec::as_slice).collect();
    let glyph: &[T] = &[N(-107), Op(O::Callsubr), end.clone()];
    out.push(Programs::new("charstring-ten-deep", &[notdef, glyph], &chain, &[]).clean());

    // Clean under the default caps, each refused under a cap the bodies set
    // small: an argument stack of 5, 2 stems, calls 1 deep, 10 bytes and a
    // transient array of 4.
    let six: &[T] = &[
        N(1),
        N(2),
        N(3),
        N(4),
        N(5),
        N(6),
        Op(O::Hstem),
        end.clone(),
    ];
    out.push(
        one("charstring-cap-stack", six)
            .clean()
            .caps([5, 96, 10, 255, 32]),
    );
    out.push(
        one("charstring-cap-stems", six)
            .clean()
            .caps([48, 2, 10, 255, 32]),
    );
    let deep: [&[T]; 2] = [
        &[N(-106), Op(O::Callsubr), ret.clone()],
        core::slice::from_ref(&ret),
    ];
    let glyph: &[T] = &[N(-107), Op(O::Callsubr), end.clone()];
    let caps = [48, 96, 1, 255, 32];
    out.push(
        Programs::new("charstring-cap-depth", &[notdef, glyph], &deep, &[])
            .clean()
            .caps(caps),
    );
    let long: &[T] = &[
        N(0),
        N(0),
        Op(O::Rmoveto),
        N(10),
        N(10),
        Op(O::Rlineto),
        N(10),
        N(0),
        Op(O::Rlineto),
        end.clone(),
    ];
    out.push(
        one("charstring-cap-bytes", long)
            .clean()
            .caps([48, 96, 10, 9, 32]),
    );
    let transient: &[T] = &[
        N(7),
        N(4),
        Op(O::Put),
        N(4),
        Op(O::Get),
        Op(O::Drop),
        end.clone(),
    ];
    out.push(
        one("charstring-cap-transient", transient)
            .clean()
            .caps([48, 96, 10, 255, 4]),
    );

    // A fault each.
    out.push(one("charstring-no-endchar", &[N(0), N(0), Op(O::Rmoveto)]));
    out.push(one("charstring-empty", &[]));
    let glyph: &[T] = &[N(-107), Op(O::Callsubr), end.clone()];
    let no_return: &[T] = &[N(1), N(2), Op(O::Hstem)];
    out.push(Programs::new(
        "charstring-no-return",
        &[notdef, glyph],
        &[no_return],
        &[],
    ));
    let after: &[T] = &[ret.clone(), N(1)];
    let glyph: &[T] = &[N(-107), Op(O::Callgsubr), end.clone(), N(1)];
    out.push(Programs::new(
        "charstring-after-end",
        &[notdef, glyph],
        &[],
        &[after],
    ));
    let fault = |name, operator: &[T]| one(name, &[operator, &[Op(O::Drop), end.clone()]].concat());
    out.push(fault(
        "charstring-divide-by-zero",
        &[N(1), N(0), Op(O::Div)],
    ));
    out.push(fault("charstring-negative-sqrt", &[N(-1), Op(O::Sqrt)]));
    out.push(fault("charstring-transient-unset", &[N(0), Op(O::Get)]));
    let moved: &[T] = &[N(0), N(0), Op(O::Rmoveto)];
    let after_moveto =
        |name, tokens: &[T]| one(name, &[moved, tokens, core::slice::from_ref(&end)].concat());
    out.push(after_moveto(
        "charstring-arguments",
        &[N(1), N(2), N(3), Op(O::Hmoveto)],
    ));
    // A count PDFium draws nothing of the glyph at, refused.
    out.push(after_moveto(
        "charstring-arguments-refused",
        &[N(1), N(2), N(3), Op(O::Rlineto)],
    ));
    out.push(one(
        "charstring-no-moveto",
        &[N(1), N(2), Op(O::Rlineto), end.clone()],
    ));
    out.push(one(
        "charstring-hint-order",
        &[
            N(10),
            N(20),
            Op(O::Vstem),
            N(10),
            N(20),
            Op(O::Hstem),
            end.clone(),
        ],
    ));
    // A stem hint after the moveto, which PDFium doesn't count, refused.
    out.push(after_moveto(
        "charstring-hint-order-refused",
        &[N(10), N(20), Op(O::Hstem)],
    ));
    out.push(one(
        "charstring-mask-without-stems",
        &[Op(O::Hintmask), N(0), N(0), Op(O::Rmoveto), end.clone()],
    ));
    out.push(one(
        "charstring-mask-bits",
        &[
            N(10),
            N(20),
            Op(O::Hstemhm),
            Op(O::Hintmask),
            Raw(vec![0x81]),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ],
    ));
    // A fault a `get`, two bytes each.
    let gets: Vec<T> = [N(0)]
        .into_iter()
        .chain(vec![Op(O::Get); 1900])
        .chain([end.clone()])
        .collect();
    out.push(one("charstring-fault-a-get", &gets));

    // A refusal each.
    out.push(one("charstring-truncated", &[N(1), Raw(vec![255, 0, 0])]));
    out.push(one("charstring-reserved", &[N(1), Raw(vec![16])]));
    out.push(one(
        "charstring-reserved-escaped",
        &[N(1), Raw(vec![12, 38])],
    ));
    let overflow: Vec<T> = (0..49).map(|_| N(1)).collect();
    out.push(one("charstring-stack-overflow", &overflow));
    out.push(one("charstring-stack-underflow", &[N(1), Op(O::Sub)]));
    let chain: Vec<Vec<T>> = (0..=10)
        .map(|i| match i {
            10 => vec![ret.clone()],
            _ => vec![N(i + 1 - 107), Op(O::Callsubr), ret.clone()],
        })
        .collect();
    let chain: Vec<&[T]> = chain.iter().map(Vec::as_slice).collect();
    let glyph: &[T] = &[N(-107), Op(O::Callsubr), end.clone()];
    out.push(Programs::new(
        "charstring-too-deep",
        &[notdef, glyph],
        &chain,
        &[],
    ));
    // A call's number: computed by an operator, left by a call, carried in
    // from the caller (the call first in its subroutine), with a fraction;
    // and a whole number of the 255 form, which the analysis reads but
    // another reader's subroutine lookup by a real number can't, so it's a
    // seed of `programs` alone.
    let leaf: &[T] = &[N(1), N(2), Op(O::Hstem), ret.clone()];
    let leaves_a_number: &[T] = &[N(-107), ret.clone()];
    let calls_first: &[T] = &[Op(O::Callsubr), ret.clone()];
    let subrs = [leaf, leaves_a_number, calls_first];
    let computed = [
        ("charstring-computed-add", vec![N(-108), N(1), Op(O::Add)]),
        ("charstring-computed-dup", vec![N(-107), Op(O::Dup)]),
        ("charstring-computed-exch", vec![N(0), N(-107), Op(O::Exch)]),
        (
            "charstring-computed-index",
            vec![N(-107), N(0), Op(O::Index)],
        ),
        (
            "charstring-computed-roll",
            vec![N(-107), N(0), N(2), N(1), Op(O::Roll)],
        ),
        (
            "charstring-computed-get",
            vec![N(-107), N(0), Op(O::Put), N(0), Op(O::Get)],
        ),
        (
            "charstring-computed-ifelse",
            vec![N(-107), N(-107), N(0), N(1), Op(O::Ifelse)],
        ),
        ("charstring-computed-call", vec![N(-106), Op(O::Callsubr)]),
        (
            "charstring-computed-dotsection",
            vec![N(-107), Op(O::Dotsection)],
        ),
        ("charstring-computed-carried-in", vec![N(-107), N(-105)]),
        (
            "charstring-fractional-subr",
            vec![Bits((-107 << 16) | 0x8000)],
        ),
        ("charstring-255-form-subr", vec![Bits(-107 << 16)]),
    ];
    for (name, tokens) in computed {
        let glyph = [&tokens[..], &[Op(O::Callsubr), end.clone()]].concat();
        let programs = Programs::new(name, &[notdef, &glyph], &subrs, &[]);
        let whole = name == "charstring-255-form-subr";
        out.push(Programs {
            clean: whole,
            set_seed: !whole,
            ..programs
        });
    }
    let past: &[T] = &[N(-106), Op(O::Callsubr), end.clone()];
    let only: &[T] = core::slice::from_ref(&ret);
    out.push(Programs::new(
        "charstring-no-such-subr",
        &[notdef, past],
        &[only],
        &[],
    ));
    out.push(one(
        "charstring-no-local-subrs",
        &[N(-107), Op(O::Callsubr), end.clone()],
    ));
    out.push(one(
        "charstring-transient-index",
        &[N(7), N(32), Op(O::Put), end.clone()],
    ));
    out.push(one(
        "charstring-index-out-of-range",
        &[N(1), N(1), Op(O::Index)],
    ));
    out.push(one(
        "charstring-roll-out-of-range",
        &[N(1), N(2), N(1), Op(O::Roll)],
    ));
    out.push(one(
        "charstring-return-in-glyph",
        core::slice::from_ref(&ret),
    ));
    out.push(one(
        "charstring-random",
        &[N(1), Op(O::Random), Op(O::Add), end.clone()],
    ));
    // A call after the one whose subroutine ended the glyph, which a reader
    // back from that subroutine would run.
    let ending: &[T] = &[N(0), N(0), Op(O::Rmoveto), end.clone()];
    let line: &[T] = &[N(5), N(5), Op(O::Rlineto), ret.clone()];
    let glyph: &[T] = &[
        N(-107),
        Op(O::Callsubr),
        N(-106),
        Op(O::Callsubr),
        end.clone(),
    ];
    out.push(Programs::new(
        "charstring-after-ending-call",
        &[notdef, glyph],
        &[ending, line],
        &[],
    ));
    let mut stems: Vec<T> = Vec::new();
    for _ in 0..4 {
        stems.extend((0..48).map(|_| N(1)));
        stems.push(Op(O::Hstemhm));
    }
    stems.extend([N(1), N(1), Op(O::Hintmask)]);
    out.push(one("charstring-too-many-stems", &stems));
    // A `seac`'s: in a CIDFont; of code 1, which the Standard Encoding
    // doesn't encode; and of `A`, code 65, which the default charset gives
    // a font of two glyphs no glyph of.
    let seac = |base: i32, accent: i32| [N(0), N(0), N(base), N(accent), end.clone()];
    out.push(
        Programs::new(
            "charstring-seac-in-cid-font",
            &[notdef, &seac(32, 32)],
            &[],
            &[],
        )
        .cid(),
    );
    out.push(one("charstring-seac-code", &seac(1, 32)));
    out.push(one("charstring-seac-glyph", &seac(65, 32)));
    // The closure's: a `seac`, glyph 4, whose base, glyph 3, is a `seac`
    // itself, each glyph read alone; and a subroutine whose mask glyph 1
    // reads at 1 byte, of its 1 stem, and glyph 2 at 2, of its 16, each
    // glyph read alone, the byte after the first width's mask a number.
    let drawn: &[T] = &[
        N(0),
        N(0),
        Op(O::Rmoveto),
        N(10),
        N(10),
        Op(O::Rlineto),
        end.clone(),
    ];
    let glyphs = [notdef, notdef, drawn, &seac(33, 33), &seac(34, 33)];
    out.push(Programs::new("charstring-seac-nested", &glyphs, &[], &[]));
    let one_stem: &[T] = &[
        N(1),
        N(2),
        Op(O::Hstem),
        N(-107),
        Op(O::Callsubr),
        N(0),
        Op(O::Rmoveto),
        end.clone(),
    ];
    let sixteen: Vec<T> = (0..32)
        .map(N)
        .chain([
            Op(O::Hstem),
            N(-107),
            Op(O::Callsubr),
            N(0),
            N(0),
            Op(O::Rmoveto),
            end.clone(),
        ])
        .collect();
    let mask: &[T] = &[Op(O::Hintmask), Raw(vec![0x80, 139]), ret.clone()];
    out.push(Programs::new(
        "charstring-mask-widths",
        &[notdef, one_stem, &sixteen[..]],
        &[mask],
        &[],
    ));

    // Eight levels of subroutines, each calling the next eight times, the
    // leaf computing: 8^8 runs of it, past the default work.
    let levels: Vec<Vec<T>> = (0..=8)
        .map(|level| match level {
            8 => vec![N(1), N(1), Op(O::Add), Op(O::Drop), ret.clone()],
            _ => (0..8)
                .flat_map(|_| [N(level + 1 - 107), Op(O::Callsubr)])
                .chain([ret.clone()])
                .collect(),
        })
        .collect();
    let levels: Vec<&[T]> = levels.iter().map(Vec::as_slice).collect();
    let glyph: &[T] = &[N(-107), Op(O::Callsubr), end];
    out.push(Programs::new(
        "charstring-computing-dag",
        &[notdef, glyph],
        &levels,
        &[],
    ));
    out.extend(super::outline::fixtures());
    out
}

/// The charstring fixtures in [`programs`]' cut form, for its fuzzing to
/// begin from programs it reads whole: each of [`fixtures`], by name.
#[must_use]
pub fn program_seeds() -> Vec<Seed> {
    let fixtures = fixtures().into_iter();
    let seed = |programs: Programs| Seed {
        name: programs.name,
        data: programs.cut(),
        clean: programs.clean,
    };
    fixtures.map(seed).collect()
}
