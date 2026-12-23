//! The heap each call takes, held to what it charges its budget's working
//! memory: a call's charged peak is the least `Limits::working` under which
//! it does what it does under the default limits ([`charged`]); and
//! the most the heap holds during the call (`bytes_max`) is no more than
//! that peak and [`ALLOWANCE`], one fixed allowance for every call and
//! every input, so that what the budget doesn't see can't grow with the
//! input. A subset's output isn't working memory: the subset grows it once,
//! by the size it laid out, held to `Limits::output`, and its capacity is
//! added to the bound.
//!
//! The calls are `FontSet::read` with `FontSet::font`, `Font::glyph` of
//! every glyph, `Font::closure` of every glyph, every glyph drawn through
//! `Font::outlines`, and `Font::subset` of every glyph under each keying:
//! as the font is, by their GIDs as CIDs, and by a map of CIDs that turns
//! their order around, of a collection whose strings the font hasn't; the
//! inputs, a test each, are the ones where an undercount would show: a
//! CIDFont of 65,535 glyphs with subroutines, a CIDFont of 256 Font DICTs,
//! a DAG of subroutines that computes until the default work runs out, and
//! a small font, the last two name-keyed.
//!
//! A test binary of its own, since the counter it uses is the process's
//! global allocator, and counts every allocation of the thread that
//! measures, a `Vec`'s growth as a block beside the old one, then the old
//! one freed. The crate's test builder is built into it, and its own tests,
//! which its `#[cfg(test)]` keeps, run here too.

extern crate alloc;

use allocation_counter::{AllocationInfo, measure};
use cff_font::charstring::Operator as O;
use cff_font::{Budget, Cids, Collection, Error, Exhausted, Font, FontSet, Keying, Limits};
use cff_font::{Path, Point};
use fixture::charstring::{T, program};
use fixture::{Cid, Font as Built, FontDict, charset_0, entry, fd_select_0};

/// The crate's test builder, which names the crate's public items alone, as
/// `crate::dict` and `crate::charstring` below give them: what the tests
/// here don't use of it, and its own tests' imports, go unused here.
#[allow(dead_code, unused_imports)]
#[path = "../src/fixture.rs"]
mod fixture;

/// The builder's `crate::dict`.
mod dict {
    pub use cff_font::dict::*;
}

/// The builder's `crate::charstring`.
mod charstring {
    pub use cff_font::charstring::*;
}

/// The heap a call may hold past what it charged, for every call and every
/// input alike: none, as each charges what it allocates before it
/// allocates it, and the inputs here show every call holding no more.
const ALLOWANCE: u64 = 0;

/// The calls measured: each given an input's data and limits, and doing
/// what it does under them, the bytes of a subset's output its own.
#[derive(Clone, Copy, Debug)]
enum Call {
    /// `FontSet::read` and `FontSet::font` of the set's first font.
    Read,
    /// `Font::glyph` of every glyph, each under a budget of its own.
    Glyph,
    /// `Font::closure` of every glyph.
    Closure,
    /// Every glyph drawn through a handle `Font::outlines` makes.
    Outlines,
    /// `Font::subset` to every glyph, keyed as the font is.
    Subset,
    /// `Font::subset` to every glyph, keyed by their GIDs as CIDs.
    SubsetGid,
    /// `Font::subset` to every glyph, keyed by the input's map of CIDs.
    SubsetMap,
}

/// Every call, in the order measured.
const CALLS: [Call; 7] = [
    Call::Read,
    Call::Glyph,
    Call::Closure,
    Call::Outlines,
    Call::Subset,
    Call::SubsetGid,
    Call::SubsetMap,
];

/// A path that counts what it's told and allocates nothing.
#[derive(Debug, Default)]
struct Counted(usize);

impl Path for Counted {
    fn move_to(&mut self, _: Point) {
        self.0 += 1;
    }
    fn line_to(&mut self, _: Point) {
        self.0 += 1;
    }
    fn curve_to(&mut self, _: Point, _: Point, _: Point) {
        self.0 += 1;
    }
    fn close(&mut self) {
        self.0 += 1;
    }
}

