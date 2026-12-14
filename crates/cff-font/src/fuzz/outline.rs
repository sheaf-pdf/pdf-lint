//! What the outline fuzz body checks: a glyph's drawing of any bytes, read
//! as a font set's and cut into programs and built as a font, keeps its
//! promises, and a path told by it is told by the rules
//! [`Path`] gives; and the fixtures of drawings it begins from.

use alloc::vec;
use alloc::vec::Vec;
use core::mem::{Discriminant, discriminant};

use super::charstring::{Programs, chosen};
use super::{FONTS_WORK, HELD};
use crate::charstring::{Glyph, Heard, Operator as O, Recording};
use crate::fixture::charstring::{T, tokens};
use crate::limits::Caps;
use crate::{Budget, Error, Exhausted, Fault, Font, FontSet, Limits, Path, Place, Point, Refusal};
use crate::{Outlines, Reading, Sink, Structure};

/// The work the outline body gives the glyphs it draws of one font under
/// one caps, all of them together: each is drawn under what's left, and
/// those after the first it refuses are left, so that an input's time is
/// bounded however many glyphs it has and however much each costs. The
/// body draws two fonts, the input's as a font set and its programs' built,
/// each under two caps, and each glyph at most seven times over (through
/// three sinks, through the font's handle, at the work it took and one
/// unit short, and once by a listener that keeps what it hears), and once
/// more through the handle over the data with a byte changed, under this
/// work again; and each font read as PDFium reads one too, under each of
/// the two caps, each glyph at most seven times over (the same six and
/// once by the note's reading); so its work is at most sixty times this,
/// past the font set's and its fonts' reads.
///
/// It's set by the time an input made to spend it all takes in the
/// fuzzer's build, beside the charstring bodies the same target runs, whose
/// own worst is some 1.1 s
/// ([`CHARSTRINGS_WORK`](super::CHARSTRINGS_WORK)): a subroutine DAG whose
/// leaf computes, a glyph calling it refused at this work in every pass,
/// takes some 0.5 s in this body, read as a font set or cut as programs,
/// past the 0.6 s and 0.7 s of theirs; and one whose leaf draws, refused
/// the same, some 0.2 s.
pub const OUTLINES_WORK: u64 = 1 << 15;

/// How many glyphs of a font set's first font the body draws, from a GID
/// the input chooses.
const GLYPHS: usize = 64;

/// What the outline body reached: how many glyphs it drew whole, how many
/// of them are `seac`s, what their paths were told, how many were told a
/// coordinate wrapped, how many the analysis refuses for a call's number,
/// how many were held to what a listener heard of them; and each kind of
/// refusal it met, under the default caps and under the caps the input
/// chose.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Drew {
    /// Glyphs drawn without an error.
    pub glyphs: u64,
    /// Those whose `endchar` is a `seac`'s, drawn with their components.
    pub components: u64,
    /// The subpaths those glyphs were told, each a `move_to` and its
    /// `close`.
    pub subpaths: u64,
    /// The lines.
    pub lines: u64,
    /// The curves.
    pub curves: u64,
    /// The masks.
    pub masks: u64,
    /// Those told a coordinate wrapped ([`Fault::Coordinate`]).
    pub wrapped: u64,
    /// Those drawn that [`Font::glyph`] refuses for a call's number
    /// ([`Refusal::ComputedSubr`], [`Refusal::FractionalSubr`]).
    pub computed: u64,
    /// Those whose path was held, count for count, to what each operator a
    /// listener heard draws by its pattern.
    pub counted: u64,
    /// The drawings held to the same through the font's handle, whole or
    /// refused.
    pub kept: u64,
    /// Glyphs a handle drew whole over the data with a byte changed.
    pub changed: u64,
    /// Glyphs a handle found gone from the data, a byte or an offset of it
    /// changed ([`Error::Truncated`]).
    pub gone: u64,
    /// The drawings its work refused.
    pub exhausted: u64,
    /// Those of them refused short of the work, at a charge of more than
    /// the units left (a number of two bytes or more).
    pub short: u64,
    /// Glyphs drawn whole as PDFium draws, of a font read as PDFium reads
    /// one.
    pub pdfium: u64,
    /// Those of them the note's reading refuses, or draws another path of.
    pub parted: u64,
    /// Glyphs PDFium draws nothing of ([`Error::Undrawn`]).
    pub undrawn: u64,
    /// Each kind of refusal met under the default caps.
    pub refusals: Vec<Discriminant<Refusal>>,
    /// Each kind of refusal met under the caps the input chose.
    pub capped: Vec<Discriminant<Refusal>>,
}

impl Drew {
    /// What `self` and `other` reached, together.
    pub fn merge(&mut self, other: &Drew) {
        self.glyphs += other.glyphs;
        self.components += other.components;
        self.subpaths += other.subpaths;
        self.lines += other.lines;
        self.curves += other.curves;
        self.masks += other.masks;
        self.wrapped += other.wrapped;
        self.computed += other.computed;
        self.counted += other.counted;
        self.kept += other.kept;
        self.changed += other.changed;
        self.gone += other.gone;
        self.exhausted += other.exhausted;
        self.short += other.short;
        self.pdfium += other.pdfium;
        self.parted += other.parted;
        self.undrawn += other.undrawn;
        for (all, more) in [
            (&mut self.refusals, &other.refusals),
            (&mut self.capped, &other.capped),
        ] {
            for kind in more {
                if !all.contains(kind) {
                    all.push(*kind);
                }
            }
        }
    }

    /// Whether `why`'s kind was met, under the caps the input chose where
    /// `capped`.
    #[must_use]
    pub fn refused(&self, why: &Refusal, capped: bool) -> bool {
        let kinds = if capped { &self.capped } else { &self.refusals };
        kinds.contains(&discriminant(why))
    }
}

