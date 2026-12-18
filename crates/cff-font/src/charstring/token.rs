//! A Type 2 charstring cut into tokens (Technical Note #5177, §§3.2, 3.3):
//! numbers in §3.2's five forms, operators of one byte or of the escape and
//! a second, and a mask's bytes, which the machine asks for by the stem
//! count only a run knows (§4.3). Each byte read is a unit of work, charged
//! before it's read; but a run of numbers and the operator after it read at
//! once ([`Program::numbers`], [`Program::operator`]), which the machine
//! charges, having found the work left before it read them.

use super::{Fixed, Operator};
use crate::error::Refusal;
use crate::fault::Structure;
use crate::limits::{Budget, Exhausted};

/// A token of a program: a number, pushed onto the stack, or an operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Token {
    /// A number, in any of §3.2's forms.
    Number(Fixed),
    /// An operator, of one byte or of the escape and a second (§3.3).
    Operator(Operator),
}

/// The token a program read last: what a call's subroutine number is
/// written as, or isn't (ruling the number rewritable or not).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Last {
    /// None: the program's first token is next.
    Start,
    /// A number, and its token's length in bytes, its form's (§3.2: 1, 2,
    /// 3 or 5), which a call's number is rewritten from.
    Number(Fixed, u8),
    /// An operator; a mask's bytes after it aren't a token.
    Operator(Operator),
}

/// Why the tokenizer stopped: the budget ran out, or the bytes are refused
/// at `at`, an offset from the data's first byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Halt {
    /// The work ran out.
    Exhausted(Exhausted),
    /// What's refused, and where.
    Refused {
        /// The byte it's at, from the data's first.
        at: usize,
        /// What's refused.
        why: Refusal,
    },
}

impl From<Exhausted> for Halt {
    fn from(exhausted: Exhausted) -> Halt {
        Halt::Exhausted(exhausted)
    }
}

/// A program read token by token: a glyph's charstring or a subroutine, the
/// bytes of one object of its INDEX. It has no `Debug`, as it holds them.
#[derive(Clone, Copy)]
pub(super) struct Program<'a> {
    /// Its bytes.
    bytes: &'a [u8],
    /// Where its first byte is, from the data's first byte.
    start: usize,
    /// The INDEX it's an object of.
    structure: Structure,
    /// Where the next token begins, in `bytes`.
    at: usize,
    /// The token read last.
    last: Last,
    /// The token read before the operator read last: what a call's
    /// subroutine number is written as, or isn't.
    before: Last,
}

impl<'a> Program<'a> {
    /// `bytes`, an object of `structure` at `start` from the data's first
    /// byte, from its first token.
    #[inline]
    pub(super) const fn new(bytes: &'a [u8], start: usize, structure: Structure) -> Program<'a> {
        Program {
            bytes,
            start,
            structure,
            at: 0,
            last: Last::Start,
            before: Last::Start,
        }
    }

    /// How many bytes it is.
    #[inline]
    pub(super) const fn len(&self) -> usize {
        self.bytes.len()
    }

    /// The INDEX it's an object of.
    #[inline]
    pub(super) const fn structure(&self) -> Structure {
        self.structure
    }

    /// Where its first byte is, from the data's first byte.
    #[inline]
    pub(super) const fn start(&self) -> usize {
        self.start
    }

    /// Where its next token begins, from the data's first byte: one past its
    /// last byte where it's read whole. An object of an INDEX the read held
    /// to the data, so the sum is no more than the data's length.
    #[inline]
    pub(super) const fn offset(&self) -> usize {
        self.start + self.at
    }

    /// How many of its bytes are read: where its next token begins, from
    /// its own first byte.
    #[inline]
    pub(super) const fn read(&self) -> usize {
        self.at
    }

    /// The bytes it has left, from its next token's first.
    #[inline]
    pub(super) fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or(&[])
    }

    /// Whether it's read whole.
    #[inline]
    pub(super) const fn is_done(&self) -> bool {
        self.at >= self.bytes.len()
    }

    /// The token read last.
    #[inline]
    pub(super) const fn last(&self) -> Last {
        self.last
    }

    /// The token read before the operator read last: [`Last::Start`] where
    /// the operator was the program's first token, and before any is read.
    #[inline]
    pub(super) const fn before(&self) -> Last {
        self.before
    }

