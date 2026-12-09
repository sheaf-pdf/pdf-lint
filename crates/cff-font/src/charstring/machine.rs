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
//! 4's operators. Each operator that clears the stack and each mask is told
//! to the run's [`Outline`], with its arguments or its bytes. One unit of
//! work a byte read and one a call; the glyph's is charged by its caller.

use super::outline::Outline;
use super::token::{Halt, Last, Program, Token};
use super::{Fixed, Glyph, Operator, SubrRef, Width};
use crate::dict::Number;
use crate::error::{Error, Refusal};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::font::{Font, Subrs};
use crate::limits::{
    ARGUMENT_STACK, Budget, CHARSTRING_BYTES, Caps, STEM_HINTS, SUBR_DEPTH, TRANSIENT_ARRAY,
};

/// A program running, and the subroutine it is, where it's one.
#[derive(Clone, Copy)]
struct Frame<'f> {
    /// The program, read up to its next token.
    program: Program<'f>,
    /// The subroutine it is; `None` for the glyph's own.
    subr: Option<SubrRef>,
}

/// What a glyph's analysis gives: the [`Glyph`], and, for the tests and the
/// fuzz bodies, what it reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    /// The glyph.
    pub(crate) glyph: Glyph,
    /// The calls it ran, local and global.
    #[cfg(any(test, fuzzing))]
    pub(crate) calls: [u64; 2],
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
}

/// The machine, running one glyph's charstring and its subroutines, telling
/// `O` what it runs. It has no `Debug`: its frames hold the data's bytes,
/// and nothing prints it.
pub(crate) struct Machine<'f, O: Outline> {
    /// The glyph.
    gid: u16,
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
    /// `random`'s state (§4.4).
    random: u32,
    /// The programs running, the glyph's at 0, each call's above its caller.
    frames: [Frame<'f>; SUBR_DEPTH + 1],
    /// The running program's frame.
    depth: usize,
    /// The calls run, local and global.
    #[cfg(any(test, fuzzing))]
    calls: [u64; 2],
}

/// `random`'s first state, the same for every glyph, so that an analysis is
/// the same every time (§4.4 leaves the sequence the interpreter's).
const RANDOM_SEED: u32 = 0x2545_F491;

/// Whether `count` arguments, the width aside, are a count the stack-clearing
/// `operator`'s pattern takes (§§4.1-4.3): `rmoveto` 2; `hmoveto` and
/// `vmoveto` 1; `rlineto` 2k; `hlineto` and `vlineto` k; `rrcurveto` 6k;
/// `hhcurveto` and `vvcurveto` 4k or 4k+1; `hvcurveto` and `vhcurveto` 4+8k or
/// 5+8k, k from 0, or 8k or 8k+1; `rcurveline` 6k+2; `rlinecurve` 2k+6;
/// `hflex` 7, `flex` 13, `hflex1` 9 and `flex1` 11; a stem hint operator 2k;
/// a mask's implicit `vstem`s 2k, k from 0; and `endchar` 0, or 4, the
/// deprecated `seac`'s (Appendix C); k from 1 where it isn't said.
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

/// The operators a path is drawn by (§4.1): they take their arguments and
/// clear the stack.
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

