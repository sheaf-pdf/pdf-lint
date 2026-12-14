//! What the subset fuzz body checks: a subset of any font, of any glyphs,
//! keyed any way, under any caps and limits, keeps its promises, read back
//! and held to its source ([`subset`]); and the seeds it begins from
//! ([`subset_seeds`]).

use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Debug;
use core::mem::{Discriminant, discriminant};

use super::charstring::{Programs, chosen};
use super::{Choices, FONTS_WORK, HELD, Shape, program_seeds, seeds};
use crate::charstring::{Glyph, Heard, Operator as O, Recording, SubrRef};
use crate::dict::{Dict, Operands, Operator as D};
use crate::fixture::charstring::{self as cs, T, program};
use crate::fixture::{self, Font as Built};
use crate::limits::Caps;
use crate::{
    Budget, CHARSTRING_BYTES, Cids, Collection, Error, Exhausted, Fault, Font, FontSet, Index,
    Keying, Limits, OUTPUT_BYTES, Place, Refusal, Sid, Sink, Subset,
};

/// The work [`subset`] gives a subset, at the most: the input chooses the
/// call's own limit within it. A body makes the subset up to seven times
/// (at its limits, at the work, memory and output it took and one short of
/// each, the source's keying's of the same glyphs beside one keyed by
/// CIDs, and the subset's own subset), and the closure of its glyphs in the
/// source and in the subset, each under this work, and analyses and
/// records the first [`GLYPHS`] of its glyphs in each under what's left of
/// this work, so its work is at most some eleven times this, past the
/// font set's and its font's reads ([`FONTS_WORK`]) and the subsets' reads.
///
/// It's set by the time an input made to spend it all takes in the fuzzer's
/// build, which checks every access and traces every comparison: a
/// subroutine DAG whose leaf computes, so that no summary is taken, its
/// glyph's calls counted out so that its subset takes nearly all of this
/// work (within a sixteenth, which a test holds), written and held to its
/// source by every check. At this
/// work it takes 0.52 s a run keyed by its source's keys and 0.58 s keyed
/// by CIDs, a twentieth of libFuzzer's 10 s timeout; a DAG whose leaf
/// draws, which its recordings spend, 0.14 s; and the charstring bodies'
/// DAG, whose subset its work refuses, 0.06 s.
pub const SUBSET_WORK: u64 = 1 << 17;

/// The output [`subset`] gives a subset, at the most: the input chooses the
/// call's own limit within it. A megabyte, and no more than the writer may
/// write under [`SUBSET_WORK`], which charges a unit of work for each eight
/// bytes.
pub const SUBSET_OUTPUT: usize = {
    let by_work = SUBSET_WORK as usize * 8;
    if by_work < 1 << 20 { by_work } else { 1 << 20 }
};

/// How many of a subset's glyphs [`subset`] analyses and records, in the
/// subset and in its source, from the first.
const GLYPHS: usize = 64;

/// The bytes of an input [`subset`] reads its choices from, before the
/// font's: what it doesn't hold reads as 0.
pub(super) const HEAD: usize = 31;

/// What the subset body reached: the subsets it wrote under each keying,
/// those of a frozen numbering, the glyphs it held to their source's
/// analysis and recording, the subsets held to the source's keying's,
/// subset again, and held to the work, memory and output they took; and
/// each kind of error, of budget refusal and of charstring refusal it met.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wrote {
    /// Subsets written, under [`Keying::Source`], [`Cids::Gid`] and
    /// [`Cids::Map`].
    pub written: [u64; 3],
    /// Those whose source's closure holds a shared global subroutine
    /// ([`Closure::shared_global_subrs`](crate::charstring::Closure::shared_global_subrs)),
    /// so that a Font DICT keeps its source's numbering.
    pub frozen: u64,
    /// Glyphs whose analysis and recording in the subset were held to the
    /// source glyph's.
    pub recorded: u64,
    /// Subsets keyed by CIDs whose programs were held to the source's
    /// keying's subset of the same glyphs.
    pub partners: u64,
    /// Subsets subset again whole, under [`Keying::Source`], to their own
    /// bytes.
    pub again: u64,
    /// Subsets written again at the work, memory and output they took, and
    /// refused one short of each.
    pub held: u64,
    /// Kinds of error met by the subset the input asked for.
    pub errors: Vec<Discriminant<Error>>,
    /// Kinds of budget refusal met by it.
    pub exhausted: Vec<Discriminant<Exhausted>>,
    /// Kinds of charstring refusal met by it.
    pub refusals: Vec<Discriminant<Refusal>>,
    /// Its refusals of a program whose calls' numbers, written anew, made
    /// it too long, where the source's program wasn't.
    pub rewritten: u64,
    /// The most work a subset it wrote took.
    pub work: u64,
    /// The most subroutines a Subr INDEX of a subset it wrote kept.
    pub subrs: usize,
}

impl Wrote {
    /// What `self` and `other` reached, together.
    pub fn merge(&mut self, other: &Wrote) {
        for (all, more) in self.written.iter_mut().zip(other.written) {
            *all += more;
        }
        self.frozen += other.frozen;
        self.recorded += other.recorded;
        self.partners += other.partners;
        self.again += other.again;
        self.held += other.held;
        self.rewritten += other.rewritten;
        self.work = self.work.max(other.work);
        self.subrs = self.subrs.max(other.subrs);
        for kind in &other.errors {
            add(&mut self.errors, *kind);
        }
        for kind in &other.exhausted {
            add(&mut self.exhausted, *kind);
        }
        for kind in &other.refusals {
            add(&mut self.refusals, *kind);
        }
    }

    /// Whether `error`'s kind was met.
    #[must_use]
    pub fn met(&self, error: &Error) -> bool {
        self.errors.contains(&discriminant(error))
    }

    /// Whether `exhausted`'s kind was met.
    #[must_use]
    pub fn ran_out(&self, exhausted: &Exhausted) -> bool {
        self.exhausted.contains(&discriminant(exhausted))
    }

    /// Whether `why`'s kind was met.
    #[must_use]
    pub fn refused(&self, why: &Refusal) -> bool {
        self.refusals.contains(&discriminant(why))
    }
}

/// Adds `kind` to `kinds` where it isn't there.
fn add<K: PartialEq>(kinds: &mut Vec<K>, kind: K) {
    if !kinds.contains(&kind) {
        kinds.push(kind);
    }
}

/// A sink that keeps each kind of fault once: as many as the kinds, at the
/// most.
#[derive(Debug, Default, PartialEq, Eq)]
struct Variants(Vec<Discriminant<Fault>>);

impl Sink<Fault> for Variants {
    fn fault(&mut self, _: Place, fault: Fault) {
        add(&mut self.0, discriminant(&fault));
    }
}

impl Variants {
    /// Whether every kind it holds, `of` holds.
    fn within(&self, of: &Variants) -> bool {
        self.0.iter().all(|kind| of.0.contains(kind))
    }
}

/// How the bytes past the head are read as a font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    /// As a font set, as they are.
    Set,
    /// As the choices of a font's shape, built ([`super::built`]'s).
    Built,
    /// Cut into programs and built as a font ([`super::programs`]').
    Programs,
    /// Cut into programs past two bytes, one Subr INDEX grown past 1,239
    /// subroutines and a glyph added that calls them ([`multiplied`]).
    Multiplied,
}

