//! The Type 2 charstring machine (Technical Note #5177, §§3, 4): a glyph's
//! program and the subroutines it calls run on the argument stack, the
//! transient array and the call frames, each a fixed array of Appendix B's
//! size, so that nothing is allocated a token.
//!
//! It runs every operator: the hints, whose stems a mask's bytes are
//! counted by (§4.3); the calls, through the font's Subr INDEXes and their
//! bias (§4.7), each call's number the number written just before it, as a
//! subsetter that renumbers subroutines rewrites it there; `endchar` and
//! `return` (§§4.2, 4.7); §4.4-4.6's arithmetic, storage and conditional
//! operators; and the path operators, each held to its pattern of arguments
//! (§4.1) and to §3.1's organisation, the width taken from the first of Note
//! 4's operators; and `seac`'s `endchar` (Appendix C), its components found
//! by name. Each operator that clears the stack and each mask is told to
//! the run's [`Outline`], with its arguments or its bytes; and each call it
//! runs and each mask's width to its [`Marker`]. One unit of work a byte
//! read, one a call and one a fault, given or not, so that a run's faults
//! are no more than its work; the glyph's is charged by its caller.
//!
//! A run reads as the note has it, or, a drawing of a font read as PDFium
//! reads one, as PDFium runs a charstring where the two part ([`Mode`]):
//! what the note's reading refuses and PDFium reads past is then a fault,
//! and what PDFium draws nothing of is a refusal. Where PDFium cuts a
//! program's bytes otherwise than the note's reading would read past a
//! fault, that reading refuses, so that no analysis rests on bytes a
//! renderer reads another way.
//!
//! Most of a program is read a run of tokens at once, its numbers and the
//! operator after them (`Machine::tokens`), where neither the budget's
//! work nor a count PDFium's reading keeps can stop the run; every other
//! token is read alone (`Machine::token`), which reads those the same, so
//! that a glyph's run is one run however its tokens are read.
//!
//! A pure subroutine run (`summary`'s rule) is summarised when it returns,
//! and a call of the same subroutine from the same state takes its summary
//! for a unit of work and one a number it left, without running it again,
//! where the listener doesn't draw ([`Outline::GEOMETRY`]).

use super::closure::{Marker, Site};
use super::outline::Outline;
use super::programs::{Programs, Taken};
use super::summary::{Key, Summaries, Summary};
use super::token::{Halt, Last, Program, Token};
use super::{Components, Fixed, Glyph, Operator, SubrRef, Width};
use crate::dict::Number;
use crate::error::{Error, Refusal};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::font::Subrs;
use crate::limits::{
    ARGUMENT_STACK, Budget, CHARSTRING_BYTES, Caps, PDFIUM_OPERATIONS, PDFIUM_SUBR_DEPTH,
    STEM_HINTS, SUBR_DEPTH, TRANSIENT_ARRAY,
};

/// What [`Machine::token`] read.
enum Read {
    /// An operator, with where it is: to be run.
    Operator(Operator, usize),
    /// A number, pushed; a reserved operator PDFium reads past; or a
    /// subroutine's end, returned from: the run reads on.
    On,
    /// The end of the glyph's program, which has no `endchar`, at this
    /// offset.
    End(usize),
}

/// The most tokens [`Machine::tokens`] reads at once: the numbers a stack
/// holds, and an operator.
const RUN_TOKENS: u64 = ARGUMENT_STACK as u64 + 1;

/// The most bytes [`Machine::tokens`] reads at once: the longest number's
/// five (§3.2) for each of a stack's, and the escape's two (§3.3).
const RUN_BYTES: u64 = 5 * ARGUMENT_STACK as u64 + 2;

/// The frames a run has: the glyph's program and each call's above it, to
/// the deeper of the two readings' nesting, PDFium's 16.
const FRAMES: usize = PDFIUM_SUBR_DEPTH + 1;

// A run's arrays are on its caller's stack: none is past 4 KiB.
const _: () = {
    assert!(size_of::<[Frame<'static>; FRAMES]>() <= 4096);
    assert!(size_of::<[Fixed; ARGUMENT_STACK]>() <= 4096);
    assert!(size_of::<[Fixed; TRANSIENT_ARRAY]>() <= 4096);
};

/// A program running, the subroutine it is, where it's one, and what its
/// run has done that its summary needs.
#[derive(Clone, Copy)]
struct Frame<'f> {
    /// The program, read up to its next token.
    program: Program<'f>,
    /// The subroutine it is; `None` for the glyph's own.
    subr: Option<SubrRef>,
    /// What its run is summarised under, without the stems: a
    /// subroutine's.
    key: Key,
    /// The stack's length when it was entered.
    entry: usize,
    /// The stem hints declared when it was entered.
    stems: usize,
    /// Whether its run is pure so far: no arithmetic, storage or
    /// conditional operator, no width decided, and every run it made pure.
    pure: bool,
    /// Whether it met a hint or mask operator, itself or in a run it made.
    hinted: bool,
    /// Whether it cleared the stack, itself or in a run it made.
    cleared: bool,
    /// How deep its own calls nested, 0 where it made none.
    height: usize,
    /// Whether it met what a glyph whose stems are all declared is refused
    /// at ([`Seen::declared`]), itself or in a run it made: a stem hint
    /// operator, or a mask with two numbers or more before it.
    declares: bool,
    /// Whether it met a `hintmask` or a moveto, after which the stems are
    /// all declared, itself or in a run it made.
    settles: bool,
}

impl<'f> Frame<'f> {
    /// `program`, the subroutine `subr` or the glyph's own, entered with
    /// `entry` arguments on the stack and `stems` stem hints declared, its
    /// run summarised under `key`.
    #[inline]
    const fn new(
        program: Program<'f>,
        subr: Option<SubrRef>,
        key: Key,
        entry: usize,
        stems: usize,
    ) -> Frame<'f> {
        Frame {
            program,
            subr,
            key,
            entry,
            stems,
            pure: true,
            hinted: false,
            cleared: false,
            height: 0,
            declares: false,
            settles: false,
        }
    }
}

/// How a run reads its glyph: what it's run for. Between the analysis and
/// a drawing the one difference is which subroutine a call calls where its
/// number isn't written just before it (`Machine::call`); every other
/// operator, fault and refusal is the same, so a drawing's stems, masks and
/// width are the analysis's. A drawing as PDFium draws reads on where
/// PDFium does, and refuses where PDFium draws nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The analysis, [`Font::glyph`](crate::Font::glyph)'s, a closure's and
    /// a subset's: each call's number must be the number written just
    /// before it, a whole one, as a subsetter rewrites it there
    /// ([`Refusal::ComputedSubr`], [`Refusal::FractionalSubr`]).
    #[default]
    Analysis,
    /// A drawing, [`Font::outline`](crate::Font::outline)'s: it runs the
    /// program and rewrites nothing, so a call calls the subroutine the
    /// stack's top names however it came there, by its integer part, as
    /// `index`, `roll`, `put` and `get` take an operand's (§§4.4, 4.5). Its
    /// [`Marker`] is told such a call at a site of no bytes, so it's run
    /// with one that keeps no site.
    Drawing,
    /// A drawing of a font read as PDFium reads one
    /// ([`Reading::Pdfium`](crate::Reading::Pdfium), whose docs list each
    /// rule): never an analysis's, whatever the font's reading, as a subset
    /// keeps the note's tokens.
    Pdfium,
}

