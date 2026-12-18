//! The summaries: kept once a key and taken for a unit and a unit a value,
//! looked up without the stems where the run met no hint, taken only where
//! the run's calls would nest within the cap, charged before they're kept
//! and given back; the same analysis as without them, over a generator of
//! programs; and the fonts built to blow up a reading that runs every call,
//! each a fast test.

use std::format;
use std::vec;
use std::vec::Vec;

use super::*;
use crate::charstring::{NoMarker, NoOutline, Operator as O, Recording, Run};
use crate::fixture::FontAt;
use crate::fixture::charstring::{self as cs, T, program};
use crate::fuzz::charstring::summarised;
use crate::{Error, Fault, Font, FontSet, Limits, Place, Refusal, SUBR_DEPTH, Structure};

use T::{N, Op, Raw};

/// The font `built` holds, read under the default limits, given to `then`.
fn with_font<R>(built: &FontAt, then: impl FnOnce(&Font<'_>) -> R) -> R {
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    then(&font)
}

/// A name-keyed font of `glyphs` and the subroutines `local` and `global`,
/// built.
fn name_keyed(glyphs: &[&[T]], local: &[&[T]], global: &[&[T]]) -> FontAt {
    let programs = |programs: &[&[T]]| programs.iter().map(|p| program(p)).collect();
    cs::font(programs(glyphs), programs(local), programs(global)).build()
}

/// A call of local subroutine `index`, of fewer than 1,240.
fn local(index: i32) -> [T; 2] {
    [N(index - 107), Op(O::Callsubr)]
}

/// A call of global subroutine `index`, of fewer than 1,240.
fn global(index: i32) -> [T; 2] {
    [N(index - 107), Op(O::Callgsubr)]
}

/// Eight calls of local subroutine `index`.
fn eight(index: i32) -> Vec<T> {
    (0..8).flat_map(|_| local(index)).collect()
}

/// Glyph `gid` of `font` run with `summaries` under `limits`: the run, the
/// faults and the budget after it, the summaries not given back.
fn run(
    font: &Font<'_>,
    gid: u16,
    summaries: &mut Summaries,
    limits: Limits,
) -> (Result<Run, Error>, Vec<(Place, Fault)>, Budget) {
    let mut budget = Budget::new(limits);
    let mut faults = Vec::new();
    let run = font.run(
        gid,
        NoOutline,
        NoMarker,
        summaries,
        &mut budget,
        &mut faults,
    );
    (run, faults, budget)
}

/// Glyph `gid` of `font` analysed with summaries and without them, by a
/// listener that draws: each run, and the work each took.
fn both(font: &Font<'_>, gid: u16) -> [(Result<Run, Error>, u64); 2] {
    let mut budget = Budget::default();
    let with = font.analyse(gid, NoOutline, &mut budget, &mut ());
    let mut drawn = Budget::default();
    let without = font.analyse(gid, Recording::default(), &mut drawn, &mut ());
    [(with, budget.work_used()), (without, drawn.work_used())]
}

/// A pure run is summarised once a key, and the next call from its key
/// takes it, for the call's unit and a unit a number it left: here a
/// subroutine leaving two numbers is run at the glyph's start and again
/// after its `rmoveto`, the organisation read moved on, and taken after
/// its `rlineto`, where nothing moved. The run without summaries, a unit a
/// byte of every call, gives the same glyph.
#[test]
fn a_summary_is_kept_once_a_key_and_taken_for_a_unit_and_a_unit_a_value() {
    let two: &[T] = &[N(1), N(2), Op(O::Return)];
    let glyph = [
        &local(0)[..],
        &[Op(O::Rmoveto)],
        &local(0),
        &[Op(O::Rlineto)],
        &local(0),
        &[Op(O::Rlineto), Op(O::Endchar)],
    ]
    .concat();
    let font = name_keyed(&[&[Op(O::Endchar)][..], &glyph], &[two], &[]);
    with_font(&font, |font| {
        let [(with, work), (without, drawn)] = both(font, 1);
        let (with, without) = (with.unwrap(), without.unwrap());
        assert_eq!(with.glyph, without.glyph);
        assert_eq!((with.calls, with.reused, without.reused), ([3, 0], 1, 0));
        // The glyph, its 10 bytes and its three calls; the subroutine's 3
        // bytes twice, and its two numbers taken once.
        assert_eq!(work, 1 + 10 + 3 + 2 * 3 + 2);
        assert_eq!(drawn, 1 + 10 + 3 + 3 * 3);
        // Two summaries, one a key, the first the map's root; the table's
        // first 16 numbers.
        let mut summaries = Summaries::new();
        let (taken, _, budget) = run(font, 1, &mut summaries, Limits::DEFAULT);
        assert_eq!(taken.unwrap().glyph, with.glyph);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries.held(), ROOT + ENTRY + 16 * 4);
        assert_eq!(budget.working_used(), summaries.held());
        let held = ROOT + ENTRY + 64;
        let debug = format!("{summaries:?}");
        assert_eq!(
            debug,
            format!("Summaries {{ summaries: 2, values: 4, held: {held}, .. }}")
        );
    });
}