/// What an input's head chooses: how the rest is read, the bytes `out`
/// holds already, the keying, the caps and the limits, and the glyphs.
#[derive(Clone, Copy, Debug)]
struct Head {
    /// How the rest is read.
    reading: Reading,
    /// How many bytes `out` holds before the subset.
    before: usize,
    /// The keying: 0 the source's, 1 by GIDs, 2 by a map.
    keying: u8,
    /// The map's kind, and the seed it's drawn from ([`Head::map`]).
    map: (u8, u16),
    /// The collection's kind ([`Head::collection`]).
    collection: u8,
    /// A drawn registry's bytes and length.
    registry: ([u8; 4], usize),
    /// A drawn ordering's bytes and length.
    ordering: ([u8; 4], usize),
    /// A drawn supplement.
    supplement: i32,
    /// The caps the font is read under.
    caps: Caps,
    /// The call's limits.
    limits: Limits,
    /// The glyphs' kind, their count less one, and the seed they're drawn
    /// from ([`Head::asked`]).
    glyphs: (u8, u8, u16),
}

impl Head {
    /// The head `data` chooses, its missing bytes 0: byte 0, how the rest is
    /// read (its low two bits) and how many bytes `out` holds
    /// (the next two); byte 1, the keying (the low two bits, taken to 3)
    /// and the map's kind (the next three); 2 and 3, the map's seed; 4, the
    /// collection's kind (the low two bits) and a drawn registry's and
    /// ordering's lengths (the next three each, taken to 5); 5 to 8 and 9
    /// to 12 their bytes; 13 and 14, the supplement, which bit 2 of byte 15
    /// widens; 15, whether bytes 16 to 20 choose the charstring caps (bit
    /// 0) and 21 and 22 the output's (bit 1); 23 and 24, how much of
    /// [`SUBSET_WORK`] is held back, and 25 and 26 of [`SUBSET_OUTPUT`], in
    /// 65,536ths; 27, the glyphs' kind; 28, their count less one; 29 and
    /// 30, their seed.
    fn read(data: &[u8]) -> Head {
        let mut input = Choices { data, at: 0 };
        let how = input.byte();
        let keyed = input.byte();
        let map_seed = input.u16();
        let named = input.byte();
        let registry: [u8; 4] = core::array::from_fn(|_| input.byte());
        let ordering: [u8; 4] = core::array::from_fn(|_| input.byte());
        let supplement = i16::from_be_bytes([input.byte(), input.byte()]);
        let flags = input.byte();
        let charstring_caps: [u8; 5] = core::array::from_fn(|_| input.byte());
        let output_bytes = input.u16();
        let work = input.u16();
        let output = input.u16();
        let glyphs = (input.byte(), input.byte(), input.u16());

        let reading = match how % 4 {
            0 => Reading::Set,
            1 => Reading::Built,
            2 => Reading::Programs,
            _ => Reading::Multiplied,
        };
        let mut caps = Caps::DEFAULT;
        if flags & 1 == 1 {
            caps = chosen(charstring_caps);
        }
        if flags & 2 == 2 {
            caps = caps.with_output_bytes(usize::from(output_bytes));
        }
        let supplement = match flags & 4 {
            0 => i32::from(supplement),
            _ => i32::from(supplement).wrapping_mul(65_537),
        };
        // 0 holds nothing back, so the seeds' heads, of zeros, have all of it.
        let work = SUBSET_WORK - ((SUBSET_WORK * u64::from(work)) >> 16);
        let output = SUBSET_OUTPUT - ((SUBSET_OUTPUT * usize::from(output)) >> 16);
        Head {
            reading,
            before: usize::from(how >> 2) % 4,
            keying: keyed % 4 % 3,
            map: ((keyed >> 2) % 8, map_seed),
            collection: named % 4,
            registry: (registry, usize::from(named >> 2 & 7) % 5),
            ordering: (ordering, usize::from(named >> 5) % 5),
            supplement,
            caps,
            limits: Limits::DEFAULT.with_work(work).with_output(output),
            glyphs,
        }
    }

    /// The glyphs asked for, of a font of `count`: kind 0, all but
    /// `.notdef`; 1, one, from the seed; 2, a run from it, of the count; 3,
    /// that count drawn from the seed below `count` and one, so now and then
    /// one past the last.
    fn asked(&self, count: usize) -> Vec<u16> {
        let (kind, n, seed) = self.glyphs;
        let gid = |n: usize| u16::try_from(n).expect("a font's GID");
        let n = 1 + usize::from(n) % GLYPHS;
        let seed = usize::from(seed);
        match kind % 4 {
            0 => (1..count).map(gid).collect(),
            1 => vec![gid(seed % count)],
            2 => (0..n).map(|k| gid((seed + k) % count)).collect(),
            _ => {
                let mut state = drawn(self.glyphs.2);
                (0..n)
                    .map(|_| (next(&mut state) % (count as u64 + 1)) as u16)
                    .collect()
            }
        }
    }

    /// A map of CIDs for a font of `count` glyphs, of the head's kind, from
    /// its seed: 0 to 4, a CID for each glyph, `.notdef`'s 0 and no two
    /// alike, the others 1 to `count` less one, each times a stride a CID
    /// can hold (1 to 4), shuffled, of kind 3 each 8,712 more where they
    /// fit (so that the largest passes 8,719, which a CIDFont without
    /// `CIDCount` counts to, now and then), and of kind 4 one more past the
    /// glyphs; 5, the others drawn below half the count, so that two glyphs
    /// share one now and then, `.notdef`'s among them; 6, one short of the
    /// glyphs; 7, `.notdef`'s CID not 0.
    fn map(&self, count: usize) -> Vec<u16> {
        let (kind, seed) = self.map;
        let mut state = drawn(seed);
        let cid = |n: usize| u16::try_from(n).expect("a CID");
        let mut map = Vec::with_capacity(count + 1);
        map.push(0);
        if kind == 5 {
            let below = count as u64 / 2 + 1;
            map.extend((1..count).map(|_| (next(&mut state) % below) as u16));
            return map;
        }
        let past = count - 1 + 8_712 <= usize::from(u16::MAX);
        let base = if kind == 3 && past { 8_712 } else { 0 };
        let stride = (1..=1 + usize::from(seed) % 4)
            .rev()
            .find(|stride| base + (count - 1) * stride <= usize::from(u16::MAX))
            .unwrap_or(1);
        map.extend((1..count).map(|n| cid(base + n * stride)));
        for i in (2..map.len()).rev() {
            let j = 1 + (next(&mut state) % i as u64) as usize;
            map.swap(i, j);
        }
        match kind {
            4 => map.push(u16::MAX),
            6 => {
                map.pop();
            }
            7 => map[0] = 1 + seed % u16::MAX,
            _ => {}
        }
        map
    }

    /// The collection of the head's kind: 0, `Adobe`, `Identity`, 0; 1,
    /// `Adobe`, `Japan1`, 7; 2, the drawn registry, ordering and supplement;
    /// 3, a standard string, the set's first string, `own`, and the drawn
    /// supplement.
    fn collection<'h>(&'h self, own: &'h [u8]) -> Collection<'h> {
        match self.collection {
            0 => Collection::ADOBE_IDENTITY,
            1 => Collection::new(b"Adobe", b"Japan1", 7),
            2 => {
                let ((registry, r), (ordering, o)) = (&self.registry, &self.ordering);
                Collection::new(&registry[..*r], &ordering[..*o], self.supplement)
            }
            _ => Collection::new(b"Regular", own, self.supplement),
        }
    }
}

/// A generator's state from `seed`, never 0.
fn drawn(seed: u16) -> u64 {
    u64::from(seed) << 20 | 0x5eed
}

/// A plain generator: what's drawn only has to vary, and a seed gives the
/// same draws each run.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// What a subset is made of, which each check reads.
#[derive(Clone, Copy)]
struct Call<'c, 'a> {
    /// The source.
    font: &'c Font<'a>,
    /// The glyphs asked for.
    asked: &'c [u16],
    /// The keying.
    keying: Keying<'c>,
    /// The call's limits.
    limits: Limits,
    /// What `out` held before it.
    before: &'c [u8],
    /// The kinds of fault the source's read gave.
    read: &'c Variants,
}