/// What a glyph's analysis gives: the [`Glyph`], where its `seac` is, and,
/// for the tests and the fuzz bodies, what it reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    /// The glyph.
    pub(crate) glyph: Glyph,
    /// Its `seac`, where its `endchar` is one.
    pub(crate) seac: Option<Seac>,
    /// The calls it made, local and global, a summary taken for one among
    /// them.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) calls: [u64; 2],
    /// The calls a summary was taken for.
    #[cfg(any(test, cff_font_fuzzing))]
    pub(crate) reused: u64,
}

/// A glyph's `seac`: its components, and where its `endchar` is, for a
/// refusal a closure makes of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Seac {
    /// The glyph.
    glyph: u16,
    /// Its components.
    pub(crate) components: Components,
    /// The subroutine its `endchar` is in, where it's in one.
    subr: Option<SubrRef>,
    /// Its `endchar`'s place.
    place: Place,
}

impl Seac {
    /// `why`, refused at the `endchar`: a closure's refusal of the
    /// components ([`Refusal::SeacNested`]), made with the glyph, the place
    /// and the subroutine, as [`Machine::refuse`] makes the run's.
    pub(crate) const fn refuse(&self, why: Refusal) -> Error {
        Error::Charstring {
            glyph: self.glyph,
            subr: self.subr,
            place: self.place,
            why,
        }
    }
}

/// What a run has read of §3.1's organisation: which classes of operator
/// it has run, as the faults of their order ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seen {
    /// A vertical stem operator, `vstem` or `vstemhm`.
    vertical: bool,
    /// A mask, `hintmask` or `cntrmask`.
    mask: bool,
    /// A moveto, `rmoveto`, `hmoveto` or `vmoveto`.
    moveto: bool,
    /// A path operator, a moveto among them.
    path: bool,
    /// A `hintmask` or a moveto, after which the stems are all declared as
    /// PDFium counts them: a stem hint operator declares none, and a
    /// mask's arguments are no implicit `vstem`s. No bit of
    /// [`Seen::bits`]: a summary says what its run needs of it and makes of
    /// it ([`Summary::declares`], [`Summary::settles`]).
    declared: bool,
}

impl Seen {
    /// Its four flags of §3.1's order as bits, from the lowest: `vertical`,
    /// `mask`, `moveto`, `path`.
    const fn bits(self) -> u8 {
        (self.vertical as u8)
            | ((self.mask as u8) << 1)
            | ((self.moveto as u8) << 2)
            | ((self.path as u8) << 3)
    }

    /// Whether the stems are all declared, as PDFium counts them: after the
    /// first `hintmask` or the first moveto.
    const fn declared(self) -> bool {
        self.declared
    }

    /// The flags `bits` gives ([`Seen::bits`]), its higher bits aside, with
    /// the stems `declared` or not.
    const fn from_bits(bits: u8, declared: bool) -> Seen {
        Seen {
            vertical: bits & 1 != 0,
            mask: bits & 2 != 0,
            moveto: bits & 4 != 0,
            path: bits & 8 != 0,
            declared,
        }
    }
}

/// The machine, running one glyph's charstring and its subroutines, telling
/// `O` what it runs and `M` its calls and masks, and keeping the summaries
/// of its pure runs, or taking them, in `'s`'s. It has no `Debug`: its
/// frames hold the data's bytes, and nothing prints it.
pub(crate) struct Machine<'f, 's, O: Outline, M: Marker> {
    /// The glyph.
    gid: u16,
    /// What it's run for.
    mode: Mode,
    /// The font's programs, which a `seac`'s components are found in.
    programs: Programs<'f>,
    /// Its Private DICT's index, whose Local Subrs its `callsubr`s call.
    fd: u8,
    /// Its Private DICT's Local Subrs, where it has them.
    local: Option<Subrs<'f>>,
    /// Its Private DICT's `defaultWidthX`, the width where the charstring
    /// gives none.
    default_width: Number,
    /// Its Private DICT's `nominalWidthX`, what a width the charstring gives
    /// is added to.
    nominal_width: Number,
    /// The set's Global Subrs, with the font's bias.
    global: Subrs<'f>,
    /// The caps, each the lesser of the font's and the constant.
    caps: Caps,
    /// The argument stack (§3), its first `len` elements.
    stack: [Fixed; ARGUMENT_STACK],
    /// How many arguments it holds.
    len: usize,
    /// Which of its elements are numbers written as integers, one of
    /// §3.2's four integer forms that no operator has made or copied since
    /// (`roll` moves one as it is), a bit each from the bottom: what PDFium
    /// asks of a subroutine's number, an element's or a `seac`'s code. The
    /// bits at its length and above say nothing: each is set as its number
    /// is pushed.
    written: u64,
    /// The numbers and operators run, which PDFium's reading counts.
    operations: u64,
    /// The transient array (§4.5).
    transient: [Fixed; TRANSIENT_ARRAY],
    /// Which of its elements a `put` stored, a bit each.
    stored: u32,
    /// The stem hints declared (§4.3).
    stems: usize,
    /// The width, once the first of Note 4's operators decided it (§4.1):
    /// the number it gave, or `None` where it gave none.
    width: Option<Option<Fixed>>,
    /// What the run has read of §3.1's organisation.
    seen: Seen,
    /// The listener.
    outline: O,
    /// The marker of the calls and masks.
    marker: M,
    /// The summaries of pure runs, this glyph's and those before it in the
    /// same call: read and kept only where `O` doesn't draw.
    summaries: &'s mut Summaries,
    /// The `seac` the glyph's `endchar` is, once it's run.
    seac: Option<Seac>,
    /// The programs running, the glyph's at 0, each call's above its caller.
    frames: [Frame<'f>; FRAMES],
    /// The running program's frame.
    depth: usize,
    /// The calls made, local and global.
    #[cfg(any(test, cff_font_fuzzing))]
    calls: [u64; 2],
    /// The calls a summary was taken for.
    #[cfg(any(test, cff_font_fuzzing))]
    reused: u64,
}

/// Whether `count` arguments, the width aside, are a count the stack-clearing
/// `operator`'s pattern takes (§§4.1-4.3): `rmoveto` 2; `hmoveto` and
/// `vmoveto` 1; `rlineto` 2k; `hlineto` and `vlineto` k; `rrcurveto` 6k;
/// `hhcurveto` and `vvcurveto` 4k or 4k+1; `hvcurveto` and `vhcurveto` 4+8k or
/// 5+8k, k from 0, or 8k or 8k+1; `rcurveline` 6k+2; `rlinecurve` 2k+6;
/// `hflex` 7, `flex` 13, `hflex1` 9 and `flex1` 11; a stem hint operator 2k;
/// a mask's implicit `vstem`s 2k, k from 0; and `endchar` 0, or 4, the
/// deprecated `seac`'s (Appendix C; of more, the last four are read as
/// its, with this count's fault); k from 1 where it isn't said.
#[inline]
const fn takes(operator: Operator, count: usize) -> bool {
    use Operator::*;
    let even = count.is_multiple_of(2);
    match operator {
        Rmoveto => count == 2,
        Hmoveto | Vmoveto => count == 1,
        Rlineto | Hstem | Vstem | Hstemhm | Vstemhm => count >= 2 && even,
        Hlineto | Vlineto => count >= 1,
        Rrcurveto => count >= 6 && count.is_multiple_of(6),
        Hhcurveto | Vvcurveto => count >= 4 && count % 4 <= 1,
        Hvcurveto | Vhcurveto => matches!(count % 8, 4 | 5) || (count >= 8 && count % 8 <= 1),
        Rcurveline => count >= 8 && count % 6 == 2,
        Rlinecurve => count >= 8 && even,
        Hflex => count == 7,
        Flex => count == 13,
        Hflex1 => count == 9,
        Flex1 => count == 11,
        Hintmask | Cntrmask => even,
        Endchar => count == 0 || count == 4,
        // No other operator clears the stack.
        _ => true,
    }
}

/// Whether `count` arguments on the stack, the width among them, are a
/// count PDFium, as of chromium/8152, draws nothing of the glyph at: fewer
/// than a moveto takes (`rmoveto` 2, `hmoveto` and `vmoveto` 1); an odd
/// count for `rlineto`; one for `hhcurveto`, `vvcurveto`, `hvcurveto` or
/// `vhcurveto`; no two after `rcurveline`'s curves of six; for `rlinecurve`
/// an odd count or one to five; a flex short of the arguments it draws by
/// (`flex` 12, `hflex` 7, `hflex1` 9, `flex1` 11); and two or three for
/// `endchar`, or left where a glyph's program ends without one. A run of
/// any reading refuses the glyph there ([`Refusal::Arguments`]).
#[inline]
const fn fails(operator: Operator, count: usize) -> bool {
    use Operator::*;
    let odd = !count.is_multiple_of(2);
    match operator {
        Rmoveto => count < 2,
        Hmoveto | Vmoveto => count < 1,
        Rlineto => odd,
        Hhcurveto | Vvcurveto | Hvcurveto | Vhcurveto => count == 1,
        Rcurveline => count % 6 < 2,
        Rlinecurve => odd || (count > 0 && count < 6),
        Flex => count < 12,
        Hflex => count < 7,
        Hflex1 => count < 9,
        Flex1 => count < 11,
        Endchar => count == 2 || count == 3,
        _ => false,
    }
}

/// The operators a path is drawn by (§4.1): they take their arguments and
/// clear the stack.
#[inline]
const fn is_path(operator: Operator) -> bool {
    use Operator::*;
    matches!(
        operator,
        Rmoveto
            | Hmoveto
            | Vmoveto
            | Rlineto
            | Hlineto
            | Vlineto
            | Rrcurveto
            | Hhcurveto
            | Hvcurveto
            | Rcurveline
            | Rlinecurve
            | Vhcurveto
            | Vvcurveto
            | Flex
            | Hflex
            | Hflex1
            | Flex1
    )
}

impl<'f, 's, O: Outline, M: Marker> Machine<'f, 's, O, M> {
    /// The machine for glyph `gid` of `programs`' font, which the caller
    /// has held to the font's glyph count, before its first token, telling
    /// `outline` what it runs and `marker` its calls and masks, with
    /// `summaries`, which the caller gives back.
    ///
    /// # Errors
    ///
    /// [`Error::Truncated`] where the glyph's charstring isn't in the data,
    /// as a handle's over other bytes than it was read from may not be
    /// ([`Programs::charstring`]): a font's is always there.
    pub(crate) fn new(
        programs: Programs<'f>,
        gid: u16,
        outline: O,
        marker: M,
        summaries: &'s mut Summaries,
    ) -> Result<Machine<'f, 's, O, M>, Error> {
        let fd = programs.fd(gid);
        let Taken {
            local,
            default_width,
            nominal_width,
        } = programs.taken(fd);
        let (bytes, start) = programs.charstring(gid)?;
        let caps = programs.caps();
        let program = Program::new(bytes, start, Structure::CharStringsIndex);
        let glyph = Frame::new(program, None, Key::default(), 0, 0);
        Ok(Machine {
            gid,
            mode: Mode::Analysis,
            programs,
            fd,
            local,
            default_width,
            nominal_width,
            global: programs.global(),
            caps: Caps {
                argument_stack: caps.argument_stack.min(ARGUMENT_STACK),
                stem_hints: caps.stem_hints.min(STEM_HINTS),
                subr_depth: caps.subr_depth.min(SUBR_DEPTH),
                charstring_bytes: caps.charstring_bytes.min(CHARSTRING_BYTES),
                transient_array: caps.transient_array.min(TRANSIENT_ARRAY),
                pdfium_subr_depth: caps.pdfium_subr_depth.min(PDFIUM_SUBR_DEPTH),
                pdfium_operations: caps.pdfium_operations.min(PDFIUM_OPERATIONS),
                ..caps
            },
            stack: [Fixed::ZERO; ARGUMENT_STACK],
            len: 0,
            written: 0,
            operations: 0,
            transient: [Fixed::ZERO; TRANSIENT_ARRAY],
            stored: 0,
            stems: 0,
            width: None,
            seen: Seen::default(),
            outline,
            marker,
            summaries,
            seac: None,
            frames: [glyph; FRAMES],
            depth: 0,
            #[cfg(any(test, cff_font_fuzzing))]
            calls: [0; 2],
            #[cfg(any(test, cff_font_fuzzing))]
            reused: 0,
        })
    }