/// A path that holds what it's told to [`Path`]'s first three rules as
/// it's told, and keeps its counts and a hash of it all: a `move_to` only
/// where no subpath is open, a line, a curve and a `close` only where one
/// is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Checked {
    /// Whether a subpath is open.
    open: bool,
    /// The `move_to`s.
    moves: u64,
    /// The `line_to`s.
    lines: u64,
    /// The `curve_to`s.
    curves: u64,
    /// The `close`s.
    closes: u64,
    /// The masks.
    masks: u64,
    /// A hash of every call, its points and its bytes, in order: FNV-1a's
    /// steps from 0.
    hash: u64,
}

impl Checked {
    /// Takes a call into the hash: its `kind`, and its points.
    fn told(&mut self, kind: u8, points: &[Point]) {
        self.byte(kind);
        for point in points {
            for bits in [point.x.to_bits(), point.y.to_bits()] {
                for byte in bits.to_be_bytes() {
                    self.byte(byte);
                }
            }
        }
    }

    /// Takes a byte into the hash.
    fn byte(&mut self, byte: u8) {
        self.hash = (self.hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
    }

    /// The calls it was told.
    const fn calls(&self) -> u64 {
        self.moves + self.lines + self.curves + self.closes + self.masks
    }
}

impl Path for Checked {
    fn move_to(&mut self, to: Point) {
        assert!(!self.open, "a subpath begun in another");
        self.told(b'M', &[to]);
        self.open = true;
        self.moves += 1;
    }

    fn line_to(&mut self, to: Point) {
        assert!(self.open, "a line outside a subpath");
        self.told(b'L', &[to]);
        self.lines += 1;
    }

    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        assert!(self.open, "a curve outside a subpath");
        self.told(b'C', &[c1, c2, to]);
        self.curves += 1;
    }

    fn close(&mut self) {
        assert!(self.open, "a close with no subpath");
        self.told(b'Z', &[]);
        self.open = false;
        self.closes += 1;
    }

    fn hint_mask(&mut self, mask: &[u8]) {
        self.told(b'H', &[]);
        mask.iter().for_each(|&byte| self.byte(byte));
        self.masks += 1;
    }

    fn counter_mask(&mut self, mask: &[u8]) {
        self.told(b'K', &[]);
        mask.iter().for_each(|&byte| self.byte(byte));
        self.masks += 1;
    }
}

/// The lines and the curves a path operator given `count` arguments draws,
/// and whether it's a moveto that moves: [`Path`]'s fourth rule, each
/// operator's whole groups by its pattern (Technical Note #5177, §4.1),
/// written apart from the drawer's reading of the arguments.
fn whole(operator: O, count: usize) -> ([u64; 2], bool) {
    let n = count as u64;
    let segments = match operator {
        O::Rlineto => [n / 2, 0],
        O::Hlineto | O::Vlineto => [n, 0],
        O::Rrcurveto => [0, n / 6],
        // The first argument is apart where the count is one more than a
        // multiple of four, and four more are a curve either way.
        O::Hhcurveto | O::Vvcurveto | O::Hvcurveto | O::Vhcurveto => [0, n / 4],
        O::Rcurveline => [u64::from(n % 6 >= 2), n / 6],
        O::Rlinecurve if n >= 6 => [(n - 6) / 2, 1],
        O::Flex if n >= 13 => [0, 2],
        O::Hflex if n >= 7 => [0, 2],
        O::Hflex1 if n >= 9 => [0, 2],
        O::Flex1 if n >= 11 => [0, 2],
        _ => [0, 0],
    };
    let moves = match operator {
        O::Rmoveto => n >= 2,
        O::Hmoveto | O::Vmoveto => n >= 1,
        _ => false,
    };
    (segments, moves)
}

/// What a glyph's path is told by what a listener heard of its run, which
/// ended whole: the `move_to`s, each moveto that moves and each line or
/// curve drawn where no subpath is open; the lines and the curves, each
/// operator's whole groups ([`whole`]); the `close`s, one a `move_to`; and
/// the masks.
fn counted(heard: &[Heard]) -> [u64; 5] {
    let (mut moves, mut lines, mut curves, mut masks) = (0, 0, 0, 0);
    let mut open = false;
    for heard in heard {
        match heard {
            Heard::Operator(operator, arguments) => {
                let ([more_lines, more_curves], moved) = whole(*operator, arguments.len());
                if moved || (!open && more_lines + more_curves > 0) {
                    moves += 1;
                    open = true;
                }
                lines += more_lines;
                curves += more_curves;
            }
            Heard::Mask(..) => masks += 1,
        }
    }
    [moves, lines, curves, moves, masks]
}

/// Draws glyph `gid` of `font` with `faults`, on a budget of `limits`, as
/// [`drawing`] holds a drawing.
fn draw<S: Sink<Fault>>(
    font: &Font<'_>,
    gid: u16,
    limits: Limits,
    faults: S,
) -> (Result<Glyph, Error>, Checked, u64) {
    drawing(limits, |path, budget| {
        font.outline(gid, path, budget, faults)
    })
}

/// Draws glyph `gid` through `outlines` over `data` with `faults`, on a
/// budget of `limits`, as [`drawing`] holds a drawing.
fn draw_kept<S: Sink<Fault>>(
    outlines: &Outlines,
    data: &[u8],
    gid: u16,
    limits: Limits,
    faults: S,
) -> (Result<Glyph, Error>, Checked, u64) {
    drawing(limits, |path, budget| {
        outlines.draw(data, gid, path, budget, faults)
    })
}

/// A drawing, `draw`'s, on a budget of `limits` that holds [`HELD`] bytes
/// already: it holds no working memory, then or ever, and its path's calls
/// are no more than the work it charged ([`Path`]'s sixth rule). Gives the
/// glyph, what the path was told, and the work.
fn drawing(
    limits: Limits,
    draw: impl FnOnce(&mut Checked, &mut Budget) -> Result<Glyph, Error>,
) -> (Result<Glyph, Error>, Checked, u64) {
    let mut budget = Budget::new(limits);
    budget.charge_working(HELD).expect("the limits hold it");
    let mut path = Checked::default();
    let glyph = draw(&mut path, &mut budget);
    assert_eq!(budget.working_used(), HELD, "a drawing holds no memory");
    assert_eq!(budget.working_peak(), HELD, "a drawing takes no memory");
    let work = budget.work_used();
    assert!(work <= limits.work, "{work} units of {}", limits.work);
    assert!(
        path.calls() <= work,
        "{} calls on {work} units",
        path.calls()
    );
    // A glyph drawn whole has every subpath closed (the second rule).
    if glyph.is_ok() {
        assert!(!path.open, "a subpath left open");
        assert_eq!(path.moves, path.closes);
    }
    (glyph, path, work)
}