impl Call<'_, '_> {
    /// The subset, made under `limits`, appended to `out`, on a budget
    /// that holds [`HELD`] bytes already; giving the budget back, and the
    /// kinds of fault it gave.
    fn make(&self, keying: Keying<'_>, limits: Limits, out: &mut Vec<u8>) -> Made {
        let mut budget = Budget::new(limits);
        budget.charge_working(HELD).expect("the limits hold it");
        let mut faults = Variants::default();
        let made = self
            .font
            .subset(self.asked, keying, &mut budget, &mut faults, out);
        (made, budget, faults)
    }

    /// Each glyph's CID under the keying, its GID where it has no map.
    fn cid(&self, gid: u16) -> u16 {
        match self.keying {
            Keying::Cid {
                cids: Cids::Map(map),
                ..
            } => map[usize::from(gid)],
            _ => gid,
        }
    }

    /// The glyphs a subset's closure is made of: `.notdef` and those asked.
    fn wanted(&self) -> Vec<u16> {
        [&[0], self.asked].concat()
    }
}

/// The programs past `rest`'s first two bytes, cut ([`Programs::uncut`]),
/// with lone `return`s added to one Subr INDEX, the local where the first
/// byte's top bit is clear and else the global, so that it holds 1,239 to
/// 3,286 subroutines as the two bytes' other 15 bits choose; and a glyph
/// after the others that calls each one added, then ends. A subset of all
/// its glyphs so keeps some 1,220 to 3,286 of that INDEX: across 1,240,
/// where the bias becomes 1,131 (Technical Note #5176, §16), and past
/// 2,262, where a number's token takes three bytes (#5177, §3.2), which an
/// input of 4,096 bytes can't hold calls for. Built as [`Reading::Programs`]
/// builds its programs.
fn multiplied(rest: &[u8]) -> Vec<u8> {
    use T::{N, Op};
    let byte = |i: usize| rest.get(i).copied().unwrap_or(0);
    let chosen = u16::from_be_bytes([byte(0), byte(1)]);
    let count = 1_239 + usize::from(chosen & 0x7FFF) % 2_048;
    let mut programs = Programs::uncut(rest.get(2..).unwrap_or_default());
    let (index, call) = match chosen & 0x8000 {
        0 => (&mut programs.local, O::Callsubr),
        _ => (&mut programs.global, O::Callgsubr),
    };
    // A cut form's INDEX holds 15 at the most.
    let own = index.len();
    index.resize(count, program(&[Op(O::Return)]));
    let bias: i32 = if count < 1_240 { 107 } else { 1_131 };
    let mut tokens = Vec::with_capacity(2 * (count - own) + 1);
    for i in own..count {
        let i = i32::try_from(i).expect("3,286 at the most");
        tokens.extend([N(i - bias), Op(call)]);
    }
    tokens.push(Op(O::Endchar));
    programs.glyphs.push(program(&tokens));
    programs.font().build().data
}

/// A subset made, its budget and the kinds of fault it gave.
type Made = (Result<Subset, Error>, Budget, Variants);

/// A subset of any font keeps its promises: the input's head
/// ([`Head::read`]) choosing how the rest is read (as a font set, as a
/// font's shape built, as programs cut and built, or as those with a Subr
/// INDEX grown, [`multiplied`]), the caps it's read
/// under, the call's limits, within [`SUBSET_WORK`] and
/// [`SUBSET_OUTPUT`], the bytes `out` holds before it, the keying (the
/// source's, by GIDs, or by a map and a collection drawn from it) and the
/// glyphs; its first font read under [`FONTS_WORK`], by the strict reading,
/// or by PDFium's where the strict one refuses a font PDFium's reads on (a
/// synthetic font, an FDSelect whose first range begins late), whose subset
/// is held to the same, and is written without `SyntheticBase`.
///
/// Refused, `out` is as it was and the budget holds nothing, and each
/// error is what it says ([`refused`]). Written ([`written`]): `out`
/// grown by no more than its limit and its cap; the subset's table its
/// memory alone; its glyphs `.notdef` first, then in their keys' order,
/// the closure of those asked and `.notdef` that the source's closure
/// makes, which gives the faults the subset gave; read back as one font,
/// every fault of its read of a kind the source's read gave, its glyph
/// count the subset's, and each glyph's name or CID the source glyph's or
/// the caller's, a CID keying's collection its `ROS`; its Top DICT, each
/// Font DICT and each Private DICT its glyphs take holding the source's
/// entries, their bytes, but those the subset writes for itself
/// ([`dict_kept`]); each of the first
/// [`GLYPHS`] glyphs' analysis and recording the source glyph's, under
/// what's left of [`SUBSET_WORK`]; its subroutines exactly the closure's,
/// but a frozen Font DICT's `return`s, and its own closure of all its
/// glyphs keeping every one, giving faults of the source closure's kinds
/// and no [`Fault::AfterEnd`]; under the source's keying, a name-keyed
/// font's encoding by its promise; keyed by CIDs, its programs and
/// subroutines the source's keying's subset's, where that's written; the
/// subset of all its glyphs, under its own keying, byte for byte itself;
/// at the work, memory and output it took written alike, and one short of
/// each refused, `out` as it was and nothing held; and the subset's
/// release giving back all it held. Gives what it reached.
#[must_use]
pub fn subset(data: &[u8]) -> Wrote {
    let mut wrote = Wrote::default();
    let head = Head::read(data.get(..HEAD).unwrap_or(data));
    let rest = data.get(HEAD..).unwrap_or_default();
    let built;
    let source: &[u8] = match head.reading {
        Reading::Set => rest,
        Reading::Built => {
            built = Shape::choose(&mut Choices { data: rest, at: 0 }).build();
            &built
        }
        Reading::Programs => {
            built = Programs::uncut(rest).font().build().data;
            &built
        }
        Reading::Multiplied => {
            built = multiplied(rest);
            &built
        }
    };
    let mut read = Variants::default();
    let mut budget = Budget::new(Limits::DEFAULT.with_work(FONTS_WORK));
    let Ok(set) = FontSet::read_with(source, head.caps, &mut budget, &mut read) else {
        return wrote;
    };
    let font = match set.font(0, &mut budget, &mut read) {
        Ok(font) => font,
        // A font PDFium's reading reads on where the strict one refuses it, a
        // synthetic font or an FDSelect whose first range begins late: its
        // subset is held to all a strictly read font's is.
        Err(Error::Synthetic { .. } | Error::Malformed { .. }) => {
            let pdfium = crate::Reading::Pdfium;
            match set.font_as(0, pdfium, &mut budget, &mut read) {
                Ok(font) => font,
                Err(_) => return wrote,
            }
        }
        Err(_) => return wrote,
    };
    let count = font.glyph_count();
    let asked = head.asked(count);
    let map = head.map(count);
    let collection = head.collection(set.strings().get(0).unwrap_or_default());
    let keying = match head.keying {
        0 => Keying::Source,
        1 => Keying::Cid {
            cids: Cids::Gid,
            collection,
        },
        _ => Keying::Cid {
            cids: Cids::Map(&map),
            collection,
        },
    };
    let before: Vec<u8> = (0..head.before).map(|i| 0xA5 ^ i as u8).collect();
    let call = Call {
        font: &font,
        asked: &asked,
        keying,
        limits: head.limits,
        before: &before,
        read: &read,
    };
    let mut out = before.clone();
    let (made, budget, faults) = call.make(keying, head.limits, &mut out);
    match made {
        Ok(made) => written(&call, made, budget, &faults, &out, &mut wrote),
        Err(error) => {
            assert_eq!(out, before, "{error:?}: out as it was");
            assert_eq!(
                budget.working_used(),
                HELD,
                "{error:?}: a refused subset holds nothing"
            );
            refused(&call, &error, &mut wrote);
        }
    }
    wrote
}