    /// Has the machine run for `mode`, where [`Machine::new`]'s is the
    /// analysis's. It's set where it stands, as its run is made: a machine
    /// holds every program a glyph's calls may nest, too much to move.
    pub(crate) const fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Gives the machine Font DICT `fd`'s Local Subrs in place of its
    /// glyph's own: a `seac`'s component's, which PDFium runs with the
    /// `seac` glyph's.
    pub(crate) fn set_subrs_of(&mut self, fd: u8) {
        self.fd = fd;
        self.local = self.programs.taken(fd).local;
    }

    /// Whether the run reads as PDFium does.
    const fn pdfium(&self) -> bool {
        matches!(self.mode, Mode::Pdfium)
    }

    /// How deep the run's calls may nest: Appendix B's 10, or PDFium's 16
    /// where it reads as PDFium does.
    const fn depth_cap(&self) -> usize {
        match self.mode {
            Mode::Pdfium => self.caps.pdfium_subr_depth,
            Mode::Analysis | Mode::Drawing => self.caps.subr_depth,
        }
    }

    /// Runs the glyph's program to its end, giving its faults to `faults`:
    /// to `endchar`, at any depth, or to the end of its bytes, as if
    /// `endchar` were there ([`Fault::NoEnd`]), the stack its arguments,
    /// refused where an `endchar` of them is ([`Refusal::Arguments`]).
    pub(crate) fn run<S: Sink<Fault>>(
        &mut self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Run, Error> {
        if let Some(end) = self.execute(budget, faults)? {
            // The glyph's program ends as at `endchar`, the stack its
            // arguments: two or three of them, and PDFium draws nothing of
            // the glyph, as at an `endchar` that is written.
            self.counted(Operator::Endchar, end)?;
            self.endchar(end, budget, faults)?;
        }
        Ok(self.finish())
    }

    /// [`Machine::run`]'s running, which leaves the machine as the glyph's
    /// end left it: at its `endchar`, or where the glyph's program ends
    /// without one ([`Fault::NoEnd`]), whose offset it gives.
    fn execute<S: Sink<Fault>>(
        &mut self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Option<usize>, Error> {
        self.too_long(0, budget, faults)?;
        loop {
            // Most of a charstring's tokens are numbers and whole operators
            // the note names, read at once with nothing else to look for;
            // each other token, and each of these a count or the budget
            // stops, is read one at a time, which reads these the same.
            let (operator, at) = match self.tokens(budget) {
                Some(read) => read,
                None => match self.token(budget, faults)? {
                    Read::Operator(operator, at) => (operator, at),
                    Read::On => continue,
                    Read::End(end) => return Ok(Some(end)),
                },
            };
            if self.operator(operator, at, budget, faults)? {
                return Ok(None);
            }
        }
    }

    /// Reads the running program's next token, any there is, or its end:
    /// a number is pushed, and an operator given to be run; a program that
    /// ends without its last operator returns to its caller, or is the
    /// glyph's end ([`Fault::NoEnd`]).
    #[inline(never)]
    fn token<S: Sink<Fault>>(
        &mut self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Read, Error> {
        let program = &self.frames[self.depth].program;
        if program.is_done() {
            // A program that ends without its last operator: a
            // subroutine returns, and the glyph's ends as at `endchar`.
            let end = program.offset();
            let structure = program.structure();
            self.fault(self.place(structure, end), Fault::NoEnd, budget, faults)?;
            if self.depth == 0 {
                return Ok(Read::End(end));
            }
            self.returned(budget)?;
            return Ok(Read::On);
        }
        let at = program.offset();
        if self.pdfium() {
            // PDFium draws nothing of a glyph of 20,000,000 numbers and
            // operators, each one of them, through every call.
            self.operations += 1;
            if self.operations >= self.caps.pdfium_operations {
                return Err(self.refuse(at, Refusal::TooManyOperations));
            }
        }
        // PDFium reads a number or an escape its program's end cuts
        // short with a 0 for each byte missing.
        let cut = self.pdfium() && program.is_cut();
        if cut {
            let why = Refusal::Truncated;
            self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
        }
        let token = match self.frames[self.depth].program.next(cut, budget) {
            Err(Halt::Refused {
                why: why @ Refusal::Reserved { escaped, code },
                ..
            }) if self.pdfium() => {
                // PDFium reads past a reserved operator, and empties
                // the stack as at one that clears it, but at 12 16 and
                // 12 17, which leave it.
                self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
                if !(escaped && matches!(code, 16 | 17)) {
                    self.no_width();
                    self.clear();
                }
                return Ok(Read::On);
            }
            token => token.map_err(|halt| self.halted(halt))?,
        };
        match token {
            Token::Number(n) => {
                // §3.2's 255 form is five bytes, and each other an
                // integer's.
                let program = &self.frames[self.depth].program;
                let integer = !matches!(program.last(), Last::Number(_, 5));
                self.push(n, at)?;
                if integer {
                    self.written |= 1 << (self.len - 1);
                }
                Ok(Read::On)
            }
            Token::Operator(operator) => Ok(Read::Operator(operator, at)),
        }
    }

    /// Reads the run of numbers the running program has next, and the
    /// operator after them where it's whole and one the note names: most
    /// of a charstring's tokens, each read as [`Machine::token`] reads one
    /// alone, with the count PDFium's reading keeps, the token's bytes
    /// charged and a number's push. It reads nothing where the budget's
    /// work or that count might not have room for a whole run
    /// ([`RUN_BYTES`], [`RUN_TOKENS`]), and no token but these, nor a
    /// number the stack has no room for: all [`Machine::token`]'s to
    /// read, refuse or run. Gives the operator it read, where it read one,
    /// with where it is, to be run. Apart from the rest of the run, so
    /// that what it reads by stays at hand through a run of numbers.
    #[inline(never)]
    fn tokens(&mut self, budget: &mut Budget) -> Option<(Operator, usize)> {
        #[cfg(any(test, cff_font_fuzzing))]
        if self.caps.token_by_token {
            return None;
        }
        let pdfium = self.pdfium();
        if budget.work_remaining() < RUN_BYTES
            || pdfium && self.operations.saturating_add(RUN_TOKENS) >= self.caps.pdfium_operations
        {
            return None;
        }
        let len = self.len;
        let room = self.caps.argument_stack;
        let slots = self.stack.get_mut(len..room)?;
        let program = &mut self.frames[self.depth].program;
        let start = program.read();
        let (count, fives) = program.numbers(slots);
        // A number as its program writes it, an integer's form or not. The
        // bits at the stack's length and above say nothing: each is set as
        // its number is pushed.
        self.written = (self.written | u64::MAX << len) & !(fives << len);
        self.len = len + count;
        let operator = program.operator();
        if pdfium {
            self.operations += count as u64 + u64::from(operator.is_some());
        }
        // No more than a whole run's, which the budget has left.
        budget.charge_work_left((program.read() - start) as u64);
        operator
    }

    /// What the run gives at its end.
    fn finish(&self) -> Run {
        let width = match self.width {
            Some(Some(delta)) => Width::Stated {
                nominal: self.nominal_width,
                delta,
            },
            _ => Width::Default(self.default_width),
        };
        Run {
            glyph: Glyph {
                gid: self.gid,
                stems: self.stems,
                width,
                components: self.seac.map(|seac| seac.components),
            },
            seac: self.seac,
            #[cfg(any(test, cff_font_fuzzing))]
            calls: self.calls,
            #[cfg(any(test, cff_font_fuzzing))]
            reused: self.reused,
        }
    }

    /// Runs `operator`, read at `at`: whether it ends the
    /// glyph.
    fn operator<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<bool, Error> {
        use Operator::*;
        match operator {
            Hstem | Vstem | Hstemhm | Vstemhm => {
                // §3.1's order: the stems before any mask or path, the
                // horizontal ones before the vertical.
                self.frames[self.depth].hinted = true;
                self.frames[self.depth].declares = true;
                if self.seen.declared() {
                    // After the first `hintmask` or moveto PDFium counts no
                    // stem, so its masks keep their length, and it empties
                    // the stack: another cutting of the bytes after it than
                    // the note's count gives, so no other run reads on.
                    if !self.pdfium() {
                        return Err(self.refuse(at, Refusal::HintOrder { operator }));
                    }
                    let fault = Fault::HintOrder { operator };
                    self.fault(self.place_here(at), fault, budget, faults)?;
                    self.clear();
                    return Ok(false);
                }
                let horizontal = matches!(operator, Hstem | Hstemhm);
                let vertical_first = horizontal && self.seen.vertical;
                if self.seen.mask || self.seen.path || vertical_first {
                    let fault = Fault::HintOrder { operator };
                    self.fault(self.place_here(at), fault, budget, faults)?;
                }
                let first = self.width_of(operator);
                self.pattern(operator, first, at, budget, faults)?;
                self.declare(first, at)?;
                self.outline
                    .operator(operator, &self.stack[first..self.len]);
                self.seen.vertical |= !horizontal;
                self.clear();
            }
            Hintmask | Cntrmask => self.mask(operator, at, budget, faults)?,
            Callsubr | Callgsubr => self.call(operator, at, budget, faults)?,
            Return => {
                if self.depth == 0 {
                    return Err(self.refuse(at, Refusal::ReturnInGlyph));
                }
                self.after_end(self.depth, budget, faults)?;
                self.returned(budget)?;
            }
            Endchar => {
                // It ends the glyph from any depth (§4.2, Note 6): the bytes
                // after it never run; and after each call that led to it,
                // only the calling program's own last operator may be left.
                // PDFium draws nothing of a glyph whose `endchar` has two
                // or three arguments.
                self.counted(operator, at)?;
                self.endchar(at, budget, faults)?;
                self.after_end(self.depth, budget, faults)?;
                for depth in (0..self.depth).rev() {
                    match (self.after_call(depth), self.mode) {
                        (Ok(()), _) => {}
                        // PDFium ends the glyph there all the same.
                        (Err(Error::Charstring { place, why, .. }), Mode::Pdfium) => {
                            self.fault(place, Fault::ReadPast(why), budget, faults)?;
                        }
                        (Err(error), _) => return Err(error),
                    }
                }
                return Ok(true);
            }
            // A no-op that leaves the stack as it is (Appendix C). PDFium
            // empties the stack there, and takes no width after it.
            Dotsection => {
                if self.pdfium() {
                    if self.len > 0 {
                        let count = u8::try_from(self.len).unwrap_or(u8::MAX);
                        let fault = Fault::Arguments { operator, count };
                        self.fault(self.place_here(at), fault, budget, faults)?;
                    }
                    self.no_width();
                    self.clear();
                }
            }
            _ if is_path(operator) => self.path(operator, at, budget, faults)?,
            _ => {
                // A value of the run, not of the bytes: no summary.
                self.frames[self.depth].pure = false;
                self.arithmetic(operator, at, budget, faults)?;
            }
        }
        Ok(false)
    }

    /// Runs the mask operator at `at` (§4.3): the arguments before it are
    /// its implicit `vstem`s, at every mask, out of §3.1's order after a mask
    /// or a path; then its bytes, a bit a stem, none where there are no
    /// stems, and the bits past the stems zero.
    fn mask<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        self.frames[self.depth].hinted = true;
        let first = self.width_of(operator);
        self.frames[self.depth].declares |= self.len - first >= 2;
        if self.seen.declared() && self.len - first >= 2 {
            // After the first `hintmask` or moveto PDFium drops two or more
            // numbers before a mask and reads no byte of it, where the
            // note's count reads a longer mask: no other run reads on.
            if !self.pdfium() {
                return Err(self.refuse(at, Refusal::HintOrder { operator }));
            }
            let fault = Fault::HintOrder { operator };
            self.fault(self.place_here(at), fault, budget, faults)?;
            self.clear();
            self.seen.mask = true;
            self.outline.operator(operator, &[]);
            self.outline.mask(operator, &[]);
            return Ok(());
        }
        if self.len > first && (self.seen.mask || self.seen.path) {
            let fault = Fault::HintOrder { operator };
            self.fault(self.place_here(at), fault, budget, faults)?;
        }
        self.pattern(operator, first, at, budget, faults)?;
        self.declare(first, at)?;
        self.outline
            .operator(operator, &self.stack[first..self.len]);
        self.clear();
        self.seen.mask = true;
        if matches!(operator, Operator::Hintmask) {
            self.settle();
        }
        let count = self.stems.div_ceil(8);
        // The width its program's masks are read at, told before its bytes
        // are read.
        let subr = self.frames[self.depth].subr;
        (self.marker.mask(subr, count)).map_err(|why| self.refuse(at, why))?;
        let pdfium = self.pdfium();
        let program = &mut self.frames[self.depth].program;
        let mask = match program.mask(count, at, budget) {
            // PDFium reads a mask its program ends in as the bytes it has,
            // and the program ends there.
            Err(Halt::Refused { why, .. }) if pdfium => {
                let mask = program.take_rest();
                self.outline.mask(operator, mask);
                return self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults);
            }
            mask => mask.map_err(|halt| self.halted(halt))?,
        };
        let fault = match mask.last() {
            None => Some((at, Fault::MaskWithoutStems)),
            Some(&last) => {
                // The bits past the stems, the last byte's low ones.
                let unused = count * 8 - self.stems;
                let byte = self.frames[self.depth].program.offset() - 1;
                (u32::from(last) & ((1 << unused) - 1) != 0).then_some((byte, Fault::MaskBits))
            }
        };
        self.outline.mask(operator, mask);
        if let Some((at, fault)) = fault {
            self.fault(self.place_here(at), fault, budget, faults)?;
        }
        Ok(())
    }

    /// Runs the path operator at `at` (§4.1): a moveto may give the width,
    /// and any other is out of §3.1's order before the first moveto.
    fn path<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        use Operator::*;
        self.counted(operator, at)?;
        let moveto = matches!(operator, Rmoveto | Hmoveto | Vmoveto);
        let first = match (moveto, self.mode) {
            // PDFium takes a first moveto's width by its count over what
            // it moves by.
            (true, Mode::Pdfium) => {
                let need = if matches!(operator, Rmoveto) { 2 } else { 1 };
                self.width_where(self.len > need)
            }
            (true, _) => self.width_of(operator),
            // And no width after any operator that clears the stack.
            (false, Mode::Pdfium) => self.no_width(),
            (false, _) => 0,
        };
        if !moveto && !self.seen.moveto {
            self.fault(self.place_here(at), Fault::NoMoveto, budget, faults)?;
        }
        self.pattern(operator, first, at, budget, faults)?;
        self.outline
            .operator(operator, &self.stack[first..self.len]);
        self.seen.path = true;
        self.seen.moveto |= moveto;
        if moveto {
            self.settle();
        }
        self.clear();
        Ok(())
    }