/// A summary's key doesn't say whether the glyph's stems are all declared,
/// after its first `hintmask` or moveto, so the summary does: one whose run
/// met a stem hint operator, or a mask with two numbers before it, isn't
/// taken once they are, and the run is made again, to its refusal; and one
/// whose run met a `hintmask` leaves them all declared wherever it was
/// made, where one whose run met none leaves them as they were. Each glyph
/// is the one a run with no summary to take gives.
#[test]
fn a_summary_says_what_its_run_declares_and_settles() {
    let glyphs = [
        "endchar",
        // The stem subroutine after a `cntrmask`, and after a `hintmask`.
        "1 2 hstemhm cntrmask #80 -107 callsubr hintmask #c0 endchar",
        "1 2 hstemhm hintmask #80 -107 callsubr hintmask #c0 endchar",
        // The `hintmask` subroutine after a `hintmask`; and after a
        // `cntrmask`, a stem after it.
        "1 2 hstemhm hintmask #80 -106 callsubr endchar",
        "1 2 hstemhm cntrmask #80 -106 callsubr 3 4 hstemhm endchar",
        // The `cntrmask` subroutine the same.
        "1 2 hstemhm hintmask #80 -105 callsubr endchar",
        "1 2 hstemhm cntrmask #80 -105 callsubr 3 4 hstemhm hintmask #c0 endchar",
        // The subroutine of a mask with two numbers before it.
        "1 2 hstemhm cntrmask #80 -104 callsubr endchar",
        "1 2 hstemhm hintmask #80 -104 callsubr endchar",
    ];
    let subrs = [
        "3 4 hstemhm return",
        "hintmask #80 return",
        "cntrmask #80 return",
        "3 4 hintmask #c0 return",
    ];
    let programs =
        |texts: &[&str]| -> Vec<Vec<T>> { texts.iter().map(|t| cs::tokens(t)).collect() };
    let (glyphs, subrs) = (programs(&glyphs), programs(&subrs));
    fn borrowed(programs: &[Vec<T>]) -> Vec<&[T]> {
        programs.iter().map(Vec::as_slice).collect()
    }
    let font = name_keyed(&borrowed(&glyphs), &borrowed(&subrs), &[]);
    let refused = |operator| Some(Refusal::HintOrder { operator });
    // Each glyph's refusal, and whether its call takes a summary.
    let expected = [
        (None, false),
        (refused(O::Hstemhm), false),
        (None, false),
        (refused(O::Hstemhm), true),
        (None, false),
        (None, true),
        (None, false),
        (refused(O::Hintmask), false),
    ];
    with_font(&font, |font| {
        let mut summaries = Summaries::new();
        for (gid, (why, taken)) in (1..).zip(expected) {
            let (with, _, _) = run(font, gid, &mut summaries, Limits::DEFAULT);
            let mut none = Summaries::new();
            let (alone, _, _) = run(font, gid, &mut none, Limits::DEFAULT);
            let glyph =
                |run: &Result<Run, Error>| run.as_ref().map(|run| run.glyph).map_err(Clone::clone);
            assert_eq!(glyph(&with), glyph(&alone), "glyph {gid}");
            let found = match &with {
                Ok(_) => None,
                Err(Error::Charstring { why, .. }) => Some(*why),
                Err(other) => panic!("glyph {gid}: {other:?}"),
            };
            assert_eq!(found, why, "glyph {gid}");
            if let Ok(run) = &with {
                assert_eq!(run.reused, u64::from(taken), "glyph {gid}");
            }
        }
        // The glyph after the `hintmask` subroutine's summary is refused at
        // its own stem, the summary taken before it: its work is short of
        // the run's without one by the subroutine's bytes less the unit.
        let (_, _, taken) = run(font, 4, &mut summaries, Limits::DEFAULT);
        let (_, _, alone) = run(font, 4, &mut Summaries::new(), Limits::DEFAULT);
        assert!(taken.work_used() < alone.work_used());
    });
}

/// A run that met no hint or mask is looked up without the stems, so it's
/// taken whatever stems are declared; one that met a mask is kept with the
/// stems it was entered with, as its bytes are a bit a stem, and run again
/// when they're more.
#[test]
fn a_summary_is_looked_up_without_the_stems_where_its_run_met_no_hint() {
    let plain: &[T] = &[N(5), Op(O::Return)];
    // A `cntrmask`, which stem hints may follow: after a `hintmask` none
    // is declared.
    let masked: &[T] = &[Op(O::Cntrmask), Raw(vec![0x80]), Op(O::Return)];
    let stems = |count: usize| {
        let mut tokens: Vec<T> = (0..2 * count).map(|_| N(10)).collect();
        tokens.push(Op(O::Hstemhm));
        tokens
    };
    let calls = |subr: i32| {
        [
            stems(1),
            local(subr).to_vec(),
            stems(1),
            local(subr).to_vec(),
            stems(1),
            local(subr).to_vec(),
            vec![Op(O::Endchar)],
        ]
        .concat()
    };
    let font = name_keyed(
        &[&[Op(O::Endchar)][..], &calls(0), &calls(1)],
        &[plain, masked],
        &[],
    );
    with_font(&font, |font| {
        // Each call is entered with the stack cleared and the stems one
        // more: the plain run is taken twice, its 5 an `hstemhm`'s odd
        // argument each time, and the masked one run three times.
        let [(plain, _), (unsummarised, _)] = both(font, 1);
        let plain = plain.unwrap();
        assert_eq!(plain.glyph, unsummarised.unwrap().glyph);
        assert_eq!((plain.glyph.stems(), plain.reused), (3, 2));
        let [(masked, _), (unsummarised, _)] = both(font, 2);
        let masked = masked.unwrap();
        assert_eq!(masked.glyph, unsummarised.unwrap().glyph);
        assert_eq!((masked.glyph.stems(), masked.reused), (3, 0));
    });
}

/// A summary is taken only where the run's own calls would nest within the
/// cap from the call: here a chain of five local subroutines, run from the
/// glyph, then called again at the end of a chain of six global ones,
/// where the run reaches an eleventh call and is refused there, at the
/// fourth local subroutine's call, as the run without summaries is.
#[test]
fn a_summary_is_taken_only_where_its_calls_nest_within_the_cap() {
    let ret = |mut call: Vec<T>| {
        call.push(Op(O::Return));
        call
    };
    let locals: Vec<Vec<T>> = (0..5)
        .map(|i| match i {
            4 => ret(vec![]),
            _ => ret(local(i + 1).to_vec()),
        })
        .collect();
    let globals: Vec<Vec<T>> = (0..6)
        .map(|i| match i {
            5 => ret(local(0).to_vec()),
            _ => ret(global(i + 1).to_vec()),
        })
        .collect();
    let glyph = [&local(0)[..], &global(0), &[Op(O::Endchar)]].concat();
    let programs = |programs: &[Vec<T>]| programs.iter().map(|p| program(p)).collect();
    let glyphs = vec![vec![14], program(&glyph)];
    let built = cs::font(glyphs, programs(&locals), programs(&globals)).build();
    assert_eq!(SUBR_DEPTH, 10);
    let at = built.subrs.as_ref().unwrap().objects[3] + 1;
    let why = Error::Charstring {
        glyph: 1,
        subr: Some(SubrRef::Local { fd: 0, index: 3 }),
        place: Place::new(Structure::LocalSubrIndex, at).with_glyph(1),
        why: Refusal::TooDeep,
    };
    with_font(&built, |font| {
        let [(with, _), (without, _)] = both(font, 1);
        assert_eq!(with.map(|run| run.glyph), Err(why.clone()));
        assert_eq!(without.map(|run| run.glyph), Err(why));
    });
}