/// A refused subset's `error` is what it says: a map's refusals the map's;
/// a glyph past the last one asked for; a glyph without a name one whose
/// charset gives it none a subset can write; a subset too large past its
/// cap; one past its output's limit written given its bytes, of exactly
/// them, where the work holds out; a charstring's refusal of its glyph, a
/// `seac` refused only under a keying by CIDs or in a CIDFont, and the
/// source's closure refused alike but where the subset refuses what it
/// keeps (a `seac` keyed by CIDs, a program its calls' numbers make too
/// long); and the charstrings' type not 2.
#[allow(clippy::too_many_lines)]
fn refused(call: &Call<'_, '_>, error: &Error, wrote: &mut Wrote) {
    let font = call.font;
    let count = font.glyph_count();
    let map = match call.keying {
        Keying::Cid {
            cids: Cids::Map(map),
            ..
        } => Some(map),
        _ => None,
    };
    let output_bytes = font.caps().output_bytes.min(OUTPUT_BYTES);
    match error {
        Error::CidMap { cids, glyphs } => {
            let map = map.expect("a map's refusal");
            assert_eq!((*cids, *glyphs), (map.len(), count));
            assert!(cids < glyphs);
        }
        Error::NotdefCid { cid } => {
            let map = map.expect("a map's refusal");
            assert!(map.len() >= count);
            assert_eq!(map.first(), Some(cid));
            assert_ne!(*cid, 0);
        }
        Error::CidTwice {
            cid,
            glyphs: [first, then],
        } => {
            let map = map.expect("a map's refusal");
            assert!(first < then);
            assert_eq!(map[usize::from(*first)], *cid);
            assert_eq!(map[usize::from(*then)], *cid);
        }
        Error::NoSuchGlyph { glyph, glyphs } => {
            assert_eq!(*glyphs, count);
            assert!(usize::from(*glyph) >= count);
            assert!(call.asked.contains(glyph));
        }
        Error::Unkeyed { glyph } => {
            assert_eq!(call.keying, Keying::Source);
            assert!(usize::from(*glyph) < count);
            let charset = font.charset();
            let named = match font.is_cid() {
                true => charset.cid(*glyph).is_some(),
                false => charset
                    .sid(*glyph)
                    .is_some_and(|sid| sid <= Sid::MAX && font.string(sid).is_some()),
            };
            assert!(!named, "glyph {glyph} has a name");
        }
        Error::TooLarge { bytes } => assert!(*bytes > output_bytes, "{bytes}"),
        Error::Exhausted(Exhausted::Output { bytes, limit }) => {
            assert_eq!(*limit, call.limits.output);
            assert!(bytes > limit && *bytes <= output_bytes, "{bytes}");
            let mut out = call.before.to_vec();
            let limits = call.limits.with_output(*bytes);
            let (made, mut budget, _) = call.make(call.keying, limits, &mut out);
            match made {
                Ok(made) => {
                    assert_eq!(out.len() - call.before.len(), *bytes);
                    made.release(&mut budget);
                }
                Err(Error::Exhausted(Exhausted::Work { .. })) => {}
                Err(error) => panic!("{error:?}, given the bytes"),
            }
        }
        Error::Exhausted(_) => {}
        Error::Charstring {
            glyph,
            subr,
            place,
            why,
        } => {
            assert!(usize::from(*glyph) < count, "{error:?}");
            assert_eq!(place.glyph, Some(*glyph), "{error:?}");
            let cap = font.caps().charstring_bytes.min(CHARSTRING_BYTES);
            let rewritten = match why {
                Refusal::TooLong { bytes } => {
                    assert!(*bytes > cap, "{error:?}");
                    source_len(font, *glyph, *subr) <= cap
                }
                _ => false,
            };
            let by_cid = call.keying != Keying::Source;
            let seac = *why == Refusal::SeacInCidFont;
            if seac {
                assert!(by_cid || font.is_cid(), "{error:?}");
            }
            if !rewritten && !(seac && by_cid && !font.is_cid()) {
                let mut budget = Budget::new(call.limits);
                let closure = font.closure(&call.wanted(), &mut budget, ());
                assert_eq!(closure.err().as_ref(), Some(error), "the closure's");
            }
            wrote.rewritten += u64::from(rewritten);
            add(&mut wrote.refusals, discriminant(why));
        }
        Error::CharstringType { found } => {
            assert_eq!(*found, font.charstring_type());
            assert_ne!(*found, 2);
        }
        _ => panic!("{error:?}"),
    }
    if let Error::Exhausted(exhausted) = error {
        add(&mut wrote.exhausted, discriminant(exhausted));
    }
    add(&mut wrote.errors, discriminant(error));
}

/// The length of the program a refusal names in `font`: glyph `glyph`'s,
/// or the subroutine `subr`'s.
fn source_len(font: &Font<'_>, glyph: u16, subr: Option<SubrRef>) -> usize {
    let bytes = match subr {
        None => font.charstring(glyph),
        Some(SubrRef::Global { index }) => font.global_subrs().index().get(usize::from(index)),
        Some(SubrRef::Local { fd, index }) => font
            .private(usize::from(fd))
            .and_then(|private| private.local_subrs())
            .and_then(|subrs| subrs.index().get(usize::from(index))),
    };
    bytes.map_or(0, <[u8]>::len)
}