    /// Runs `endchar`, at `at`, or as if at the end of a glyph's program
    /// that ends without it (§3.1): its arguments, 0, or 4 of the
    /// deprecated `seac`'s (Appendix C), the width aside, whose components
    /// it finds; or more, a count [`Machine::pattern`] faults, whose last
    /// four are taken for a `seac`'s, as other readers take them, so that a
    /// closure keeps the components they draw.
    fn endchar<S: Sink<Fault>>(
        &mut self,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        let first = match self.mode {
            // PDFium takes an `endchar`'s width where it has one argument,
            // or one and a `seac`'s four.
            Mode::Pdfium => self.width_where(matches!(self.len, 1 | 5)),
            Mode::Analysis | Mode::Drawing => self.width_of(Operator::Endchar),
        };
        self.pattern(Operator::Endchar, first, at, budget, faults)?;
        let arguments = &self.stack[first..self.len];
        self.outline.operator(Operator::Endchar, arguments);
        if let &[.., adx, ady, bchar, achar] = arguments {
            if self.pdfium() {
                if !(self.is_written(0) && self.is_written(1)) {
                    let operator = Operator::Endchar;
                    return Err(self.refuse(at, Refusal::Operand { operator }));
                }
                // A code the note gives no glyph and PDFium's table may: a
                // CIDFont's, told once, and one that isn't encoded.
                let base = self.programs.departs(bchar);
                let accent = (self.programs.departs(achar))
                    .filter(|why| !matches!(why, Refusal::SeacInCidFont));
                for why in [base, accent].into_iter().flatten() {
                    self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
                }
            }
            let components = Components {
                base: self.component(bchar, at)?,
                accent: self.component(achar, at)?,
                adx,
                ady,
            };
            let frame = &self.frames[self.depth];
            self.seac = Some(Seac {
                glyph: self.gid,
                components,
                subr: frame.subr,
                place: self.place(frame.program.structure(), at),
            });
        }
        self.clear();
        Ok(())
    }