/// An input: its data, its first font read, every GID of it, and a map of
/// CIDs for its glyphs, each made outside what's measured.
struct Input<'d> {
    /// The data.
    data: &'d [u8],
    /// Its first font.
    font: Font<'d>,
    /// Every GID of the font.
    all: Vec<u16>,
    /// A CID for each glyph, by its GID: 0 for `.notdef`, and the rest in
    /// the order turned around, so a subset sorts them.
    map: Vec<u16>,
}

/// Does `call` on `input` under `limits`: what it gives, `Ok` with the
/// capacity of a subset's output, or its error.
fn run(call: Call, input: &Input<'_>, limits: Limits) -> Result<usize, Error> {
    let Input {
        data,
        font,
        all,
        map,
    } = input;
    let glyphs = u16::try_from(all.len()).unwrap();
    let mut budget = Budget::new(limits);
    match call {
        Call::Read => {
            let set = FontSet::read(data, &mut budget, ())?;
            set.font(0, &mut budget, ())?.release(&mut budget);
        }
        Call::Glyph => {
            for gid in 0..glyphs {
                font.glyph(gid, &mut Budget::new(limits), ())?;
            }
        }
        Call::Closure => font.closure(all, &mut budget, ())?.release(&mut budget),
        Call::Outlines => {
            let outlines = font.outlines(&mut budget)?;
            let mut path = Counted::default();
            for gid in 0..glyphs {
                outlines.draw(data, gid, &mut path, &mut budget, ())?;
            }
            outlines.release(&mut budget);
        }
        Call::Subset | Call::SubsetGid | Call::SubsetMap => {
            let keying = match call {
                Call::SubsetGid => Keying::Cid {
                    cids: Cids::Gid,
                    collection: Collection::ADOBE_IDENTITY,
                },
                Call::SubsetMap => Keying::Cid {
                    cids: Cids::Map(map),
                    collection: Collection::new(b"Registry", b"Ordering", 1),
                },
                _ => Keying::Source,
            };
            let mut out = Vec::new();
            font.subset(all, keying, &mut budget, (), &mut out)?
                .release(&mut budget);
            assert!(out.len() <= limits.output);
            return Ok(out.capacity());
        }
    }
    Ok(0)
}

/// Whether `outcome` is the working memory run out.
fn short(outcome: &Result<usize, Error>) -> bool {
    matches!(outcome, Err(Error::Exhausted(Exhausted::Working { .. })))
}

/// A run under the peak: its outcome and its heap, measured.
type Measured = (Result<usize, Error>, AllocationInfo);

/// What `call` on `input` charged at its peak, under `limits` but their
/// working memory: the least working memory under which it doesn't run out
/// of it. A run that runs out tells what it held and asked for there, which
/// the call needs at the least, as it charges the same up to there under
/// any limit: so the search runs the call under none, then under what each
/// run needed, and once that has taken 16 runs, bisects between the most
/// needed so far and the least found enough, doubled from it, taking what a
/// run short needed as it goes. Each run is measured. Gives the peak, the
/// runs it took, and the run under the peak.
fn charged(call: Call, input: &Input<'_>, limits: Limits) -> (usize, usize, Measured) {
    let mut runs = 0;
    // What a run under `working` needed past it, where it ran out, and
    // otherwise the run.
    let mut under = |working: usize| {
        runs += 1;
        let mut outcome = None;
        let info = measure(|| outcome = Some(run(call, input, limits.with_working(working))));
        match outcome.unwrap() {
            Err(Error::Exhausted(Exhausted::Working {
                used, requested, ..
            })) => {
                let needed = used.checked_add(requested).unwrap();
                assert!(needed > working, "{call:?}: {needed} under {working}");
                assert!(needed <= limits.working, "{call:?} ran out of the default");
                Err(needed)
            }
            outcome => Ok((outcome, info)),
        }
    };
    // Needed at the least, and enough, with its run, where it's known.
    let mut needed = 0;
    let mut enough = None;
    for _ in 0..16 {
        match under(needed) {
            Err(more) => needed = more,
            Ok(run) => {
                enough = Some((needed, run));
                break;
            }
        }
    }
    let (mut enough, mut measured) = match enough {
        Some(enough) => enough,
        None => {
            let mut high = 2 * needed;
            loop {
                match under(high) {
                    Err(more) => (needed, high) = (more, 2 * more),
                    Ok(run) => break (high, run),
                }
            }
        }
    };
    while needed < enough {
        let mid = needed + (enough - needed) / 2;
        match under(mid) {
            Err(more) => needed = more,
            Ok(run) => (enough, measured) = (mid, run),
        }
    }
    (enough, runs, measured)
}