/// A written subset keeps its promises, as [`subset`] says.
#[allow(clippy::too_many_lines)]
fn written(
    call: &Call<'_, '_>,
    made: Subset,
    mut budget: Budget,
    faults: &Variants,
    out: &[u8],
    wrote: &mut Wrote,
) {
    let Call {
        font,
        asked,
        keying,
        limits,
        before,
        read,
    } = *call;
    let count = font.glyph_count();
    assert_eq!(out.get(..before.len()), Some(before), "what out held");
    let bytes = &out[before.len()..];
    let size = bytes.len();
    assert!(size <= limits.output, "{size} bytes");
    assert!(size <= font.caps().output_bytes.min(OUTPUT_BYTES), "{size}");
    assert_eq!(made.held(), 2 * made.glyph_count());
    assert_eq!(budget.working_used(), HELD + made.held(), "its table alone");

    // Its glyphs: `.notdef`, then in their keys' order; the closure of those
    // asked, which gives the faults the subset gave.
    let glyphs = made.glyphs();
    assert_eq!(glyphs.first(), Some(&0));
    assert!(glyphs.iter().all(|&gid| usize::from(gid) < count));
    assert!(
        glyphs
            .windows(2)
            .all(|pair| call.cid(pair[0]) < call.cid(pair[1])),
        "in their keys' order"
    );
    let mut sorted = glyphs.to_vec();
    sorted.sort_unstable();
    let mut closure_faults = Variants::default();
    let mut closure_budget = Budget::new(limits);
    let closure = font.closure(&call.wanted(), &mut closure_budget, &mut closure_faults);
    let closure = closure.expect("the closure, within the subset's budget");
    assert!(closure.glyphs().eq(sorted.iter().copied()), "the closure's");
    assert!(asked.iter().all(|gid| sorted.binary_search(gid).is_ok()));
    assert_eq!(
        faults, &closure_faults,
        "the closure's faults, and no others"
    );

    // Read back: one font, of no fault the source's read didn't give, its
    // glyphs those written, each named or keyed as its source glyph or
    // the caller's CIDs say.
    let mut back_faults = Variants::default();
    let mut read_budget = Budget::default();
    let set = FontSet::read_with(bytes, font.caps(), &mut read_budget, &mut back_faults);
    let set = set.expect("the subset reads");
    assert_eq!(set.font_count(), 1);
    let back = set.font(0, &mut read_budget, &mut back_faults);
    let back = back.expect("its font reads");
    assert!(back_faults.within(read), "{back_faults:?}, of {read:?}");
    assert_eq!(back.glyph_count(), made.glyph_count());
    let by_cid = match keying {
        Keying::Source => None,
        Keying::Cid { collection, .. } => Some(collection),
    };
    assert_eq!(back.is_cid(), font.is_cid() || by_cid.is_some());
    assert_eq!(back.charstring_type(), 2);
    let charset = back.charset();
    for (new, &gid) in (0..=u16::MAX).zip(glyphs) {
        match (by_cid, font.is_cid()) {
            (Some(_), _) => assert_eq!(charset.cid(new), Some(call.cid(gid))),
            (None, true) => assert_eq!(charset.cid(new), font.charset().cid(gid)),
            (None, false) => assert_eq!(back.glyph_name(new), font.glyph_name(gid)),
        }
    }
    // Its Top DICT's entries the source's, where they were, but those a
    // subset writes for itself, a synthetic font's `SyntheticBase`, which
    // the font was read without, and keyed by CIDs, the keys a cache keys
    // glyphs by.
    let uids: &[D] = match by_cid {
        Some(_) => &[D::UniqueId, D::Xuid, D::UidBase],
        None => &[],
    };
    let left = [&[D::SyntheticBase], uids].concat();
    dict_kept(font.top_dict(), back.top_dict(), &left, "Top DICT");
    if let Some(collection) = by_cid {
        let ros = back.ros().expect("a CIDFont's ROS");
        assert_eq!(back.string(ros.registry), Some(collection.registry));
        assert_eq!(back.string(ros.ordering), Some(collection.ordering));
        assert_eq!(ros.supplement.integer(), Some(collection.supplement));
        assert!(back.encoding().is_none(), "a CIDFont's, with no encoding");
    }

    // The first glyphs' analyses and recordings, under what's left of the
    // work, up to the first either side's work refuses.
    let mut left = [SUBSET_WORK; 2];
    for (new, &gid) in (0..=u16::MAX).zip(glyphs).take(GLYPHS) {
        let source = recorded(font, gid, &mut left[0]);
        let written = recorded(&back, new, &mut left[1]);
        let (Some((source, heard)), Some((written, again))) = (source, written) else {
            break;
        };
        assert_eq!(written.gid(), new);
        assert_eq!(told(&written, None), told(&source, Some(glyphs)), "{gid}");
        assert_eq!(again, heard, "glyph {gid}'s recording");
        wrote.recorded += 1;
    }

    // Its subroutines: exactly the closure's, but a frozen Font DICT's
    // `return`s; each Font DICT's the source's of its glyphs.
    let frozen = closure.shared_global_subrs().next().is_some();
    let global: Vec<u16> = closure.global_subrs().collect();
    let globals = *back.global_subrs().index();
    subrs_held(Some(globals), &global, 0, false);
    wrote.subrs = wrote.subrs.max(globals.len());
    let mut fds: Vec<Option<u8>> = vec![None; back.fd_count()];
    for (new, &gid) in (0..=u16::MAX).zip(glyphs) {
        let (Some(of), Some(was)) = (back.fd_index(new), font.fd_index(gid)) else {
            panic!("glyph {gid}'s Font DICT");
        };
        let slot = &mut fds[usize::from(of)];
        assert!(slot.is_none_or(|fd| fd == was), "one source Font DICT");
        *slot = Some(was);
    }
    for (of, was) in fds.into_iter().enumerate() {
        let was = usize::from(was.expect("a Font DICT a glyph takes"));
        // Its Private DICT's entries the source's, and a CIDFont's Font
        // DICT's; a name-keyed font's one Font DICT keyed by CIDs holds its
        // Private alone.
        if let (Some(source), Some(written)) = (font.private(was), back.private(of)) {
            dict_kept(source.dict(), written.dict(), &[], "Private DICT");
        }
        match (font.font_dict(was), back.font_dict(of)) {
            (Some(source), Some(written)) => dict_kept(source, written, uids, "Font DICT"),
            (None, Some(written)) => {
                assert!(written.spans().all(|(operator, _)| operator == D::Private));
            }
            (_, None) => assert!(!back.is_cid(), "a CIDFont's Font DICT"),
        }
        let written = locals(&back, of);
        let source = locals(font, was).map_or(0, |index| index.len());
        let kept: Vec<u16> = closure.local_subrs(was).collect();
        subrs_held(written, &kept, source, frozen);
        wrote.subrs = wrote.subrs.max(written.map_or(0, |index| index.len()));
    }
    wrote.frozen += u64::from(frozen);
    closure.release(&mut closure_budget);
    assert_eq!(closure_budget.working_used(), 0);

    // Its own closure keeps all it has, but a frozen INDEX's `return`s, and
    // gives the source closure's faults, but those after an end.
    let all: Vec<u16> = (0..=u16::MAX).take(made.glyph_count()).collect();
    let mut own_faults = Variants::default();
    let mut own_budget = Budget::new(Limits::DEFAULT.with_work(SUBSET_WORK));
    match back.closure(&all, &mut own_budget, &mut own_faults) {
        Ok(own) => {
            assert_eq!(own.global_subrs().count(), globals.len(), "every global");
            for fd in 0..back.fd_count() {
                let count = locals(&back, fd).map_or(0, |index| index.len());
                assert!(frozen || own.local_subrs(fd).count() == count, "{fd}");
            }
            assert!(own_faults.within(&closure_faults), "{own_faults:?}");
            assert!(!own_faults.0.contains(&discriminant(&Fault::AfterEnd)));
            own.release(&mut own_budget);
        }
        Err(Error::Exhausted(_)) => {}
        Err(error) => panic!("{error:?}, the subset's own closure"),
    }

    // A name-keyed font's encoding: each code the subset gives a glyph, the
    // source gives it; and from a source read without a fault, each code
    // the source gives a glyph kept, the subset gives it.
    if let (Some(source), Some(written)) = (font.encoding(), back.encoding()) {
        for code in 0..=u8::MAX {
            if let Some(new) = written.gid(code) {
                let gid = glyphs.get(usize::from(new)).copied();
                assert_eq!(source.gid(code), gid, "code {code}");
            }
            let kept = source.gid(code).map(|gid| glyphs.binary_search(&gid));
            if read.0.is_empty()
                && let Some(Ok(new)) = kept
            {
                assert_eq!(written.gid(code), u16::try_from(new).ok(), "code {code}");
            }
        }
    }

    // Keyed by CIDs, its programs are the source's keying's subset's.
    if by_cid.is_some() {
        partner(call, glyphs, &back, wrote);
    }

    // Its own subset of all its glyphs is itself.
    let mut again = Vec::new();
    let limits_again = Limits::DEFAULT
        .with_work(SUBSET_WORK)
        .with_output(limits.output);
    let mut again_budget = Budget::new(limits_again);
    let twice = back.subset(&all[1..], Keying::Source, &mut again_budget, (), &mut again);
    match twice {
        Ok(twice) => {
            assert_eq!(again, bytes, "the subset of a subset");
            assert_eq!(twice.glyphs(), all);
            twice.release(&mut again_budget);
            wrote.again += 1;
        }
        Err(Error::Exhausted(Exhausted::Work { .. })) => {}
        Err(error) => panic!("{error:?}, the subset of a subset"),
    }

    // At the work, memory and output it took, written alike; one short of
    // each, refused, `out` as it was and nothing held.
    let used = budget.work_used();
    let peak = budget.working_peak();
    assert!(used > 0 && peak > HELD);
    let exact = limits.with_work(used).with_working(peak).with_output(size);
    let mut again = before.to_vec();
    let (alike, mut alike_budget, _) = call.make(keying, exact, &mut again);
    let alike = alike.expect("at the limits it took");
    assert_eq!(again, out, "at the limits it took");
    assert_eq!(alike.glyphs(), glyphs);
    alike.release(&mut alike_budget);
    assert_eq!(alike_budget.working_used(), HELD);
    let shorts = [
        exact.with_work(used - 1),
        exact.with_working(peak - 1),
        exact.with_output(size - 1),
    ];
    for (short, limits) in shorts.into_iter().enumerate() {
        let mut again = before.to_vec();
        let (made, short_budget, _) = call.make(keying, limits, &mut again);
        match (short, &made) {
            (0, Err(Error::Exhausted(Exhausted::Work { .. })))
            | (1, Err(Error::Exhausted(Exhausted::Working { .. }))) => {}
            (2, Err(Error::Exhausted(Exhausted::Output { bytes, limit }))) => {
                assert_eq!((*bytes, *limit), (size, size - 1), "the layout's size");
            }
            _ => panic!("{short}: {made:?}, one short"),
        }
        assert_eq!(again, before, "one short, out as it was");
        assert_eq!(short_budget.working_used(), HELD, "one short, nothing held");
    }
    wrote.held += 1;
    wrote.work = wrote.work.max(used);

    made.release(&mut budget);
    assert_eq!(budget.working_used(), HELD, "release gives it all back");
    wrote.written[place(keying)] += 1;
}