    /// How many bytes its next token is, by its first byte: §3.2's forms and
    /// §3.3's escape. `None` where it's read whole.
    #[inline]
    fn need(&self) -> Option<usize> {
        Some(match self.bytes.get(self.at)? {
            28 => 3,
            12 | 247..=254 => 2,
            255 => 5,
            _ => 1,
        })
    }

    /// Reads the run of numbers its next tokens are into `into`, one a
    /// slot from its first, each as [`Program::next`] reads it but at no
    /// charge: a number whole within its bytes, of §3.2's five forms. It
    /// stops at the first token that isn't one, which it leaves to be read:
    /// an operator, a number its end cuts short, or none; and where `into`
    /// is full. Gives how many it read and which of them were written in
    /// the five-byte form, a bit each from the first: every other form is
    /// an integer's. The caller charges the bytes it moved past
    /// ([`Program::read`]).
    #[inline(always)]
    pub(super) fn numbers(&mut self, into: &mut [Fixed]) -> (usize, u64) {
        let bytes = self.bytes;
        let mut at = self.at;
        let (mut count, mut fives) = (0, 0_u64);
        // How many bytes the number read last is: one of §3.2's forms.
        let mut form = 0;
        while let Some(slot) = into.get_mut(count) {
            let Some(&b0) = bytes.get(at) else { break };
            let bits = match b0 {
                32..=246 => {
                    form = 1;
                    (i32::from(b0) - 139) << 16
                }
                247..=254 => {
                    let Some(&b1) = bytes.get(at + 1) else { break };
                    form = 2;
                    let (high, low) = (i32::from(b0), i32::from(b1));
                    match b0 {
                        247..=250 => ((high - 247) * 256 + low + 108) << 16,
                        _ => (-(high - 251) * 256 - low - 108) << 16,
                    }
                }
                28 => {
                    let Some(&[high, low]) = bytes.get(at + 1..).and_then(<[u8]>::first_chunk)
                    else {
                        break;
                    };
                    form = 3;
                    i32::from(i16::from_be_bytes([high, low])) << 16
                }
                255 => {
                    let Some(&four) = bytes.get(at + 1..).and_then(<[u8]>::first_chunk::<4>) else {
                        break;
                    };
                    form = 5;
                    // A slice of the argument stack, of fewer numbers than
                    // a `u64` has bits.
                    fives |= 1 << count;
                    i32::from_be_bytes(four)
                }
                _ => break,
            };
            *slot = Fixed::from_bits(bits);
            count += 1;
            at += usize::from(form);
        }
        if let Some(&n) = count.checked_sub(1).and_then(|last| into.get(last)) {
            self.at = at;
            self.last = Last::Number(n, form);
        }
        (count, fives)
    }

    /// Reads the operator its next token is, where that token is an
    /// operator whole within its bytes that Appendix A doesn't reserve, as
    /// [`Program::next`] reads it but at no charge: the caller charges the
    /// bytes it moved past, 1 or the escape's 2 (§3.3). Gives it with where
    /// it is. `None`, having read nothing, at a number, at a reserved
    /// operator, at an escape its end cuts short, and where it's read
    /// whole.
    #[inline(always)]
    pub(super) fn operator(&mut self) -> Option<(Operator, usize)> {
        let at = self.at;
        let (operator, form) = match *self.bytes.get(at)? {
            12 => (Operator::from_escaped(*self.bytes.get(at + 1)?)?, 2),
            code => (Operator::from_byte(code)?, 1),
        };
        self.at = at + form;
        self.before = self.last;
        self.last = Last::Operator(operator);
        Some((operator, self.start + at))
    }

    /// Whether its next token, a number or an escape, runs past its end.
    #[inline]
    pub(super) fn is_cut(&self) -> bool {
        (self.need()).is_some_and(|need| need > self.bytes.len() - self.at)
    }