/// A charge one byte short of the first summary's, a node of the map, is
/// refused, the glyph's and the closure's, with everything given back; the
/// exact charge reads, and the summaries are given back when the call ends.
#[test]
fn a_summarys_charge_one_byte_short_is_refused_with_everything_given_back() {
    let font = name_keyed(
        &[
            &[Op(O::Endchar)][..],
            &[&local(0)[..], &[Op(O::Endchar)]].concat(),
        ],
        &[&[Op(O::Return)]],
        &[],
    );
    with_font(&font, |font| {
        let short = Limits::DEFAULT.with_working(ROOT - 1);
        let mut budget = Budget::new(short);
        let refused = font.glyph(1, &mut budget, ());
        let exhausted = Exhausted::Working {
            used: 0,
            requested: ROOT,
            limit: ROOT - 1,
        };
        assert_eq!(refused, Err(Error::Exhausted(exhausted)));
        assert_eq!(budget.working_used(), 0);
        let mut budget = Budget::new(Limits::DEFAULT.with_working(ROOT));
        assert!(font.glyph(1, &mut budget, ()).is_ok());
        assert_eq!(budget.working_used(), 0);

        // The closure's sets, which a limit of none says, then the summary.
        let mut budget = Budget::new(Limits::DEFAULT.with_working(0));
        let sets = match font.closure(&[1], &mut budget, ()) {
            Err(Error::Exhausted(Exhausted::Working { requested, .. })) => requested,
            other => panic!("{other:?}"),
        };
        let mut budget = Budget::new(Limits::DEFAULT.with_working(sets + ROOT - 1));
        let refused = font.closure(&[1], &mut budget, ());
        assert!(
            matches!(refused, Err(Error::Exhausted(Exhausted::Working { .. }))),
            "{refused:?}"
        );
        assert_eq!(budget.working_used(), 0);
        let mut budget = Budget::new(Limits::DEFAULT.with_working(sets + ROOT));
        let closure = font.closure(&[1], &mut budget, ()).unwrap();
        assert_eq!(budget.working_used(), closure.held());
        closure.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
    });
    // The charge bounds a node's share: eleven entries and twelve links.
    assert_eq!(ROOT, NODE);
    assert_eq!(ENTRY, NODE.div_ceil(5));
    let entry = size_of::<Key>() + size_of::<Summary>();
    assert!(NODE >= 11 * entry + 12 * size_of::<usize>());
}

/// Where the table of numbers grows, its new block is charged whole before
/// it's made, and the old one given back once the numbers are moved, as
/// both are held while they move: here two subroutines each leave 16
/// numbers, so the second summary moves the table from 16 numbers to 32. A
/// limit one byte short of both blocks with the first summary's node
/// refuses the second summary; at that limit the glyph reads.
#[test]
fn a_growing_tables_old_and_new_blocks_are_charged_while_it_moves() {
    let sixteen: Vec<T> = (1..=16).map(N).chain([Op(O::Return)]).collect();
    let glyph = [
        &[N(0), N(0), Op(O::Rmoveto)][..],
        &local(0),
        &[Op(O::Rlineto)],
        &local(1),
        &[Op(O::Rlineto), Op(O::Endchar)],
    ]
    .concat();
    let glyphs = [&[Op(O::Endchar)][..], &glyph];
    let built = name_keyed(&glyphs, &[&sixteen, &sixteen], &[]);
    let number = size_of::<Fixed>();
    let kept = ROOT + 16 * number;
    let moving = ENTRY + 32 * number;
    with_font(&built, |font| {
        let limits = Limits::DEFAULT.with_working(kept + moving);
        let mut summaries = Summaries::new();
        let (made, _, mut budget) = run(font, 1, &mut summaries, limits);
        assert!(made.is_ok(), "{made:?}");
        let held = ROOT + ENTRY + 32 * number;
        assert_eq!((summaries.held(), budget.working_used()), (held, held));
        summaries.release(&mut budget);
        assert_eq!(budget.working_used(), 0);

        let limits = Limits::DEFAULT.with_working(kept + moving - 1);
        let mut summaries = Summaries::new();
        let (refused, _, mut budget) = run(font, 1, &mut summaries, limits);
        let exhausted = Exhausted::Working {
            used: kept,
            requested: moving,
            limit: kept + moving - 1,
        };
        let refused = refused.map(|run| run.glyph);
        assert_eq!(refused, Err(Error::Exhausted(exhausted)));
        assert_eq!((summaries.len(), summaries.held()), (1, kept));
        summaries.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
    });
}

