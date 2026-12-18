//! A glyph's analysis through the public API: the operator table, the
//! numbers, every refusal at its place, the calls and their numbers, the
//! ends of a program, the hints and the masks, the bias, the work, and each
//! of Appendix B's limits reached at its real value and set small.

use std::string::ToString;
use std::vec;
use std::vec::Vec;

use super::*;
use crate::charstring::Operator as O;
use crate::dict::Number;
use crate::fixture::FontAt;
use crate::fixture::charstring::{self as cs, Form, T, program};
use crate::limits::Caps;
use crate::{
    ARGUMENT_STACK, Budget, CHARSTRING_BYTES, Error, Fault, FontSet, Place, Refusal, STEM_HINTS,
    SUBR_DEPTH, Sid, Structure, TRANSIENT_ARRAY,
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
    assert_eq!(
        budget.working_used(),
        0,
        "an analysis holds no memory once it ends"
    );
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

/// The width of a glyph of [`font`]'s that states none: its Private DICT's
/// `defaultWidthX`.
const DEFAULT: Width = Width::Default(Number::Integer(300));

/// The glyph `gid`, of `stems` stems, stating no width.
fn glyph(gid: u16, stems: usize) -> Result<Glyph, Error> {
    Ok(Glyph {
        gid,
        stems,
        width: DEFAULT,
        components: None,
    })
}

/// The glyph `gid`, of `stems` stems, stating the width `delta` with
/// [`font`]'s `nominalWidthX`, 120.
fn stated(gid: u16, stems: usize, delta: Fixed) -> Result<Glyph, Error> {
    let nominal = Number::Integer(120);
    Ok(Glyph {
        gid,
        stems,
        width: Width::Stated { nominal, delta },
        components: None,
    })
}

/// `glyph`, a `seac` of `base` and `accent`, the accent offset by (`adx`,
/// `ady`).
fn seac(
    glyph: Result<Glyph, Error>,
    [base, accent]: [u16; 2],
    [adx, ady]: [i16; 2],
) -> Result<Glyph, Error> {
    let components = Components {
        base,
        accent,
        adx: int(adx),
        ady: int(ady),
    };
    glyph.map(|glyph| Glyph {
        components: Some(components),
        ..glyph
    })
}

/// The integer `n` as a [`Fixed`].
const fn int(n: i16) -> Fixed {
    Fixed::from_i16(n)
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
        Refusal::SeacInCidFont => 13,
        Refusal::SeacCode { .. } => 14,
        Refusal::SeacGlyph { .. } => 15,
        Refusal::SeacNested { .. } => 16,
        Refusal::MaskWidths { .. } => 17,
        Refusal::Random => 18,
        Refusal::AfterEndingCall => 19,
        Refusal::Arguments { .. } => 20,
        Refusal::HintOrder { .. } => 21,
        Refusal::Operand { .. } => 22,
        Refusal::TooManyOperations => 23,
    }
}

/// How many [`refusal`] numbers.
const REFUSALS: usize = 24;

/// A path that keeps nothing of what it's told.
struct Untold;

impl crate::Path for Untold {
    fn move_to(&mut self, _: crate::Point) {}
    fn line_to(&mut self, _: crate::Point) {}
    fn curve_to(&mut self, _: crate::Point, _: crate::Point, _: crate::Point) {}
    fn close(&mut self) {}
}

