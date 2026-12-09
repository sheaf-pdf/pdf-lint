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
//! operators; and the path operators, which clear the stack. One unit of work
//! a byte read and one a call; the glyph's is charged by its caller.

use super::token::{Halt, Last, Program, Token};
use super::{Fixed, Glyph, Operator, SubrRef};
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

/// The machine, running one glyph's charstring and its subroutines. It has
/// no `Debug`: its frames hold the data's bytes, and nothing prints it.
pub(crate) struct Machine<'f> {
    /// The glyph.
    gid: u16,
    /// Its Private DICT's index, whose Local Subrs its `callsubr`s call.
    fd: u8,
    /// Its Private DICT's Local Subrs, where it has them.
    local: Option<Subrs<'f>>,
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

impl<'f> Machine<'f> {
    /// The machine for glyph `gid` of `font`, which the caller has held to
    /// the font's glyph count, before its first token.
    pub(crate) fn new(font: &Font<'f>, gid: u16) -> Machine<'f> {
        let fd = font.fd_index(gid).unwrap_or(0);
        let local = (font.private(usize::from(fd))).and_then(|private| private.local_subrs());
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
            random: RANDOM_SEED,
            frames: [glyph; SUBR_DEPTH + 1],
            depth: 0,
            #[cfg(any(test, fuzzing))]
            calls: [0; 2],
        }
    }

    /// Runs the glyph's program to its end, giving its faults to `faults`:
    /// to `endchar`, at any depth, or to the end of its bytes, as if
    /// `endchar` were there ([`Fault::NoEnd`]).
    pub(crate) fn run<S: Sink<Fault>>(
        mut self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Run, Error> {
        self.execute(budget, faults)?;
        Ok(self.finish())
    }

    /// [`Machine::run`]'s running, which leaves the machine as the glyph's
    /// end left it.
    fn execute<S: Sink<Fault>>(
        &mut self,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<(), Error> {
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
                    return Ok(());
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
                        return Ok(());
                    }
                }
            }
        }
    }

    /// What the run gives at its end.
    fn finish(&self) -> Run {
        Run {
            glyph: Glyph {
                gid: self.gid,
                stems: self.stems,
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
                self.declare(at)?;
                self.len = 0;
            }
            Hintmask | Cntrmask => {
                // The arguments before a mask are its implicit `vstem`s
                // (§4.3), at every mask; and it's a bit a stem, none for none.
                self.declare(at)?;
                self.len = 0;
                let count = self.stems.div_ceil(8);
                let program = &mut self.frames[self.depth].program;
                let mask = program.mask(count, at, budget);
                mask.map_err(|halt| self.halted(halt))?;
            }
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
                for depth in (0..=self.depth).rev() {
                    self.after_end(depth, faults);
                }
                self.len = 0;
                return Ok(true);
            }
            // A no-op that leaves the stack as it is (Appendix C).
            Dotsection => {}
            _ if is_path(operator) => self.len = 0,
            _ => self.arithmetic(operator, at, faults)?,
        }
        Ok(false)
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

    /// The stems the stack's arguments declare, half of them rounded down
    /// (§4.3): [`Refusal::TooManyStems`] at `at` where they bring the count
    /// past the cap.
    fn declare(&mut self, at: usize) -> Result<(), Error> {
        let stems = self.stems + self.len / 2;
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