    /// Reads its next token, charging a unit a byte before it's read: the
    /// bytes it has where the token runs past its end, then [`Refusal::Truncated`]
    /// at the token's first byte, or with `padded` the token its bytes
    /// and a 0 for each one missing make, the program then read whole; and
    /// [`Refusal::Reserved`] at an operator Appendix A reserves. A program
    /// read whole has no token: the caller asks [`Program::is_done`] first.
    #[inline]
    pub(super) fn next(&mut self, padded: bool, budget: &mut Budget) -> Result<Token, Halt> {
        let at = self.at;
        let Some(need) = self.need() else {
            return Err(self.refused(at, Refusal::Truncated));
        };
        let left = self.bytes.len() - at;
        budget.charge_work(need.min(left) as u64)?;
        // A token is 5 bytes at the most.
        let mut whole = [0; 5];
        let bytes = match self.bytes.get(at..at + need) {
            Some(bytes) => bytes,
            None if padded => {
                let has = self.rest();
                whole[..has.len()].copy_from_slice(has);
                &whole[..need]
            }
            None => return Err(self.refused(at, Refusal::Truncated)),
        };
        self.at = self.bytes.len().min(at + need);
        let token = match *bytes {
            [28, high, low] => Token::Number(Fixed::from_i16(i16::from_be_bytes([high, low]))),
            [b0 @ 32..=246] => Token::Number(Fixed::from_i16(i16::from(b0) - 139)),
            [b0 @ 247..=250, b1] => {
                let n = (i16::from(b0) - 247) * 256 + i16::from(b1) + 108;
                Token::Number(Fixed::from_i16(n))
            }
            [b0 @ 251..=254, b1] => {
                let n = -(i16::from(b0) - 251) * 256 - i16::from(b1) - 108;
                Token::Number(Fixed::from_i16(n))
            }
            [255, b1, b2, b3, b4] => {
                Token::Number(Fixed::from_bits(i32::from_be_bytes([b1, b2, b3, b4])))
            }
            [12, code] => match Operator::from_escaped(code) {
                Some(operator) => Token::Operator(operator),
                None => {
                    let why = Refusal::Reserved {
                        escaped: true,
                        code,
                    };
                    return Err(self.refused(at, why));
                }
            },
            [code, ..] => match Operator::from_byte(code) {
                Some(operator) => Token::Operator(operator),
                None => {
                    let why = Refusal::Reserved {
                        escaped: false,
                        code,
                    };
                    return Err(self.refused(at, why));
                }
            },
            [] => return Err(self.refused(at, Refusal::Truncated)),
        };
        self.last = match token {
            // A token is 5 bytes at the most.
            Token::Number(n) => Last::Number(n, need as u8),
            Token::Operator(operator) => {
                self.before = self.last;
                Last::Operator(operator)
            }
        };
        Ok(token)
    }