/// The entries a subset writes for itself: its structures' offsets, its
/// `ROS` and its `CIDCount`.
const OWN: [D; 9] = [
    D::Charset,
    D::Encoding,
    D::CharStrings,
    D::Private,
    D::FdArray,
    D::FdSelect,
    D::Subrs,
    D::Ros,
    D::CidCount,
];

/// Holds `written`, a subset's DICT, to `source`'s: each entry of the
/// source's but those `left`, a SID's (which a subset writes for its own
/// strings, or leaves out where it names none) and the subset's [`OWN`],
/// the same bytes, so a `FontMatrix`, a font's metrics and a Private DICT's
/// hints where they were; none of those `left`; and no entry the source
/// hasn't but the subset's own. At most 52 entries a DICT, its operators'.
fn dict_kept(source: &Dict<'_>, written: &Dict<'_>, left: &[D], what: &str) {
    for (operator, span) in source.spans() {
        let sid = matches!(operator.operands(), Operands::Sid | Operands::SidSidNumber);
        if left.contains(&operator) {
            assert!(
                find(written, operator).is_none(),
                "{what}: {operator:?} left"
            );
        } else if !sid && !OWN.contains(&operator) {
            let kept = find(written, operator);
            assert_eq!(kept, Some(span), "{what}: {operator:?}");
        }
    }
    for (operator, _) in written.spans() {
        let own = OWN.contains(&operator) || find(source, operator).is_some();
        assert!(own, "{what}: {operator:?} added");
    }
}

/// `dict`'s entry of `operator`, its bytes.
fn find<'a>(dict: &Dict<'a>, operator: D) -> Option<&'a [u8]> {
    (dict.spans()).find_map(|(o, span)| (o == operator).then_some(span))
}

/// The keying's place in [`Wrote::written`].
fn place(keying: Keying<'_>) -> usize {
    match keying {
        Keying::Cid {
            cids: Cids::Gid, ..
        } => 1,
        Keying::Cid { .. } => 2,
        _ => 0,
    }
}

/// Font DICT `fd`'s Local Subr INDEX in `font`, if it has one.
fn locals<'a>(font: &Font<'a>, fd: usize) -> Option<Index<'a>> {
    let private = font.private(fd)?;
    private.local_subrs().map(|subrs| *subrs.index())
}

/// An INDEX's objects, none where there's no INDEX.
fn objects(index: Option<Index<'_>>) -> impl Iterator<Item = &[u8]> {
    index.into_iter().flat_map(|index| index.iter())
}

/// Holds a subset's Subr INDEX, `written`, to the closure's `kept` of its
/// source's `source`: exactly as many as it keeps; or, where the closure
/// holds a shared global subroutine (`frozen`), the source's count, each
/// subroutine it doesn't keep a lone `return`.
fn subrs_held(written: Option<Index<'_>>, kept: &[u16], source: usize, frozen: bool) {
    let count = written.map_or(0, |index| index.len());
    if count == kept.len() {
        return;
    }
    assert!(frozen, "{count} subroutines, the closure's {}", kept.len());
    assert_eq!(count, source, "frozen, the source's count");
    let index = written.expect("subroutines");
    for (i, subr) in (0..=u16::MAX).zip(index.iter()) {
        if kept.binary_search(&i).is_err() {
            assert_eq!(subr, [11], "{i}, a lone return");
        }
    }
}

/// Glyph `gid`'s analysis of `font`, and its recording, under what's
/// `left` of the work, which is charged: `None` where it spends it.
fn recorded(font: &Font<'_>, gid: u16, left: &mut u64) -> Option<(Glyph, Vec<Heard>)> {
    let mut recording = Recording::default();
    let mut budget = Budget::new(Limits::DEFAULT.with_work(*left));
    let run = font.analyse(gid, &mut recording, &mut budget, &mut ());
    *left -= budget.work_used();
    match run {
        Ok(run) => Some((run.glyph, recording.heard)),
        Err(Error::Exhausted(_)) => None,
        Err(error) => panic!("glyph {gid}: {error:?}, in a closure kept"),
    }
}

/// What a glyph's analysis tells, its GID aside: its components by their
/// places among `glyphs`, where they're of a subset's source.
fn told(glyph: &Glyph, glyphs: Option<&[u16]>) -> impl PartialEq + Debug {
    let new = |gid: u16| match glyphs {
        Some(glyphs) => glyphs.iter().position(|&of| of == gid),
        None => Some(usize::from(gid)),
    };
    let components = glyph
        .components()
        .map(|c| (new(c.base), new(c.accent), c.adx, c.ady));
    (glyph.stems(), glyph.width(), components)
}

/// A subset keyed by CIDs, read back as `back`, of `glyphs`, holds the
/// programs the source's keying's subset of the same glyphs holds, where
/// that's written: each glyph's charstring and Font DICT, the Global
/// Subrs and each Font DICT's Local Subrs, byte for byte.
fn partner(call: &Call<'_, '_>, glyphs: &[u16], back: &Font<'_>, wrote: &mut Wrote) {
    let mut theirs = Vec::new();
    let (made, mut budget, _) = call.make(Keying::Source, call.limits, &mut theirs);
    let partner = match made {
        Ok(partner) => partner,
        Err(Error::Unkeyed { .. } | Error::TooLarge { .. } | Error::Exhausted(_)) => return,
        Err(error) => panic!("{error:?}, the source's keying's"),
    };
    let caps = call.font.caps();
    let mut read_budget = Budget::default();
    let set = FontSet::read_with(&theirs, caps, &mut read_budget, ());
    let set = set.expect("the source's keying's subset reads");
    let theirs = set.font(0, &mut read_budget, ()).expect("its font reads");
    let places = partner.glyphs();
    for (new, &gid) in (0..=u16::MAX).zip(glyphs) {
        let at = places.binary_search(&gid).expect("the same glyphs");
        let at = u16::try_from(at).expect("a GID");
        assert_eq!(back.charstring(new), theirs.charstring(at), "glyph {gid}");
        assert_eq!(back.fd_index(new), theirs.fd_index(at), "glyph {gid}");
    }
    let (ours, global) = (*back.global_subrs().index(), *theirs.global_subrs().index());
    assert!(ours.iter().eq(global.iter()), "the globals");
    assert_eq!(back.fd_count(), theirs.fd_count());
    for fd in 0..back.fd_count() {
        let (ours, theirs) = (locals(back, fd), locals(&theirs, fd));
        assert!(objects(ours).eq(objects(theirs)), "Font DICT {fd}'s locals");
    }
    partner.release(&mut budget);
    wrote.partners += 1;
}

