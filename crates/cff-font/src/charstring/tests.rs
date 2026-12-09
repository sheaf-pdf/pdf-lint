//! A glyph's analysis through the public API: the operator table, the
//! numbers, every refusal at its place, the calls and their numbers, the
//! ends of a program, the hints and the masks, the bias, the work, and each
//! of Appendix B's limits reached at its real value and set small.

use std::string::ToString;
use std::vec;
use std::vec::Vec;

use super::*;
use crate::charstring::Operator as O;
use crate::fixture::FontAt;
use crate::fixture::charstring::{self as cs, Form, T, program};
use crate::limits::Caps;
use crate::{
    ARGUMENT_STACK, Budget, CHARSTRING_BYTES, Error, Fault, FontSet, Place, Refusal, STEM_HINTS,
    SUBR_DEPTH, Structure, TRANSIENT_ARRAY,
};

use T::{Bits, In, N, Op, Raw};

/// What a glyph's analysis gave: the glyph or the error, the faults, and the
/// work it took.
type Analysis = (Result<Glyph, Error>, Vec<(Place, Fault)>, u64);

/// Glyph `gid` of `built`'s font analysed under `caps`.
fn analyse_under(built: &FontAt, gid: u16, caps: Caps) -> Analysis {
    let mut budget = Budget::default();
    let set = FontSet::read_with(&built.data, caps, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut budget = Budget::default();
    let mut faults = Vec::new();
    let glyph = font.glyph(gid, &mut budget, &mut faults);
    assert_eq!(budget.working_used(), 0, "an analysis holds no memory");
    assert!(faults.len() as u64 <= budget.work_used());
    (glyph, faults, budget.work_used())
}

/// Glyph `gid` of `built`'s font analysed.
fn analyse(built: &FontAt, gid: u16) -> Analysis {
    analyse_under(built, gid, Caps::DEFAULT)
}

/// A name-keyed font whose glyph 1 is `glyph`, with `local` and `global`
/// subroutines, glyph 0 an `endchar`.
fn font(glyph: &[T], local: &[&[T]], global: &[&[T]]) -> FontAt {
    let programs = |programs: &[&[T]]| programs.iter().map(|p| program(p)).collect();
    cs::font(
        vec![vec![14], program(glyph)],
        programs(local),
        programs(global),
    )
    .build()
}

/// The place `offset` bytes into glyph `gid`'s charstring.
fn in_glyph(built: &FontAt, gid: u16, offset: usize) -> Place {
    let at = built.charstrings.objects[usize::from(gid)] + offset;
    Place::new(Structure::CharStringsIndex, at).with_glyph(gid)
}

/// The place `offset` bytes into local subroutine `index`, in glyph `gid`'s
/// analysis.
fn in_local(built: &FontAt, index: usize, offset: usize, gid: u16) -> Place {
    let at = built.subrs.as_ref().unwrap().objects[index] + offset;
    Place::new(Structure::LocalSubrIndex, at).with_glyph(gid)
}

/// The place `offset` bytes into global subroutine `index`, in glyph `gid`'s
/// analysis.
fn in_global(built: &FontAt, index: usize, offset: usize, gid: u16) -> Place {
    let at = built.set.global_subrs.objects[index] + offset;
    Place::new(Structure::GlobalSubrIndex, at).with_glyph(gid)
}

/// The glyph `gid`, of `stems` stems.
fn glyph(gid: u16, stems: usize) -> Result<Glyph, Error> {
    Ok(Glyph { gid, stems })
}

/// The refusal of `why` in glyph `gid`'s analysis, at `place`, in `subr`.
fn refused(gid: u16, subr: Option<SubrRef>, place: Place, why: Refusal) -> Result<Glyph, Error> {
    Err(Error::Charstring {
        glyph: gid,
        subr,
        place,
        why,
    })
}

/// Where each of `tokens` begins in their program.
fn at(tokens: &[T], i: usize) -> usize {
    cs::places(tokens)[i]
}

/// Appendix A, typed from the Technical Note's page: each operator's code,
/// after the escape for an escaped one, and its name, by a match with no
/// wildcard arm, so that a variant added without its row doesn't build.
fn appendix_a(operator: Operator) -> (bool, u8, &'static str) {
    use Operator::*;
    match operator {
        Hstem => (false, 1, "hstem"),
        Vstem => (false, 3, "vstem"),
        Vmoveto => (false, 4, "vmoveto"),
        Rlineto => (false, 5, "rlineto"),
        Hlineto => (false, 6, "hlineto"),
        Vlineto => (false, 7, "vlineto"),
        Rrcurveto => (false, 8, "rrcurveto"),
        Callsubr => (false, 10, "callsubr"),
        Return => (false, 11, "return"),
        Endchar => (false, 14, "endchar"),
        Hstemhm => (false, 18, "hstemhm"),
        Hintmask => (false, 19, "hintmask"),
        Cntrmask => (false, 20, "cntrmask"),
        Rmoveto => (false, 21, "rmoveto"),
        Hmoveto => (false, 22, "hmoveto"),
        Vstemhm => (false, 23, "vstemhm"),
        Rcurveline => (false, 24, "rcurveline"),
        Rlinecurve => (false, 25, "rlinecurve"),
        Vvcurveto => (false, 26, "vvcurveto"),
        Hhcurveto => (false, 27, "hhcurveto"),
        Callgsubr => (false, 29, "callgsubr"),
        Vhcurveto => (false, 30, "vhcurveto"),
        Hvcurveto => (false, 31, "hvcurveto"),
        Dotsection => (true, 0, "dotsection"),
        And => (true, 3, "and"),
        Or => (true, 4, "or"),
        Not => (true, 5, "not"),
        Abs => (true, 9, "abs"),
        Add => (true, 10, "add"),
        Sub => (true, 11, "sub"),
        Div => (true, 12, "div"),
        Neg => (true, 14, "neg"),
        Eq => (true, 15, "eq"),
        Drop => (true, 18, "drop"),
        Put => (true, 20, "put"),
        Get => (true, 21, "get"),
        Ifelse => (true, 22, "ifelse"),
        Random => (true, 23, "random"),
        Mul => (true, 24, "mul"),
        Sqrt => (true, 26, "sqrt"),
        Dup => (true, 27, "dup"),
        Exch => (true, 28, "exch"),
        Index => (true, 29, "index"),
        Roll => (true, 30, "roll"),
        Hflex => (true, 34, "hflex"),
        Flex => (true, 35, "flex"),
        Hflex1 => (true, 36, "hflex1"),
        Flex1 => (true, 37, "flex1"),
    }
}

/// Every operator is Appendix A's row, and its lookups each other's
/// inverse: 23 of one byte, 25 escaped, 48 in all, each once.
#[test]
fn every_operator_is_appendix_as_row() {
    let mut escaped = 0;
    for (i, operator) in OPERATORS.into_iter().enumerate() {
        let (is_escaped, code, name) = appendix_a(operator);
        assert_eq!(operator.is_escaped(), is_escaped, "{name}");
        assert_eq!(operator.code(), code, "{name}");
        assert_eq!(operator.name(), name);
        assert_eq!(operator.to_string(), name);
        let back = match is_escaped {
            true => Operator::from_escaped(code),
            false => Operator::from_byte(code),
        };
        assert_eq!(back, Some(operator));
        assert!(!OPERATORS[..i].contains(&operator));
        escaped += usize::from(is_escaped);
    }
    assert_eq!((OPERATORS.len(), escaped), (48, 25));
    let one: Vec<u8> = (0..=u8::MAX)
        .filter(|&code| Operator::from_byte(code).is_some())
        .collect();
    let two = (0..=u8::MAX).filter(|&code| Operator::from_escaped(code).is_some());
    assert_eq!((one.len(), two.count()), (23, 25));
    // A number's first byte, and the escape, aren't operators.
    assert!(
        one.iter()
            .all(|&code| code < 32 && code != 12 && code != 28)
    );
}

/// `CFF_FONT_CHARSTRING_OPERATORS` names a file: writes the operator table
/// there, one line an operator, `code<TAB>name` or `12 code<TAB>name`, for
/// another reader's table to be held to.
#[test]
#[ignore = "needs CFF_FONT_CHARSTRING_OPERATORS, a file to write the operator table to"]
fn the_operators_are_written() {
    use std::fmt::Write as _;
    let path = std::env::var_os("CFF_FONT_CHARSTRING_OPERATORS")
        .expect("CFF_FONT_CHARSTRING_OPERATORS names a file");
    let mut table = std::string::String::new();
    for operator in OPERATORS {
        let escape = if operator.is_escaped() { "12 " } else { "" };
        let (code, name) = (operator.code(), operator.name());
        writeln!(table, "{escape}{code}\t{name}").unwrap();
    }
    std::fs::write(path, table).unwrap();
}

/// A number says itself exactly, its integer part where it has one.
#[test]
fn a_number_is_16_16_and_says_itself_exactly() {
    assert_eq!(Fixed::ONE.to_bits(), 0x0001_0000);
    assert_eq!(Fixed::from_i16(-3).to_bits(), -3 << 16);
    assert_eq!(Fixed::from_i16(i16::MIN).integer(), Some(-32_768));
    assert_eq!(Fixed::from_bits(-0x0001_8000).integer(), None);
    assert_eq!(Fixed::from_bits(0x0001_8000).to_f64(), 1.5);
    assert_eq!(Fixed::from_bits(1).to_string(), "0.0000152587890625");
    assert_eq!(Fixed::from_bits(-0x0001_8000).to_string(), "-1.5");
    assert_eq!(Fixed::from_bits(0x0007_0000).to_string(), "7");
    assert_eq!(Fixed::from_bits(i32::MIN).to_string(), "-32768");
    assert_eq!(
        Fixed::from_bits(i32::MAX).to_string(),
        "32767.9999847412109375"
    );
    assert_eq!(Fixed::from_bits(-1).to_string(), "-0.0000152587890625");
    assert_eq!(Fixed::ZERO.to_string(), "0");
    assert_eq!(Fixed::from_bits(-0x0000_C000).trunc(), 0);
    assert_eq!(Fixed::from_bits(-0x0001_C000).trunc(), -1);
}

/// Each refusal's number, by a match with no wildcard arm: a variant added
/// without one doesn't build, and the test below holds each number to a
/// fixture that makes it.
fn refusal(why: &Refusal) -> usize {
    match why {
        Refusal::Truncated => 0,
        Refusal::Reserved { .. } => 1,
        Refusal::TooLong { .. } => 2,
        Refusal::StackOverflow => 3,
        Refusal::StackUnderflow { .. } => 4,
        Refusal::TooDeep => 5,
        Refusal::ComputedSubr { .. } => 6,
        Refusal::FractionalSubr => 7,
        Refusal::NoSuchSubr { .. } => 8,
        Refusal::TransientIndex { .. } => 9,
        Refusal::OutOfRange { .. } => 10,
        Refusal::ReturnInGlyph => 11,
        Refusal::TooManyStems { .. } => 12,
    }
}

/// How many [`refusal`] numbers.
const REFUSALS: usize = 13;

/// `count` numbers, 0 up, each one byte.
fn numbers(count: i32) -> Vec<T> {
    (0..count).map(|n| In(n % 100, Form::Byte)).collect()
}

/// A chain of `length` local subroutines, each calling the next, the last a
/// `return`; and a glyph that calls the first.
fn chain(length: usize) -> FontAt {
    let link = |i: usize| {
        let next = i32::try_from(i).unwrap() + 1 - 107;
        vec![N(next), Op(O::Callsubr), Op(O::Return)]
    };
    let mut subrs: Vec<Vec<T>> = (0..length - 1).map(link).collect();
    subrs.push(vec![Op(O::Return)]);
    let subrs: Vec<&[T]> = subrs.iter().map(Vec::as_slice).collect();
    font(&[N(-107), Op(O::Callsubr), Op(O::Endchar)], &subrs, &[])
}

/// Each refusal, made by a fixture of its own, at its place, with its glyph
/// and its subroutine.
#[test]
fn every_refusal_is_made_at_its_place() {
    let mut made_each = [false; REFUSALS];
    let mut made = |built: &FontAt, caps: Caps, expected: Result<Glyph, Error>| {
        let (glyph, _, _) = analyse_under(built, 1, caps);
        assert_eq!(glyph, expected);
        let Err(Error::Charstring {
            glyph, place, why, ..
        }) = expected
        else {
            panic!("{expected:?}");
        };
        assert_eq!(place.glyph, Some(glyph));
        made_each[refusal(&why)] = true;
    };
    let default = Caps::DEFAULT;
    let glyph_only = |tokens: &[T]| font(tokens, &[], &[]);

    let truncated = glyph_only(&[N(1), Raw(vec![28, 0])]);
    let why = Refusal::Truncated;
    made(
        &truncated,
        default,
        refused(1, None, in_glyph(&truncated, 1, 1), why),
    );

    let reserved = glyph_only(&[N(1), Raw(vec![12, 38])]);
    let why = Refusal::Reserved {
        escaped: true,
        code: 38,
    };
    made(
        &reserved,
        default,
        refused(1, None, in_glyph(&reserved, 1, 1), why),
    );

    let long = glyph_only(&numbers(4));
    let why = Refusal::TooLong { bytes: 4 };
    let place = in_glyph(&long, 1, 0);
    made(
        &long,
        default.with_charstring_bytes(3),
        refused(1, None, place, why),
    );

    let tokens = numbers(49);
    let overflow = glyph_only(&tokens);
    let place = in_glyph(&overflow, 1, 48);
    made(
        &overflow,
        default,
        refused(1, None, place, Refusal::StackOverflow),
    );

    let underflow = glyph_only(&[Op(O::Add)]);
    let why = Refusal::StackUnderflow { operator: O::Add };
    made(
        &underflow,
        default,
        refused(1, None, in_glyph(&underflow, 1, 0), why),
    );

    let deep = chain(SUBR_DEPTH + 1);
    let subr = Some(SubrRef::Local { fd: 0, index: 9 });
    let place = in_local(&deep, 9, 1, 1);
    made(&deep, default, refused(1, subr, place, Refusal::TooDeep));

    let tokens = [N(-108), N(1), Op(O::Add), Op(O::Callsubr)];
    let computed = font(&tokens, &[&[Op(O::Return)]], &[]);
    let why = Refusal::ComputedSubr { by: Some(O::Add) };
    let place = in_glyph(&computed, 1, at(&tokens, 3));
    made(&computed, default, refused(1, None, place, why));

    let tokens = [Bits(0x0001_8000), Op(O::Callgsubr)];
    let fraction = font(&tokens, &[], &[&[Op(O::Return)]]);
    let place = in_glyph(&fraction, 1, 5);
    made(
        &fraction,
        default,
        refused(1, None, place, Refusal::FractionalSubr),
    );

    let tokens = [N(-106), Op(O::Callsubr)];
    let missing = font(&tokens, &[&[Op(O::Return)]], &[]);
    let why = Refusal::NoSuchSubr { number: -106 };
    made(
        &missing,
        default,
        refused(1, None, in_glyph(&missing, 1, 1), why),
    );

    let tokens = [N(7), N(32), Op(O::Put)];
    let transient = glyph_only(&tokens);
    let why = Refusal::TransientIndex { index: 32 };
    made(
        &transient,
        default,
        refused(1, None, in_glyph(&transient, 1, 2), why),
    );

    let tokens = [N(1), N(1), Op(O::Index)];
    let range = glyph_only(&tokens);
    let why = Refusal::OutOfRange { operator: O::Index };
    made(
        &range,
        default,
        refused(1, None, in_glyph(&range, 1, 2), why),
    );

    let in_glyph_return = glyph_only(&[N(1), Op(O::Return)]);
    let place = in_glyph(&in_glyph_return, 1, 1);
    let why = Refusal::ReturnInGlyph;
    made(&in_glyph_return, default, refused(1, None, place, why));

    let stems = [
        &numbers(6)[..],
        &[Op(O::Hstem)],
        &numbers(2),
        &[Op(O::Vstem)],
    ]
    .concat();
    let many = glyph_only(&stems);
    let why = Refusal::TooManyStems { stems: 4 };
    let place = in_glyph(&many, 1, 9);
    made(
        &many,
        default.with_stem_hints(3),
        refused(1, None, place, why),
    );

    assert_eq!(made_each, [true; REFUSALS]);
}

/// A call's subroutine number is the number written just before it in the
/// same program, in any form, a whole number; anything else, a value
/// computed or carried in, is refused, naming what came before the call.
#[test]
fn a_subroutine_number_is_the_number_written_before_its_call() {
    let leaf: &[T] = &[N(1), N(2), Op(O::Hstem), Op(O::Return)];
    let leaves_a_number: &[T] = &[N(-107), Op(O::Return)];
    let calls_first: &[T] = &[Op(O::Callsubr), Op(O::Return)];
    let local = [leaf, leaves_a_number, calls_first];
    let read = |tokens: &[T]| {
        let built = font(tokens, &local, &[leaf]);
        analyse(&built, 1).0
    };
    let end = |tokens: &[T]| [tokens, &[Op(O::Endchar)]].concat();
    // Written in each form, local or global, and the 255 form's whole number.
    for number in [N(-107), In(-107, Form::Short), Bits(-107 << 16)] {
        assert_eq!(read(&end(&[number.clone(), Op(O::Callsubr)])), glyph(1, 1));
        assert_eq!(read(&end(&[number, Op(O::Callgsubr)])), glyph(1, 1));
    }
    // Computed by each of §4.4-4.6's operators that may leave a number, or
    // left by a call.
    let computed = [
        (vec![N(-108), N(1), Op(O::Add)], O::Add),
        (vec![N(-107), Op(O::Dup)], O::Dup),
        (vec![N(0), N(-107), Op(O::Exch)], O::Exch),
        (vec![N(-107), N(0), Op(O::Index)], O::Index),
        (vec![N(-107), N(0), N(2), N(1), Op(O::Roll)], O::Roll),
        (vec![N(-107), N(0), Op(O::Put), N(0), Op(O::Get)], O::Get),
        (vec![N(-107), N(-107), N(0), N(1), Op(O::Ifelse)], O::Ifelse),
        (vec![Op(O::Random)], O::Random),
        (vec![N(-106), Op(O::Callsubr)], O::Callsubr),
        (vec![N(-107), Op(O::Dotsection)], O::Dotsection),
    ];
    for (tokens, by) in computed {
        let tokens = [&tokens[..], &[Op(O::Callsubr), Op(O::Endchar)]].concat();
        let built = font(&tokens, &local, &[leaf]);
        let call = tokens.len() - 2;
        let why = Refusal::ComputedSubr { by: Some(by) };
        let place = in_glyph(&built, 1, at(&tokens, call));
        assert_eq!(analyse(&built, 1).0, refused(1, None, place, why), "{by}");
    }
    // Carried in: the call is its subroutine's first token.
    let tokens = [N(-107), N(-105), Op(O::Callsubr), Op(O::Endchar)];
    let built = font(&tokens, &local, &[leaf]);
    let subr = Some(SubrRef::Local { fd: 0, index: 2 });
    let why = Refusal::ComputedSubr { by: None };
    let place = in_local(&built, 2, 0, 1);
    assert_eq!(analyse(&built, 1).0, refused(1, subr, place, why));
    // 5.5 has a fraction; 5.0 doesn't.
    let tokens = [Bits((-107 << 16) | 0x8000), Op(O::Callsubr)];
    let built = font(&tokens, &local, &[leaf]);
    let place = in_glyph(&built, 1, 5);
    assert_eq!(
        analyse(&built, 1).0,
        refused(1, None, place, Refusal::FractionalSubr)
    );
    // An empty stack has no number: underflow, asked first.
    for tokens in [
        vec![Op(O::Callsubr)],
        vec![N(-107), Op(O::Hstem), Op(O::Callgsubr)],
    ] {
        let operator = match tokens.last() {
            Some(Op(operator)) => *operator,
            _ => unreachable!(),
        };
        let built = font(&tokens, &local, &[leaf]);
        let place = in_glyph(&built, 1, at(&tokens, tokens.len() - 1));
        let why = Refusal::StackUnderflow { operator };
        assert_eq!(analyse(&built, 1).0, refused(1, None, place, why));
    }
}

/// A local call names its glyph's Private DICT's subroutines: in a
/// CIDFont, its Font DICT's; and a global subroutine's local calls the
/// calling glyph's too.
#[test]
fn a_local_call_is_of_the_glyphs_private_dict() {
    let computing = [N(1), N(1), Op(O::Add), Op(O::Callsubr)];
    let local = vec![
        program(&[N(0), Op(O::Return), Op(O::Return)]),
        program(&computing),
    ];
    let global = vec![program(&[N(-107), Op(O::Callsubr), Op(O::Return)])];
    let through_global = program(&[N(-107), Op(O::Callgsubr), Op(O::Endchar)]);
    let computes = program(&[N(-106), Op(O::Callsubr)]);
    let glyphs = vec![
        through_global.clone(),
        through_global,
        computes.clone(),
        computes,
    ];
    let built = cs::cid_font(glyphs, local, global).build();
    for gid in [0, 1] {
        // `return` ends a subroutine: the byte after it never runs.
        let fd = usize::from(gid);
        let local = built.font_dicts[fd].subrs.as_ref().unwrap().objects[0];
        let after = Place::new(Structure::LocalSubrIndex, local + 2).with_glyph(gid);
        let expected = (glyph(gid, 0), vec![(after, Fault::AfterEnd)], 11);
        assert_eq!(analyse(&built, gid), expected);
    }
    // A refusal in a local subroutine names the glyph's Font DICT.
    for gid in [2_u16, 3] {
        let fd = (gid % 2) as u8;
        let local = built.font_dicts[usize::from(fd)]
            .subrs
            .as_ref()
            .unwrap()
            .objects[1];
        let place = Place::new(Structure::LocalSubrIndex, local + at(&computing, 3));
        let subr = Some(SubrRef::Local { fd, index: 1 });
        let why = Refusal::ComputedSubr { by: Some(O::Add) };
        let expected = refused(gid, subr, place.with_glyph(gid), why);
        assert_eq!(analyse(&built, gid).0, expected);
    }
}

/// A program ends at its last operator, `endchar` or `return`, or where its
/// bytes do, with `NoEnd`: a subroutine returns there, and a glyph's ends as
/// at `endchar`, a charstring of no bytes too. `endchar` in a subroutine
/// ends the glyph, the bytes after it and after the call never run.
#[test]
fn a_program_ends_at_its_last_operator_or_its_last_byte() {
    let empty = font(&[], &[], &[]);
    let end = in_glyph(&empty, 1, 0);
    assert_eq!(
        analyse(&empty, 1),
        (glyph(1, 0), vec![(end, Fault::NoEnd)], 1)
    );

    let tokens = [N(1), N(2), N(3), Op(O::Hstem)];
    let no_endchar = font(&tokens, &[], &[]);
    let end = in_glyph(&no_endchar, 1, 4);
    assert_eq!(
        analyse(&no_endchar, 1),
        (glyph(1, 1), vec![(end, Fault::NoEnd)], 5)
    );

    let tokens = [
        N(-107),
        Op(O::Callsubr),
        N(3),
        N(4),
        Op(O::Vstem),
        Op(O::Endchar),
    ];
    let no_return = font(&tokens, &[&[N(1), N(2), Op(O::Hstem)]], &[]);
    let end = in_local(&no_return, 0, 3, 1);
    let expected = (glyph(1, 2), vec![(end, Fault::NoEnd)], 11);
    assert_eq!(analyse(&no_return, 1), expected);

    let tokens = [N(-107), Op(O::Callgsubr), N(5), Op(O::Endchar)];
    let in_subr = font(
        &tokens,
        &[],
        &[&[N(1), N(2), Op(O::Hstem), Op(O::Endchar), N(7)]],
    );
    let faults = vec![
        (in_global(&in_subr, 0, 4, 1), Fault::AfterEnd),
        (in_glyph(&in_subr, 1, 2), Fault::AfterEnd),
    ];
    assert_eq!(analyse(&in_subr, 1), (glyph(1, 1), faults, 8));

    let tokens = [Op(O::Endchar), N(5), Op(O::Endchar)];
    let after = font(&tokens, &[], &[]);
    let faults = vec![(in_glyph(&after, 1, 1), Fault::AfterEnd)];
    assert_eq!(analyse(&after, 1), (glyph(1, 0), faults, 2));
}

/// Each hint operator declares half its arguments' stems, rounded down; a
/// mask its arguments' as `vstem`s, the first and every later one, and is a
/// bit a stem, no byte for none; `dotsection` leaves the stack.
#[test]
fn hints_count_stems_and_masks_are_a_bit_each() {
    let stems = |tokens: &[T]| analyse(&font(tokens, &[], &[]), 1).0;
    let end = Op(O::Endchar);
    assert_eq!(
        stems(&[N(1), N(2), N(3), Op(O::Hstem), end.clone()]),
        glyph(1, 1)
    );
    let tokens = [
        N(1),
        N(2),
        N(3),
        N(4),
        Op(O::Hstemhm),
        Op(O::Hintmask),
        Raw(vec![0xC0]),
        end.clone(),
    ];
    assert_eq!(stems(&tokens), glyph(1, 2));
    // A mask's arguments are stems, at the first mask and a later one: nine
    // stems make the next mask two bytes.
    let eight = [
        &numbers(16)[..],
        &[Op(O::Hstemhm), Op(O::Hintmask), Raw(vec![0xFF])],
    ]
    .concat();
    let later = [
        &eight[..],
        &[N(1), N(2), Op(O::Cntrmask), Raw(vec![0xFF, 0x80])],
        &[Op(O::Hintmask), Raw(vec![0xFF, 0x80]), end.clone()],
    ]
    .concat();
    assert_eq!(stems(&later), glyph(1, 9));
    let implicit = [N(1), N(2), Op(O::Hintmask), Raw(vec![0x80]), end.clone()];
    assert_eq!(stems(&implicit), glyph(1, 1));
    // A mask of no stems reads no byte.
    assert_eq!(stems(&[Op(O::Hintmask), end.clone()]), glyph(1, 0));
    // A mask past the end is refused at its operator.
    let tokens = [N(1), N(2), Op(O::Hstemhm), Op(O::Cntrmask)];
    let built = font(&tokens, &[], &[]);
    let place = in_glyph(&built, 1, 3);
    assert_eq!(
        analyse(&built, 1).0,
        refused(1, None, place, Refusal::Truncated)
    );
    // `dotsection` leaves the numbers before it for the next operator.
    let tokens = [N(1), N(2), Op(O::Dotsection), Op(O::Hstem), end.clone()];
    assert_eq!(stems(&tokens), glyph(1, 1));
    // A path operator clears the stack.
    let tokens = [N(1), N(2), Op(O::Rmoveto), Op(O::Hstem), end];
    assert_eq!(stems(&tokens), glyph(1, 0));
}

/// A call's number takes §16's bias, by the INDEX's count: 107 below
/// 1,240, 1,131 below 33,900, and 32,768 from it.
#[test]
fn a_call_takes_the_bias_at_each_of_section_16s_counts() {
    let first: &[T] = &[N(1), N(2), Op(O::Hstem), Op(O::Return)];
    let other: &[T] = &[Op(O::Return)];
    for (count, number) in [
        (1, In(-107, Form::Byte)),
        (1239, In(-107, Form::Byte)),
        (1240, In(-1131, Form::Two)),
        (33_899, In(-1131, Form::Two)),
        (33_900, In(-32_768, Form::Short)),
    ] {
        let mut subrs = vec![first];
        subrs.resize(count, other);
        let tokens = [number.clone(), Op(O::Callsubr), Op(O::Endchar)];
        let built = font(&tokens, &subrs, &[]);
        assert_eq!(analyse(&built, 1).0, glyph(1, 1), "{count}");
        let tokens = [number, Op(O::Callgsubr), Op(O::Endchar)];
        let built = font(&tokens, &[], &subrs);
        assert_eq!(analyse(&built, 1).0, glyph(1, 1), "{count}");
    }
    // Past either end of the INDEX.
    for number in [-108, 0] {
        let tokens = [N(number), Op(O::Callsubr)];
        let built = font(&tokens, &[other], &[]);
        let why = Refusal::NoSuchSubr { number };
        let place = in_glyph(&built, 1, at(&tokens, 1));
        assert_eq!(analyse(&built, 1).0, refused(1, None, place, why));
    }
    // A glyph whose Private DICT has no Local Subrs calls none.
    let tokens = [N(-107), Op(O::Callsubr)];
    let built = font(&tokens, &[], &[other]);
    let why = Refusal::NoSuchSubr { number: -107 };
    assert_eq!(
        analyse(&built, 1).0,
        refused(1, None, in_glyph(&built, 1, 1), why)
    );
}

/// A unit of work a glyph, a byte read and a call; a budget one short of
/// it is refused.
#[test]
fn the_work_is_a_unit_a_glyph_a_byte_and_a_call() {
    let tokens = [
        N(-107),
        Op(O::Callsubr),
        N(-107),
        Op(O::Callgsubr),
        Op(O::Endchar),
    ];
    let built = font(&tokens, &[&[Op(O::Return)]], &[&[Op(O::Return)]]);
    // The glyph, its 5 bytes, two calls and each `return`.
    assert_eq!(analyse(&built, 1), (glyph(1, 0), vec![], 1 + 5 + 2 + 2));
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut short = Budget::new(crate::Limits::DEFAULT.with_work(9));
    let error = font.glyph(1, &mut short, ());
    assert!(matches!(error, Err(Error::Exhausted(_))), "{error:?}");
    let mut exact = Budget::new(crate::Limits::DEFAULT.with_work(10));
    assert_eq!(font.glyph(1, &mut exact, ()), glyph(1, 0));
}

/// A font whose charstrings aren't Type 2's is refused, as is a glyph past
/// the last.
#[test]
fn only_type_2_charstrings_of_the_fonts_glyphs_are_analysed() {
    for found in [0, 1, 3] {
        let mut built = cs::font(vec![vec![14]], Vec::new(), Vec::new());
        built.top.push(crate::fixture::entry(
            &[found],
            crate::dict::Operator::CharstringType,
        ));
        let built = built.build();
        assert_eq!(analyse(&built, 0).0, Err(Error::CharstringType { found }));
    }
    let built = font(&[Op(O::Endchar)], &[], &[]);
    let past = Err(Error::NoSuchGlyph {
        glyph: 2,
        glyphs: 2,
    });
    assert_eq!(analyse(&built, 2), (past, vec![], 0));
}

/// The argument stack holds 48 (Appendix B): the 49th number is refused,
/// and so past a cap set small.
#[test]
fn argument_stack_cap_is_reached() {
    assert_eq!(ARGUMENT_STACK, 48);
    // `count` numbers, then `hstem`; the last number past the cap.
    let stack = |count: i32, caps: Caps| {
        let tokens = [&numbers(count)[..], &[Op(O::Hstem), Op(O::Endchar)]].concat();
        let built = font(&tokens, &[], &[]);
        let place = in_glyph(&built, 1, usize::try_from(count).unwrap() - 1);
        (analyse_under(&built, 1, caps).0, place)
    };
    assert_eq!(stack(48, Caps::DEFAULT).0, glyph(1, 24));
    let (refusal, place) = stack(49, Caps::DEFAULT);
    assert_eq!(refusal, refused(1, None, place, Refusal::StackOverflow));
    let small = Caps::DEFAULT.with_argument_stack(5);
    assert_eq!(stack(5, small).0, glyph(1, 2));
    let (refusal, place) = stack(6, small);
    assert_eq!(refusal, refused(1, None, place, Refusal::StackOverflow));
}

/// 96 stem hints (Appendix B): a hint operator or a mask that declares the
/// 97th is refused, and so past a cap set small.
#[test]
fn stem_hints_cap_is_reached() {
    assert_eq!(STEM_HINTS, 96);
    let full: Vec<T> = (0..4)
        .flat_map(|_| [&numbers(48)[..], &[Op(O::Hstemhm)]].concat())
        .collect();
    let mask = Raw(vec![0xFF; 12]);
    let read = [&full[..], &[Op(O::Hintmask), mask, Op(O::Endchar)]].concat();
    assert_eq!(analyse(&font(&read, &[], &[]), 1).0, glyph(1, 96));
    for operator in [O::Vstemhm, O::Hintmask] {
        let tokens = [&full[..], &[N(0), N(1), Op(operator)]].concat();
        let built = font(&tokens, &[], &[]);
        let place = in_glyph(&built, 1, at(&tokens, tokens.len() - 1));
        let why = Refusal::TooManyStems { stems: 97 };
        assert_eq!(analyse(&built, 1).0, refused(1, None, place, why));
    }
    let small = Caps::DEFAULT.with_stem_hints(3);
    let three = [&numbers(6)[..], &[Op(O::Hstem), Op(O::Endchar)]].concat();
    assert_eq!(
        analyse_under(&font(&three, &[], &[]), 1, small).0,
        glyph(1, 3)
    );
    let four = [
        &numbers(6)[..],
        &[Op(O::Hstem)],
        &numbers(2),
        &[Op(O::Hintmask)],
    ]
    .concat();
    let built = font(&four, &[], &[]);
    let place = in_glyph(&built, 1, at(&four, 9));
    let why = Refusal::TooManyStems { stems: 4 };
    assert_eq!(
        analyse_under(&built, 1, small).0,
        refused(1, None, place, why)
    );
}

/// Calls nest 10 deep (Appendix B), the glyph's program at 0: the eleventh
/// is refused at its call, and so past a cap set small.
#[test]
fn subr_depth_cap_is_reached() {
    assert_eq!(SUBR_DEPTH, 10);
    // Ten calls deep: the glyph's, then each subroutine's but the last.
    let ten = chain(SUBR_DEPTH);
    assert_eq!(analyse(&ten, 1).0, glyph(1, 0));
    let eleven = chain(SUBR_DEPTH + 1);
    let subr = Some(SubrRef::Local { fd: 0, index: 9 });
    let place = in_local(&eleven, 9, 1, 1);
    assert_eq!(
        analyse(&eleven, 1).0,
        refused(1, subr, place, Refusal::TooDeep)
    );
    let small = Caps::DEFAULT.with_subr_depth(2);
    assert_eq!(analyse_under(&chain(2), 1, small).0, glyph(1, 0));
    let three = chain(3);
    let subr = Some(SubrRef::Local { fd: 0, index: 1 });
    let place = in_local(&three, 1, 1, 1);
    assert_eq!(
        analyse_under(&three, 1, small).0,
        refused(1, subr, place, Refusal::TooDeep)
    );
}

/// A program is 65,535 bytes at the most (Appendix B), a glyph's or a
/// subroutine's: one longer is refused at its first byte, and so past a cap
/// set small.
#[test]
fn charstring_bytes_cap_is_reached() {
    assert_eq!(CHARSTRING_BYTES, 65_535);
    // `dotsection`s, two bytes each, a number where it's even, and its end.
    let program = |bytes: usize, end: O| {
        let mut tokens = vec![Op(O::Dotsection); (bytes - 1) / 2];
        if bytes.is_multiple_of(2) {
            tokens.push(N(0));
        }
        tokens.push(Op(end));
        assert_eq!(cs::program(&tokens).len(), bytes);
        tokens
    };
    let longest = font(&program(65_535, O::Endchar), &[], &[]);
    assert_eq!(analyse(&longest, 1).0, glyph(1, 0));
    let longer = font(&program(65_536, O::Endchar), &[], &[]);
    let why = Refusal::TooLong { bytes: 65_536 };
    assert_eq!(
        analyse(&longer, 1).0,
        refused(1, None, in_glyph(&longer, 1, 0), why)
    );
    let call = [N(-107), Op(O::Callsubr), Op(O::Endchar)];
    let subr = font(&call, &[&program(65_535, O::Return)], &[]);
    assert_eq!(analyse(&subr, 1).0, glyph(1, 0));
    let subr = font(&call, &[&program(65_536, O::Return)], &[]);
    let local = Some(SubrRef::Local { fd: 0, index: 0 });
    let place = in_local(&subr, 0, 0, 1);
    assert_eq!(analyse(&subr, 1).0, refused(1, local, place, why));

    let small = Caps::DEFAULT.with_charstring_bytes(10);
    let ten = font(&program(10, O::Endchar), &[], &[]);
    assert_eq!(analyse_under(&ten, 1, small).0, glyph(1, 0));
    let eleven = font(&program(11, O::Endchar), &[], &[]);
    let why = Refusal::TooLong { bytes: 11 };
    let place = in_glyph(&eleven, 1, 0);
    assert_eq!(
        analyse_under(&eleven, 1, small).0,
        refused(1, None, place, why)
    );
}

/// The transient array is 32 elements (Appendix B): a `put` or `get` of the
/// 33rd is refused, and so past a cap set small.
#[test]
fn transient_array_cap_is_reached() {
    assert_eq!(TRANSIENT_ARRAY, 32);
    let put = |i: i32, caps: Caps| {
        let tokens = [
            N(7),
            N(i),
            Op(O::Put),
            N(i),
            Op(O::Get),
            Op(O::Drop),
            Op(O::Endchar),
        ];
        let built = font(&tokens, &[], &[]);
        let place = in_glyph(&built, 1, 2);
        (analyse_under(&built, 1, caps).0, place)
    };
    assert_eq!(put(31, Caps::DEFAULT).0, glyph(1, 0));
    let (refusal, place) = put(32, Caps::DEFAULT);
    let why = Refusal::TransientIndex { index: 32 };
    assert_eq!(refusal, refused(1, None, place, why));
    let small = Caps::DEFAULT.with_transient_array(4);
    assert_eq!(put(3, small).0, glyph(1, 0));
    let (refusal, place) = put(4, small);
    let why = Refusal::TransientIndex { index: 4 };
    assert_eq!(refusal, refused(1, None, place, why));
}