    /// Reads a mask of `count` bytes, after its operator at `operator` from
    /// the data's first byte (§4.3), charging a unit a byte: the bytes it has
    /// where the mask runs past its end, then [`Refusal::Truncated`] at the
    /// operator.
    #[inline]
    pub(super) fn mask(
        &mut self,
        count: usize,
        operator: usize,
        budget: &mut Budget,
    ) -> Result<&'a [u8], Halt> {
        let left = self.bytes.len() - self.at;
        budget.charge_work(count.min(left) as u64)?;
        let Some(mask) = self.bytes.get(self.at..self.at + count) else {
            let why = Refusal::Truncated;
            return Err(Halt::Refused { at: operator, why });
        };
        self.at += count;
        Ok(mask)
    }

    /// The bytes it has left, read as a mask its end cuts short: it's read
    /// whole after them. [`Program::mask`] charged them before it refused
    /// the mask.
    #[inline]
    pub(super) fn take_rest(&mut self) -> &'a [u8] {
        let rest = self.rest();
        self.at = self.bytes.len();
        rest
    }

    /// `why`, refused at `at` in its bytes.
    #[inline]
    const fn refused(&self, at: usize, why: Refusal) -> Halt {
        Halt::Refused {
            at: self.start + at,
            why,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::Limits;

    /// `bytes`' tokens, from 100 bytes into the data, and the work they took;
    /// or where they stopped.
    fn tokens(bytes: &[u8]) -> (Vec<Token>, Result<(), Halt>, u64) {
        let mut budget = Budget::default();
        let mut program = Program::new(bytes, 100, Structure::CharStringsIndex);
        let mut out = Vec::new();
        while !program.is_done() {
            match program.next(false, &mut budget) {
                Ok(token) => out.push(token),
                Err(halt) => return (out, Err(halt), budget.work_used()),
            }
        }
        (out, Ok(()), budget.work_used())
    }

    fn number(bytes: &[u8]) -> i32 {
        match tokens(bytes) {
            (tokens, Ok(()), _) => match tokens[..] {
                [Token::Number(n)] => n.to_bits(),
                _ => panic!("{tokens:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    /// §3.2's five forms, each at its ends: 32 and 246 (-107 and 107), 247
    /// 0 and 250 255 (108 and 1131), 251 0 and 254 255 (-108 and -1131), 28
    /// at -32,768 and 32,767, and 255 at `i32`'s ends and a fraction.
    #[test]
    fn each_number_form_is_read_at_its_ends() {
        let int = |n: i32| n << 16;
        assert_eq!(number(&[32]), int(-107));
        assert_eq!(number(&[139]), int(0));
        assert_eq!(number(&[246]), int(107));
        assert_eq!(number(&[247, 0]), int(108));
        assert_eq!(number(&[250, 255]), int(1131));
        assert_eq!(number(&[251, 0]), int(-108));
        assert_eq!(number(&[254, 255]), int(-1131));
        assert_eq!(number(&[28, 0x80, 0x00]), int(-32_768));
        assert_eq!(number(&[28, 0x7F, 0xFF]), int(32_767));
        assert_eq!(number(&[28, 0xFF, 0xFF]), int(-1));
        assert_eq!(number(&[255, 0x80, 0, 0, 0]), i32::MIN);
        assert_eq!(number(&[255, 0x7F, 0xFF, 0xFF, 0xFF]), i32::MAX);
        assert_eq!(number(&[255, 0, 1, 0x80, 0]), 0x0001_8000);
        // Each byte is a unit of work.
        assert_eq!(tokens(&[255, 0, 0, 0, 0, 28, 0, 0, 139]).2, 9);
    }

    /// The writer of a subset's call numbers writes each integer in its
    /// least form, §3.2's bytes typed by hand at each form's ends, and the
    /// tokenizer reads each back, its token's length the form's.
    #[test]
    fn the_number_writer_is_section_3_2s_least_form_at_each_end() {
        let typed: [(i16, &[u8]); 13] = [
            (-107, &[32]),
            (0, &[139]),
            (107, &[246]),
            (108, &[247, 0]),
            (-108, &[251, 0]),
            (1131, &[250, 255]),
            (-1131, &[254, 255]),
            (1132, &[28, 0x04, 0x6C]),
            (-1132, &[28, 0xFB, 0x94]),
            (-32_768, &[28, 0x80, 0x00]),
            (32_767, &[28, 0x7F, 0xFF]),
            (365, &[248, 1]),
            (-620, &[253, 0]),
        ];
        for (value, bytes) in typed {
            let mut written = Vec::new();
            crate::write::charstring_int(&mut written, value);
            assert_eq!(written, bytes, "{value}");
            assert_eq!(number(&written), i32::from(value) << 16, "{value}");
            let mut program = Program::new(&written, 0, Structure::CharStringsIndex);
            program.next(false, &mut Budget::default()).unwrap();
            let read = Last::Number(Fixed::from_i16(value), written.len() as u8);
            assert_eq!(program.last(), read, "{value}");
        }
    }

    /// Technical Note #5177's Table 1, typed from the note: the bytes of
    /// integer `v` in its least form, worked out by the table's own
    /// formulas and not by the crate's writer. 32 to 246 are `v - 139`, -107
    /// to 107; 247 to 250 with a byte `w` are `(b0 - 247) * 256 + w + 108`,
    /// 108 to 1131; 251 to 254 with `w` are `-(b0 - 251) * 256 - w - 108`,
    /// -108 to -1131; and 28 and two bytes a 16-bit two's-complement
    /// number, -32,768 to 32,767.
    fn table_1(v: i16) -> Vec<u8> {
        let v = i32::from(v);
        let byte = |n: i32| u8::try_from(n).unwrap();
        match v {
            -107..=107 => [byte(v + 139)].to_vec(),
            108..=1131 => [byte((v - 108) / 256 + 247), byte((v - 108) % 256)].to_vec(),
            -1131..=-108 => [byte((-v - 108) / 256 + 251), byte((-v - 108) % 256)].to_vec(),
            _ => [&[28][..], &i16::try_from(v).unwrap().to_be_bytes()].concat(),
        }
    }

    /// Every `i16` the subset writer may write a call's number as, all
    /// 65,536 of them, is written in Table 1's least form, bytes held to the
    /// note's formulas ([`table_1`]), and read back by the tokenizer as the
    /// same integer, its token as long as the form. And the 16.16 form, 255
    /// and four bytes, reads every `i16` back as itself, and its own ends,
    /// `i32`'s, as written: the subset writer never writes it, but a source
    /// program's call number may be one, which the subset writes again.
    #[test]
    fn every_charstring_integer_reads_back() {
        let mut lengths = [0usize; 4];
        let mut budget = Budget::default();
        for value in i16::MIN..=i16::MAX {
            let mut written = Vec::new();
            crate::write::charstring_int(&mut written, value);
            assert_eq!(written, table_1(value), "{value}");
            lengths[written.len()] += 1;
            let mut program = Program::new(&written, 0, Structure::CharStringsIndex);
            let token = program.next(false, &mut budget).unwrap();
            assert_eq!(token, Token::Number(Fixed::from_i16(value)), "{value}");
            let read = Last::Number(Fixed::from_i16(value), written.len() as u8);
            assert_eq!(program.last(), read, "{value}");
            assert!(program.is_done(), "{value}");
            let fixed = [&[255][..], &(i32::from(value) << 16).to_be_bytes()].concat();
            assert_eq!(number(&fixed), i32::from(value) << 16, "{value}");
        }
        // 215 of one byte, 2 * 1024 of two, and the rest of three.
        assert_eq!(lengths, [0, 215, 2048, 65_536 - 215 - 2048]);
        for bits in [i32::MIN, i32::MIN + 1, -1, 0, 1, i32::MAX - 1, i32::MAX] {
            let fixed = [&[255][..], &bits.to_be_bytes()].concat();
            assert_eq!(number(&fixed), bits);
        }
    }

    /// Every one-byte code and every escaped one is a number's first byte, an
    /// operator, or reserved, refused at its first byte.
    #[test]
    fn every_code_is_a_number_an_operator_or_reserved() {
        let one = [0, 2, 9, 13, 15, 16, 17];
        for code in 0..=u8::MAX {
            let operator = Operator::from_byte(code);
            let (out, end, _) = tokens(&[code, 0, 0, 0, 0]);
            match code {
                12 => assert_eq!(out[0], Token::Operator(Operator::Dotsection)),
                28 | 32..=255 => assert!(matches!(out[0], Token::Number(_)), "{code}"),
                _ if one.contains(&code) => {
                    assert_eq!(operator, None);
                    let why = Refusal::Reserved {
                        escaped: false,
                        code,
                    };
                    assert_eq!(end, Err(Halt::Refused { at: 100, why }));
                }
                _ => assert_eq!(out[0], Token::Operator(operator.unwrap()), "{code}"),
            }
        }
        let escaped = [1, 2, 6, 7, 8, 13, 16, 17, 19, 25, 31, 32, 33];
        for code in 0..=u8::MAX {
            let (out, end, work) = tokens(&[139, 12, code]);
            assert_eq!(work, 3);
            match Operator::from_escaped(code) {
                Some(operator) => {
                    assert_eq!(out[1], Token::Operator(operator));
                    assert!(!escaped.contains(&code));
                }
                None => {
                    assert!(escaped.contains(&code) || code >= 38, "{code}");
                    let why = Refusal::Reserved {
                        escaped: true,
                        code,
                    };
                    assert_eq!(end, Err(Halt::Refused { at: 101, why }));
                }
            }
        }
    }

    /// A run of numbers read at once, and the operator read after it, are
    /// the tokens [`Program::next`] reads one by one, and leave the program
    /// as they do: over every first byte after a number, with tails of each
    /// kind, cut at each length, into room for none, one, two and all of
    /// the numbers. What `next` refuses or finds cut short is left unread.
    #[test]
    fn a_run_read_at_once_is_its_tokens_read_one_by_one() {
        let tails: [[u8; 5]; 5] = [
            [0; 5],
            [0xFF; 5],
            [12, 34, 139, 14, 28],
            [28, 255, 12, 0, 247],
            [246, 250, 1, 21, 255],
        ];
        let state = |program: &Program<'_>| (program.offset(), program.last(), program.before());
        let (mut runs, mut operators) = (0, 0);
        for code in 0..=u8::MAX {
            for tail in tails {
                let whole = [&[139, code][..], &tail].concat();
                for (len, room) in (0..=whole.len()).flat_map(|len| [0, 1, 2, 48].map(|r| (len, r)))
                {
                    let bytes = &whole[..len];
                    let mut budget = Budget::default();
                    let mut one = Program::new(bytes, 100, Structure::CharStringsIndex);
                    let (mut numbers, mut fives) = (Vec::new(), 0_u64);
                    while numbers.len() < room {
                        let mut ahead = one;
                        let Ok(Token::Number(n)) = ahead.next(false, &mut budget) else {
                            break;
                        };
                        let five = matches!(ahead.last(), Last::Number(_, 5));
                        fives |= u64::from(five) << numbers.len();
                        numbers.push(n);
                        one = ahead;
                    }
                    let mut run = Program::new(bytes, 100, Structure::CharStringsIndex);
                    let mut stack = [Fixed::ZERO; 48];
                    let (count, in_five) = run.numbers(&mut stack[..room]);
                    assert_eq!(&stack[..count], &numbers[..], "{bytes:?} into {room}");
                    assert_eq!(in_five, fives, "{bytes:?} into {room}");
                    assert_eq!(state(&run), state(&one), "{bytes:?} into {room}");
                    assert_eq!(run.read(), one.offset() - 100);
                    runs += usize::from(count > 1);
                    let mut ahead = one;
                    match ahead.next(false, &mut budget) {
                        Ok(Token::Operator(operator)) => {
                            assert_eq!(run.operator(), Some((operator, one.offset())));
                            assert_eq!(state(&run), state(&ahead), "{bytes:?} into {room}");
                            assert_eq!(run.before(), one.last());
                            operators += 1;
                        }
                        _ => {
                            assert_eq!(run.operator(), None, "{bytes:?} into {room}");
                            assert_eq!(state(&run), state(&one), "{bytes:?} into {room}");
                        }
                    }
                }
            }
        }
        assert!(
            runs > 1000 && operators > 1000,
            "{runs} runs, {operators} operators"
        );
    }

    /// A number or an escape that runs past the program's end is refused at
    /// its first byte, after the bytes it has were charged.
    #[test]
    fn a_token_past_the_end_is_truncated_at_its_first_byte() {
        let truncated = |at| {
            Err(Halt::Refused {
                at,
                why: Refusal::Truncated,
            })
        };
        for (bytes, work) in [
            (&[139, 28, 0][..], 3),
            (&[139, 255, 0, 0, 0], 5),
            (&[139, 247], 2),
            (&[139, 254], 2),
            (&[139, 12], 2),
        ] {
            let (out, end, used) = tokens(bytes);
            assert_eq!(out, [Token::Number(Fixed::ZERO)]);
            assert_eq!(end, truncated(101));
            assert_eq!(used, work);
        }
    }

    /// A mask is as many bytes as asked, charged; one past the end is
    /// refused at its operator.
    #[test]
    fn a_mask_is_read_by_its_count_and_truncated_at_its_operator() {
        let bytes = [19, 0xF0, 0x0F, 14];
        let mut budget = Budget::default();
        let mut program = Program::new(&bytes, 10, Structure::LocalSubrIndex);
        let hintmask = Token::Operator(Operator::Hintmask);
        assert_eq!(program.next(false, &mut budget), Ok(hintmask));
        assert_eq!(program.mask(2, 10, &mut budget), Ok(&bytes[1..3]));
        assert_eq!(program.last(), Last::Operator(Operator::Hintmask));
        assert_eq!(program.offset(), 13);
        let why = Refusal::Truncated;
        assert_eq!(
            program.mask(2, 10, &mut budget),
            Err(Halt::Refused { at: 10, why })
        );
        assert_eq!(budget.work_used(), 4);
        let mut short = Budget::new(Limits::DEFAULT.with_work(2));
        let mut program = Program::new(&bytes, 10, Structure::LocalSubrIndex);
        assert_eq!(program.next(false, &mut short), Ok(hintmask));
        assert!(matches!(
            program.mask(2, 10, &mut short),
            Err(Halt::Exhausted(_))
        ));
    }
}