/// Glyph `gid` of `built`'s font, read as PDFium reads one, drawn under
/// `caps`: the error it's refused by.
fn undrawn(built: &FontAt, gid: u16, caps: Caps) -> Option<Error> {
    let mut budget = Budget::default();
    let set = FontSet::read_with(&built.data, caps, &mut budget, ()).unwrap();
    let font = set.font_as(0, crate::Reading::Pdfium, &mut budget, ());
    let drawn = font.unwrap().outline(gid, &mut Untold, &mut budget, ());
    drawn.err()
}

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

    let tokens = [N(1), N(2), Op(O::Random)];
    let random = glyph_only(&tokens);
    let place = in_glyph(&random, 1, 2);
    made(&random, default, refused(1, None, place, Refusal::Random));

    let tokens = [N(-107), Op(O::Callsubr), N(5), Op(O::Endchar)];
    let ending: &[T] = &[N(0), N(0), Op(O::Rmoveto), Op(O::Endchar)];
    let after = font(&tokens, &[ending], &[]);
    let place = in_glyph(&after, 1, 2);
    let why = Refusal::AfterEndingCall;
    made(&after, default, refused(1, None, place, why));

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

    // A `seac`'s, at its `endchar`: in a CIDFont; of code 1, which the
    // Standard Encoding doesn't encode; and of `A`, code 65, SID 34, which
    // a font of two glyphs, `.notdef` and `space`, hasn't.
    let tokens = [N(0), N(0), N(32), N(32), Op(O::Endchar)];
    let built = cs::cid_font(vec![vec![14], program(&tokens)], vec![], vec![]).build();
    let place = in_glyph(&built, 1, 4);
    made(
        &built,
        default,
        refused(1, None, place, Refusal::SeacInCidFont),
    );
    let tokens = [N(0), N(0), N(1), N(32), Op(O::Endchar)];
    let code = glyph_only(&tokens);
    let why = Refusal::SeacCode { code: int(1) };
    made(&code, default, refused(1, None, in_glyph(&code, 1, 4), why));
    let tokens = [N(0), N(0), N(65), N(32), Op(O::Endchar)];
    let named = glyph_only(&tokens);
    let why = Refusal::SeacGlyph { sid: Sid::new(34) };
    made(
        &named,
        default,
        refused(1, None, in_glyph(&named, 1, 4), why),
    );

    // A count PDFium draws nothing of the glyph at, an odd `rlineto`'s,
    // and a stem hint after the moveto, which PDFium doesn't count: each
    // analysis's, at its operator.
    let tokens = [&numbers(2)[..], &[Op(O::Rmoveto)], &numbers(3)].concat();
    let odd = glyph_only(&[&tokens[..], &[Op(O::Rlineto), Op(O::Endchar)]].concat());
    let why = Refusal::Arguments {
        operator: O::Rlineto,
        count: 3,
    };
    made(&odd, default, refused(1, None, in_glyph(&odd, 1, 6), why));
    let late = glyph_only(&[&tokens[..5], &[Op(O::Hstem), Op(O::Endchar)]].concat());
    let why = Refusal::HintOrder { operator: O::Hstem };
    made(&late, default, refused(1, None, in_glyph(&late, 1, 5), why));

    // The closure's: a component, glyph 2, `exclam`, code 33, a `seac`
    // itself, refused at glyph 1's `endchar`; and a subroutine whose mask
    // glyph 1 reads at 1 byte, 1 stem, and glyph 2 at 2, 9 stems.
    let made_by_closure = |built: &FontAt, asked: &[u16], expected: Error| {
        let mut budget = Budget::default();
        let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let mut budget = Budget::default();
        let closure = font.closure(asked, &mut budget, ());
        assert_eq!(closure.err(), Some(expected.clone()));
        assert_eq!(budget.working_used(), 0, "a refused closure holds nothing");
        let Error::Charstring {
            glyph, place, why, ..
        } = expected
        else {
            panic!("{expected:?}");
        };
        assert_eq!(place.glyph, Some(glyph));
        refusal(&why)
    };
    let tokens = [N(0), N(0), N(33), N(33), Op(O::Endchar)];
    let glyphs = vec![vec![14], program(&tokens), program(&tokens)];
    let nested = cs::font(glyphs, vec![], vec![]).build();
    let why = Refusal::SeacNested { component: 2 };
    let expected = refused(1, None, in_glyph(&nested, 1, 4), why).unwrap_err();
    made_each[made_by_closure(&nested, &[1], expected)] = true;
    let one = [
        N(1),
        N(2),
        Op(O::Hstem),
        N(-107),
        Op(O::Callsubr),
        Op(O::Endchar),
    ];
    let nine = [&numbers(18)[..], &one[2..]].concat();
    let glyphs = vec![vec![14], program(&one), program(&nine)];
    let mask = vec![program(&[
        Op(O::Hintmask),
        Raw(vec![0x80, 139]),
        Op(O::Return),
    ])];
    let widths = cs::font(glyphs, mask, vec![]).build();
    let subr = Some(SubrRef::Local { fd: 0, index: 0 });
    let why = Refusal::MaskWidths { first: 1, then: 2 };
    let expected = refused(2, subr, in_local(&widths, 0, 0, 2), why).unwrap_err();
    made_each[made_by_closure(&widths, &[1, 2], expected)] = true;

    // A drawing's as PDFium draws, alone: a subroutine's number of the 255
    // form, and a glyph of as many numbers and operators as the cap, here
    // four, refused at its fourth. Each a glyph PDFium draws nothing of.
    let made_by_drawing = |built: &FontAt, caps: Caps, expected: Result<Glyph, Error>| {
        let Err(Error::Charstring {
            glyph,
            subr,
            place,
            why,
        }) = expected
        else {
            panic!("{expected:?}");
        };
        let expected = Error::Undrawn {
            glyph,
            subr,
            place,
            why,
        };
        assert_eq!(undrawn(built, 1, caps), Some(expected));
        refusal(&why)
    };
    let tokens = [Bits(-107 << 16), Op(O::Callsubr), Op(O::Endchar)];
    let operand = font(&tokens, &[&[Op(O::Return)]], &[]);
    let why = Refusal::Operand {
        operator: O::Callsubr,
    };
    let expected = refused(1, None, in_glyph(&operand, 1, 5), why);
    made_each[made_by_drawing(&operand, default, expected)] = true;
    let tokens = [&numbers(2)[..], &[Op(O::Rmoveto), Op(O::Endchar)]].concat();
    let counted = glyph_only(&tokens);
    let why = Refusal::TooManyOperations;
    let expected = refused(1, None, in_glyph(&counted, 1, 3), why);
    let four = default.with_pdfium_operations(4);
    made_each[made_by_drawing(&counted, four, expected)] = true;
    assert_eq!(
        undrawn(&counted, 1, default.with_pdfium_operations(5)),
        None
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
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    for gid in [0, 1] {
        // `return` ends a subroutine: the byte after it never runs.
        let fd = usize::from(gid);
        let local = built.font_dicts[fd].subrs.as_ref().unwrap().objects[0];
        let after = Place::new(Structure::LocalSubrIndex, local + 2).with_glyph(gid);
        // The 0 the subroutine leaves is `endchar`'s width, stated with the
        // glyph's Font DICT's `nominalWidthX`: none, 0, and -20.25.
        let nominal = font.private(fd).unwrap().nominal_width_x();
        assert_eq!(nominal.to_f64(), [0.0, -20.25][fd]);
        let width = Width::Stated {
            nominal,
            delta: Fixed::ZERO,
        };
        let stems = 0;
        let components = None;
        let glyph = Ok(Glyph {
            gid,
            stems,
            width,
            components,
        });
        let expected = (glyph, vec![(after, Fault::AfterEnd)], 12);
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
/// ends the glyph, the bytes after it never run; after the call, and after
/// each call that led to it, a program may have its own last operator
/// alone, `endchar` or a subroutine's `return`, with no fault, and any
/// other byte is refused.
#[test]
fn a_program_ends_at_its_last_operator_or_its_last_byte() {
    let empty = font(&[], &[], &[]);
    let end = in_glyph(&empty, 1, 0);
    assert_eq!(
        analyse(&empty, 1),
        (glyph(1, 0), vec![(end, Fault::NoEnd)], 2)
    );

    let tokens = [N(1), N(2), N(3), Op(O::Hstem)];
    let no_endchar = font(&tokens, &[], &[]);
    let end = in_glyph(&no_endchar, 1, 4);
    // Its stack is `endchar`'s arguments: the width.
    assert_eq!(
        analyse(&no_endchar, 1),
        (stated(1, 1, int(1)), vec![(end, Fault::NoEnd)], 6)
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
    let expected = (glyph(1, 2), vec![(end, Fault::NoEnd)], 12);
    assert_eq!(analyse(&no_return, 1), expected);

    let ends: &[T] = &[N(1), N(2), Op(O::Hstem), Op(O::Endchar), N(7)];
    let tokens = [N(-107), Op(O::Callgsubr), Op(O::Endchar)];
    let in_subr = font(&tokens, &[], &[ends]);
    let faults = vec![(in_global(&in_subr, 0, 4, 1), Fault::AfterEnd)];
    assert_eq!(analyse(&in_subr, 1), (glyph(1, 1), faults.clone(), 9));
    // A number and `endchar` after the call: another reader, back from the
    // subroutine, would run them.
    let tokens = [N(-107), Op(O::Callgsubr), N(5), Op(O::Endchar)];
    let more = font(&tokens, &[], &[ends]);
    let why = Refusal::AfterEndingCall;
    let refusal = refused(1, None, in_glyph(&more, 1, 2), why);
    assert_eq!(analyse(&more, 1), (refusal, faults, 9));

    // The glyph's charstring ends with a call (Note 6), whose subroutine
    // calls the one that ends the glyph and then has its own `return`, or
    // `endchar`, the form §2.3 asks of it: no fault.
    let leaf: &[T] = &[N(2), N(2), Op(O::Rlineto), Op(O::Endchar)];
    let tokens = [N(0), N(0), Op(O::Rmoveto), N(-107), Op(O::Callsubr)];
    for last in [O::Return, O::Endchar] {
        let calls: &[T] = &[
            N(1),
            N(1),
            Op(O::Rlineto),
            N(-106),
            Op(O::Callsubr),
            Op(last),
        ];
        let nested = font(&tokens, &[calls, leaf], &[]);
        assert_eq!(analyse(&nested, 1), (glyph(1, 0), vec![], 17), "{last}");
    }
    // But a number before that `return`, or a `return` in the glyph's own
    // program, is refused, in the program it's in.
    let calls: &[T] = &[N(-106), Op(O::Callsubr), N(5), Op(O::Return)];
    let nested = font(&tokens, &[calls, leaf], &[]);
    let subr = Some(SubrRef::Local { fd: 0, index: 0 });
    let refusal = refused(1, subr, in_local(&nested, 0, 2, 1), why);
    assert_eq!(analyse(&nested, 1).0, refusal);
    let tokens = [N(-106), Op(O::Callsubr), Op(O::Return)];
    let returns = font(&tokens, &[calls, leaf], &[]);
    let refusal = refused(1, None, in_glyph(&returns, 1, 2), why);
    assert_eq!(analyse(&returns, 1).0, refusal);

    let tokens = [Op(O::Endchar), N(5), Op(O::Endchar)];
    let after = font(&tokens, &[], &[]);
    let faults = vec![(in_glyph(&after, 1, 1), Fault::AfterEnd)];
    assert_eq!(analyse(&after, 1), (glyph(1, 0), faults, 3));
}

/// Each hint operator declares half its arguments' stems, rounded down; a
/// mask its arguments' as `vstem`s, the first and each `cntrmask` before a
/// `hintmask` (one after a `hintmask` or a moveto, which PDFium reads no
/// byte of, is refused), and is a bit a stem, no byte for none;
/// `dotsection` leaves the stack.
#[test]
fn hints_count_stems_and_masks_are_a_bit_each() {
    let stems = |tokens: &[T]| analyse(&font(tokens, &[], &[]), 1).0;
    let end = Op(O::Endchar);
    assert_eq!(
        stems(&[N(1), N(2), N(3), Op(O::Hstem), end.clone()]),
        stated(1, 1, int(1))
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
    // A mask's arguments are stems, at the first mask and a later one
    // before any `hintmask`: nine stems make the next mask two bytes.
    let eight = [
        &numbers(16)[..],
        &[Op(O::Hstemhm), Op(O::Cntrmask), Raw(vec![0xFF])],
    ]
    .concat();
    let later = [
        &eight[..],
        &[N(1), N(2), Op(O::Cntrmask), Raw(vec![0xFF, 0x80])],
        &[Op(O::Hintmask), Raw(vec![0xFF, 0x80]), end.clone()],
    ]
    .concat();
    assert_eq!(stems(&later), glyph(1, 9));
    // After a `hintmask`, or a moveto, a mask's two arguments are refused.
    let first = [&numbers(16)[..], &[Op(O::Hstemhm)]].concat();
    for declared in [
        vec![Op(O::Hintmask), Raw(vec![0xFF])],
        vec![N(0), Op(O::Hmoveto)],
    ] {
        for operator in [O::Hintmask, O::Cntrmask] {
            let mask = [N(1), N(2), Op(operator), Raw(vec![0xFF, 0x80]), end.clone()];
            let tokens = [&first[..], &declared, &mask].concat();
            let built = font(&tokens, &[], &[]);
            let place = in_glyph(&built, 1, 17 + 2 + 2);
            let why = Refusal::HintOrder { operator };
            assert_eq!(analyse(&built, 1).0, refused(1, None, place, why));
            // One argument is no stem, and the mask is read at its length.
            let mask = [N(1), Op(operator), Raw(vec![0xFF]), end.clone()];
            let tokens = [&first[..], &declared, &mask].concat();
            assert_eq!(stems(&tokens), glyph(1, 8));
        }
    }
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
    let tokens = [N(1), N(2), Op(O::Rlineto), Op(O::Hstem), end];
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

/// A unit of work a glyph, a byte read, a call and a fault; a budget one
/// short of it is refused. An operator of three faults on one byte, and a
/// program's end of two on none, are a unit a fault, given or not: the
/// faults are no more than the work, which no sink moves.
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
    let read = set.font(0, &mut budget, ()).unwrap();
    let mut short = Budget::new(crate::Limits::DEFAULT.with_work(9));
    let error = read.glyph(1, &mut short, ());
    assert!(matches!(error, Err(Error::Exhausted(_))), "{error:?}");
    let mut exact = Budget::new(crate::Limits::DEFAULT.with_work(10));
    assert_eq!(read.glyph(1, &mut exact, ()), glyph(1, 0));

    // `rlineto` alone: no moveto before it, no arguments, and no `endchar`
    // after it, three faults on its one byte; and a number alone, `endchar`'s
    // as at the end, after the width is decided: its count and the end.
    let tokens = [Op(O::Rlineto)];
    let path = font(&tokens, &[], &[]);
    let (_, faults, work) = analyse(&path, 1);
    let kinds: Vec<Fault> = faults.iter().map(|(_, fault)| *fault).collect();
    let arguments = Fault::Arguments {
        operator: O::Rlineto,
        count: 0,
    };
    assert_eq!(kinds, [Fault::NoMoveto, arguments, Fault::NoEnd]);
    assert_eq!(work, 1 + 1 + 3);
    let tokens = [N(0), N(0), Op(O::Rmoveto), N(9)];
    let ended = font(&tokens, &[], &[]);
    let (_, faults, work) = analyse(&ended, 1);
    assert_eq!(faults.len(), 2);
    assert_eq!(work, 1 + 4 + 2);
    let set = FontSet::read(&path.data, &mut budget, ()).unwrap();
    let read = set.font(0, &mut budget, ()).unwrap();
    for limit in [4, 5] {
        let mut quiet = Budget::new(crate::Limits::DEFAULT.with_work(limit));
        let glyph = read.glyph(1, &mut quiet, ());
        assert_eq!(glyph.is_ok(), limit == 5, "{glyph:?}");
        assert_eq!(quiet.work_used(), limit);
    }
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
    // The fifth number is the width (Note 4).
    assert_eq!(stack(5, small).0, stated(1, 2, int(0)));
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
    // Its number, 0, is `endchar`'s width.
    assert_eq!(analyse_under(&ten, 1, small).0, stated(1, 0, int(0)));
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

/// What a glyph's analysis gave, with what a [`Recording`] heard of it: the
/// glyph or the error, what it heard, and the faults.
type Listened = (Result<Glyph, Error>, Vec<Heard>, Vec<(Place, Fault)>);

/// Glyph `gid` of `built`'s font analysed, with what a [`Recording`] heard
/// of it and the faults.
fn analyse_heard(built: &FontAt, gid: u16) -> Listened {
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut recording = Recording::default();
    let mut faults = Vec::new();
    let run = font.analyse(gid, &mut recording, &mut budget, &mut faults);
    (run.map(|run| run.glyph), recording.heard, faults)
}

/// What a [`Recording`] hears of a stack-clearing `operator` given the
/// integers `arguments`.
fn told(operator: Operator, arguments: &[i16]) -> Heard {
    Heard::Operator(operator, arguments.iter().map(|&n| int(n)).collect())
}

/// The fault of `operator` given `count` arguments its pattern doesn't take.
const fn arguments(operator: Operator, count: u8) -> Fault {
    Fault::Arguments { operator, count }
}

/// Each stack-clearing operator's counts of arguments (§§4.1-4.3), each
/// read with no fault; the counts beside them each faulted at the
/// operator, the stack cleared all the same (the `endchar` after it given
/// none), a hint operator's stems counted all the same; and the counts
/// PDFium draws nothing of the glyph at, each refused at the operator:
/// after a moveto for a path operator and `endchar`, and after a `hstemhm`
/// for a hint operator and a mask, so that the width is decided, given
/// none, before it.
#[test]
fn each_operator_takes_its_patterns_counts_and_faults_or_refuses_another() {
    use O::*;
    type Line<'a> = (Operator, &'a [u8], &'a [u8], &'a [u8]);
    let lines: &[Line] = &[
        (Rmoveto, &[2], &[3, 4], &[0, 1]),
        (Hmoveto, &[1], &[2], &[0]),
        (Vmoveto, &[1], &[2], &[0]),
        (Rlineto, &[2, 4, 6], &[0], &[1, 3, 5]),
        (Hlineto, &[1, 2, 3, 4], &[0], &[]),
        (Vlineto, &[1, 2, 3, 4], &[0], &[]),
        (Rrcurveto, &[6, 12, 18], &[0, 5, 7, 11, 13], &[]),
        (Hhcurveto, &[4, 5, 8, 9, 12, 13], &[0, 2, 3, 6, 7, 10], &[1]),
        (Vvcurveto, &[4, 5, 8, 9, 12, 13], &[0, 2, 3, 6, 7, 10], &[1]),
        (
            Hvcurveto,
            &[4, 5, 8, 9, 12, 13, 16, 17, 20, 21],
            &[0, 2, 3, 6, 7, 10, 11, 14, 15, 18, 19],
            &[1],
        ),
        (
            Vhcurveto,
            &[4, 5, 8, 9, 12, 13, 16, 17, 20, 21],
            &[0, 2, 3, 6, 7, 10, 11, 14, 15, 18, 19],
            &[1],
        ),
        (Rcurveline, &[8, 14, 20], &[2, 9, 15], &[0, 1, 6, 7, 12, 13]),
        (Rlinecurve, &[8, 10, 12], &[0, 6], &[1, 2, 4, 5, 7, 9, 11]),
        (Hflex, &[7], &[8], &[0, 6]),
        (Flex, &[13], &[12, 14], &[0, 11]),
        (Hflex1, &[9], &[10], &[0, 8]),
        (Flex1, &[11], &[12], &[0, 10]),
        (Endchar, &[0, 4], &[1, 5, 6], &[2, 3]),
        (Hstem, &[2, 4, 6], &[0, 1, 3, 5], &[]),
        (Vstem, &[2, 4, 6], &[0, 1, 3, 5], &[]),
        (Hstemhm, &[2, 4, 6], &[0, 1, 3, 5], &[]),
        (Vstemhm, &[2, 4, 6], &[0, 1, 3, 5], &[]),
        (Hintmask, &[0, 2, 4], &[1, 3, 5], &[]),
        (Cntrmask, &[0, 2, 4], &[1, 3, 5], &[]),
    ];
    for &(operator, read, faulted, refusals) in lines {
        let hint = matches!(
            operator,
            Hstem | Vstem | Hstemhm | Vstemhm | Hintmask | Cntrmask
        );
        let first = match hint {
            true => [N(1), N(2), Op(Hstemhm)],
            false => [N(0), N(0), Op(Rmoveto)],
        };
        for &count in refusals {
            let numbers = numbers(i32::from(count));
            let tokens = [&first[..], &numbers, &[Op(operator), Op(Endchar)]].concat();
            let built = font(&tokens, &[], &[]);
            let place = in_glyph(&built, 1, 3 + usize::from(count));
            let why = Refusal::Arguments { operator, count };
            let (glyph_read, _, made) = analyse_heard(&built, 1);
            assert_eq!(made, [], "{operator} given {count}");
            let expected = refused(1, None, place, why);
            assert_eq!(glyph_read, expected, "{operator} given {count}");
        }
        for (&count, faults) in read
            .iter()
            .map(|c| (c, false))
            .chain(faulted.iter().map(|c| (c, true)))
        {
            // `endchar`'s last 4 are a `seac`'s, of `space`, code 32, glyph
            // 1: its 4, and the last of more, faulted.
            let seac_of = operator == Endchar && count >= 4;
            let values: Vec<i16> = match seac_of {
                true => (0..i16::from(count) - 2).chain([32, 32]).collect(),
                false => (0..i16::from(count)).collect(),
            };
            let numbers: Vec<T> = values.iter().map(|&v| N(i32::from(v))).collect();
            let mut tokens = [&first[..], &numbers, &[Op(operator)]].concat();
            let stems = 1 + usize::from(count / 2) * usize::from(hint);
            if matches!(operator, Hintmask | Cntrmask) {
                tokens.push(Raw(vec![0; stems.div_ceil(8)]));
            }
            if operator != Endchar {
                tokens.push(Op(Endchar));
            }
            let built = font(&tokens, &[], &[]);
            let place = in_glyph(&built, 1, 3 + usize::from(count));
            let expected: Vec<(Place, Fault)> = match faults {
                true => vec![(place, arguments(operator, count))],
                false => vec![],
            };
            let (glyph_read, heard, made) = analyse_heard(&built, 1);
            assert_eq!(made, expected, "{operator} given {count}");
            let stems = stems * usize::from(hint);
            let expected = match seac_of {
                true => {
                    let offsets = [values[values.len() - 4], values[values.len() - 3]];
                    seac(glyph(1, stems), [1, 1], offsets)
                }
                false => glyph(1, stems),
            };
            assert_eq!(glyph_read, expected, "{operator} given {count}");
            // Told with each argument, the pattern's or not.
            let told = told(operator, &values);
            assert_eq!(heard[1], told, "{operator} given {count}");
            // The stack cleared: the `endchar` after it given none.
            if operator != Endchar {
                assert_eq!(heard.last(), Some(&Heard::Operator(Endchar, vec![])));
            }
        }
    }
}

/// Each of Note 4's operators (§4.1), first in a glyph, gives the width
/// where it's given one more argument than its pattern takes, by parity,
/// and decides that there's none where it isn't: the width never among the
/// arguments it's told with. A mask's implicit `vstem`s with a width and
/// without.
#[test]
fn each_of_note_4s_operators_first_gives_a_width_or_none() {
    use O::*;
    let firsts: &[(Operator, &[i16], usize)] = &[
        (Hstem, &[10, 20], 1),
        (Vstem, &[10, 20], 1),
        (Hstemhm, &[10, 20, 30, 40], 2),
        (Vstemhm, &[10, 20], 1),
        (Hintmask, &[10, 20], 1),
        (Cntrmask, &[10, 20, 30, 40], 2),
        (Rmoveto, &[5, 6], 0),
        (Hmoveto, &[5], 0),
        (Vmoveto, &[5], 0),
        (Endchar, &[], 0),
    ];
    for &(operator, pattern, stems) in firsts {
        for width in [None, Some(-77), Some(0)] {
            let mut tokens: Vec<T> = width.iter().map(|&w| N(i32::from(w))).collect();
            tokens.extend(pattern.iter().map(|&n| N(i32::from(n))));
            tokens.push(Op(operator));
            if matches!(operator, Hintmask | Cntrmask) {
                tokens.push(Raw(vec![[0x80, 0xC0][stems - 1]]));
            }
            if operator != Endchar {
                tokens.push(Op(Endchar));
            }
            let built = font(&tokens, &[], &[]);
            let (read, heard, faults) = analyse_heard(&built, 1);
            let expected = match width {
                Some(w) => stated(1, stems, int(w)),
                None => glyph(1, stems),
            };
            assert_eq!((read, faults), (expected, vec![]), "{operator} {width:?}");
            assert_eq!(heard[0], told(operator, pattern), "{operator} {width:?}");
        }
    }
}

/// An operator not of Note 4's list first (a path operator, `NoMoveto`)
/// decides no width, given an odd count or an even one: the next of the
/// list's does. One of the list's after the first decides none.
#[test]
fn only_the_first_of_note_4s_operators_decides_the_width() {
    use O::*;
    for count in [2, 3] {
        let tokens = [
            &numbers(count)[..],
            &[Op(Hlineto), N(9), N(5), Op(Hmoveto), N(4), Op(Endchar)],
        ]
        .concat();
        let built = font(&tokens, &[], &[]);
        let hlineto = in_glyph(&built, 1, at(&tokens, usize::try_from(count).unwrap()));
        let endchar = in_glyph(&built, 1, at(&tokens, tokens.len() - 1));
        let faults = vec![(hlineto, Fault::NoMoveto), (endchar, arguments(Endchar, 1))];
        let (read, heard, made) = analyse_heard(&built, 1);
        assert_eq!((read, made), (stated(1, 0, int(9)), faults), "{count}");
        let all: Vec<i16> = (0..i16::try_from(count).unwrap()).collect();
        let expected = [
            told(Hlineto, &all),
            told(Hmoveto, &[5]),
            told(Endchar, &[4]),
        ];
        assert_eq!(heard, expected);
    }
}

/// The width given in a subroutine, the glyph's first stack-clearing
/// operator in its first call; and given in the glyph to an operator in
/// a subroutine.
#[test]
fn a_width_is_given_across_a_call() {
    use O::*;
    let rmoveto: &[T] = &[N(55), N(0), N(0), Op(Rmoveto), Op(Return)];
    let tokens = [N(-107), Op(Callsubr), N(10), Op(Hlineto), Op(Endchar)];
    let built = font(&tokens, &[rmoveto], &[]);
    let (read, heard, faults) = analyse_heard(&built, 1);
    assert_eq!((read, faults), (stated(1, 0, int(55)), vec![]));
    assert_eq!(heard[0], told(Rmoveto, &[0, 0]));

    let bare: &[T] = &[Op(Rmoveto), Op(Return)];
    let tokens = [N(56), N(1), N(2), N(-107), Op(Callgsubr), Op(Endchar)];
    let built = font(&tokens, &[], &[bare]);
    let (read, heard, faults) = analyse_heard(&built, 1);
    assert_eq!((read, faults), (stated(1, 0, int(56)), vec![]));
    assert_eq!(heard[0], told(Rmoveto, &[1, 2]));
}

/// `endchar` given 1 argument, a width, and 5, a width and the 4 of
/// Appendix C's `seac`, each read, the second naming its components; given
/// either after the width is decided, faulted, and given more than four, a
/// width aside or none, faulted with its last four read as a `seac`'s, as
/// other readers read them; given two or three, of which PDFium draws
/// nothing, refused. A glyph that ends without `endchar` ends as at one,
/// the stack its arguments: a width, or a count faulted one past its last
/// byte.
#[test]
fn endchar_is_given_a_width_and_four_or_none() {
    use O::*;
    let one = font(&[N(7), Op(Endchar)], &[], &[]);
    let (read, heard, faults) = analyse_heard(&one, 1);
    assert_eq!(
        (read, heard, faults),
        (stated(1, 0, int(7)), vec![told(Endchar, &[])], vec![])
    );
    // Code 32 is the Standard Encoding's `space`, SID 1, glyph 1 here.
    let five = font(&[N(7), N(1), N(2), N(32), N(32), Op(Endchar)], &[], &[]);
    let (read, heard, faults) = analyse_heard(&five, 1);
    let told_seac = told(Endchar, &[1, 2, 32, 32]);
    let expected = seac(stated(1, 0, int(7)), [1, 1], [1, 2]);
    assert_eq!((read, heard, faults), (expected, vec![told_seac], vec![]));
    let moved = [N(0), N(0), Op(Rmoveto)];
    for (before, given, components) in [
        (&moved[..], &[N(1)][..], false),
        (&moved[..], &[N(9), N(1), N(2), N(32), N(32)][..], true),
        (&[][..], &[N(9), N(8), N(1), N(2), N(32), N(32)][..], true),
    ] {
        let tokens = [before, given, &[Op(Endchar)]].concat();
        let built = font(&tokens, &[], &[]);
        let place = in_glyph(&built, 1, at(&tokens, tokens.len() - 1));
        let count = u8::try_from(given.len()).unwrap();
        let faults = vec![(place, arguments(Endchar, count))];
        let expected = match components {
            true => seac(glyph(1, 0), [1, 1], [1, 2]),
            false => glyph(1, 0),
        };
        let (read, _, analysed) = analyse_heard(&built, 1);
        assert_eq!((read, analysed), (expected, faults), "{given:?}");
    }
    // Two or three, the glyph's first operator, a width among them, or
    // after a moveto.
    for (before, given) in [
        (&[][..], &[N(5), N(32)][..]),
        (&[][..], &[N(5), N(32), N(32)][..]),
        (&moved[..], &[N(32), N(32)][..]),
        (&moved[..], &[N(5), N(32), N(32)][..]),
    ] {
        let tokens = [before, given, &[Op(Endchar)]].concat();
        let built = font(&tokens, &[], &[]);
        let place = in_glyph(&built, 1, at(&tokens, tokens.len() - 1));
        let count = u8::try_from(given.len()).unwrap();
        let operator = Endchar;
        let why = Refusal::Arguments { operator, count };
        let (read, _, analysed) = analyse_heard(&built, 1);
        assert_eq!((read, analysed), (refused(1, None, place, why), vec![]));
    }

    // No `endchar`: its stack a width, and a count faulted.
    let width = font(&[N(44)], &[], &[]);
    let end = in_glyph(&width, 1, 1);
    let (read, heard, faults) = analyse_heard(&width, 1);
    assert_eq!(
        (read, faults),
        (stated(1, 0, int(44)), vec![(end, Fault::NoEnd)])
    );
    assert_eq!(heard, [told(Endchar, &[])]);
    let tokens = [N(0), N(0), Op(Rmoveto), N(44)];
    let past = font(&tokens, &[], &[]);
    let end = in_glyph(&past, 1, 4);
    let faults = vec![(end, Fault::NoEnd), (end, arguments(Endchar, 1))];
    assert_eq!(analyse_heard(&past, 1).2, faults);
    assert_eq!(analyse_heard(&past, 1).0, glyph(1, 0));
}

/// A width before `dotsection`, which leaves the stack, is the width of the
/// operator after it.
#[test]
fn a_width_before_dotsection_is_the_next_operators() {
    use O::*;
    let tokens = [N(33), Op(Dotsection), N(5), Op(Hmoveto), Op(Endchar)];
    let built = font(&tokens, &[], &[]);
    let (read, heard, faults) = analyse_heard(&built, 1);
    assert_eq!((read, faults), (stated(1, 0, int(33)), vec![]));
    assert_eq!(heard, [told(Hmoveto, &[5]), told(Endchar, &[])]);
}

/// A glyph's width is its own Private DICT's: in a CIDFont, its Font
/// DICT's, `defaultWidthX` or `nominalWidthX` with the number it gives, an
/// integer or a real; and [`Width::to_f64`] their sum.
#[test]
fn a_width_is_of_the_glyphs_private_dict() {
    let glyphs = [
        program(&[Op(O::Endchar)]),
        program(&[Op(O::Endchar)]),
        program(&[N(10), Op(O::Endchar)]),
        program(&[Bits(0x0064_8000), Op(O::Endchar)]),
    ];
    let built = cs::cid_font(glyphs.to_vec(), Vec::new(), Vec::new()).build();
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let width = |gid| font.glyph(gid, &mut Budget::default(), ()).unwrap().width();
    let private = |fd: usize| font.private(fd).unwrap();
    assert_eq!(width(0), Width::Default(Number::Integer(500)));
    assert_eq!(width(1), Width::Default(private(1).default_width_x()));
    let delta = Fixed::from_i16(10);
    let nominal = Number::Integer(0);
    assert_eq!(width(2), Width::Stated { nominal, delta });
    let delta = Fixed::from_bits(0x0064_8000);
    let nominal = private(1).nominal_width_x();
    assert_eq!(width(3), Width::Stated { nominal, delta });
    let advances = [0, 1, 2, 3].map(|gid| width(gid).to_f64());
    assert_eq!(advances, [500.0, 250.5, 10.0, 100.5 - 20.25]);
}

/// §3.1's order: the stem hints before any mask or path operator, the
/// horizontal before the vertical, and a mask's implicit `vstem`s at the
/// first mask before any path. Out of it where PDFium counts the stems as
/// the note does, before any `hintmask` or moveto, each is faulted at its
/// operator, its stems declared all the same; a stem hint operator after a
/// `hintmask` or a moveto, which PDFium counts no stem of, is refused. A
/// mask without arguments after a path, or after another mask, is in order.
#[test]
fn hints_out_of_order_are_faulted_or_refused() {
    use O::*;
    let mask = |bits: u8| Raw(vec![bits]);
    // Refused: a stem after a `hintmask`, and after a moveto.
    let declared = [
        vec![N(1), N(2), Op(Hstemhm), Op(Hintmask), mask(0x80)],
        vec![N(0), N(0), Op(Rmoveto)],
        vec![N(0), Op(Vmoveto)],
    ];
    for before in declared {
        for operator in [Hstem, Vstem, Hstemhm, Vstemhm] {
            let tokens = [&before[..], &[N(3), N(4), Op(operator), Op(Endchar)]].concat();
            let built = font(&tokens, &[], &[]);
            let place = in_glyph(&built, 1, at(&tokens, tokens.len() - 2));
            let why = Refusal::HintOrder { operator };
            let (read, _, faults) = analyse_heard(&built, 1);
            assert_eq!((read, faults), (refused(1, None, place, why), vec![]));
        }
    }
    let cases: Vec<(Vec<T>, Option<Operator>, usize)> = vec![
        // A stem after a `cntrmask`.
        (
            vec![
                N(1),
                N(2),
                Op(Hstemhm),
                Op(Cntrmask),
                mask(0x80),
                N(3),
                N(4),
                Op(Vstem),
            ],
            Some(Vstem),
            2,
        ),
        // The horizontal after the vertical.
        (
            vec![N(1), N(2), Op(Vstem), N(3), N(4), Op(Hstem)],
            Some(Hstem),
            2,
        ),
        (
            vec![N(1), N(2), Op(Vstemhm), N(3), N(4), Op(Hstemhm)],
            Some(Hstemhm),
            2,
        ),
        // A later mask's arguments, after a `cntrmask`.
        (
            vec![
                N(1),
                N(2),
                Op(Hstemhm),
                Op(Cntrmask),
                mask(0x80),
                N(3),
                N(4),
                Op(Cntrmask),
                mask(0xC0),
            ],
            Some(Cntrmask),
            2,
        ),
        (
            vec![
                N(1),
                N(2),
                Op(Hstemhm),
                Op(Cntrmask),
                mask(0x80),
                N(3),
                N(4),
                Op(Hintmask),
                mask(0xC0),
            ],
            Some(Hintmask),
            2,
        ),
        // In order: masks without arguments after a path and after a mask,
        // the vertical after the horizontal, and a mask's first arguments.
        (
            vec![
                N(1),
                N(2),
                Op(Hstem),
                N(3),
                N(4),
                Op(Vstemhm),
                N(5),
                N(6),
                Op(Hintmask),
                mask(0xE0),
                N(0),
                N(0),
                Op(Rmoveto),
                Op(Cntrmask),
                mask(0xE0),
                Op(Hintmask),
                mask(0x20),
            ],
            None,
            3,
        ),
    ];
    for (tokens, out_of_order, stems) in cases {
        let tokens = [&tokens[..], &[Op(Endchar)]].concat();
        let built = font(&tokens, &[], &[]);
        let last = tokens.iter().rposition(|token| matches!(token, Op(operator) if *operator != Endchar && Some(*operator) == out_of_order));
        let expected: Vec<(Place, Fault)> = match (out_of_order, last) {
            (Some(operator), Some(i)) => {
                vec![(
                    in_glyph(&built, 1, at(&tokens, i)),
                    Fault::HintOrder { operator },
                )]
            }
            _ => vec![],
        };
        let (read, _, faults) = analyse_heard(&built, 1);
        assert_eq!(
            (read, faults),
            (glyph(1, stems), expected),
            "{out_of_order:?}"
        );
    }
}

/// A path operator before the glyph's first moveto is faulted at it, in a
/// subroutine too: each of §4.1's but the movetos, given a count it takes,
/// and given one more, which isn't a width: none of them decides it, so the
/// `endchar` after it, given one, does. (One more of `rlineto`'s or
/// `rlinecurve`'s is a count the glyph is refused at.)
#[test]
fn a_path_before_the_first_moveto_is_faulted() {
    use O::*;
    // Each operator, a count it takes, and whether it takes one more.
    for (operator, count, more) in [
        (Rlineto, 2, false),
        (Hlineto, 1, true),
        (Vlineto, 1, true),
        (Rrcurveto, 6, false),
        (Hhcurveto, 4, true),
        (Vvcurveto, 4, true),
        (Hvcurveto, 4, true),
        (Vhcurveto, 4, true),
        (Rcurveline, 8, false),
        (Rlinecurve, 8, false),
        (Hflex, 7, false),
        (Flex, 13, false),
        (Hflex1, 9, false),
        (Flex1, 11, false),
    ] {
        for (count, faulted) in [(count, false), (count + 1, !more)] {
            let tokens = [&numbers(count)[..], &[Op(operator), N(9), Op(Endchar)]].concat();
            let built = font(&tokens, &[], &[]);
            let place = in_glyph(&built, 1, at(&tokens, usize::try_from(count).unwrap()));
            let (read, _, made) = analyse_heard(&built, 1);
            // One more of `rlineto`'s or `rlinecurve`'s is an odd count,
            // which PDFium draws nothing of: refused before anything's
            // told.
            if faulted && matches!(operator, Rlineto | Rlinecurve) {
                let count = u8::try_from(count).unwrap();
                let why = Refusal::Arguments { operator, count };
                let expected = refused(1, None, place, why);
                assert_eq!((read, made), (expected, vec![]), "{operator} {count}");
                continue;
            }
            let mut faults = vec![(place, Fault::NoMoveto)];
            if faulted {
                faults.push((place, arguments(operator, u8::try_from(count).unwrap())));
            }
            assert_eq!(
                (read, made),
                (stated(1, 0, int(9)), faults),
                "{operator} {count}"
            );
        }
    }
    let subr: &[T] = &[N(1), N(2), Op(Rlineto), Op(Return)];
    let tokens = [N(-107), Op(Callsubr), N(0), N(0), Op(Rmoveto), Op(Endchar)];
    let built = font(&tokens, &[subr], &[]);
    let place = in_local(&built, 0, 2, 1);
    assert_eq!(analyse_heard(&built, 1).2, [(place, Fault::NoMoveto)]);
}

/// A mask's bits past its stems are zero, or faulted at its last byte; a
/// mask where no stem is declared reads no byte, faulted at its operator.
#[test]
fn a_masks_bits_past_its_stems_are_zero_and_a_mask_needs_stems() {
    use O::*;
    for (stems, bytes, faulted) in [
        (1, vec![0x80], false),
        (1, vec![0x40], true),
        (1, vec![0x01], true),
        (7, vec![0xFE], false),
        (7, vec![0x01], true),
        (8, vec![0xFF], false),
        (9, vec![0xFF, 0x80], false),
        (9, vec![0x00, 0x40], true),
    ] {
        let tokens = [
            &numbers(i32::try_from(stems * 2).unwrap())[..],
            &[Op(Hstemhm), Op(Hintmask), Raw(bytes.clone()), Op(Endchar)],
        ]
        .concat();
        let built = font(&tokens, &[], &[]);
        let last = at(&tokens, tokens.len() - 1) - 1;
        let expected = match faulted {
            true => vec![(in_glyph(&built, 1, last), Fault::MaskBits)],
            false => vec![],
        };
        let (read, heard, faults) = analyse_heard(&built, 1);
        assert_eq!((read, faults), (glyph(1, stems), expected), "{bytes:?}");
        assert_eq!(heard[2], Heard::Mask(Hintmask, bytes));
    }
    for operator in [Hintmask, Cntrmask] {
        let tokens = [Op(operator), N(0), N(0), Op(Rmoveto), Op(Endchar)];
        let built = font(&tokens, &[], &[]);
        let place = in_glyph(&built, 1, 0);
        let (read, heard, faults) = analyse_heard(&built, 1);
        assert_eq!(
            (read, faults),
            (glyph(1, 0), vec![(place, Fault::MaskWithoutStems)])
        );
        let expected = [
            told(operator, &[]),
            Heard::Mask(operator, vec![]),
            told(Rmoveto, &[0, 0]),
            told(Endchar, &[]),
        ];
        assert_eq!(heard, expected);
    }
}

/// What each operator tells the run's listener, in order, through a call:
/// each stack-clearing operator its arguments, the width never among them,
/// each mask its bytes after its implicit `vstem`s; `dotsection`, the calls
/// and §4.4-4.6's operators nothing.
#[test]
fn each_operator_tells_the_listener_its_arguments() {
    use O::*;
    let n = |values: &[i32]| values.iter().map(|&v| N(v)).collect::<Vec<T>>();
    let tokens: Vec<T> = [
        n(&[77, 1, 2]),
        vec![Op(Hstemhm)],
        n(&[3, 4]),
        vec![Op(Hintmask), Raw(vec![0xC0])],
        n(&[5, 6]),
        vec![Op(Rmoveto), Op(Dotsection)],
        n(&[7]),
        vec![Op(Hlineto)],
        n(&[8]),
        vec![Op(Vlineto)],
        n(&[9, 10]),
        vec![Op(Rlineto)],
        n(&[1, 2, 3, 4, 5, 6]),
        vec![Op(Rrcurveto)],
        n(&[1, 2, 3, 4, 5]),
        vec![Op(Hhcurveto)],
        n(&[1, 2, 3, 4]),
        vec![Op(Vvcurveto)],
        n(&[1, 2, 3, 4, 5, 6, 7, 8, 9]),
        vec![Op(Hvcurveto)],
        n(&[1, 2, 3, 4]),
        vec![Op(Vhcurveto)],
        n(&[1, 2, 3, 4, 5, 6, 7, 8]),
        vec![Op(Rcurveline)],
        n(&[1, 2, 3, 4, 5, 6, 7, 8]),
        vec![Op(Rlinecurve)],
        n(&[1, 2, 3, 4, 5, 6, 7]),
        vec![Op(Hflex)],
        n(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]),
        vec![Op(Flex)],
        n(&[1, 2, 3, 4, 5, 6, 7, 8, 9]),
        vec![Op(Hflex1)],
        n(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
        vec![Op(Flex1)],
        vec![Op(Cntrmask), Raw(vec![0x40])],
        n(&[2, 3]),
        vec![Op(Add)],
        vec![Op(Hmoveto)],
        n(&[-107]),
        vec![Op(Callsubr)],
        n(&[1, 2, 32, 32]),
        vec![Op(Endchar)],
    ]
    .concat();
    let subr: &[T] = &[N(12), Op(Vmoveto), Op(Return)];
    let built = font(&tokens, &[subr], &[]);
    let (read, heard, faults) = analyse_heard(&built, 1);
    let expected = seac(stated(1, 2, int(77)), [1, 1], [1, 2]);
    assert_eq!((read, faults), (expected, vec![]));
    let expected = [
        told(Hstemhm, &[1, 2]),
        told(Hintmask, &[3, 4]),
        Heard::Mask(Hintmask, vec![0xC0]),
        told(Rmoveto, &[5, 6]),
        told(Hlineto, &[7]),
        told(Vlineto, &[8]),
        told(Rlineto, &[9, 10]),
        told(Rrcurveto, &[1, 2, 3, 4, 5, 6]),
        told(Hhcurveto, &[1, 2, 3, 4, 5]),
        told(Vvcurveto, &[1, 2, 3, 4]),
        told(Hvcurveto, &[1, 2, 3, 4, 5, 6, 7, 8, 9]),
        told(Vhcurveto, &[1, 2, 3, 4]),
        told(Rcurveline, &[1, 2, 3, 4, 5, 6, 7, 8]),
        told(Rlinecurve, &[1, 2, 3, 4, 5, 6, 7, 8]),
        told(Hflex, &[1, 2, 3, 4, 5, 6, 7]),
        told(Flex, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]),
        told(Hflex1, &[1, 2, 3, 4, 5, 6, 7, 8, 9]),
        told(Flex1, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
        told(Cntrmask, &[]),
        Heard::Mask(Cntrmask, vec![0x40]),
        told(Hmoveto, &[5]),
        told(Vmoveto, &[12]),
        told(Endchar, &[1, 2, 32, 32]),
    ];
    assert_eq!(heard, expected);
}

/// PDFium's `sqrt` rounds the exact root to the nearest unit: 0's is 0, a
/// negative number has none, and a square of `root² + root` units, whose
/// exact root is just short of `root + ½`, rounds down; one more unit, up.
#[test]
fn the_nearest_root_rounds_to_the_nearest_unit() {
    assert_eq!(Fixed(0).nearest_sqrt(), Some(Fixed(0)));
    assert_eq!(Fixed(-1).nearest_sqrt(), None);
    assert_eq!(Fixed(i32::MIN).nearest_sqrt(), None);
    // 65,535 units: their square in units is 65,535 × 65,536, root² +
    // root for a root of 65,535, so the exact root is 65,535.49999...
    assert_eq!(Fixed(65_535).nearest_sqrt(), Some(Fixed(65_535)));
    // 65,536 units, 1: its root is 1 exactly.
    assert_eq!(Fixed(65_536).nearest_sqrt(), Some(Fixed(65_536)));
    // 2 units: sqrt(2 × 65,536) is 362.04, so 362; 3 units, 443.4, so 443.
    assert_eq!(Fixed(2).nearest_sqrt(), Some(Fixed(362)));
    assert_eq!(Fixed(3).nearest_sqrt(), Some(Fixed(443)));
}