    /// The glyph a `seac`'s `code`, at `at`, names (Appendix C)
    /// ([`Programs::component`]). As the note has it, the Standard Encoding
    /// gives the code's name, a SID, and the font's charset its glyph:
    /// refused in a CIDFont, whose glyphs have no names; for a code that
    /// isn't an integer the Standard Encoding encodes; and for a name the
    /// charset gives no glyph. A drawing as PDFium draws finds it by that
    /// reading's table, and refuses a code that names none there.
    fn component(&self, code: Fixed, at: usize) -> Result<u16, Error> {
        let component = self.programs.component(code, self.pdfium());
        component.map_err(|why| self.refuse(at, why))
    }

    /// Where the stack-clearing `operator`, one of Note 4's (§4.1), finds
    /// its first argument: 1 where it's the first of them the run meets and
    /// is given the width, one more argument than its pattern takes, by
    /// parity (an even count for `hmoveto` and `vmoveto`, which take one,
    /// and an odd one for every other); 0 otherwise. The first decides the
    /// width, given or not, once.
    fn width_of(&mut self, operator: Operator) -> usize {
        if self.width.is_some() {
            return 0;
        }
        let given = match operator {
            Operator::Hmoveto | Operator::Vmoveto => self.len >= 2 && self.len.is_multiple_of(2),
            _ => !self.len.is_multiple_of(2),
        };
        self.width = Some(given.then(|| self.stack[0]));
        // A run that decides the width reads a number it may not have
        // written: no summary.
        self.frames[self.depth].pure = false;
        usize::from(given)
    }