/// A run that computes is run at each call, and gives its faults at each:
/// here a subroutine that `get`s an unset element, called eight times by a
/// subroutine the glyph calls eight times, gives the same fault at the same
/// place 64 times, from a font of a few bytes. The faults are bounded by
/// the work, never by the data.
#[test]
fn a_computing_runs_faults_are_given_at_each_call() {
    let leaf: &[T] = &[N(0), Op(O::Get), Op(O::Drop), Op(O::Return)];
    let middle = [eight(1), vec![Op(O::Return)]].concat();
    let glyph = [eight(0), vec![N(0), N(0), Op(O::Rmoveto), Op(O::Endchar)]].concat();
    let built = name_keyed(&[&[Op(O::Endchar)][..], &glyph], &[&middle, leaf], &[]);
    with_font(&built, |font| {
        let mut budget = Budget::default();
        let mut faults = Vec::new();
        assert!(font.glyph(1, &mut budget, &mut faults).is_ok());
        assert_eq!(faults.len(), 64);
        assert!(faults.iter().all(|fault| *fault == faults[0]));
        assert_eq!(faults[0].1, Fault::TransientUnset);
        assert!((faults.len() as u64) < budget.work_used());
    });
}

/// A deterministic generator of programs: xorshift64's numbers.
struct Draw(u64);

impl Draw {
    /// The next number.
    const fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// A number below `n`.
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap()).unwrap()
    }

    /// Whether a chance of one in `n` came.
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    /// A small number, -20 to 20, or now and then 40 or -40, past the
    /// transient array's and the stack's indices.
    fn number(&mut self) -> T {
        match self.one_in(10) {
            true => N([40, -40][self.below(2)]),
            false => N(i32::try_from(self.below(41)).unwrap() - 20),
        }
    }

    /// A number below `n`, as a token.
    fn small(&mut self, n: usize) -> T {
        N(i32::try_from(self.below(n)).unwrap())
    }

    /// `count` small numbers.
    fn numbers(&mut self, count: usize) -> Vec<T> {
        (0..count).map(|_| self.number()).collect()
    }
}

/// What a generated program may call: the counts of local and global
/// subroutines, and the rank of the subroutine it is (a local one's index
/// twice, a global one's and one), which calls only those ranked after it
/// but now and then, so that most calls end.
#[derive(Clone, Copy)]
struct Reach {
    /// The local subroutines.
    locals: usize,
    /// The global subroutines.
    globals: usize,
    /// The program's rank; `None` for a glyph's.
    rank: Option<usize>,
}

/// A call `draw` chooses within `reach`, or none where there's no
/// subroutine to call.
fn call(draw: &mut Draw, reach: Reach) -> Vec<T> {
    let ranks = 2 * reach.locals.max(reach.globals);
    let floor = match reach.rank {
        Some(rank) if !draw.one_in(24) => rank + 1,
        _ => 0,
    };
    let callable: Vec<usize> = (floor..ranks)
        .filter(|rank| match rank % 2 {
            0 => rank / 2 < reach.locals,
            _ => rank / 2 < reach.globals,
        })
        .collect();
    if callable.is_empty() {
        return Vec::new();
    }
    let rank = callable[draw.below(callable.len())];
    let index = i32::try_from(rank / 2).unwrap();
    match rank % 2 {
        0 => local(index).to_vec(),
        _ => global(index).to_vec(),
    }
}

/// A fragment of §4.4-4.6's operators `draw` chooses: on numbers of its
/// own, or, half the time, on the stack it's given, its caller's in a
/// subroutine, whose values a fault or a refusal may read.
fn computed(draw: &mut Draw) -> Vec<T> {
    let op = |mut tokens: Vec<T>, operator| {
        tokens.push(Op(operator));
        tokens
    };
    match draw.below(32) {
        0 => op(draw.numbers(2), O::Add),
        1 => op(draw.numbers(2), O::Sub),
        2 => op(draw.numbers(2), O::Mul),
        3 => op(draw.numbers(2), O::Div),
        4 => op(vec![draw.number(), N(0)], O::Div),
        5 => op(draw.numbers(1), O::Neg),
        6 => op(draw.numbers(1), O::Abs),
        7 => op(draw.numbers(1), O::Sqrt),
        8 => op(draw.numbers(2), O::Exch),
        9 => op(draw.numbers(2), O::Eq),
        10 => op(draw.numbers(2), O::And),
        11 => op(draw.numbers(1), O::Not),
        12 => vec![draw.number(), draw.small(4), Op(O::Put)],
        13 => vec![draw.small(4), Op(O::Get)],
        14 => op(draw.numbers(2), O::Or),
        15 => op(draw.numbers(4), O::Ifelse),
        // On what the stack holds already.
        16 => vec![Op(O::Add)],
        17 => vec![Op(O::Dup)],
        18 => vec![Op(O::Drop)],
        19 => vec![Op(O::Exch)],
        20 => vec![Op(O::Neg)],
        21 => vec![Op(O::Abs)],
        22 => vec![Op(O::Sqrt)],
        23 => vec![N(1), Op(O::Exch), Op(O::Div)],
        24 => vec![Op(O::Get)],
        25 => vec![Op(O::Index)],
        26 => vec![Op(O::Not)],
        27 => vec![draw.number(), Op(O::Exch), Op(O::Put)],
        28 => vec![draw.small(3), Op(O::Index)],
        29 => vec![N(2), N(1), Op(O::Roll)],
        30 => vec![Op(O::Mul)],
        _ => op(draw.numbers(1), O::Drop),
    }
}