/// One of the body's passes over a font's glyphs: the font's data, its
/// handle, and whether the input chose the caps the font was read under.
#[derive(Clone, Copy)]
struct Pass<'a> {
    /// The data the font was read from.
    data: &'a [u8],
    /// The font's handle.
    outlines: &'a Outlines,
    /// Whether the input chose the caps; the default caps' pass is first.
    capped: bool,
    /// The font read to read each token of a charstring alone
    /// (`Caps::token_by_token`).
    alone: &'a Font<'a>,
}

/// What the body holds of glyph `gid`'s drawing in `pass`, under `work`,
/// giving the work it took, or `None` where `work` refused it: the same
/// glyph, the same path and the same work through each sink; faults no
/// more than the work, each placed with a glyph inside the data; the same
/// glyph or error, path, faults and work through the font's handle over
/// its data; the same of all four with each token of its programs read
/// alone, and the same analysis; at the work it took the same, and one unit
/// short refused; the glyph
/// [`Font::glyph`]'s where both give one, and its refusal the drawing's
/// but for a call's number; where a listener hears the glyph whole, the
/// path's counts what its operators draw by their patterns ([`counted`]),
/// its glyph, its faults and its work the listener's run's but for a
/// wrapped coordinate; and under the caps the input chose, the glyph and
/// the path the default caps' drew, where both drew it.
fn glyph(
    font: &Font<'_>,
    gid: u16,
    pass: Pass<'_>,
    work: u64,
    drawn: &mut Vec<(u16, Glyph, Checked)>,
    drew: &mut Drew,
) -> Option<u64> {
    let limits = Limits::DEFAULT.with_work(work);
    let (quiet, path, used) = draw(font, gid, limits, ());
    let mut first: Option<(Place, Fault)> = None;
    let one = draw(font, gid, limits, &mut first);
    assert_eq!(one, (quiet.clone(), path, used), "the sink moved it");
    let mut every: Vec<(Place, Fault)> = Vec::new();
    let all = draw(font, gid, limits, &mut every);
    assert_eq!(all, (quiet.clone(), path, used), "the sink moved it");
    assert_eq!(first, every.first().copied());
    assert!(every.len() as u64 <= used, "{} faults", every.len());
    // Through the font's handle, over its data: the same drawing.
    let mut kept: Vec<(Place, Fault)> = Vec::new();
    let again = draw_kept(pass.outlines, pass.data, gid, limits, &mut kept);
    assert_eq!(again, all, "the handle drew another");
    assert_eq!(kept, every, "the handle told other faults");
    drew.kept += 1;
    // A run of tokens read at once is each of them read alone.
    let mut alone: Vec<(Place, Fault)> = Vec::new();
    let slowly = draw(pass.alone, gid, limits, &mut alone);
    assert_eq!((&slowly, &alone), (&all, &every), "a run moved it");
    let analysed = |font: &Font<'_>| {
        let mut budget = Budget::new(limits);
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let glyph = font.glyph(gid, &mut budget, &mut faults);
        (glyph, faults, budget.work_used())
    };
    assert_eq!(analysed(font), analysed(pass.alone), "a run moved it");
    let wrapped = |&(_, fault): &(Place, Fault)| fault == Fault::Coordinate;
    let wraps = every.iter().filter(|fault| wrapped(fault)).count();
    for (place, fault) in &every {
        assert!(place.glyph.is_some(), "{place:?}");
        assert!(place.offset <= pass.data.len(), "{place:?}");
        if *fault == Fault::Coordinate {
            // The glyph's own, the last told, at its charstring's start.
            let start = font.charstrings().offset(usize::from(gid));
            assert_eq!(Some(place.offset), start);
            assert_eq!(place.structure, Structure::CharStringsIndex);
            assert_eq!(place.glyph, Some(gid));
        }
    }
    assert!(wraps <= 1, "{wraps} wraps told");
    if wraps == 1 {
        assert!(every.last().is_some_and(wrapped) && quiet.is_ok());
    }

    // At the work it took it draws the same, and one unit short it's
    // refused, having told no more than it told whole. One its work
    // refused is refused at the work it took by the same charge, which
    // names the limit it's given.
    let (exact, told, spent) = draw(font, gid, limits.with_work(used), ());
    assert_eq!((told, spent), (path, used));
    match (&quiet, &exact) {
        (Err(Error::Exhausted(before)), Err(Error::Exhausted(after))) => {
            let charge = |exhausted: &Exhausted| match *exhausted {
                Exhausted::Work {
                    used,
                    requested,
                    limit,
                } => (used, requested, limit),
                _ => panic!("{exhausted:?}"),
            };
            let (charged, requested, limit) = charge(before);
            assert_eq!((charged, limit), (used, work), "{before:?}");
            assert_eq!(charge(after), (used, requested, used));
            drew.short += u64::from(used < work);
        }
        _ => assert_eq!(exact, quiet),
    }
    if used > 0 {
        let (short, told, _) = draw(font, gid, limits.with_work(used - 1), ());
        assert!(
            matches!(short, Err(Error::Exhausted(Exhausted::Work { .. }))),
            "{short:?}"
        );
        assert!(told.calls() <= path.calls());
    }

    // The analysis of the same glyph, with its summaries, and a listener's
    // run of it, without them, as a drawing runs.
    let mut budget = Budget::new(limits);
    let analysed = font.glyph(gid, &mut budget, ());
    let computed = |error: &Error| {
        matches!(
            error,
            Error::Charstring {
                why: Refusal::ComputedSubr { .. } | Refusal::FractionalSubr,
                ..
            }
        )
    };
    match (&analysed, &quiet) {
        (Ok(analysed), Ok(glyph)) => assert_eq!(analysed, glyph),
        // What the analysis refuses a drawing refuses, where its work
        // reaches it, but a call's number.
        (Err(error @ Error::Charstring { .. }), _) if computed(error) => {
            drew.computed += u64::from(quiet.is_ok());
        }
        (Err(error @ Error::Charstring { .. }), drawn) => {
            let exhausted = matches!(drawn, Err(Error::Exhausted(_)));
            assert!(exhausted || drawn.as_ref() == Err(error), "{drawn:?}");
        }
        _ => {}
    }
    let mut recording = Recording::default();
    let mut budget = Budget::new(limits);
    let mut heard_faults: Vec<(Place, Fault)> = Vec::new();
    let heard = font.analyse(gid, &mut recording, &mut budget, &mut heard_faults);
    match &heard {
        Ok(run) if run.seac.is_none() => {
            every.retain(|fault| !wrapped(fault));
            match &quiet {
                Ok(glyph) => {
                    assert_eq!(*glyph, run.glyph);
                    assert_eq!(every, heard_faults);
                    assert_eq!(used, budget.work_used() + wraps as u64);
                    let [moves, lines, curves, closes, masks] = counted(&recording.heard);
                    let told = [path.moves, path.lines, path.curves, path.closes, path.masks];
                    assert_eq!(told, [moves, lines, curves, closes, masks]);
                    drew.counted += 1;
                }
                // The listener's run fits the work, and the fault's unit
                // doesn't.
                Err(error) => {
                    assert!(matches!(error, Error::Exhausted(Exhausted::Work { .. })));
                    assert_eq!(budget.work_used(), work, "{error:?}");
                }
            }
        }
        Ok(run) => {
            if let Ok(glyph) = &quiet {
                assert_eq!(*glyph, run.glyph);
            }
        }
        Err(error) if computed(error) => {}
        // A drawing meets what a listener's run meets, at the same work.
        Err(error) => {
            assert_eq!(quiet.as_ref(), Err(error));
            assert_eq!(every, heard_faults);
            assert_eq!(used, budget.work_used());
        }
    }

    match &quiet {
        Ok(glyph) => {
            assert_eq!(glyph.gid(), gid);
            drew.glyphs += 1;
            drew.components += u64::from(glyph.components().is_some());
            drew.subpaths += path.moves;
            drew.lines += path.lines;
            drew.curves += path.curves;
            drew.masks += path.masks;
            drew.wrapped += wraps as u64;
            // A cap only refuses: a glyph drawn under the input's caps is
            // the one the default caps drew, where they drew it.
            match pass.capped {
                false => drawn.push((gid, *glyph, path)),
                true => {
                    if let Some((_, before, told)) = drawn.iter().find(|(g, ..)| *g == gid) {
                        assert_eq!((before, told), (glyph, &path), "glyph {gid} capped");
                    }
                }
            }
        }
        Err(Error::Exhausted(_)) => {
            drew.exhausted += 1;
            return None;
        }
        Err(Error::Charstring {
            glyph, place, why, ..
        }) => {
            // The glyph's own, or a `seac`'s component's.
            assert_eq!(place.glyph, Some(*glyph));
            assert!(place.offset <= pass.data.len(), "{place:?}");
            let kinds = if pass.capped {
                &mut drew.capped
            } else {
                &mut drew.refusals
            };
            if !kinds.contains(&discriminant(why)) {
                kinds.push(discriminant(why));
            }
        }
        Err(Error::CharstringType { found }) => assert_eq!(*found, font.charstring_type()),
        Err(error) => panic!("{error:?}"),
    }
    Some(used)
}