impl<'f, O: Outline> Machine<'f, O> {
    /// The machine for glyph `gid` of `font`, which the caller has held to
    /// the font's glyph count, before its first token, telling `outline`
    /// what it runs.
    pub(crate) fn new(font: &Font<'f>, gid: u16, outline: O) -> Machine<'f, O> {
        let fd = font.fd_index(gid).unwrap_or(0);
        let private = font.private(usize::from(fd));
        let local = private.and_then(|private| private.local_subrs());
        let (default_width, nominal_width) = match private {
            Some(private) => (private.default_width_x(), private.nominal_width_x()),
            None => (Number::Integer(0), Number::Integer(0)),
        };
        let charstrings = font.charstrings();
        let bytes = charstrings.get(usize::from(gid)).unwrap_or(&[]);
        let start = (charstrings.offset(usize::from(gid))).unwrap_or(charstrings.end());
        let caps = font.caps();
        let program = Program::new(bytes, start, Structure::CharStringsIndex);
        let glyph = Frame {
            program,
            subr: None,
        };
        Machine {
            gid,
            fd,
            local,
            default_width,
            nominal_width,
            global: font.global_subrs(),
            caps: Caps {
                argument_stack: caps.argument_stack.min(ARGUMENT_STACK),
                stem_hints: caps.stem_hints.min(STEM_HINTS),
                subr_depth: caps.subr_depth.min(SUBR_DEPTH),
                charstring_bytes: caps.charstring_bytes.min(CHARSTRING_BYTES),
                transient_array: caps.transient_array.min(TRANSIENT_ARRAY),
                ..caps
            },
            stack: [Fixed::ZERO; ARGUMENT_STACK],
            len: 0,
            transient: [Fixed::ZERO; TRANSIENT_ARRAY],
            stored: 0,
            stems: 0,
            width: None,
            seen: Seen::default(),
            outline,
            random: RANDOM_SEED,
            frames: [glyph; SUBR_DEPTH + 1],
            depth: 0,
            #[cfg(any(test, fuzzing))]
            calls: [0; 2],
        }
    }

    /// Runs the glyph's program to its end, giving its faults to `faults`:
    /// to `endchar`, at any depth, or to the end of its bytes, as if
    /// `endchar` were there ([`Fault::NoEnd`]), the stack its arguments.
    pub(crate) fn run<S: Sink<Fault>>(
        mut self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Run, Error> {
        if let Some(end) = self.execute(budget, faults)? {
            // The glyph's program ends as at `endchar`, the stack its
            // arguments.
            self.endchar(end, faults);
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
        self.too_long(0)?;
        loop {
            let program = &self.frames[self.depth].program;
            if program.is_done() {
                // A program that ends without its last operator: a
                // subroutine returns, and the glyph's ends as at `endchar`.
                let end = program.offset();
                let structure = program.structure();
                faults.fault(self.place(structure, end), Fault::NoEnd);
                if self.depth == 0 {
                    return Ok(Some(end));
                }
                self.depth -= 1;
                continue;
            }
            let at = program.offset();
            let before = program.last();
            let token = self.frames[self.depth].program.next(budget);
            match token.map_err(|halt| self.halted(halt))? {
                Token::Number(n) => self.push(n, at)?,
                Token::Operator(operator) => {
                    if self.operator(operator, at, before, budget, faults)? {
                        return Ok(None);
                    }
                }
            }
        }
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
            },
            #[cfg(any(test, fuzzing))]
            calls: self.calls,
        }
    }

    /// Runs `operator`, read at `at` after `before`: whether it ends the
    /// glyph.
    fn operator<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        before: Last,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<bool, Error> {
        use Operator::*;
        match operator {
            Hstem | Vstem | Hstemhm | Vstemhm => {
                // §3.1's order: the stems before any mask or path, the
                // horizontal ones before the vertical.
                let horizontal = matches!(operator, Hstem | Hstemhm);
                let vertical_first = horizontal && self.seen.vertical;
                if self.seen.mask || self.seen.path || vertical_first {
                    faults.fault(self.place_here(at), Fault::HintOrder { operator });
                }
                let first = self.width_of(operator);
                self.pattern(operator, first, at, faults);
                self.declare(first, at)?;
                self.outline
                    .operator(operator, &self.stack[first..self.len]);
                self.seen.vertical |= !horizontal;
                self.len = 0;
            }
            Hintmask | Cntrmask => self.mask(operator, at, budget, faults)?,
            Callsubr | Callgsubr => self.call(operator, at, before, budget)?,
            Return => {
                if self.depth == 0 {
                    return Err(self.refuse(at, Refusal::ReturnInGlyph));
                }
                self.after_end(self.depth, faults);
                self.depth -= 1;
            }
            Endchar => {
                // It ends the glyph from any depth (§4.7, Note 6): the bytes
                // after it, and after each call that led to it, never run.
                self.endchar(at, faults);
                for depth in (0..=self.depth).rev() {
                    self.after_end(depth, faults);
                }
                return Ok(true);
            }
            // A no-op that leaves the stack as it is (Appendix C).
            Dotsection => {}
            _ if is_path(operator) => self.path(operator, at, faults),
            _ => self.arithmetic(operator, at, faults)?,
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
        let first = self.width_of(operator);
        if self.len > first && (self.seen.mask || self.seen.path) {
            faults.fault(self.place_here(at), Fault::HintOrder { operator });
        }
        self.pattern(operator, first, at, faults);
        self.declare(first, at)?;
        self.outline
            .operator(operator, &self.stack[first..self.len]);
        self.len = 0;
        self.seen.mask = true;
        let count = self.stems.div_ceil(8);
        let program = &mut self.frames[self.depth].program;
        let mask = (program.mask(count, at, budget)).map_err(|halt| self.halted(halt))?;
        match mask.last() {
            None => faults.fault(self.place_here(at), Fault::MaskWithoutStems),
            Some(&last) => {
                // The bits past the stems, the last byte's low ones.
                let unused = count * 8 - self.stems;
                if u32::from(last) & ((1 << unused) - 1) != 0 {
                    let byte = self.frames[self.depth].program.offset() - 1;
                    faults.fault(self.place_here(byte), Fault::MaskBits);
                }
            }
        }
        self.outline.mask(operator, mask);
        Ok(())
    }

    /// Runs the path operator at `at` (§4.1): a moveto may give the width,
    /// and any other is out of §3.1's order before the first moveto.
    fn path<S: Sink<Fault>>(&mut self, operator: Operator, at: usize, faults: &mut S) {
        use Operator::*;
        let moveto = matches!(operator, Rmoveto | Hmoveto | Vmoveto);
        let first = match moveto {
            true => self.width_of(operator),
            false => 0,
        };
        if !moveto && !self.seen.moveto {
            faults.fault(self.place_here(at), Fault::NoMoveto);
        }
        self.pattern(operator, first, at, faults);
        self.outline
            .operator(operator, &self.stack[first..self.len]);
        self.seen.path = true;
        self.seen.moveto |= moveto;
        self.len = 0;
    }

    /// Runs `endchar`, at `at`, or as if at the end of a glyph's program
    /// that ends without it (§3.1): its arguments, 0, or 4 of the
    /// deprecated `seac`'s (Appendix C), the width aside.
    fn endchar<S: Sink<Fault>>(&mut self, at: usize, faults: &mut S) {
        let first = self.width_of(Operator::Endchar);
        self.pattern(Operator::Endchar, first, at, faults);
        let arguments = &self.stack[first..self.len];
        self.outline.operator(Operator::Endchar, arguments);
        self.len = 0;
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
        usize::from(given)
    }

    /// [`Fault::Arguments`] at `at` where the stack-clearing `operator`'s
    /// arguments, from `first`, are a count its pattern doesn't take.
    fn pattern<S: Sink<Fault>>(&self, operator: Operator, first: usize, at: usize, faults: &mut S) {
        let count = self.len - first;
        if !takes(operator, count) {
            // The stack holds 48 at the most.
            let count = u8::try_from(count).unwrap_or(u8::MAX);
            faults.fault(self.place_here(at), Fault::Arguments { operator, count });
        }
    }

    /// Runs one of §4.4-4.6's operators, read at `at`.
    fn arithmetic<S: Sink<Fault>>(
        &mut self,
        operator: Operator,
        at: usize,
        faults: &mut S,
    ) -> Result<(), Error> {
        use Operator::*;
        let flag = |b: bool| if b { Fixed::ONE } else { Fixed::ZERO };
        match operator {
            Abs | Neg | Not | Sqrt | Drop | Dup | Get => self.arguments(operator, at, 1)?,
            Add | Sub | Mul | Div | And | Or | Eq | Exch | Put | Index | Roll => {
                self.arguments(operator, at, 2)?;
            }
            Ifelse => self.arguments(operator, at, 4)?,
            _ => {}
        }
        match operator {
            Abs => {
                let a = self.pop();
                self.push(a.wrapping_abs(), at)?;
            }
            Neg => {
                let a = self.pop();
                self.push(a.wrapping_neg(), at)?;
            }
            Not => {
                let a = self.pop();
                self.push(flag(!a.is_nonzero()), at)?;
            }
            Sqrt => {
                let a = self.pop();
                let root = a.checked_sqrt().unwrap_or_else(|| {
                    faults.fault(self.place_here(at), Fault::NegativeSqrt);
                    Fixed::ZERO
                });
                self.push(root, at)?;
            }
            Drop => {
                self.pop();
            }
            Dup => {
                let a = self.top(0);
                self.push(a, at)?;
            }
            Add | Sub | Mul | Div | And | Or | Eq => {
                let b = self.pop();
                let a = self.pop();
                let result = match operator {
                    Add => a.wrapping_add(b),
                    Sub => a.wrapping_sub(b),
                    Mul => a.wrapping_mul(b),
                    Div => a.checked_div(b).unwrap_or_else(|| {
                        faults.fault(self.place_here(at), Fault::DivideByZero);
                        Fixed::ZERO
                    }),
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
            Random => {
                // An xorshift, its 16 low bits plus one: in (0, 1].
                let mut x = self.random;
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                self.random = x;
                let bits = i32::from(x as u16) + 1;
                self.push(Fixed::from_bits(bits), at)?;
            }
            Index => {
                // A negative element is the top (§4.4).
                let i = self.pop().trunc();
                let element = usize::try_from(i).unwrap_or(0);
                if element >= self.len {
                    return Err(self.refuse(at, Refusal::OutOfRange { operator }));
                }
                let a = self.top(element);
                self.push(a, at)?;
            }
            Roll => {
                let j = self.pop().trunc();
                let n = self.pop().trunc();
                let count = match usize::try_from(n) {
                    Ok(count) if count <= self.len => count,
                    _ => return Err(self.refuse(at, Refusal::OutOfRange { operator })),
                };
                if count > 0 {
                    // Positive J moves the elements up, toward the top.
                    let shift = j.rem_euclid(n) as usize;
                    self.stack[self.len - count..self.len].rotate_right(shift);
                }
            }
            Put => {
                let i = self.pop().trunc();
                let value = self.pop();
                let element = self.element(i, at)?;
                self.transient[element] = value;
                self.stored |= 1 << element;
            }
            Get => {
                let i = self.pop().trunc();
                let element = self.element(i, at)?;
                let value = match self.stored & (1 << element) {
                    0 => {
                        faults.fault(self.place_here(at), Fault::TransientUnset);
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
    /// [`Refusal::TransientIndex`] outside it.
    fn element(&self, i: i32, at: usize) -> Result<usize, Error> {
        match usize::try_from(i) {
            Ok(element) if element < self.caps.transient_array => Ok(element),
            _ => Err(self.refuse(at, Refusal::TransientIndex { index: i })),
        }
    }

    /// A call at `at` after `before`: its number the number written just
    /// before it, refused otherwise; the subroutine its number and the
    /// bias name, refused where none; no deeper than the cap; a unit of
    /// work; and the subroutine no longer than the cap, refused at its first
    /// byte where it's longer.
    fn call(
        &mut self,
        operator: Operator,
        at: usize,
        before: Last,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        if self.len == 0 {
            return Err(self.refuse(at, Refusal::StackUnderflow { operator }));
        }
        let number = match before {
            Last::Number(n) => match n.integer() {
                Some(number) => number,
                None => return Err(self.refuse(at, Refusal::FractionalSubr)),
            },
            Last::Operator(by) => {
                let why = Refusal::ComputedSubr { by: Some(by) };
                return Err(self.refuse(at, why));
            }
            Last::Start => {
                let why = Refusal::ComputedSubr { by: None };
                return Err(self.refuse(at, why));
            }
        };
        // The number written before the call is the stack's top.
        self.pop();
        let local = operator == Operator::Callsubr;
        let (subrs, structure) = match local {
            true => (self.local, Structure::LocalSubrIndex),
            false => (Some(self.global), Structure::GlobalSubrIndex),
        };
        let no_such = Refusal::NoSuchSubr { number };
        let Some(subrs) = subrs else {
            return Err(self.refuse(at, no_such));
        };
        let index = i64::from(number) + i64::from(subrs.bias());
        let found = (usize::try_from(index).ok()).and_then(|index| {
            let bytes = subrs.index().get(index)?;
            let start = subrs.index().offset(index)?;
            Some((u16::try_from(index).ok()?, bytes, start))
        });
        let Some((index, bytes, start)) = found else {
            return Err(self.refuse(at, no_such));
        };
        if self.depth >= self.caps.subr_depth {
            return Err(self.refuse(at, Refusal::TooDeep));
        }
        budget.charge_work(1)?;
        #[cfg(any(test, fuzzing))]
        {
            self.calls[usize::from(!local)] += 1;
        }
        let subr = match local {
            true => SubrRef::Local { fd: self.fd, index },
            false => SubrRef::Global { index },
        };
        self.depth += 1;
        self.frames[self.depth] = Frame {
            program: Program::new(bytes, start, structure),
            subr: Some(subr),
        };
        self.too_long(self.depth)
    }

    /// [`Refusal::TooLong`] at the first byte of the program at `depth`,
    /// where it's longer than the cap.
    fn too_long(&self, depth: usize) -> Result<(), Error> {
        let program = &self.frames[depth].program;
        match program.len() > self.caps.charstring_bytes {
            true => Err(self.refuse(
                program.start(),
                Refusal::TooLong {
                    bytes: program.len(),
                },
            )),
            false => Ok(()),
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
    /// left, at the first.
    fn after_end<S: Sink<Fault>>(&self, depth: usize, faults: &mut S) {
        let program = &self.frames[depth].program;
        if !program.is_done() {
            let place = self.place(program.structure(), program.offset());
            faults.fault(place, Fault::AfterEnd);
        }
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
        self.len += 1;
        Ok(())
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

    /// `why`, refused at `at` in the running program: every refusal is made
    /// here, with its glyph, its place and its subroutine.
    fn refuse(&self, at: usize, why: Refusal) -> Error {
        let frame = &self.frames[self.depth];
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