/// A program `draw` chooses within `reach`: numbers, hints, masks, path
/// operators, calls (some after numbers, so entered at a depth), now and
/// then §4.4-4.6's operators, `dotsection`; a glyph's begins with a width
/// a third of the time and ends with `endchar`, a `seac`'s in a name-keyed
/// font of `glyphs` now and then, or nothing; a subroutine's with `return`,
/// now and then `endchar` or nothing.
fn generated(draw: &mut Draw, reach: Reach, cid: bool, glyphs: usize) -> Vec<T> {
    use O::{
        Cntrmask, Dotsection, Endchar, Hintmask, Hlineto, Hmoveto, Hstem, Hstemhm, Return, Rmoveto,
        Rrcurveto, Vlineto, Vmoveto, Vstem, Vstemhm,
    };
    let mut out = Vec::new();
    if reach.rank.is_none() && draw.one_in(3) {
        out.push(draw.number());
    }
    // Half the glyphs call one subroutine again and again from the same
    // organisation read, each time with numbers of their own before it and
    // the stack cleared after it: calls from one key, or from keys that
    // differ by the stack's depth alone, and the numbers' values different.
    // The operators after a moveto are ones no count of arguments refuses,
    // and no stem hint's, which is refused there, as one a subroutine
    // called after it declares is: so the calls come after a moveto one
    // time in four, and most programs read to their end.
    let mut moved = false;
    if reach.rank.is_none() && draw.one_in(2) {
        if draw.one_in(4) {
            moved = true;
            out.extend([N(0), N(0), Op(Rmoveto)]);
        }
        let again = call(draw, reach);
        let clear = [Hlineto, Vlineto, Rrcurveto][draw.below(3)];
        for _ in 0..2 + draw.below(5) {
            let count = draw.below(3);
            out.extend(draw.numbers(count));
            out.extend(again.iter().cloned());
            out.push(Op(clear));
        }
    }
    let path = |draw: &mut Draw| {
        let (operator, count) = [
            (Rmoveto, 2),
            (Hmoveto, 1),
            (Vmoveto, 1),
            (Hlineto, 2),
            (Hlineto, 1),
            (Vlineto, 2),
            (Rrcurveto, 6),
            (Rrcurveto, 3),
        ][draw.below(8)];
        let moveto = matches!(operator, Rmoveto | Hmoveto | Vmoveto);
        (moveto, [draw.numbers(count), vec![Op(operator)]].concat())
    };
    for _ in 0..draw.below(10) {
        let item = match draw.below(20) {
            0 | 1 => {
                let count = 1 + draw.below(3);
                draw.numbers(count)
            }
            2 | 3 if !(moved || reach.rank.is_some()) || draw.one_in(6) => {
                let operator = [Hstem, Vstem, Hstemhm, Vstemhm][draw.below(4)];
                let count = 2 * draw.below(3) + usize::from(draw.one_in(5));
                [draw.numbers(count), vec![Op(operator)]].concat()
            }
            4 => {
                let operator = [Hintmask, Cntrmask][draw.below(2)];
                let count = 1 + draw.below(2);
                let bytes = (0..count).map(|_| [0x80, 0xC0, 0xFF, 0][draw.below(4)]);
                vec![Op(operator), Raw(bytes.collect())]
            }
            5 | 6 => {
                let (moveto, item) = path(draw);
                moved |= moveto;
                item
            }
            7..=9 => call(draw, reach),
            10 | 11 => {
                let count = 1 + draw.below(3);
                [draw.numbers(count), call(draw, reach)].concat()
            }
            // A call entered with numbers, and the stack cleared after it,
            // so that the next such call may be from the same state.
            12..=14 => {
                let count = draw.below(3);
                let operator = match moved || reach.rank.is_some() {
                    true => [Hlineto, Vlineto, Rrcurveto, Rrcurveto][draw.below(4)],
                    false => [Hlineto, Vlineto, Hstem, Rrcurveto][draw.below(4)],
                };
                [draw.numbers(count), call(draw, reach), vec![Op(operator)]].concat()
            }
            15 | 16 if reach.rank.is_some() || draw.one_in(2) => computed(draw),
            17 => vec![Op(Dotsection)],
            _ => draw.numbers(1),
        };
        out.extend(item);
    }
    match reach.rank {
        None if draw.one_in(10) => {}
        None if !cid && draw.one_in(5) => {
            let base = 32 + draw.below(glyphs);
            let accent = 32 + draw.below(glyphs);
            let code = |code: usize| N(i32::try_from(code).unwrap());
            out.extend([N(0), N(0), code(base), code(accent), Op(Endchar)]);
        }
        // Most often after an operator that clears the stack, as an
        // `endchar` of two or three arguments is refused.
        None if draw.one_in(4) => out.push(Op(Endchar)),
        None => out.extend([Op(Vlineto), Op(Endchar)]),
        Some(_) if draw.one_in(10) => {}
        Some(_) if draw.one_in(16) => out.push(Op(Endchar)),
        Some(_) => out.push(Op(Return)),
    }
    out
}

/// The font `draw` chooses: a name-keyed font or a CIDFont of two Font
/// DICTs, its glyphs taking them in turn; 2 to 8 glyphs, and up to 6 local
/// and 6 global subroutines.
fn generated_font(draw: &mut Draw, cid: bool) -> FontAt {
    let glyphs = 2 + draw.below(7);
    let (locals, globals) = (draw.below(7), draw.below(7));
    let mut program_of = |rank: Option<usize>| {
        let reach = Reach {
            locals,
            globals,
            rank,
        };
        program(&generated(draw, reach, cid, glyphs))
    };
    let glyph: Vec<Vec<u8>> = (0..glyphs).map(|_| program_of(None)).collect();
    let local: Vec<Vec<u8>> = (0..locals).map(|i| program_of(Some(2 * i))).collect();
    let global: Vec<Vec<u8>> = (0..globals).map(|i| program_of(Some(2 * i + 1))).collect();
    match cid {
        true => cs::cid_font(glyph, local, global),
        false => cs::font(glyph, local, global),
    }
    .build()
}

/// The property, over programs a deterministic generator chooses: with
/// summaries and without them, each glyph's analysis and the closure of
/// every glyph give the same, and the same faults as a set, the glyph left
/// out ([`summarised`]). Over floors it states: of the programs, how many
/// finished both ways, how many of those took a summary, and how many of
/// those were CIDFonts, so that a generator whose programs all fail, or
/// take none, proves nothing.
#[test]
fn summaries_give_what_the_run_without_them_gives_on_generated_programs() {
    const PROGRAMS: usize = 2000;
    let mut draw = Draw(0x9E37_79B9_7F4A_7C15);
    let (mut finished, mut taken, mut cid_taken) = (0, 0, 0);
    for i in 0..PROGRAMS {
        let cid = i % 2 == 1;
        let built = generated_font(&mut draw, cid);
        let agreed = with_font(&built, summarised);
        finished += usize::from(agreed.finished);
        let both = agreed.finished && agreed.reused;
        taken += usize::from(both);
        cid_taken += usize::from(both && cid);
    }
    // 2,000, 753 and 376 as the generator stands.
    std::eprintln!("{finished} finished, {taken} took a summary, {cid_taken} of them CIDFonts");
    assert!(finished >= 1900, "{finished} finished");
    assert!(taken >= 600, "{taken} took a summary");
    assert!(cid_taken >= 300, "{cid_taken} CIDFonts took one");
}