/// What the body holds of the drawings of `gids` as PDFium draws them:
/// `font` is `strict`'s font read as PDFium reads one
/// ([`Reading::Pdfium`]), from `data`. Each glyph is drawn under what's
/// left of [`OUTLINES_WORK`], up to and with the first its work refuses:
/// it holds what [`drawing`] holds of any drawing (the path's first three
/// rules, each `move_to` closed where the glyph is drawn whole, the calls
/// no more than the work, no memory); the same glyph, path and work
/// whatever hears its faults, the faults no more than the work and each
/// placed with a glyph inside the data; the same through the font's
/// handle; the same with each token of its programs read alone, `alone`'s
/// drawing; at the work it took the same, and one unit short refused; its
/// error one such a drawing gives, a glyph PDFium draws nothing of
/// ([`Error::Undrawn`]), and the note's for a token its program's end cuts
/// ([`Refusal::Truncated`]) alone, which it reads; and the glyph's analysis
/// the same glyph or error, the same faults and the same work as
/// `strict`'s, as an analysis is the note's whatever the font's reading.
fn as_pdfium(
    font: &Font<'_>,
    strict: &Font<'_>,
    alone: &Font<'_>,
    gids: impl Iterator<Item = u16>,
    data: &[u8],
    drew: &mut Drew,
) {
    assert_eq!(font.reading(), Reading::Pdfium);
    let mut held = Budget::default();
    let outlines = font.outlines(&mut held);
    let outlines = outlines.expect("the default limits hold a handle");
    assert_eq!(outlines.reading(), Reading::Pdfium);
    let mut left = OUTLINES_WORK;
    for gid in gids {
        let limits = Limits::DEFAULT.with_work(left);
        let (quiet, path, used) = draw(font, gid, limits, ());
        let mut first: Option<(Place, Fault)> = None;
        let one = draw(font, gid, limits, &mut first);
        assert_eq!(one, (quiet.clone(), path, used), "the sink moved it");
        let mut every: Vec<(Place, Fault)> = Vec::new();
        let all = draw(font, gid, limits, &mut every);
        assert_eq!(all, (quiet.clone(), path, used), "the sink moved it");
        assert_eq!(first, every.first().copied());
        assert!(every.len() as u64 <= used, "{} faults", every.len());
        for (place, _) in &every {
            assert!(place.glyph.is_some(), "{place:?}");
            assert!(place.offset <= data.len(), "{place:?}");
        }
        let mut kept: Vec<(Place, Fault)> = Vec::new();
        let again = draw_kept(&outlines, data, gid, limits, &mut kept);
        assert_eq!(again, all, "the handle drew another");
        assert_eq!(kept, every, "the handle told other faults");
        // A run of tokens read at once is each of them read alone.
        let mut each: Vec<(Place, Fault)> = Vec::new();
        let slowly = draw(alone, gid, limits, &mut each);
        assert_eq!((&slowly, &each), (&all, &every), "a run moved it");

        let (exact, told, spent) = draw(font, gid, limits.with_work(used), ());
        assert_eq!((told, spent), (path, used));
        let exhausted = |drawn: &Result<Glyph, Error>| matches!(drawn, Err(Error::Exhausted(_)));
        assert!(exact == quiet || (exhausted(&exact) && exhausted(&quiet)));
        if used > 0 {
            let (short, told, _) = draw(font, gid, limits.with_work(used - 1), ());
            assert!(exhausted(&short), "{short:?}");
            assert!(told.calls() <= path.calls());
        }

        // The analysis is the note's under either reading.
        let analysed = |font: &Font<'_>| {
            let mut budget = Budget::new(limits);
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let glyph = font.glyph(gid, &mut budget, &mut faults);
            (glyph, faults, budget.work_used())
        };
        assert_eq!(analysed(font), analysed(strict), "the reading moved it");

        match &quiet {
            Ok(glyph) => {
                assert_eq!(glyph.gid(), gid);
                drew.pdfium += 1;
                let (noted, by_note, _) = draw(strict, gid, limits, ());
                drew.parted += u64::from(noted.is_err() || by_note != path);
            }
            Err(Error::Exhausted(_)) => {
                drew.exhausted += 1;
                break;
            }
            // The glyph's own, or a `seac`'s component's.
            Err(Error::Undrawn { glyph, place, .. }) => {
                assert_eq!(place.glyph, Some(*glyph));
                assert!(place.offset <= data.len(), "{place:?}");
                drew.undrawn += 1;
            }
            Err(Error::Charstring {
                glyph, place, why, ..
            }) => {
                assert_eq!(*why, Refusal::Truncated);
                assert_eq!(place.glyph, Some(*glyph));
            }
            Err(Error::CharstringType { found }) => assert_eq!(*found, font.charstring_type()),
            Err(error) => panic!("{error:?}"),
        }
        left -= used;
    }
    outlines.release(&mut held);
    assert_eq!(held.working_used(), 0, "a handle's memory given back");
}