/// A line of its own for each GID, and calls of a local and a global
/// subroutine.
fn glyph(gid: usize, locals: usize, globals: usize, bias: (i32, i32)) -> Vec<u8> {
    let n = |n: usize| i32::try_from(n).unwrap();
    program(&[
        T::N(0),
        T::N(0),
        T::Op(O::Rmoveto),
        T::N(n(gid % 200) - 100),
        T::N(n(gid / 200) + 1),
        T::Op(O::Rlineto),
        T::N(n(gid % locals) - bias.0),
        T::Op(O::Callsubr),
        T::N(n(gid % globals) - bias.1),
        T::Op(O::Callgsubr),
        T::Op(O::Endchar),
    ])
}

/// `count` subroutines, each a line of its own.
fn subrs(count: usize) -> Vec<Vec<u8>> {
    (0..count)
        .map(|i| {
            let i = i32::try_from(i).unwrap();
            program(&[
                T::N(i % 200),
                T::N(i / 200),
                T::Op(O::Rlineto),
                T::Op(O::Return),
            ])
        })
        .collect()
}

/// The largest font the builder makes: a CIDFont of 65,535 glyphs, the
/// most an INDEX counts, each calling one of 1,300 local subroutines and
/// one of 400 global ones, of two Font DICTs.
fn largest() -> Vec<u8> {
    let (locals, globals) = (1_300, 400);
    let glyphs = (0..65_535)
        .map(|gid| glyph(gid, locals, globals, (1_131, 107)))
        .collect();
    fixture::charstring::cid_font(glyphs, subrs(locals), subrs(globals))
        .build()
        .data
}

/// A CIDFont of 256 Font DICTs, the most an FDSelect names, each with a
/// Private DICT and two local subroutines, and two glyphs of each.
fn font_dicts() -> Vec<u8> {
    let count = 512;
    let glyphs = (0..count).map(|gid| glyph(gid, 2, 2, (107, 107))).collect();
    let fds: Vec<u8> = (0..count).map(|gid| (gid % 256) as u8).collect();
    let private = vec![entry(&[500], dict::Operator::DefaultWidthX)];
    let cids: Vec<u16> = (1..count as u16).collect();
    let cid = Built::cid();
    Built {
        set: fixture::Set {
            global_subrs: subrs(2),
            ..cid.set.clone()
        },
        charstrings: glyphs,
        charset: Some(charset_0(&cids)),
        cid: Some(Cid {
            fd_array_entry: true,
            font_dicts: vec![FontDict::of(private, subrs(2)); 256],
            fd_select: Some(fd_select_0(&fds)),
        }),
        ..cid
    }
    .build()
    .data
}

/// §4.7's limit of nested subroutine calls.
const SUBR_DEPTH: i32 = 10;