/// Ten levels of subroutines, the most §4.7's limit takes from a glyph,
/// each calling the next eight times, and the glyph calling the first
/// eight times after its `rmoveto`: 8^10 runs of the last for a reading
/// that runs every call. The last is `leaf`.
fn dag(leaf: &[T]) -> FontAt {
    let levels = i32::try_from(SUBR_DEPTH).unwrap();
    let subrs: Vec<Vec<T>> = (0..levels)
        .map(|level| match level + 1 == levels {
            true => leaf.to_vec(),
            false => [eight(level + 1), vec![Op(O::Return)]].concat(),
        })
        .collect();
    let glyph = [
        vec![N(0), N(0), Op(O::Rmoveto)],
        eight(0),
        vec![Op(O::Endchar)],
    ]
    .concat();
    let refs: Vec<&[T]> = subrs.iter().map(Vec::as_slice).collect();
    name_keyed(&[&[Op(O::Endchar)][..], &glyph], &refs, &[])
}

/// A pure DAG of subroutines, ten levels of eight calls drawing a line at
/// the last, is analysed by `glyph` and by `closure` under the default
/// limits in a few units of work a byte of its programs: each level run
/// once, and each other call taken from its summary. The same shape thirty
/// levels deep is refused at its eleventh call, §4.7's limit, in a few
/// units.
#[test]
fn a_pure_dag_bomb_is_analysed_in_work_linear_in_its_bytes() {
    let line: &[T] = &[N(1), N(1), Op(O::Rlineto), Op(O::Return)];
    let built = dag(line);
    let bytes = built.data.len() as u64;
    with_font(&built, |font| {
        let mut budget = Budget::default();
        font.glyph(1, &mut budget, ()).unwrap();
        let glyph = budget.work_used();
        assert!(glyph < 2 * bytes, "{glyph} units, {bytes} bytes");
        assert_eq!(budget.working_used(), 0);
        let mut budget = Budget::default();
        let closure = font.closure(&[0, 1], &mut budget, ()).unwrap();
        let closed = budget.work_used();
        assert!(closed < 2 * bytes, "{closed} units, {bytes} bytes");
        let all: Vec<u16> = closure.local_subrs(0).collect();
        assert_eq!(all, (0..10).collect::<Vec<u16>>());
        std::eprintln!("{bytes} bytes: {glyph} units a glyph, {closed} a closure");
    });

    // Thirty levels: the eleventh call is too deep, before any leaf runs.
    let subrs: Vec<Vec<T>> = (0..30)
        .map(|level| [eight(level + 1), vec![Op(O::Return)]].concat())
        .collect();
    let refs: Vec<&[T]> = subrs.iter().map(Vec::as_slice).collect();
    let glyph = [&local(0)[..], &[Op(O::Endchar)]].concat();
    let deep = name_keyed(&[&[Op(O::Endchar)][..], &glyph[..]], &refs, &[]);
    with_font(&deep, |font| {
        let mut budget = Budget::default();
        let why = match font.glyph(1, &mut budget, ()) {
            Err(Error::Charstring { why, .. }) => why,
            other => panic!("{other:?}"),
        };
        assert_eq!(why, Refusal::TooDeep);
        assert!(budget.work_used() < 64, "{}", budget.work_used());
    });
}

/// The same DAG with `add` and `drop` in its leaf, §4.4's and §4.5's, which
/// no summary is kept for, so every call runs: refused for the work at the
/// cap `limit`, `glyph`'s and `closure`'s, the work used the cap but for
/// the token whose charge crossed it, an escaped operator's two bytes at
/// the most, and nothing held.
fn computing_dag_is_refused_at(limit: u64) {
    let computing: &[T] = &[N(1), N(1), Op(O::Add), Op(O::Drop), Op(O::Return)];
    let built = dag(computing);
    let at_the_cap = |refused: Result<(), Error>, budget: &Budget| match refused {
        Err(Error::Exhausted(Exhausted::Work {
            used,
            requested,
            limit: cap,
        })) => {
            assert_eq!((used, cap), (budget.work_used(), limit));
            assert!(
                used + requested > limit && requested <= 2,
                "{used} {requested}"
            );
            assert_eq!(budget.working_used(), 0);
        }
        other => panic!("{other:?}"),
    };
    with_font(&built, |font| {
        let limits = Limits::DEFAULT.with_work(limit);
        let mut budget = Budget::new(limits);
        let refused = font.glyph(1, &mut budget, ());
        at_the_cap(refused.map(drop), &budget);
        let mut budget = Budget::new(limits);
        let refused = font.closure(&[1], &mut budget, ());
        at_the_cap(refused.map(drop), &budget);
    });
}

/// A computing DAG bomb is refused at a work limit of 2^20, and of 2^22.
#[test]
fn a_computing_dag_bomb_is_refused_at_the_work_cap() {
    computing_dag_is_refused_at(1 << 20);
    computing_dag_is_refused_at(1 << 22);
}

/// A computing DAG bomb spends the default work, and is refused there.
#[test]
fn a_computing_dag_bomb_spends_the_default_work() {
    computing_dag_is_refused_at(Limits::DEFAULT.work);
}

/// The most glyphs a font has: an INDEX's count is 16 bits.
const GLYPHS: usize = 65_535;

/// Every GID of a font of [`GLYPHS`].
fn every_gid() -> Vec<u16> {
    (0..u16::MAX).collect()
}