/// The body's drawing of `gids` of `font`, read from `data` under the
/// caps the input chose where `capped`, each under what's left of
/// [`OUTLINES_WORK`], up to and with the first its work refuses; and of
/// the font's handle, which it makes, and holds to what the font says of
/// itself and to the memory it charges, given back whole: its drawings
/// over other data ([`other`]), `change` the input's choice of a byte.
/// `alone` is the font read to read each token of a charstring alone.
fn glyphs(
    (font, alone): (&Font<'_>, &Font<'_>),
    gids: impl Iterator<Item = u16> + Clone,
    data: &[u8],
    capped: bool,
    change: [u8; 3],
    drawn: &mut Vec<(u16, Glyph, Checked)>,
    drew: &mut Drew,
) {
    let mut held = Budget::default();
    let outlines = font.outlines(&mut held);
    let outlines = outlines.expect("the default limits hold a handle");
    assert_eq!(held.working_used(), outlines.held());
    assert_eq!(outlines.glyph_count(), font.glyph_count());
    assert_eq!(outlines.reading(), font.reading());
    assert_eq!(outlines.is_cid(), font.is_cid());
    let pass = Pass {
        data,
        outlines: &outlines,
        capped,
        alone,
    };
    let mut left = OUTLINES_WORK;
    for gid in gids.clone() {
        assert_eq!(outlines.fd_index(gid), font.fd_index(gid));
        match glyph(font, gid, pass, left, drawn, drew) {
            // Within what was left, as the budget holds it.
            Some(work) => left -= work,
            None => break,
        }
    }
    other(font, pass, gids, change, drew);
    outlines.release(&mut held);
    assert_eq!(held.working_used(), 0, "a handle's memory given back");
}