    /// Where an operator that may give the width finds its first argument,
    /// as PDFium decides it: 1 where it's the first operator that clears
    /// the stack and `given`, its count one PDFium takes a width of; 0
    /// otherwise. The first decides the width, once.
    fn width_where(&mut self, given: bool) -> usize {
        if self.width.is_some() {
            return 0;
        }
        self.width = Some(given.then(|| self.stack[0]));
        self.frames[self.depth].pure = false;
        usize::from(given)
    }

    /// Decides that the charstring gives no width, where none is decided:
    /// PDFium's reading at an operator that clears the stack and takes no
    /// width. Gives 0, where its arguments begin.
    fn no_width(&mut self) -> usize {
        self.width_where(false)
    }

    /// [`Refusal::Arguments`] at `at` where `operator` has a count of
    /// arguments on the stack PDFium draws nothing of the glyph at
    /// ([`fails`]).
    fn counted(&self, operator: Operator, at: usize) -> Result<(), Error> {
        if !fails(operator, self.len) {
            return Ok(());
        }
        // The stack holds 48 at the most.
        let count = u8::try_from(self.len).unwrap_or(u8::MAX);
        Err(self.refuse(at, Refusal::Arguments { operator, count }))
    }

    /// [`Fault::Arguments`] at `at` where the stack-clearing `operator`'s
    /// arguments, from `first`, are a count its pattern doesn't take.
    fn pattern<S: Sink<Fault>>(
        &self,
        operator: Operator,
        first: usize,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        let count = self.len - first;
        if takes(operator, count) {
            return Ok(());
        }
        // The stack holds 48 at the most.
        let count = u8::try_from(count).unwrap_or(u8::MAX);
        let fault = Fault::Arguments { operator, count };
        self.fault(self.place_here(at), fault, budget, faults)
    }

    /// Runs one of §4.4-4.6's operators, read at `at`.
    fn arithmetic<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        use Operator::*;
        let flag = |b: bool| if b { Fixed::ONE } else { Fixed::ZERO };
        let pdfium = self.pdfium();
        match operator {
            Abs | Neg | Not | Sqrt | Drop | Dup | Get => self.arguments(operator, at, 1)?,
            Add | Sub | Mul | Div | And | Or | Eq | Exch | Put | Index | Roll => {
                self.arguments(operator, at, 2)?;
            }
            Ifelse => self.arguments(operator, at, 4)?,
            _ => {}
        }
        // PDFium draws nothing of a glyph that gives one of these a number
        // that isn't written as an integer: `index`'s, `roll`'s two, and
        // `put`'s and `get`'s element.
        let operands = match operator {
            Index | Put | Get => 1,
            Roll => 2,
            _ => 0,
        };
        if pdfium && !(0..operands).all(|i| self.is_written(i)) {
            return Err(self.refuse(at, Refusal::Operand { operator }));
        }
        match operator {
            // The least number's size and negation are past the most: they
            // wrap, and PDFium holds them at the most.
            Abs => {
                let a = self.pop();
                let size = if pdfium {
                    a.saturating_abs()
                } else {
                    a.wrapping_abs()
                };
                self.push(size, at)?;
            }
            Neg => {
                let a = self.pop();
                let negated = if pdfium {
                    a.saturating_neg()
                } else {
                    a.wrapping_neg()
                };
                self.push(negated, at)?;
            }
            Not => {
                let a = self.pop();
                self.push(flag(!a.is_nonzero()), at)?;
            }
            Sqrt => {
                let a = self.pop();
                // The exact root cut down, and to the nearest for PDFium.
                let root = if pdfium {
                    a.nearest_sqrt()
                } else {
                    a.checked_sqrt()
                };
                let root = match root {
                    Some(root) => root,
                    None => {
                        self.fault(self.place_here(at), Fault::NegativeSqrt, budget, faults)?;
                        Fixed::ZERO
                    }
                };
                self.push(root, at)?;
            }
            Drop => {
                self.pop();
            }
            // Taken and left twice, as PDFium's is: neither is then a
            // number as written.
            Dup => {
                let a = self.pop();
                self.push(a, at)?;
                self.push(a, at)?;
            }
            Add | Sub | Mul | Div | And | Or | Eq => {
                let b = self.pop();
                let a = self.pop();
                let result = match operator {
                    Add => a.wrapping_add(b),
                    Sub => a.wrapping_sub(b),
                    Mul => a.wrapping_mul(b),
                    Div => match a.checked_div(b) {
                        Some(quotient) => quotient,
                        None => {
                            let place = self.place_here(at);
                            self.fault(place, Fault::DivideByZero, budget, faults)?;
                            // PDFium's is the most a number is, or the
                            // least but one unit for a dividend below 0.
                            match (pdfium, a < Fixed::ZERO) {
                                (false, _) => Fixed::ZERO,
                                (true, false) => Fixed::from_bits(i32::MAX),
                                (true, true) => Fixed::from_bits(-i32::MAX),
                            }
                        }
                    },
                    And => flag(a.is_nonzero() && b.is_nonzero()),
                    Or => flag(a.is_nonzero() || b.is_nonzero()),
                    _ => flag(a == b),
                };
                self.push(result, at)?;
            }
            Exch => {
                let (b, a) = (self.pop(), self.pop());
                self.push(b, at)?;
                self.push(a, at)?;
            }
            Ifelse => {
                let v2 = self.pop();
                let v1 = self.pop();
                let s2 = self.pop();
                let s1 = self.pop();
                self.push(if v1 <= v2 { s1 } else { s2 }, at)?;
            }
            // A number above 0 and no more than 1, the interpreter's own
            // (§4.4): PDFium's differs from run to run, and the one read
            // here is always 1.
            Random => {
                let why = Refusal::Random;
                if !pdfium {
                    return Err(self.refuse(at, why));
                }
                self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
                self.push(Fixed::ONE, at)?;
            }
            Index => {
                // A negative element is the top (§4.4).
                let i = self.pop().trunc();
                let mut element = usize::try_from(i).unwrap_or(0);
                if element >= self.len {
                    let why = Refusal::OutOfRange { operator };
                    if !pdfium {
                        return Err(self.refuse(at, why));
                    }
                    // PDFium takes the bottom for an element below it.
                    self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
                    element = self.len - 1;
                }
                let a = self.top(element);
                self.push(a, at)?;
            }
            Roll => {
                let j = self.pop().trunc();
                let n = self.pop().trunc();
                let why = Refusal::OutOfRange { operator };
                let count = match usize::try_from(n) {
                    Ok(count) if count <= self.len => count,
                    // PDFium rolls nothing for a count below 0.
                    Err(_) if pdfium => {
                        self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
                        0
                    }
                    _ => return Err(self.refuse(at, why)),
                };
                if count > 0 {
                    // Positive J moves the elements up, toward the top.
                    let shift = j.rem_euclid(n) as usize;
                    let base = self.len - count;
                    self.stack[base..self.len].rotate_right(shift);
                    // A number it moves is as written where it was: PDFium
                    // takes a rolled number as it takes one in its place.
                    let all = (1_u64 << count) - 1;
                    let were = self.written >> base & all;
                    let are = (were << shift | were >> (count - shift)) & all;
                    self.written = self.written & !(all << base) | are << base;
                }
            }
            Put => {
                let i = self.pop().trunc();
                let value = self.pop();
                match self.element(i, at) {
                    Ok(element) => {
                        self.transient[element] = value;
                        self.stored |= 1 << element;
                    }
                    // PDFium stores nothing outside the array, and reads
                    // on.
                    Err(Error::Charstring { why, .. }) if pdfium => {
                        self.fault(self.place_here(at), Fault::ReadPast(why), budget, faults)?;
                    }
                    Err(error) => return Err(error),
                }
            }
            Get => {
                let i = self.pop().trunc();
                let element = match self.element(i, at) {
                    Ok(element) => element,
                    // PDFium leaves nothing for an element outside the
                    // array, and reads on.
                    Err(Error::Charstring { why, .. }) if pdfium => {
                        let place = self.place_here(at);
                        return self.fault(place, Fault::ReadPast(why), budget, faults);
                    }
                    Err(error) => return Err(error),
                };
                let value = match self.stored & (1 << element) {
                    0 => {
                        let place = self.place_here(at);
                        self.fault(place, Fault::TransientUnset, budget, faults)?;
                        Fixed::ZERO
                    }
                    _ => self.transient[element],
                };
                self.push(value, at)?;
            }
            // Every operator but §4.4-4.6's was run by the caller.
            _ => {}
        }
        Ok(())
    }