/// 65,535 glyphs each a `seac` of the same two components, the closure of
/// them all: each glyph run once and the components once, in work linear
/// in the glyphs.
#[test]
fn a_bomb_of_glyphs_naming_the_same_two_components_is_closed_in_linear_work() {
    // `exclam` and `quotedbl`, glyphs 2 and 3 by ISOAdobe's SIDs.
    let seac = program(&[N(0), N(0), N(33), N(34), Op(O::Endchar)]);
    let mut glyphs = vec![seac; GLYPHS];
    for gid in [0, 2, 3] {
        glyphs[gid] = vec![14];
    }
    let built = cs::font(glyphs, vec![], vec![]).build();
    with_font(&built, |font| {
        let mut budget = Budget::default();
        let closure = font.closure(&every_gid(), &mut budget, ()).unwrap();
        let work = budget.work_used();
        // A glyph's unit and its 5 bytes, and the sets' units, a unit a
        // word of a bit a glyph.
        assert!(work <= 6 * GLYPHS as u64 + 4096, "{work} units");
        assert_eq!(closure.glyphs().count(), GLYPHS);
        closure.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
        std::eprintln!("{work} units");
    });
}

/// 65,535 glyphs of no bytes, the closure of them all: a unit a glyph and
/// its fault, each placed with its glyph, so no more faults than work.
#[test]
fn a_bomb_of_glyphs_of_no_bytes_is_a_unit_and_a_fault_a_glyph() {
    let built = cs::font(vec![vec![]; GLYPHS], vec![], vec![]).build();
    with_font(&built, |font| {
        let mut budget = Budget::default();
        let mut faults = Vec::new();
        let closure = font.closure(&every_gid(), &mut budget, &mut faults);
        let closure = closure.unwrap();
        let work = budget.work_used();
        assert_eq!(faults.len(), GLYPHS);
        let mut each = faults.iter().zip(0..);
        assert!(each.all(|((at, fault), gid)| at.glyph == Some(gid) && *fault == Fault::NoEnd));
        assert!((faults.len() as u64) < work);
        assert!(work <= 2 * GLYPHS as u64 + 4096, "{work} units");
        closure.release(&mut budget);
        std::eprintln!("{work} units");
    });
}

/// A subroutine reached from each of the 48 depths the stack can hold at a
/// call, twice: a summary a depth, each charged, and the second round taken
/// from them, a unit a call.
#[test]
fn a_bomb_of_a_subroutine_entered_at_each_depth_keeps_a_summary_a_depth() {
    let round: Vec<T> = (0..48)
        .flat_map(|depth| [&local(0)[..], &[N(depth)]].concat())
        .collect();
    let glyph = [
        vec![N(0), N(0), Op(O::Rmoveto)],
        round.clone(),
        vec![Op(O::Rlineto)],
        round,
        vec![Op(O::Rlineto), Op(O::Endchar)],
    ]
    .concat();
    let built = name_keyed(&[&[Op(O::Endchar)][..], &glyph], &[&[Op(O::Return)]], &[]);
    with_font(&built, |font| {
        let mut summaries = Summaries::new();
        let (made, faults, mut budget) = run(font, 1, &mut summaries, Limits::DEFAULT);
        let made = made.unwrap();
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!((made.calls, made.reused), ([96, 0], 48));
        assert_eq!(summaries.len(), 48);
        let held = ROOT + 47 * ENTRY;
        assert_eq!((summaries.held(), budget.working_used()), (held, held));
        summaries.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
        // The glyph, its bytes, its calls, and the subroutine's byte at
        // each depth once.
        let bytes = 3 + 2 * 48 * 3 + 3;
        assert_eq!(budget.work_used(), 1 + bytes + 96 + 48);
        let [(with, work), (without, drawn)] = both(font, 1);
        assert_eq!(with.unwrap().glyph, made.glyph);
        assert_eq!(without.unwrap().glyph, made.glyph);
        assert_eq!((work, drawn), (budget.work_used(), 1 + bytes + 96 + 96));
    });
}

/// Where the table of numbers grows, it doubles, from 16: a summary of 16
/// numbers, then one of 1, hold 32, charged, and no more.
#[test]
fn the_table_of_numbers_doubles_as_it_grows() {
    let sixteen: Vec<T> = (1..=16).map(N).chain([Op(O::Return)]).collect();
    let one: &[T] = &[N(1), Op(O::Return)];
    let glyph = [
        &[N(0), N(0), Op(O::Rmoveto)][..],
        &local(0),
        &[Op(O::Rlineto)],
        &local(1),
        &[Op(O::Drop), Op(O::Endchar)],
    ]
    .concat();
    let built = name_keyed(&[&[Op(O::Endchar)][..], &glyph], &[&sixteen, one], &[]);
    with_font(&built, |font| {
        let mut summaries = Summaries::new();
        let (made, _, budget) = run(font, 1, &mut summaries, Limits::DEFAULT);
        assert!(made.is_ok(), "{made:?}");
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries.values.capacity(), 32);
        let held = ROOT + ENTRY + 32 * size_of::<Fixed>();
        assert_eq!((summaries.held(), budget.working_used()), (held, held));
    });
}