/// What the body holds of a handle's drawings over other data than its
/// font's, `pass`'s. Data a byte shorter is refused with nothing charged
/// or told ([`Error::OtherData`]). Over the data with the offset that ends
/// the first of `gids` set to the most its bytes say, that glyph is
/// [`Error::Truncated`] exactly where its bytes are gone from the data,
/// placed at its entry of the CharStrings INDEX. And over the data with
/// one byte changed, at a place and to a value the input chose
/// (`change`), each of `gids` is drawn under what's left of
/// [`OUTLINES_WORK`], up to and with the first its work refuses: none
/// panics, each holds what [`drawing`] holds of a drawing, its faults are
/// no more than its work and each placed with a glyph inside the data, and
/// its error is one a drawing gives, a glyph gone from the data
/// [`Error::Truncated`] and never a glyph drawn.
fn other(
    font: &Font<'_>,
    pass: Pass<'_>,
    gids: impl Iterator<Item = u16> + Clone,
    [high, low, value]: [u8; 3],
    drew: &mut Drew,
) {
    let (outlines, data) = (pass.outlines, pass.data);
    let Some((_, shorter)) = data.split_last() else {
        return;
    };
    let len = data.len();
    let mut budget = Budget::default();
    let mut path = Checked::default();
    let refused = outlines.draw(shorter, 0, &mut path, &mut budget, ());
    let expected = len;
    let found = len - 1;
    assert_eq!(refused, Err(Error::OtherData { expected, found }));
    assert_eq!((path, budget.work_used()), (Checked::default(), 0));

    let charstrings = font.charstrings();
    let gone = |gid: u16| {
        let place = Place::new(
            Structure::CharStringsIndex,
            charstrings.entry(usize::from(gid)),
        );
        Error::Truncated {
            place: place.with_glyph(gid),
        }
    };
    let limits = Limits::DEFAULT.with_work(OUTLINES_WORK);
    if let Some(gid) = gids.clone().next() {
        let mut cut = data.to_vec();
        let end = charstrings.entry(usize::from(gid) + 1);
        let size = usize::from(charstrings.offset_size());
        cut[end..end + size].fill(0xFF);
        let there = charstrings.place().over(&cut).get(usize::from(gid));
        let (glyph, path, work) = draw_kept(outlines, &cut, gid, limits, ());
        if there.is_none() && font.charstring_type() == 2 {
            assert_eq!((glyph, path.calls(), work), (Err(gone(gid)), 0, 1));
            drew.gone += 1;
        }
    }

    let mut changed = data.to_vec();
    changed[usize::from(u16::from_be_bytes([high, low])) % len] = value;
    let mut left = OUTLINES_WORK;
    for gid in gids {
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let limits = Limits::DEFAULT.with_work(left);
        let (glyph, _, work) = draw_kept(outlines, &changed, gid, limits, &mut faults);
        assert!(faults.len() as u64 <= work, "{} faults", faults.len());
        for (place, _) in &faults {
            assert!(place.glyph.is_some(), "{place:?}");
            assert!(place.offset <= len, "{place:?}");
        }
        let there = |gid: u16| {
            let index = charstrings.place().over(&changed);
            index.get(usize::from(gid)).is_some()
        };
        match glyph {
            Ok(glyph) => {
                assert_eq!(glyph.gid(), gid);
                assert!(there(gid), "glyph {gid} drawn of no bytes");
                drew.changed += 1;
            }
            Err(Error::Exhausted(_)) => break,
            // The glyph's own, or a `seac`'s component's.
            Err(Error::Truncated { place }) => {
                let glyph = place.glyph.expect("a glyph's");
                assert!(!there(glyph), "{place:?}");
                assert_eq!(Error::Truncated { place }, gone(glyph));
                drew.gone += 1;
            }
            Err(Error::Charstring { glyph, place, .. }) => {
                assert_eq!(place.glyph, Some(glyph));
                assert!(place.offset <= len, "{place:?}");
            }
            Err(Error::CharstringType { found }) => assert_eq!(found, font.charstring_type()),
            Err(error) => panic!("{error:?}"),
        }
        left -= work;
    }
}

/// A glyph's drawing of any bytes keeps its promises, and tells a path by
/// [`Path`]'s rules: the input read as a font set, its first font read
/// under [`FONTS_WORK`] and [`GLYPHS`] of its glyphs drawn, from a GID the
/// two bytes before the input's last five choose, as
/// [`charstrings`](super::charstrings) reads it; and the input cut into a
/// glyph's charstrings and subroutines and built as a font, every glyph
/// drawn, as [`programs`](super::programs) reads it; each under the
/// default caps and under caps the input chooses, each glyph under what's
/// left of [`OUTLINES_WORK`].
///
/// Of each drawing: it doesn't panic; every line and curve it tells lies
/// in a subpath, each `move_to` has its one `close` where the glyph is
/// drawn whole, and the calls are no more than the work charged; it
/// allocates no working memory; the same glyph, the same path and the same
/// work whatever hears its faults, the faults no more than the work and
/// each placed with a glyph inside the data, a wrapped coordinate told
/// once, last, at the glyph's charstring's start; at the work it took the
/// same, one unit short refused; with each token of its programs read
/// alone, which a run of them read at once is held to, the same drawing
/// and the same analysis, glyph or error, path, faults and work; the
/// glyph [`Font::glyph`]'s where both give one, and what the analysis
/// refuses refused but for a call's number; where the glyph is no
/// `seac`, its path's `move_to`s, lines, curves, `close`s and masks
/// counted what each operator draws by its pattern at the count it's
/// given, its faults and its work a listener's run's; and under the caps
/// the input chose, the glyph and the path the default caps drew, where
/// both drew it.
///
/// Of each font read as PDFium reads one, under the default caps and
/// under the caps the input chose, PDFium's two limits among them
/// ([`Reading::Pdfium`]): each glyph's drawing, as PDFium draws, keeps the
/// same promises of its path, its sinks, its handle, its work and its
/// memory; its error is a glyph PDFium draws nothing of
/// ([`Error::Undrawn`]), the note's error for none but a token its
/// program's end cuts, which it reads; and its analysis is the note's
/// reading's, glyph, faults and work.
///
/// Of each font's handle ([`Font::outlines`]): it says of the font what
/// the font says; it charges the memory it holds and gives it back; each
/// glyph drawn through it over the font's data is the font's drawing, the
/// same glyph or error, path, faults and work; data of another length is
/// refused; and over the data with a byte changed, at a place and to a
/// value the three bytes before those choose, each glyph is drawn or
/// refused as any drawing is, one whose bytes are gone from the data an
/// error and never a glyph. Gives what it reached.
#[must_use]
pub fn outlines(data: &[u8]) -> Drew {
    let mut drew = Drew::default();
    let back = |i: usize| match data.len().checked_sub(i) {
        Some(at) => data[at],
        None => 0,
    };
    let change = [back(9), back(8), back(10)];
    if FontSet::read(data, &mut Budget::default(), ()).is_ok() {
        let caps = chosen([back(1), back(2), back(3), back(4), back(5)]);
        let first = u16::from_be_bytes([back(7), back(6)]);
        let mut drawn = Vec::new();
        for (caps, capped) in [(Caps::DEFAULT, false), (caps, true)] {
            let set = FontSet::read_with(data, caps, &mut Budget::default(), ());
            let set = set.expect("the set read once");
            let mut budget = Budget::new(Limits::DEFAULT.with_work(FONTS_WORK));
            let Ok(font) = set.font(0, &mut budget, ()) else {
                continue;
            };
            // The same font, to read each token of a charstring alone.
            let each = caps.with_token_by_token();
            let each = FontSet::read_with(data, each, &mut Budget::default(), ());
            let each = each.expect("the set read once");
            let mut budget = Budget::new(Limits::DEFAULT.with_work(FONTS_WORK));
            let alone = each.font(0, &mut budget, ()).expect("the font read once");
            let count = font.glyph_count();
            let gids = (0..GLYPHS.min(count)).map(|k| (usize::from(first) + k) % count);
            let gids = gids.map(|gid| u16::try_from(gid).expect("a GID"));
            glyphs(
                (&font, &alone),
                gids.clone(),
                data,
                capped,
                change,
                &mut drawn,
                &mut drew,
            );
            // As PDFium draws, where the font reads that way too.
            let mut budget = Budget::new(Limits::DEFAULT.with_work(FONTS_WORK));
            let read = set.font_as(0, Reading::Pdfium, &mut budget, ());
            if let Ok(pdfium) = read {
                let mut budget = Budget::new(Limits::DEFAULT.with_work(FONTS_WORK));
                let alone = each.font_as(0, Reading::Pdfium, &mut budget, ());
                let alone = alone.expect("the font read once");
                as_pdfium(&pdfium, &font, &alone, gids, data, &mut drew);
            }
        }
    }
    let programs = Programs::uncut(data);
    let built = programs.font().build();
    let mut drawn = Vec::new();
    for (caps, capped) in [(Caps::DEFAULT, false), (chosen(programs.caps), true)] {
        let mut budget = Budget::default();
        let set = FontSet::read_with(&built.data, caps, &mut budget, ());
        let set = set.expect("a built font set reads");
        let font = set.font(0, &mut budget, ()).expect("a built font reads");
        let each = caps.with_token_by_token();
        let each = FontSet::read_with(&built.data, each, &mut budget, ());
        let each = each.expect("a built font set reads");
        let alone = each.font(0, &mut budget, ()).expect("a built font reads");
        let gids = (0..font.glyph_count()).map(|gid| u16::try_from(gid).expect("a GID"));
        let data = &built.data;
        glyphs(
            (&font, &alone),
            gids.clone(),
            data,
            capped,
            change,
            &mut drawn,
            &mut drew,
        );
        let read = set.font_as(0, Reading::Pdfium, &mut budget, ());
        let pdfium = read.expect("a built font reads");
        let alone = each.font_as(0, Reading::Pdfium, &mut budget, ());
        let alone = alone.expect("a built font reads");
        as_pdfium(&pdfium, &font, &alone, gids, data, &mut drew);
    }
    drew
}