/// A seed of [`subset`]'s: a head and a font.
///
/// Its `Debug` gives its bytes as their length, as every type of the crate's
/// that holds data does.
pub struct SubsetSeed {
    /// The keying its head chooses: `source`, `gid` or `map`.
    pub keying: &'static str,
    /// How its head has the rest read: `set`, `built` or `programs`.
    pub reading: &'static str,
    /// What it is.
    pub name: &'static str,
    /// Its bytes.
    pub data: Vec<u8>,
    /// Whether it's made to spend all the body's work, the input that
    /// sets [`SUBSET_WORK`].
    pub bound: bool,
}

impl core::fmt::Debug for SubsetSeed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SubsetSeed")
            .field("keying", &self.keying)
            .field("reading", &self.reading)
            .field("name", &self.name)
            .field("data_len", &self.data.len())
            .field("bound", &self.bound)
            .finish()
    }
}

impl SubsetSeed {
    /// Its file name's stem.
    #[must_use]
    pub fn stem(&self) -> alloc::string::String {
        alloc::format!("subset-{}-{}-{}", self.keying, self.reading, self.name)
    }
}

/// The keyings a seed's head chooses, by name, and the collection each
/// takes: the source's; by GIDs, `Adobe-Identity-0`; by a map,
/// `Adobe-Japan1-7`.
const KEYINGS: [(&str, u8, u8); 3] = [("source", 0, 0), ("gid", 1, 0), ("map", 2, 1)];

/// A head of zeros but how the rest is read, the keying and its
/// collection: so each cap and limit at its most and every glyph asked.
fn head(reading: Reading, (_, keying, collection): (&str, u8, u8)) -> Vec<u8> {
    let mut head = vec![0; HEAD];
    head[0] = match reading {
        Reading::Set => 0,
        Reading::Built => 1,
        Reading::Programs => 2,
        Reading::Multiplied => 3,
    };
    head[1] = keying;
    head[4] = collection;
    head
}

/// The seeds the subset body begins from, each at most 4,096 bytes: each
/// of the container's and the charstrings' seeds, as a font set, and each
/// of the programs body's, cut, behind a head of each keying; a built font
/// of each keying; refusals: a map's three, a glyph's program and a
/// subroutine its call's new number makes too long, too little output and
/// work, a cap on the
/// output; glyphs one, a run and drawn; collections drawn and of a string
/// the font has; bytes in `out` already; Subr INDEXes grown across each
/// edge of the bias and of a number's token; a font of 300 glyphs under
/// each keying; a name two glyphs share, under the Standard Encoding and
/// under one of the font's own; every code a glyph's; and inputs made to
/// spend all the body's work ([`SubsetSeed::bound`]).
#[must_use]
pub fn subset_seeds() -> Vec<SubsetSeed> {
    let mut out = Vec::new();
    let mut seed = |keying, reading, name, data: Vec<u8>, bound| {
        let reading = match reading {
            Reading::Set => "set",
            Reading::Built => "built",
            Reading::Programs => "programs",
            Reading::Multiplied => "multiplied",
        };
        out.push(SubsetSeed {
            keying,
            reading,
            name,
            data,
            bound,
        });
    };
    let sets = seeds();
    let programs = program_seeds();
    for keying in KEYINGS {
        for set in &sets {
            let data = [head(Reading::Set, keying), set.data.clone()].concat();
            seed(keying.0, Reading::Set, set.name, data, false);
        }
        for cut in &programs {
            let data = [head(Reading::Programs, keying), cut.data.clone()].concat();
            seed(keying.0, Reading::Programs, cut.name, data, false);
        }
        let shape = [head(Reading::Built, keying), vec![0xFF; 512]].concat();
        seed(keying.0, Reading::Built, "ff", shape, false);
    }

    let [source, gid, map] = KEYINGS;
    let of = |name: &str| {
        let cut = programs.iter().find(|cut| cut.name == name);
        cut.expect("a fixture").data.clone()
    };
    let calls = of("charstring-calls");
    let with = |reading, keying, changes: &[(usize, u8)], font: &[u8]| {
        let mut head = head(reading, keying);
        for &(at, byte) in changes {
            head[at] = byte;
        }
        [head, font.to_vec()].concat()
    };
    // A map's refusals: two glyphs of one CID, one short, and `.notdef`'s
    // not 0.
    for (name, kind) in [("twice", 5), ("short", 6), ("notdef", 7)] {
        let data = with(Reading::Programs, map, &[(1, 2 | kind << 2)], &calls);
        seed("map", Reading::Programs, name, data, false);
    }
    // A program whose call's number, written anew, is a byte longer, past
    // a charstring's cap.
    let caps: &[(usize, u8)] = &[(15, 1), (16, 48), (17, 96), (18, 10), (19, 8), (20, 32)];
    let longer_glyph = with(Reading::Set, source, caps, &longer(false));
    seed("source", Reading::Set, "too-long", longer_glyph, false);
    let longer_subr = with(Reading::Set, source, caps, &longer(true));
    seed("source", Reading::Set, "too-long-subr", longer_subr, false);
    // Too little output, a cap on it, and too little work.
    let font = of("charstring-hints");
    let short = with(Reading::Programs, source, &[(25, 0xFF), (26, 0xFF)], &font);
    seed("source", Reading::Programs, "output-short", short, false);
    let capped = with(Reading::Programs, gid, &[(15, 2), (22, 16)], &font);
    seed("gid", Reading::Programs, "output-capped", capped, false);
    let short = with(Reading::Programs, map, &[(23, 0xFF), (24, 0xF0)], &font);
    seed("map", Reading::Programs, "work-short", short, false);
    // One glyph, a run of two, and three drawn, past the last among them
    // now and then.
    for (name, kind, n) in [("one", 1, 0), ("run", 2, 1), ("drawn", 3, 2)] {
        let changes = [(27, kind), (28, n), (29, 0), (30, 3)];
        let data = with(Reading::Programs, source, &changes, &calls);
        seed("source", Reading::Programs, name, data, false);
    }
    // Collections drawn, a supplement widened, and of a string the font
    // has; and bytes in `out` before the subset.
    let drawn = [
        (4, 2 | 3 << 2 | 4 << 5),
        (5, b'A'),
        (9, b'B'),
        (13, 0x80),
        (15, 4),
    ];
    let data = with(Reading::Set, gid, &drawn, &sets[0].data);
    seed("gid", Reading::Set, "collection-drawn", data, false);
    let own = [(4, 3), (13, 1)];
    let data = with(Reading::Set, map, &own, &sets[0].data);
    seed("map", Reading::Set, "collection-own", data, false);
    let data = with(Reading::Programs, source, &[(0, 2 | 3 << 2)], &calls);
    seed("source", Reading::Programs, "before", data, false);

    // Subr INDEXes grown: local, of 1,239 subroutines (the bias 107's
    // last), 1,240 (1,131's first) and 3,286, whose last numbers take three
    // bytes; global, of 2,263, the first so; and a CIDFont's local.
    let one = |cid: bool| {
        let notdef = program(&[T::Op(O::Endchar)]);
        let mut programs = Programs::uncut(&[]);
        programs.cid = cid;
        programs.glyphs = vec![notdef];
        programs.cut()
    };
    let grown = [
        ("local-1239", 0_u16, false),
        ("local-1240", 1, false),
        ("local-3286", 2_047, false),
        ("global-2263", 0x8000 | 1_024, false),
        ("cid-local-2263", 1_024, true),
    ];
    for (name, chosen, cid) in grown {
        let font = [&chosen.to_be_bytes()[..], &one(cid)].concat();
        let data = [head(Reading::Multiplied, source), font].concat();
        seed("source", Reading::Multiplied, name, data, false);
    }
    // 300 glyphs, named by SIDs 1 to 299 in turn: a charset of format 2
    // under each keying, and mapped to CIDs from 8,713, a `CIDCount`
    // written where the font has none.
    let sids: Vec<u16> = (1..300).collect();
    let many = Built {
        charset: Some(fixture::charset_0(&sids)),
        charstrings: vec![vec![14]; 300],
        ..Built::default()
    };
    let many = many.build().data;
    for keying in KEYINGS {
        let changes: &[(usize, u8)] = match keying.0 {
            "map" => &[(1, 2 | 3 << 2)],
            _ => &[],
        };
        let data = with(Reading::Set, keying, changes, &many);
        seed(keying.0, Reading::Set, "glyphs-300", data, false);
    }
    // A name two glyphs share under the Standard Encoding, the second kept
    // alone, whose code would find the first: an encoding of its own; and
    // under an encoding of its own, the second's code a supplement, which
    // would find the first, left out.
    let shared = Built {
        charset: Some(fixture::charset_0(&[34, 34])),
        charstrings: vec![vec![14]; 3],
        ..Built::default()
    };
    let changes = [(27, 1), (29, 0), (30, 2)];
    let data = with(Reading::Set, source, &changes, &shared.build().data);
    seed("source", Reading::Set, "encoding-moved", data, false);
    let supplement = Built {
        charset: Some(fixture::charset_0(&[34, 1, 34])),
        encoding: Some(fixture::encoding_0(&[65, 65, 66])),
        charstrings: vec![vec![14]; 4],
        ..Built::default()
    };
    let supplement = supplement.build().data;
    let data = with(Reading::Set, source, &[], &supplement);
    seed("source", Reading::Set, "encoding-shared", data, false);
    // The same, glyphs 2 and 3 kept: the second's supplement written, its
    // name looked for among the glyphs before it.
    let changes = [(27, 2), (28, 1), (29, 0), (30, 2)];
    let data = with(Reading::Set, source, &changes, &supplement);
    seed("source", Reading::Set, "encoding-shared-later", data, false);
    // Every code, each a glyph's: 255 in a main table of format 0, codes
    // 255 to 1, and 0 a supplement for glyph 256, which format 1 can't hold
    // in 255 ranges; and in 200 ranges of format 1, descending, which the
    // subset writes as 255 in format 0 and a supplement, the smaller.
    let sids: Vec<u16> = (1..=257).collect();
    let every = |encoding: Vec<u8>| {
        let font = Built {
            charset: Some(fixture::charset_0(&sids)),
            encoding: Some(encoding),
            charstrings: vec![vec![14]; 258],
            ..Built::default()
        };
        with(Reading::Set, source, &[], &font.build().data)
    };
    let descending: Vec<u8> = (1..=255).rev().collect();
    let main = fixture::encoding_0(&descending);
    let each = every(fixture::supplemented(&main, &[(0, 256)]));
    seed("source", Reading::Set, "encoding-256-each", each, false);
    // One range of 57 codes, from 199, then 199 of one, 198 down to 0.
    let ranges: Vec<(u8, u8)> = [(199, 56)]
        .into_iter()
        .chain((0..199).rev().map(|c| (c, 0)))
        .collect();
    let ranged = every(fixture::encoding_1(&ranges));
    seed("source", Reading::Set, "encoding-256-ranges", ranged, false);

    // The bound: a DAG whose leaf computes, sized so that each glyph's run
    // takes nearly all of the work, under each keying; and one whose leaf
    // draws, which its summaries make cheap but a recording spends.
    for keying in KEYINGS {
        let data = [head(Reading::Programs, keying), nearly_all().cut()].concat();
        seed(keying.0, Reading::Programs, "bound-computing", data, true);
    }
    let data = [head(Reading::Programs, source), drawing_dag().cut()].concat();
    seed("source", Reading::Programs, "bound-drawing", data, true);
    out
}