    /// The transient array's element `i`, for `put` or `get` at `at`:
    /// [`Refusal::TransientIndex`] outside it, which PDFium reads past.
    fn element(&self, i: i32, at: usize) -> Result<usize, Error> {
        match usize::try_from(i) {
            Ok(element) if element < self.caps.transient_array => Ok(element),
            _ => Err(self.refuse(at, Refusal::TransientIndex { index: i })),
        }
    }

    /// A call at `at`: its number the number written just
    /// before it, refused otherwise by an analysis, and for a drawing the
    /// stack's top ([`Mode`]); the subroutine its number and the
    /// bias name, refused where none; no deeper than the cap; a unit of
    /// work; its summary taken where one is kept ([`Machine::reuse`]), or
    /// else the subroutine run, no longer than the cap, refused at its first
    /// byte where it's longer.
    fn call<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        if self.len == 0 {
            return Err(self.refuse(at, Refusal::StackUnderflow { operator }));
        }
        // PDFium draws nothing of a glyph whose call's number isn't
        // written as an integer.
        if self.pdfium() && !self.is_written(0) {
            return Err(self.refuse(at, Refusal::Operand { operator }));
        }
        let written = match self.frames[self.depth].program.before() {
            Last::Number(n, len) => match n.integer() {
                Some(number) => Ok((number, len)),
                None => Err(Refusal::FractionalSubr),
            },
            Last::Operator(by) => Err(Refusal::ComputedSubr { by: Some(by) }),
            Last::Start => Err(Refusal::ComputedSubr { by: None }),
        };
        let (number, len) = match (written, self.mode) {
            (Ok(written), _) => written,
            (Err(why), Mode::Analysis) => return Err(self.refuse(at, why)),
            // A drawing calls what the stack's top names, its integer part,
            // from a site of no bytes.
            (Err(_), Mode::Drawing | Mode::Pdfium) => (self.top(0).trunc(), 0),
        };
        // The number written before the call is the stack's top.
        self.pop();
        let local = operator == Operator::Callsubr;
        let (subrs, structure) = match local {
            true => (self.local.as_ref(), Structure::LocalSubrIndex),
            false => (Some(&self.global), Structure::GlobalSubrIndex),
        };
        let no_such = Refusal::NoSuchSubr { number };
        let Some(subrs) = subrs else {
            return Err(self.refuse(at, no_such));
        };
        let index = i64::from(number) + i64::from(subrs.bias());
        let found = (usize::try_from(index).ok()).and_then(|index| {
            let (bytes, start) = subrs.index().object(index)?;
            Some((u16::try_from(index).ok()?, bytes, start))
        });
        let Some((index, bytes, start)) = found else {
            return Err(self.refuse(at, no_such));
        };
        if self.depth >= self.depth_cap() {
            return Err(self.refuse(at, Refusal::TooDeep));
        }
        if self.depth >= self.caps.subr_depth {
            // Past Appendix B's nesting, which PDFium reads to its own.
            let fault = Fault::ReadPast(Refusal::TooDeep);
            self.fault(self.place_here(at), fault, budget, faults)?;
        }
        budget.charge_work(1)?;
        #[cfg(any(test, cff_font_fuzzing))]
        {
            self.calls[usize::from(!local)] += 1;
        }
        let subr = match local {
            true => SubrRef::Local { fd: self.fd, index },
            false => SubrRef::Global { index },
        };
        // The one place a call the machine runs is told, by the program
        // that makes it, with where its number is: the token that ends where
        // the operator begins, in the same program.
        let frame = &self.frames[self.depth];
        let token = at.saturating_sub(frame.program.start());
        let site = Site {
            at: token.saturating_sub(usize::from(len)),
            len,
        };
        self.marker.call(frame.subr, subr, site, budget)?;
        if !O::GEOMETRY && self.reuse(subr, at, budget)? {
            return Ok(());
        }
        // A run is summarised under its key, and none is where the listener
        // draws.
        let key = match O::GEOMETRY {
            true => Key::default(),
            false => Key::new(subr, self.fd, self.len, self.phase()),
        };
        let program = Program::new(bytes, start, structure);
        self.depth += 1;
        self.frames[self.depth] = Frame::new(program, Some(subr), key, self.len, self.stems);
        self.too_long(self.depth, budget, faults)
    }

    /// Takes the summary of a run of `subr`, called at `at`, from the
    /// state here, where one is kept and the run's own calls would nest no
    /// deeper than the cap from here (else it's run, to the refusal there):
    /// a unit of work a number it left; the stack, the stem hints and the
    /// organisation read become what it left. Whether it was taken.
    fn reuse(&mut self, subr: SubrRef, at: usize, budget: &mut Budget) -> Result<bool, Error> {
        let key = Key::new(subr, self.fd, self.len, self.phase());
        let Some((summary, values)) = self.summaries.find(key, self.stems) else {
            return Ok(false);
        };
        if self.depth + 1 + usize::from(summary.height) > self.depth_cap() {
            return Ok(false);
        }
        // A run that met what's refused once the stems are all declared
        // is run again where they are, to the refusal.
        if self.seen.declared() && summary.declares {
            return Ok(false);
        }
        budget.charge_work(values.len() as u64)?;
        let base = if summary.cleared { 0 } else { self.len };
        let end = base + values.len();
        // The run left them from a stack as long as this one, so they fit.
        let stack = self.stack.get_mut(base..end);
        let Some(stack) = stack.filter(|_| end <= self.caps.argument_stack) else {
            return Err(self.refuse(at, Refusal::StackOverflow));
        };
        stack.copy_from_slice(values);
        self.len = end;
        // A summary's numbers aren't numbers as written.
        self.written &= (1 << base) - 1;
        if let Some(stems) = summary.stems {
            self.stems = usize::from(stems);
        }
        let declared = self.seen.declared() || summary.settles;
        self.seen = Seen::from_bits(summary.phase, declared);
        let frame = &mut self.frames[self.depth];
        frame.declares |= summary.declares;
        frame.settles |= summary.settles;
        frame.hinted |= summary.stems.is_some();
        frame.cleared |= summary.cleared;
        frame.height = frame.height.max(usize::from(summary.height) + 1);
        #[cfg(any(test, cff_font_fuzzing))]
        {
            self.reused += 1;
            self.summaries.taken();
        }
        Ok(true)
    }

    /// The running subroutine's return, at its `return` or at its end:
    /// where its run was pure, its summary kept, charged first
    /// ([`Summaries::keep`]); and what it did that its caller's summary
    /// needs given to its caller's run.
    fn returned(&mut self, budget: &mut Budget) -> Result<(), Error> {
        let frame = self.frames[self.depth];
        if !O::GEOMETRY && frame.pure {
            let base = if frame.cleared { 0 } else { frame.entry };
            // A pure run pops nothing it didn't push but where it clears.
            if let Some(values) = self.stack.get(base..self.len) {
                // 96 stems and 10 calls deep at the most.
                let stems = (u8::try_from(self.stems).ok()).filter(|_| frame.hinted);
                let height = u8::try_from(frame.height).unwrap_or(u8::MAX);
                let summary = Summary::new(frame.cleared, stems, self.phase(), height)
                    .with_stems_order(frame.declares, frame.settles);
                let entered = frame.hinted.then_some(frame.stems);
                self.summaries
                    .keep(frame.key, entered, summary, values, budget)?;
            }
        }
        self.depth -= 1;
        let caller = &mut self.frames[self.depth];
        caller.pure &= frame.pure;
        caller.hinted |= frame.hinted;
        caller.cleared |= frame.cleared;
        caller.height = caller.height.max(frame.height + 1);
        caller.declares |= frame.declares;
        caller.settles |= frame.settles;
        Ok(())
    }

    /// What of §3.1's organisation the glyph has read, as a summary's key
    /// and its summary keep it: [`Seen::bits`], and whether the width is
    /// decided, the fifth bit.
    fn phase(&self) -> u8 {
        self.seen.bits() | (u8::from(self.width.is_some()) << 4)
    }

    /// The stems are all declared from here ([`Seen::declared`]): a
    /// `hintmask` or a moveto was read.
    fn settle(&mut self) {
        self.seen.declared = true;
        self.frames[self.depth].settles = true;
    }

    /// Clears the stack (§4: `|-`), which the running program's run and
    /// every run that made it clear.
    fn clear(&mut self) {
        self.len = 0;
        self.frames[self.depth].cleared = true;
    }

    /// [`Refusal::TooLong`] at the first byte of the program at `depth`,
    /// where it's longer than the cap; a fault where the run reads as
    /// PDFium does, which runs a program of any length.
    fn too_long<S: Sink<Fault>>(
        &self,
        depth: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        let program = &self.frames[depth].program;
        if program.len() <= self.caps.charstring_bytes {
            return Ok(());
        }
        let bytes = program.len();
        let (start, why) = (program.start(), Refusal::TooLong { bytes });
        match self.mode {
            Mode::Pdfium => {
                self.fault(self.place_here(start), Fault::ReadPast(why), budget, faults)
            }
            Mode::Analysis | Mode::Drawing => Err(self.refuse(start, why)),
        }
    }

    /// The stems the stack's arguments from `first` declare, the width
    /// before it, half of them rounded down (§4.3):
    /// [`Refusal::TooManyStems`] at `at` where they bring the count past the
    /// cap.
    fn declare(&mut self, first: usize, at: usize) -> Result<(), Error> {
        let stems = self.stems + (self.len - first) / 2;
        if stems > self.caps.stem_hints {
            return Err(self.refuse(at, Refusal::TooManyStems { stems }));
        }
        self.stems = stems;
        Ok(())
    }

    /// [`Fault::AfterEnd`] where the program at `depth`, ended, has bytes
    /// left, at the first; and the marker told where it ends.
    fn after_end<S: Sink<Fault>>(
        &mut self,
        depth: usize,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        let frame = &self.frames[depth];
        let program = &frame.program;
        if program.is_done() {
            return Ok(());
        }
        let place = self.place(program.structure(), program.offset());
        let (subr, end) = (frame.subr, program.offset() - program.start());
        self.fault(place, Fault::AfterEnd, budget, faults)?;
        self.marker.ended(subr, end, budget)?;
        Ok(())
    }

    /// [`Refusal::AfterEndingCall`] where the program at `depth`, whose
    /// call led to the `endchar` that ended the glyph, has bytes left after
    /// it but its own last operator alone: `endchar`, or in a subroutine
    /// `return`, as §§2.3 and 3.1 ask a program to end. The note never runs
    /// what's left; a reader that ends only the subroutine at its `endchar`
    /// returns and runs it, alike where it's that operator alone, and
    /// otherwise not.
    fn after_call(&self, depth: usize) -> Result<(), Error> {
        let frame = &self.frames[depth];
        let last = match frame.program.rest() {
            [] => true,
            &[byte] => match Operator::from_byte(byte) {
                Some(Operator::Endchar) => true,
                Some(Operator::Return) => frame.subr.is_some(),
                _ => false,
            },
            _ => false,
        };
        match last {
            true => Ok(()),
            false => {
                let at = frame.program.offset();
                Err(self.refuse_in(depth, at, Refusal::AfterEndingCall))
            }
        }
    }

    /// `fault`, at `place`, given to `faults` after its unit of work, which
    /// is charged whether or not the sink wants it: so a run's faults are
    /// no more than its work, and its work the same through any sink.
    fn fault<S: Sink<Fault>>(
        &self,
        place: Place,
        fault: Fault,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
        budget.charge_work(1)?;
        faults.fault(place, fault);
        Ok(())
    }

    /// [`Refusal::StackUnderflow`] at `at` where the stack holds fewer than
    /// `count` arguments.
    fn arguments(&self, operator: Operator, at: usize, count: usize) -> Result<(), Error> {
        match self.len < count {
            true => Err(self.refuse(at, Refusal::StackUnderflow { operator })),
            false => Ok(()),
        }
    }

    /// Pushes `n`, read or computed at `at`: [`Refusal::StackOverflow`] where
    /// the stack is full.
    fn push(&mut self, n: Fixed, at: usize) -> Result<(), Error> {
        if self.len >= self.caps.argument_stack {
            return Err(self.refuse(at, Refusal::StackOverflow));
        }
        self.stack[self.len] = n;
        // A number an operator leaves isn't one as written; the run marks
        // a number its program writes.
        self.written &= !(1 << self.len);
        self.len += 1;
        Ok(())
    }

    /// Whether the element `i` below the top, which the caller knows is
    /// there, is a number written as an integer that no operator has
    /// touched since.
    const fn is_written(&self, i: usize) -> bool {
        self.written >> (self.len - 1 - i) & 1 != 0
    }

    /// Pops the top, which the caller knows is there.
    fn pop(&mut self) -> Fixed {
        self.len -= 1;
        self.stack[self.len]
    }

    /// The element `i` below the top, which the caller knows is there.
    const fn top(&self, i: usize) -> Fixed {
        self.stack[self.len - 1 - i]
    }

    /// The place `at`, from the data's first byte, in `structure`, of this
    /// glyph.
    fn place(&self, structure: Structure, at: usize) -> Place {
        Place::new(structure, at).with_glyph(self.gid)
    }

    /// The place `at` in the running program.
    fn place_here(&self, at: usize) -> Place {
        self.place(self.frames[self.depth].program.structure(), at)
    }

    /// The error a halt of the running program's tokenizer is.
    fn halted(&self, halt: Halt) -> Error {
        match halt {
            Halt::Exhausted(exhausted) => Error::Exhausted(exhausted),
            Halt::Refused { at, why } => self.refuse(at, why),
        }
    }

    /// `why`, refused at `at` in the running program: every refusal of a
    /// run is made here, with its glyph, its place and its subroutine (and a
    /// closure's of a `seac`'s components by [`Seac::refuse`], with the
    /// same).
    fn refuse(&self, at: usize, why: Refusal) -> Error {
        self.refuse_in(self.depth, at, why)
    }

    /// `why`, refused at `at` in the program at `depth`, which called the
    /// running one where it's below it.
    fn refuse_in(&self, depth: usize, at: usize, why: Refusal) -> Error {
        let frame = &self.frames[depth];
        Error::Charstring {
            glyph: self.gid,
            subr: frame.subr,
            place: self.place(frame.program.structure(), at),
            why,
        }
    }
}

#[cfg(test)]
mod tests;