/// A summary taken restores what of §3.1's order its run had read, the
/// vertical stems and the masks among it: a horizontal stem after a
/// vertical one, and a mask's stems after a mask, are faulted after a
/// subroutine's summary is taken as after its run. Each glyph calls a
/// subroutine that leaves a number twice, dropping it, so the second call
/// takes the first's summary.
#[test]
fn a_summary_taken_keeps_the_vertical_stems_and_masks_read() {
    let five: &[T] = &[N(5), Op(O::Return)];
    let twice = [&local(0)[..], &[Op(O::Drop)], &local(0), &[Op(O::Drop)]].concat();
    let vertical = [
        &[N(1), N(2), Op(O::Vstem)][..],
        &twice,
        &[N(3), N(4), Op(O::Hstem), Op(O::Endchar)],
    ]
    .concat();
    let masked = [
        &[N(1), N(2), Op(O::Hstem), Op(O::Cntrmask), Raw(vec![0x80])][..],
        &twice,
        &[N(3), N(4), Op(O::Cntrmask), Raw(vec![0xC0]), Op(O::Endchar)],
    ]
    .concat();
    let glyphs = [&[Op(O::Endchar)][..], &vertical, &masked];
    let built = name_keyed(&glyphs, &[five], &[]);
    with_font(&built, |font| {
        for (gid, operator) in [(1, O::Hstem), (2, O::Cntrmask)] {
            let mut summaries = Summaries::new();
            let (with, faults, _) = run(font, gid, &mut summaries, Limits::DEFAULT);
            let mut budget = Budget::default();
            let mut heard = Vec::new();
            let without = font.analyse(gid, Recording::default(), &mut budget, &mut heard);
            let with = with.unwrap();
            assert_eq!(with.reused, 1, "glyph {gid}");
            assert_eq!(with.glyph, without.unwrap().glyph, "glyph {gid}");
            let kinds: Vec<Fault> = faults.iter().map(|&(_, fault)| fault).collect();
            assert_eq!(kinds, [Fault::HintOrder { operator }], "glyph {gid}");
            assert_eq!(faults, heard, "glyph {gid}");
        }
    });
}

/// Each glyph of `gids` run in turn with one table of summaries, as a
/// closure keeps one across its glyphs, beside its run without summaries:
/// the same glyph, or the same error. How many calls of the glyphs that
/// read took a summary.
fn across(font: &Font<'_>, gids: &[u16]) -> u64 {
    let mut summaries = Summaries::new();
    let mut taken = 0;
    for &gid in gids {
        let (with, _, _) = run(font, gid, &mut summaries, Limits::DEFAULT);
        let mut budget = Budget::default();
        let without = font.analyse(gid, Recording::default(), &mut budget, &mut ());
        taken += with.as_ref().map_or(0, |run| run.reused);
        let glyph = |run: Result<Run, Error>| run.map(|run| run.glyph);
        assert_eq!(glyph(with), glyph(without), "glyph {gid} of {gids:?}");
    }
    taken
}

/// A summary is kept for the state its run was entered in, the width
/// decided among it, so another glyph's call where it isn't decided runs
/// the subroutine: here its `rmoveto` decides the width, and the
/// `endchar` after it takes none.
#[test]
fn a_summary_kept_where_the_width_is_decided_is_not_taken_where_it_is_not() {
    let moveto: &[T] = &[N(5), N(6), Op(O::Rmoveto), Op(O::Return)];
    let decided = [
        &[N(1), N(2), Op(O::Hstem)][..],
        &local(0),
        &[Op(O::Endchar)],
    ]
    .concat();
    let undecided = [&local(0)[..], &[N(100), Op(O::Endchar)]].concat();
    let glyphs = [&[Op(O::Endchar)][..], &decided, &undecided];
    let built = name_keyed(&glyphs, &[moveto], &[]);
    with_font(&built, |font| assert_eq!(across(font, &[1, 2]), 0));
}

/// A summary of a subroutine that calls another holds what the callee's
/// run did, whether the callee ran or its summary was taken: that it
/// cleared the stack, that it declared the stems, and that it read a
/// moveto, after which they're all declared. Subroutine 1 calls 0; each
/// font's glyph `n` calls subroutine `n % 2` after the same start, and
/// the sequences run 1 then 1 (the callee run within the caller's run)
/// and 2, 1 then 1 (the callee's summary taken within it), the last call
/// of each taking the caller's summary or running it, by what it holds.
#[test]
fn a_callers_summary_holds_what_its_callee_did() {
    let caller: &[T] = &[N(-107), Op(O::Callsubr), Op(O::Return)];
    let fonts = |start: &[T], callee: &[T], end: &[T]| {
        let call = |index| [start, &local(index)[..], end].concat();
        let (one, zero) = (call(1), call(0));
        let glyphs = [&[Op(O::Endchar)][..], &one[..], &zero[..]];
        name_keyed(&glyphs, &[callee, caller], &[])
    };
    // Cleared: the callee leaves 5 alone, which the `endchar` takes for
    // the width, not the 7 below it.
    let cleared = fonts(
        &[N(7)],
        &[N(1), Op(O::Rlineto), N(5), Op(O::Return)],
        &[Op(O::Endchar)],
    );
    // A moveto: a stem after it is refused.
    let moveto = fonts(
        &[N(1), N(2), Op(O::Hstem)],
        &[N(5), N(6), Op(O::Rmoveto), Op(O::Return)],
        &[N(3), N(4), Op(O::Hstem), Op(O::Endchar)],
    );
    for (built, sequences) in [(cleared, [1, 2]), (moveto, [0, 0])] {
        with_font(&built, |font| {
            assert_eq!(across(font, &[1, 1]), sequences[0]);
            assert_eq!(across(font, &[2, 1, 1]), sequences[1]);
        });
    }
    // Declared stems: after a `cntrmask`, which doesn't declare them, the
    // callee's stem is read; after a `hintmask`, which does, the caller's
    // summary isn't taken, and the stem is refused.
    let callee: &[T] = &[N(3), N(4), Op(O::Hstem), Op(O::Return)];
    let start = |mask| vec![N(1), N(2), Op(O::Hstem), Op(mask), Raw(vec![0x80])];
    let call = |mask, index| [&start(mask)[..], &local(index), &[Op(O::Endchar)]].concat();
    let glyphs = [
        vec![Op(O::Endchar)],
        call(O::Cntrmask, 1),
        call(O::Cntrmask, 0),
        call(O::Hintmask, 1),
    ];
    let glyphs: Vec<&[T]> = glyphs.iter().map(Vec::as_slice).collect();
    let built = name_keyed(&glyphs, &[callee, caller], &[]);
    with_font(&built, |font| {
        assert_eq!(across(font, &[1, 3]), 0);
        assert_eq!(across(font, &[2, 1, 3]), 1);
    });
}