/// A name-keyed font set of 218 glyphs under the ISOAdobe charset, whose
/// last glyph, of 8 bytes, calls local subroutine 0 once, and each glyph
/// from 1 to 216 the subroutine of its GID twice: so that 0, the least
/// called of 217, is renumbered last, 109, whose token is a byte longer
/// than its own, -107's, and the glyph 9 bytes, past a cap of 8. Where
/// `in_subr`, the last glyph calls subroutine 217 instead, which holds
/// those 8 bytes but for a `return` for the `endchar`, and is called once,
/// after 0 by its source's order: so 0 is renumbered 216th and the
/// subroutine is the 9 bytes.
fn longer(in_subr: bool) -> Vec<u8> {
    use T::{N, Op};
    let notdef = program(&[Op(O::Endchar)]);
    let mut glyphs = vec![notdef];
    for subr in 1..=216 {
        let number = N(subr - 107);
        let call = [number.clone(), Op(O::Callsubr)];
        let tokens = [&call[..], &call[..], &[Op(O::Endchar)]].concat();
        glyphs.push(program(&tokens));
    }
    let last = |end: O| {
        program(&[
            N(-107),
            Op(O::Callsubr),
            N(0),
            N(0),
            Op(O::Rmoveto),
            N(0),
            Op(O::Hmoveto),
            Op(end),
        ])
    };
    let mut local = vec![program(&[Op(O::Return)]); 217];
    if in_subr {
        glyphs.push(program(&[N(217 - 107), Op(O::Callsubr), Op(O::Endchar)]));
        local.push(last(O::Return));
    } else {
        glyphs.push(last(O::Endchar));
    }
    cs::font(glyphs, local, Vec::new()).build().data
}

/// A name-keyed font of levels of local subroutines, each calling the
/// next `calls` times, and the last's `leaf`; and `glyphs` glyphs after
/// `.notdef`, each moving, then calling each level of `called` its count of
/// times.
fn dag(
    name: &'static str,
    (levels, calls): (i32, usize),
    leaf: &[T],
    glyphs: usize,
    called: &[(i32, usize)],
) -> Programs {
    use T::{N, Op};
    let call = |level: i32| [N(level - 107), Op(O::Callsubr)];
    let subrs: Vec<Vec<u8>> = (0..=levels)
        .map(|level| match level == levels {
            true => program(leaf),
            false => {
                let calls = (0..calls).flat_map(|_| call(level + 1));
                program(&calls.chain([Op(O::Return)]).collect::<Vec<T>>())
            }
        })
        .collect();
    let calls = called
        .iter()
        .flat_map(|&(level, count)| (0..count).flat_map(move |_| call(level)));
    let moved = [N(0), N(0), Op(O::Rmoveto)].into_iter();
    let glyph: Vec<T> = moved.chain(calls).chain([Op(O::Endchar)]).collect();
    let notdef = program(&[Op(O::Endchar)]);
    Programs {
        name,
        cid: false,
        caps: [0; 5],
        glyphs: [vec![notdef], vec![program(&glyph); glyphs]].concat(),
        local: subrs,
        global: Vec::new(),
        clean: false,
        set_seed: false,
    }
}

/// A DAG whose leaf computes, so that no summary is taken: its glyph's
/// calls, of levels whose runs take 8^5, 8^4, ... runs of the leaf, are
/// counted out so that its run takes nearly all of [`SUBSET_WORK`].
fn nearly_all() -> Programs {
    use T::{N, Op};
    let leaf = [N(1), N(1), Op(O::Add), Op(O::Drop), Op(O::Return)];
    dag("computing", (5, 8), &leaf, 1, NEARLY_ALL)
}

/// [`nearly_all`]'s glyph's calls: each level's count.
const NEARLY_ALL: &[(i32, usize)] = &[(1, 2), (2, 7), (3, 2), (4, 5)];

/// A DAG whose leaf draws: its summaries make its closure cheap, and a
/// recording, which takes none, spends its work.
fn drawing_dag() -> Programs {
    use T::{N, Op};
    let leaf = [N(1), N(1), Op(O::Rlineto), Op(O::Return)];
    dag("drawing", (8, 8), &leaf, 3, &[(0, 1)])
}
