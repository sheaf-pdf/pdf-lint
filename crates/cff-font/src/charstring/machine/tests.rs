//! §4.4-4.6's operators through the machine itself: each one's result on
//! the stack, which a glyph's analysis shows none of.

use std::vec;
use std::vec::Vec;

use super::*;
use crate::charstring::Operator as O;
use crate::fixture::charstring::{Form, T, program};
use crate::{Budget, FontSet};

use T::{Bits, In, N, Op};

/// What `tokens` leave, run as glyph 1's charstring without an `endchar`:
/// the stack, as 16.16 bits, and the faults but the program's `NoEnd`; or
/// what's refused.
fn run(tokens: &[T]) -> Result<(Vec<i32>, Vec<Fault>), Refusal> {
    let glyphs = vec![vec![14], program(tokens)];
    let data = crate::fixture::charstring::font(glyphs, Vec::new(), Vec::new())
        .build()
        .data;
    let mut budget = Budget::default();
    let set = FontSet::read(&data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let outline = crate::charstring::NoOutline;
    let mut summaries = Summaries::new();
    let marker = crate::charstring::NoMarker;
    let mut machine = Machine::new(&font, 1, outline, marker, &mut summaries);
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    match machine.execute(&mut budget, &mut faults) {
        Ok(_) => {
            let stack = machine.stack[..machine.len].iter().map(|n| n.to_bits());
            let faults = faults.into_iter().map(|(_, fault)| fault);
            let faults = faults.filter(|fault| *fault != Fault::NoEnd);
            Ok((stack.collect(), faults.collect()))
        }
        Err(Error::Charstring { why, .. }) => Err(why),
        Err(error) => panic!("{error}"),
    }
}

/// The stack `tokens` leave, as 16.16 bits, with no fault.
fn stack(tokens: &[T]) -> Vec<i32> {
    match run(tokens) {
        Ok((stack, faults)) if faults.is_empty() => stack,
        other => panic!("{other:?}"),
    }
}

/// `n` in 16.16 bits.
const fn int(n: i32) -> i32 {
    n << 16
}

#[test]
fn add_sub_neg_and_abs_wrap() {
    assert_eq!(stack(&[N(1), N(2), Op(O::Add)]), [int(3)]);
    assert_eq!(stack(&[N(5), N(7), Op(O::Sub)]), [int(-2)]);
    assert_eq!(stack(&[Bits(i32::MAX), Bits(1), Op(O::Add)]), [i32::MIN]);
    assert_eq!(stack(&[Bits(i32::MIN), Bits(1), Op(O::Sub)]), [i32::MAX]);
    assert_eq!(stack(&[N(5), Op(O::Neg)]), [int(-5)]);
    assert_eq!(stack(&[N(-5), Op(O::Abs)]), [int(5)]);
    assert_eq!(stack(&[Bits(i32::MIN), Op(O::Neg)]), [i32::MIN]);
    assert_eq!(stack(&[Bits(i32::MIN), Op(O::Abs)]), [i32::MIN]);
}

/// `mul` and `div` round to the nearest unit, a half away from zero, of
/// either sign, and wrap.
#[test]
fn mul_and_div_round_halves_away_from_zero() {
    let half = 0x8000;
    // 0.5 × 2^-16 is half a unit.
    assert_eq!(stack(&[Bits(half), Bits(1), Op(O::Mul)]), [1]);
    assert_eq!(stack(&[Bits(-half), Bits(1), Op(O::Mul)]), [-1]);
    assert_eq!(stack(&[Bits(half), Bits(-1), Op(O::Mul)]), [-1]);
    // A quarter of a unit is 0, and so is three-eighths.
    assert_eq!(stack(&[Bits(0x4000), Bits(1), Op(O::Mul)]), [0]);
    assert_eq!(stack(&[Bits(0x6000), Bits(-1), Op(O::Mul)]), [0]);
    assert_eq!(stack(&[N(3), N(-4), Op(O::Mul)]), [int(-12)]);
    assert_eq!(stack(&[Bits(0x0001_8000), N(3), Op(O::Mul)]), [0x0004_8000]);
    // 32,767 × 32,767 wraps.
    let wrapped = (32_767_i64 * 32_767) << 16;
    assert_eq!(stack(&[N(32_767), N(32_767), Op(O::Mul)]), [wrapped as i32]);
    // Thirds: 1/3 is 21,845.33 units, 2/3 43,690.67.
    assert_eq!(stack(&[N(1), N(3), Op(O::Div)]), [21_845]);
    assert_eq!(stack(&[N(2), N(3), Op(O::Div)]), [43_691]);
    assert_eq!(stack(&[N(-2), N(3), Op(O::Div)]), [-43_691]);
    assert_eq!(stack(&[N(2), N(-3), Op(O::Div)]), [-43_691]);
    assert_eq!(stack(&[N(1), N(2), Op(O::Div)]), [half]);
    // Half a unit, of either sign.
    assert_eq!(stack(&[Bits(1), N(2), Op(O::Div)]), [1]);
    assert_eq!(stack(&[Bits(-1), N(2), Op(O::Div)]), [-1]);
    assert_eq!(stack(&[Bits(1), N(-2), Op(O::Div)]), [-1]);
    // -2^15 / -2^-16 is 2^31 units, past an `i32`: it wraps.
    let quotient = stack(&[N(-32_768), Bits(-1), Op(O::Div)]);
    assert_eq!(quotient, [(1_i64 << 47) as i32]);
    assert_eq!(stack(&[Bits(i32::MIN), Bits(1), Op(O::Div)]), [0]);
}

#[test]
fn a_division_by_zero_is_zero_with_a_fault() {
    let (stack, faults) = run(&[N(1), N(0), Op(O::Div)]).unwrap();
    assert_eq!((stack, faults), (vec![0], vec![Fault::DivideByZero]));
}

/// The floor of the exact root: of a square, of one more, and of 2.
#[test]
fn sqrt_is_the_floor_of_the_root() {
    assert_eq!(stack(&[N(4), Op(O::Sqrt)]), [int(2)]);
    assert_eq!(stack(&[Bits(int(4) + 1), Op(O::Sqrt)]), [int(2)]);
    assert_eq!(stack(&[N(9), Op(O::Sqrt)]), [int(3)]);
    // sqrt(2) is 1.41421356..., 92,681.9 units.
    assert_eq!(stack(&[N(2), Op(O::Sqrt)]), [92_681]);
    assert_eq!(stack(&[N(0), Op(O::Sqrt)]), [0]);
    // sqrt(2^-16) is 2^-8, 256 units.
    assert_eq!(stack(&[Bits(1), Op(O::Sqrt)]), [256]);
    // sqrt(32,767.99998) is 181.0193, 11,863,283.2 units.
    assert_eq!(stack(&[Bits(i32::MAX), Op(O::Sqrt)]), [11_863_283]);
    let (stack, faults) = run(&[N(-1), Op(O::Sqrt)]).unwrap();
    assert_eq!((stack, faults), (vec![0], vec![Fault::NegativeSqrt]));
}

#[test]
fn and_or_not_and_eq_are_one_or_zero() {
    let one = int(1);
    assert_eq!(stack(&[N(1), N(0), Op(O::And)]), [0]);
    assert_eq!(stack(&[N(1), Bits(1), Op(O::And)]), [one]);
    assert_eq!(stack(&[N(0), N(0), Op(O::Or)]), [0]);
    assert_eq!(stack(&[N(0), N(-3), Op(O::Or)]), [one]);
    assert_eq!(stack(&[N(0), Op(O::Not)]), [one]);
    assert_eq!(stack(&[Bits(1), Op(O::Not)]), [0]);
    assert_eq!(stack(&[N(3), N(3), Op(O::Eq)]), [one]);
    assert_eq!(stack(&[N(3), Bits(int(3) + 1), Op(O::Eq)]), [0]);
}

#[test]
fn drop_dup_and_exch_move_the_stack() {
    assert_eq!(stack(&[N(1), N(2), Op(O::Drop)]), [int(1)]);
    assert_eq!(stack(&[N(1), N(2), Op(O::Dup)]), [int(1), int(2), int(2)]);
    assert_eq!(stack(&[N(1), N(2), Op(O::Exch)]), [int(2), int(1)]);
}

/// `index` counts from the top, 0 the top; a negative element is the top;
/// its operand's integer part toward zero; past the stack refused.
#[test]
fn index_copies_an_element_from_the_top() {
    let three = [N(10), N(20), N(30)];
    let with = |more: &[T]| [&three[..], more].concat();
    let base = [int(10), int(20), int(30)];
    let copied = |n| [&base[..], &[int(n)]].concat();
    assert_eq!(stack(&with(&[N(0), Op(O::Index)])), copied(30));
    assert_eq!(stack(&with(&[N(2), Op(O::Index)])), copied(10));
    assert_eq!(stack(&with(&[N(-1), Op(O::Index)])), copied(30));
    assert_eq!(stack(&with(&[N(-5), Op(O::Index)])), copied(30));
    assert_eq!(stack(&with(&[Bits(0x0001_C000), Op(O::Index)])), copied(20));
    assert_eq!(
        stack(&with(&[Bits(-0x0000_C000), Op(O::Index)])),
        copied(30)
    );
    let out_of_range = Refusal::OutOfRange { operator: O::Index };
    assert_eq!(run(&with(&[N(3), Op(O::Index)])), Err(out_of_range));
    let underflow = Refusal::StackUnderflow { operator: O::Index };
    assert_eq!(run(&[N(0), Op(O::Index)]), Err(underflow));
}

/// `N J roll`: positive J moves the elements up, toward the top; J taken
/// modulo N; N negative or past the stack refused.
#[test]
fn roll_rotates_the_top_elements() {
    let three = [N(1), N(2), N(3)];
    let with = |more: &[T]| [&three[..], more].concat();
    let ints = |ns: [i32; 3]| ns.map(int).to_vec();
    assert_eq!(stack(&with(&[N(3), N(1), Op(O::Roll)])), ints([3, 1, 2]));
    assert_eq!(stack(&with(&[N(3), N(-1), Op(O::Roll)])), ints([2, 3, 1]));
    assert_eq!(stack(&with(&[N(3), N(4), Op(O::Roll)])), ints([3, 1, 2]));
    assert_eq!(stack(&with(&[N(3), N(-7), Op(O::Roll)])), ints([2, 3, 1]));
    assert_eq!(stack(&with(&[N(2), N(1), Op(O::Roll)])), ints([1, 3, 2]));
    assert_eq!(stack(&with(&[N(0), N(5), Op(O::Roll)])), ints([1, 2, 3]));
    assert_eq!(stack(&with(&[N(3), N(0), Op(O::Roll)])), ints([1, 2, 3]));
    let out_of_range = Err(Refusal::OutOfRange { operator: O::Roll });
    assert_eq!(run(&with(&[N(4), N(1), Op(O::Roll)])), out_of_range);
    assert_eq!(run(&with(&[N(-1), N(1), Op(O::Roll)])), out_of_range);
}

/// `s1 s2 v1 v2 ifelse` leaves s1 where v1 <= v2, s2 otherwise.
#[test]
fn ifelse_chooses_by_a_comparison() {
    let choose = |v1, v2| stack(&[N(1), N(2), v1, v2, Op(O::Ifelse)]);
    assert_eq!(choose(N(3), N(4)), [int(1)]);
    assert_eq!(choose(N(4), N(4)), [int(1)]);
    assert_eq!(choose(N(5), N(4)), [int(2)]);
    assert_eq!(choose(Bits(1), N(0)), [int(2)]);
    let underflow = Refusal::StackUnderflow {
        operator: O::Ifelse,
    };
    assert_eq!(run(&[N(1), N(2), N(3), Op(O::Ifelse)]), Err(underflow));
}

/// `put` stores, `get` gives it back; a `get` before a `put` is 0 with a
/// fault; outside the array refused.
#[test]
fn put_and_get_keep_the_transient_array() {
    let put = |value, i| [N(value), N(i), Op(O::Put)];
    let get = |i| [N(i), Op(O::Get)];
    assert_eq!(stack(&[&put(7, 0)[..], &get(0)].concat()), [int(7)]);
    assert_eq!(
        stack(&[&put(7, 31)[..], &put(8, 31), &get(31)].concat()),
        [int(8)]
    );
    // The integer part of 1.5 is 1.
    let half = [N(9), Bits(0x0001_8000), Op(O::Put), N(1), Op(O::Get)];
    assert_eq!(stack(&half), [int(9)]);
    let (stack, faults) = run(&get(5)).unwrap();
    assert_eq!((stack, faults), (vec![0], vec![Fault::TransientUnset]));
    for i in [32, -1] {
        let why = Refusal::TransientIndex { index: i };
        assert_eq!(run(&put(7, i)), Err(why));
        assert_eq!(run(&get(i)), Err(why));
    }
}

/// `random` gives numbers in (0, 1], the same ones each run.
#[test]
fn random_is_in_zero_to_one_and_the_same_each_run() {
    let tokens = vec![Op(O::Random); 40];
    let first = stack(&tokens);
    assert_eq!(first.len(), 40);
    assert!(first.iter().all(|&n| n > 0 && n <= int(1)), "{first:?}");
    let mut distinct = first.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert!(distinct.len() > 30, "{first:?}");
    assert_eq!(stack(&tokens), first);
}

/// An operator of more arguments than the stack holds is refused; a result
/// pushed onto a full stack too.
#[test]
fn the_stack_underflows_and_overflows_at_the_operator() {
    for (operator, count) in [
        (O::Abs, 1),
        (O::Add, 2),
        (O::Sub, 2),
        (O::Div, 2),
        (O::Neg, 1),
        (O::Eq, 2),
        (O::Drop, 1),
        (O::Put, 2),
        (O::Get, 1),
        (O::Mul, 2),
        (O::Sqrt, 1),
        (O::Dup, 1),
        (O::Exch, 2),
        (O::And, 2),
        (O::Or, 2),
        (O::Not, 1),
        (O::Roll, 2),
        (O::Index, 2),
        (O::Ifelse, 4),
    ] {
        let tokens: Vec<T> = (1..count).map(N).chain([Op(operator)]).collect();
        let why = Refusal::StackUnderflow { operator };
        assert_eq!(run(&tokens), Err(why), "{operator}");
    }
    let full: Vec<T> = (0..48).map(|_| In(1, Form::Byte)).collect();
    for operator in [O::Dup, O::Random] {
        let tokens = [&full[..], &[Op(operator)]].concat();
        assert_eq!(run(&tokens), Err(Refusal::StackOverflow), "{operator}");
    }
    assert_eq!(stack(&[&full[..], &[Op(O::Exch)]].concat()).len(), 48);
}