/// A DAG of subroutines whose each call is run: ten levels of eight calls
/// of the next, whose last computes `1 1 add drop`, from a glyph that
/// calls the first eight times; 8^10 runs of the last, which the default
/// work runs out before.
fn dag() -> Vec<u8> {
    let call = |level: i32| [T::N(level - 107), T::Op(O::Callsubr)];
    let eight = |level| (0..8).flat_map(move |_| call(level)).collect::<Vec<T>>();
    let subrs = (0..SUBR_DEPTH)
        .map(|level| match level + 1 == SUBR_DEPTH {
            true => vec![
                T::N(1),
                T::N(1),
                T::Op(O::Add),
                T::Op(O::Drop),
                T::Op(O::Return),
            ],
            false => [eight(level + 1), vec![T::Op(O::Return)]].concat(),
        })
        .map(|tokens| program(&tokens))
        .collect();
    let glyph = [
        vec![T::N(0), T::N(0), T::Op(O::Rmoveto)],
        eight(0),
        vec![T::Op(O::Endchar)],
    ]
    .concat();
    let glyphs = vec![vec![14], program(&glyph)];
    fixture::charstring::font(glyphs, subrs, Vec::new())
        .build()
        .data
}

/// Each call on `data`, the input `name`: what it does under the default
/// limits; its charged peak ([`charged`]), under which it does the same,
/// and under a byte less runs out; and the heap it holds at its most under
/// that peak, held to it, the allowance and a subset's output, and all
/// given back. Prints each call's numbers, to the harness's capture.
#[allow(clippy::print_stdout)]
fn held_to_the_charge(name: &str, data: &[u8]) {
    let limits = Limits::DEFAULT;
    // The font each call past `Call::Read` is made on, read outside what's
    // measured.
    let mut budget = Budget::default();
    let set = FontSet::read(data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let glyphs = u16::try_from(font.glyph_count()).unwrap();
    let all = (0..glyphs).collect();
    let map = (0..glyphs).map(|gid| (glyphs - gid) % glyphs).collect();
    let input = Input {
        data,
        font,
        all,
        map,
    };
    for call in CALLS {
        let started = std::time::Instant::now();
        let outcome = run(call, &input, limits);
        let (peak, runs, (at_peak, info)) = charged(call, &input, limits);
        assert_eq!(
            format!("{at_peak:?}"),
            format!("{outcome:?}"),
            "{name} {call:?}"
        );
        let output = *at_peak.as_ref().unwrap_or(&0);
        let bound = peak as u64 + ALLOWANCE + output as u64;
        let past = info.bytes_max as i64 - peak as i64 - output as i64;
        println!(
            "{name}, {call:?}: charged peak {peak} B ({runs} runs), heap peak {} B, \
             output {output} B, heap past the charge and output {past} B; {}; {:.2?}",
            info.bytes_max,
            match &outcome {
                Ok(_) => String::from("done"),
                Err(error) => format!("{error}"),
            },
            started.elapsed(),
        );
        assert!(
            info.bytes_max <= bound,
            "{name} {call:?}: {info:?}, bound {bound}"
        );
        assert_eq!(info.bytes_current, 0, "{name} {call:?}: {info:?}");
        if peak > 0 {
            let short_of = run(call, &input, limits.with_working(peak - 1));
            assert!(short(&short_of), "{name} {call:?}: {short_of:?}");
        }
    }
}

/// The largest font the builder makes ([`largest`]): where a charge a
/// glyph short would show most.
#[test]
fn a_cidfont_of_65535_glyphs_takes_no_more_heap_than_it_charges() {
    held_to_the_charge("65,535 glyphs", &largest());
}

/// A CIDFont of 256 Font DICTs ([`font_dicts`]): where a charge a Font
/// DICT short would show.
#[test]
fn a_cidfont_of_256_font_dicts_takes_no_more_heap_than_it_charges() {
    held_to_the_charge("256 Font DICTs", &font_dicts());
}

/// A DAG of subroutines that computes until the default work runs out
/// ([`dag`]): where a call's heap growing with the work it spends would
/// show.
#[test]
fn a_computing_dag_takes_no_more_heap_than_it_charges() {
    held_to_the_charge("computing DAG", &dag());
}

/// The builder's default font: where a fixed charge short would show.
#[test]
fn a_small_font_takes_no_more_heap_than_it_charges() {
    held_to_the_charge("small", &Built::default().build().data);
}