/// The fixtures of drawings the bodies begin from, beside the charstring
/// fixtures, each at most 4,096 bytes in either form: a `seac` whose own
/// program draws before its `endchar`, its base with a width and eight
/// stems and its accent with a mask, and one that draws nothing itself;
/// each flex, `flex1` each way, and numbers with fractions; subroutines
/// that draw, called twice, a global one, and one that ends the glyph,
/// each clean; coordinates that wrap, a `seac`'s accent's offset among
/// them, which the analysis reads clean; a glyph of more calls than the
/// body's work runs, its numbers of five bytes, clean too, as the analysis
/// summarises them; each path operator at counts its pattern doesn't take
/// and that are read past; counts and hints the glyph is refused at; what
/// PDFium reads past where the note's reading refuses, and what PDFium
/// alone draws nothing of;
/// paths begun without a moveto, a moveto alone, and masks in and between
/// subpaths; and calls whose numbers are computed, with a fraction and
/// carried in, each subroutine drawing.
pub(super) fn fixtures() -> Vec<Programs> {
    /// The fixture `name` of the programs each text writes
    /// ([`tokens`]).
    fn fixture(name: &'static str, glyphs: &[&str], local: &[&str], global: &[&str]) -> Programs {
        fn programs(texts: &[&str]) -> Vec<Vec<T>> {
            texts.iter().map(|text| tokens(text)).collect()
        }
        fn borrowed(programs: &[Vec<T>]) -> Vec<&[T]> {
            programs.iter().map(Vec::as_slice).collect()
        }
        let (glyphs, local, global) = (programs(glyphs), programs(local), programs(global));
        let (glyphs, local, global) = (borrowed(&glyphs), borrowed(&local), borrowed(&global));
        Programs::new(name, &glyphs, &local, &global)
    }
    // Glyph `n` is the Standard Encoding's code 31 + `n`: `space`, 32, is
    // glyph 1, `exclam`, 33, glyph 2, and so on.
    vec![
        fixture(
            "outline-seac",
            &[
                "endchar",
                "77 5 6 rmoveto 9 hlineto 30 40 33 34 endchar",
                "11 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstem 100 200 rmoveto 10 vlineto \
                 endchar",
                "1 2 hstemhm hintmask #80 7 hmoveto -3 hlineto endchar",
                "-20 15 33 34 endchar",
            ],
            &[],
            &[],
        )
        .clean(),
        fixture(
            "outline-flexes",
            &[
                "endchar",
                "0 0 rmoveto 1 2 3 4 5 6 7 8 9 10 11 12 50 flex 10 20 30 40 50 60 70 hflex \
                 1 2 3 4 5 6 7 8 9 hflex1 endchar",
                "100 200 rmoveto 10 1 10 2 10 3 10 -1 10 -2 7 flex1 1 10 2 10 3 10 -1 10 -2 10 7 \
                 flex1 10 -10 0 0 0 0 0 0 0 0 7 flex1 endchar",
                "0.5 0.25 rmoveto 0.5 0.75 rlineto -1.5 hlineto 0.0000152587890625 vlineto \
                 1.5 2.5 3.25 4.75 5.125 6.875 rrcurveto 1 2 3 4 5 6 10 20 rcurveline \
                 10 20 -1 -2 1 2 3 4 5 6 rlinecurve endchar",
            ],
            &[],
            &[],
        )
        .clean(),
        fixture(
            "outline-calls",
            &[
                "endchar",
                "0 0 rmoveto -107 callsubr -107 callsubr -107 callgsubr -106 callsubr",
                "5 5 rmoveto -105 callsubr 9 vmoveto -107 callgsubr endchar",
            ],
            &[
                "5 hlineto return",
                "1 2 3 4 5 6 rrcurveto endchar",
                "7 vlineto -107 callsubr return",
            ],
            &["3 4 rlineto return"],
        )
        .clean(),
        // Glyph 1 spends whatever work it's given: 4,096 runs of a
        // subroutine of 15 bytes, each number of five, so that its work
        // ends short of the limit, at a charge of more than is left. The
        // analysis summarises the subroutines, and reads it clean.
        fixture(
            "outline-spent",
            &["endchar", "1 2 rmoveto -107 callsubr endchar"],
            &[
                "-106 callsubr -106 callsubr -106 callsubr -106 callsubr -106 callsubr \
                 -106 callsubr -106 callsubr -106 callsubr return",
                "-105 callsubr -105 callsubr -105 callsubr -105 callsubr -105 callsubr \
                 -105 callsubr -105 callsubr -105 callsubr return",
                "-104 callsubr -104 callsubr -104 callsubr -104 callsubr -104 callsubr \
                 -104 callsubr -104 callsubr -104 callsubr return",
                "-103 callsubr -103 callsubr -103 callsubr -103 callsubr -103 callsubr \
                 -103 callsubr -103 callsubr -103 callsubr return",
                "0.5 1.5 rlineto -0.5 hlineto return",
            ],
            &[],
        )
        .clean(),
        fixture(
            "outline-wrapped",
            &[
                "endchar",
                "32767 0 rmoveto 1 hlineto -2 hlineto 2 hlineto endchar",
                "0 0 rmoveto 0 0 32767 0 1 0 rrcurveto endchar",
                "20000 0 33 35 endchar",
                "20000 hmoveto 5 vlineto endchar",
                "32767 0 rmoveto -1 0 0 0 0 0 0 0 0 0 2 flex1 endchar",
                "0 0 rmoveto 1 32767 3 1 5 6 7 8 9 hflex1 endchar",
            ],
            &[],
            &[],
        )
        .clean(),
        fixture(
            "outline-counts",
            &[
                "endchar",
                "0 0 rmoveto rlineto 1 2 3 4 5 6 7 rrcurveto 10 20 30 40 1 2 hhcurveto \
             10 20 30 40 1 2 3 vvcurveto 10 20 30 40 1 2 hvcurveto 10 20 30 40 1 2 3 vhcurveto \
             1 2 3 4 rcurveline 1 2 3 4 5 6 7 8 9 rcurveline 1 2 3 4 5 6 rlinecurve endchar",
                "0 0 rmoveto 1 2 3 4 5 6 7 8 9 10 11 12 flex 1 2 3 4 5 6 7 8 9 10 hflex1 \
             1 2 3 4 5 6 7 8 9 10 11 12 flex1 10 20 30 40 50 60 70 80 hflex \
             1 2 3 4 5 6 7 8 9 10 11 12 13 14 flex endchar",
                "0 0 rmoveto 1 2 3 4 rmoveto 1 2 3 hmoveto 1 2 vmoveto 5 hlineto \
             6 hlineto hlineto 1 2 3 rrcurveto 10 20 30 vvcurveto 10 20 30 hvcurveto endchar",
            ],
            &[],
            &[],
        ),
        fixture(
            "outline-refused",
            &[
                "endchar",
                "0 0 rmoveto 7 hlineto 1 2 3 4 5 rlineto endchar",
                "0 0 rmoveto 7 hlineto 10 20 30 40 50 60 hflex endchar",
                "0 0 rmoveto 7 hlineto 1 rmoveto endchar",
                "0 0 rmoveto 7 hlineto 1 2 endchar",
                "0 0 rmoveto 7 hlineto 1 2 hstem 5 vlineto endchar",
                "1 2 hstemhm hintmask #80 3 hmoveto 3 4 hintmask #80 5 vlineto endchar",
                "0 0 rmoveto 1 2 3 4 5 6 7 rlinecurve endchar",
            ],
            &[],
            &[],
        ),
        // What PDFium reads past and the note's reading refuses, and what
        // PDFium alone draws nothing of.
        fixture(
            "outline-pdfium",
            &[
                "endchar",
                "0 0 rmoveto random 5 hlineto #0f 6 vlineto #0c26 7 hlineto endchar",
                "0 0 rmoveto 1 2 3 5 index rlineto 1 2 -1 1 roll rlineto -32768 neg hlineto \
             1 0 div vlineto 2 sqrt hlineto endchar",
                "0 0 rmoveto -107 callsubr 9 hlineto endchar",
                "0 0 rmoveto -107.0 callsubr endchar",
                "0 0 rmoveto 1 2 3 1.0 index rlineto endchar",
                "1 2 hstemhm 0 0 rmoveto hintmask",
                "1 2 hstemhm 0 0 rmoveto -106 callsubr 4 hlineto endchar",
            ],
            &["5 hlineto endchar return", "3 vlineto hintmask"],
            &[],
        ),
        // A `seac` of a code the Standard Encoding doesn't encode, which
        // PDFium draws glyph 0 for, and an `endchar` of six, a `seac` with
        // no width.
        fixture(
            "outline-pdfium-seac",
            &[
                "3 hmoveto 4 vlineto endchar",
                "5 hmoveto 6 vlineto endchar",
                "7 vmoveto 8 hlineto endchar",
                "0 0 33 0 endchar",
                "9 8 0 0 33 32 endchar",
            ],
            &[],
            &[],
        ),
        fixture(
            "outline-open",
            &[
                "endchar",
                "1 2 rlineto",
                "1 2 3 4 5 6 rrcurveto 7 hlineto 9 hmoveto endchar",
                "5 6 rmoveto",
                "1 2 hstemhm 3 4 vstemhm cntrmask #40 10 20 rmoveto hintmask #c0 5 hlineto \
             3 vmoveto hintmask #80 endchar",
                "hintmask 1 hlineto cntrmask 2 vlineto",
            ],
            &[],
            &[],
        ),
        fixture(
            "outline-computed",
            &[
                "endchar",
                "0 0 rmoveto -108 1 add callsubr endchar",
                "0 0 rmoveto -106.5 callsubr endchar",
                "0 0 rmoveto -106 -105 callsubr endchar",
                "0 0 rmoveto -107 dup callsubr callgsubr endchar",
            ],
            &["5 hlineto return", "7 vlineto return", "callsubr return"],
            &["3 4 rlineto return"],
        ),
    ]
}
