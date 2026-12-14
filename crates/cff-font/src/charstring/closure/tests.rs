//! A `seac`'s components and a closure through the public API: the
//! components found by their names' SIDs, the closure of a glyph and of a
//! set, a global subroutine shared by two Font DICTs, the masks' widths, a
//! nested `seac`, and what a closure charges, holds and gives back.

use std::format;
use std::vec;
use std::vec::Vec;

use super::*;
use crate::charstring::summary::ROOT;
use crate::charstring::{Components, Fixed, Glyph, Operator as O, Width};
use crate::dict::Number;
use crate::fixture::charstring::{self as cs, T, program};
use crate::fixture::{FontAt, charset_0};
use crate::{Exhausted, Font, FontSet, Limits, Place, PredefinedEncoding, Sid, Structure};

use T::{Bits, N, Op, Raw};

/// The font `built` holds, read under the default limits, given to `then`.
fn with_font<R>(built: &FontAt, then: impl FnOnce(&Font<'_>) -> R) -> R {
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    then(&font)
}

/// What a closure call gave: the closure or the error, its faults, the work
/// it took and the memory it held after.
type Closed = (Result<Closure, Error>, Vec<(Place, Fault)>, u64, usize);

/// The closure of `asked` in `font` under `limits`.
fn close(font: &Font<'_>, asked: &[u16], limits: Limits) -> Closed {
    let mut budget = Budget::new(limits);
    let mut faults = Vec::new();
    let closure = font.closure(asked, &mut budget, &mut faults);
    let held = budget.working_used();
    if let Ok(closure) = &closure {
        assert_eq!(held, closure.held());
    }
    (closure, faults, budget.work_used(), held)
}

/// What a closure holds, as lists: the glyphs, the global subroutines,
/// each Private DICT's local ones up to `fds`, and the shared ones.
type Sets = (Vec<u16>, Vec<u16>, Vec<Vec<u16>>, Vec<u16>);

/// [`Sets`] of `closure`.
fn sets(closure: &Closure, fds: usize) -> Sets {
    let local = (0..fds).map(|fd| closure.local_subrs(fd).collect());
    (
        closure.glyphs().collect(),
        closure.global_subrs().collect(),
        local.collect(),
        closure.shared_global_subrs().collect(),
    )
}

/// The integer `n` as a [`Fixed`].
const fn int(n: i16) -> Fixed {
    Fixed::from_i16(n)
}

/// The place `offset` bytes into glyph `gid`'s charstring.
fn in_glyph(built: &FontAt, gid: u16, offset: usize) -> Place {
    let at = built.charstrings.objects[usize::from(gid)] + offset;
    Place::new(Structure::CharStringsIndex, at).with_glyph(gid)
}

/// A `seac`'s `endchar` of `base` and `accent`, the accent offset by (`adx`,
/// `ady`).
fn seac(adx: i32, ady: i32, base: i32, accent: i32) -> Vec<T> {
    vec![N(adx), N(ady), N(base), N(accent), Op(O::Endchar)]
}

/// A font of four glyphs whose glyph 2 is `glyph`, its charset naming
/// glyphs 1 to 3 `names`, and its String INDEX `strings`.
fn accented(glyph: &[T], names: &[u16], strings: Vec<Vec<u8>>) -> FontAt {
    let drawn = program(&[N(0), N(0), Op(O::Rmoveto)]);
    let glyphs = vec![vec![14], vec![14], program(glyph), drawn];
    let mut font = cs::font(glyphs, vec![], vec![]);
    font.charset = Some(charset_0(names));
    font.set.strings = strings;
    font.build()
}

/// `glyph` of [`accented`]'s refused: what's refused, at its `endchar`.
fn seac_refused(glyph: &[T], names: &[u16], strings: Vec<Vec<u8>>) -> Refusal {
    let built = accented(glyph, names, strings);
    let place = in_glyph(&built, 2, cs::places(glyph)[glyph.len() - 1]);
    let analysed = with_font(&built, |font| font.glyph(2, &mut Budget::default(), ()));
    let Err(Error::Charstring {
        glyph: 2,
        subr: None,
        place: at,
        why,
    }) = analysed
    else {
        panic!("{analysed:?}");
    };
    assert_eq!(at, place);
    why
}

/// A `seac`'s components are the glyphs its codes' names are, by SID: the
/// Standard Encoding's for the code, and the charset's glyph of the SID,
/// whatever the GIDs. `Font::glyph` names them and analyses neither. A code
/// that isn't an integer the Standard Encoding encodes, the base's first,
/// and a name whose SID the charset hasn't, are refused at the `endchar`;
/// a glyph named by a copy of a standard string in the String INDEX isn't
/// the standard string's glyph.
#[test]
fn a_seacs_components_are_found_by_their_names_sids() {
    // `A` is code 65, SID 34; `acute` code 194, SID 125; `Aacute` SID 171.
    let standard = PredefinedEncoding::Standard;
    assert_eq!(
        (standard.sid(65), standard.sid(194)),
        (Sid::new(34), Sid::new(125))
    );
    // Glyph 1 `acute`, 2 `Aacute`, 3 `A`: the components are 3 and 1.
    let names = [125, 171, 34];
    let tokens = seac(50, -10, 65, 194);
    let built = accented(&tokens, &names, vec![]);
    let glyph = with_font(&built, |font| {
        let mut budget = Budget::default();
        let glyph = font.glyph(2, &mut budget, ()).unwrap();
        // The glyph and its bytes: no component analysed.
        assert_eq!(budget.work_used(), 1 + program(&tokens).len() as u64);
        glyph
    });
    let components = Components {
        base: 3,
        accent: 1,
        adx: int(50),
        ady: int(-10),
    };
    assert_eq!(glyph.components(), Some(components));
    assert_eq!(glyph.width(), Width::Default(Number::Integer(300)));
    // With a width before it.
    let built = accented(&[&[N(7)][..], &tokens].concat(), &names, vec![]);
    let glyph = with_font(&built, |font| {
        font.glyph(2, &mut Budget::default(), ()).unwrap()
    });
    assert_eq!(glyph.components(), Some(components));
    let nominal = Number::Integer(120);
    let delta = int(7);
    assert_eq!(glyph.width(), Width::Stated { nominal, delta });

    // The codes refused, the base's first: past a byte, below 0, `.notdef`'s,
    // and the accent's after a good base; and one with a fraction.
    for (base, accent) in [(256, 194), (-1, 194), (0, 194), (65, 0), (65, 1)] {
        let why = seac_refused(&seac(0, 0, base, accent), &names, vec![]);
        let wrong = if base == 65 { accent } else { base };
        let code = Fixed::from_i16(i16::try_from(wrong).unwrap());
        assert_eq!(why, Refusal::SeacCode { code }, "{base} {accent}");
    }
    let half = (65 << 16) | 0x8000;
    let tokens = [N(0), N(0), Bits(half), N(194), Op(O::Endchar)];
    let code = Fixed::from_bits(half);
    assert_eq!(
        seac_refused(&tokens, &names, vec![]),
        Refusal::SeacCode { code }
    );
    // `A` unnamed; named by SID 391, the String INDEX's `A`; and `acute`
    // unnamed.
    let tokens = seac(0, 0, 65, 194);
    let sid = Sid::new(34);
    let why = seac_refused(&tokens, &[125, 171, 36], vec![]);
    assert_eq!(why, Refusal::SeacGlyph { sid });
    let why = seac_refused(&tokens, &[125, 171, 391], vec![b"A".to_vec()]);
    assert_eq!(why, Refusal::SeacGlyph { sid });
    let sid = Sid::new(125);
    let why = seac_refused(&tokens, &[34, 171, 36], vec![]);
    assert_eq!(why, Refusal::SeacGlyph { sid });
}

/// An `endchar` of five arguments past the width reads its last four as a
/// `seac`'s, as other readers do, with the count's fault: the closure keeps
/// the components they draw.
#[test]
fn a_closure_keeps_the_components_of_a_seac_given_more_than_four() {
    let drawn = program(&[N(0), N(0), Op(O::Rmoveto), Op(O::Endchar)]);
    let five = [
        N(0),
        N(0),
        Op(O::Rmoveto),
        N(9),
        N(0),
        N(0),
        N(33),
        N(34),
        Op(O::Endchar),
    ];
    let glyphs = vec![vec![14], vec![14], drawn.clone(), drawn, program(&five)];
    let built = cs::font(glyphs, vec![], vec![]).build();
    with_font(&built, |font| {
        let (closure, faults, _, _) = close(font, &[4], Limits::DEFAULT);
        let place = in_glyph(&built, 4, cs::places(&five)[five.len() - 1]);
        let operator = O::Endchar;
        assert_eq!(faults, [(place, Fault::Arguments { operator, count: 5 })]);
        let glyphs: Vec<u16> = closure.unwrap().glyphs().collect();
        assert_eq!(glyphs, [2, 3, 4]);
    });
}

/// A font of seven glyphs, the default charset's names, ISOAdobe's (GID
/// and SID alike: 2 `exclam`, code 33; 3 `quotedbl`, code 34), whose
/// glyphs call three local and three global subroutines: 1 locals 0 and 1;
/// 2 local 1 and global 0; 3 global 1, which calls local 0; 4 a `seac` of
/// 2 and 3, 5 a `seac` of 3 and 3; 0 and 6 nothing. Local 2 and global 2
/// are called by none.
fn seven() -> FontAt {
    let ret = Op(O::Return);
    let end = Op(O::Endchar);
    let local = [
        vec![N(10), N(20), Op(O::Hstem), ret.clone()],
        vec![N(0), N(0), Op(O::Rmoveto), ret.clone()],
        vec![ret.clone()],
    ];
    let global = [
        vec![N(5), N(5), Op(O::Rlineto), ret.clone()],
        vec![N(-107), Op(O::Callsubr), ret.clone()],
        vec![ret],
    ];
    let glyphs = [
        vec![end.clone()],
        vec![
            N(-107),
            Op(O::Callsubr),
            N(-106),
            Op(O::Callsubr),
            end.clone(),
        ],
        vec![
            N(-106),
            Op(O::Callsubr),
            N(-107),
            Op(O::Callgsubr),
            end.clone(),
        ],
        vec![N(-106), Op(O::Callgsubr), end.clone()],
        seac(0, 0, 33, 34),
        seac(0, 0, 34, 34),
        vec![end],
    ];
    let programs = |programs: &[Vec<T>]| programs.iter().map(|p| program(p)).collect();
    cs::font(programs(&glyphs), programs(&local), programs(&global)).build()
}

/// The closure of a glyph and of a set: the glyphs asked, each once, and
/// their `seac`s' components, ascending whatever the order asked; the
/// subroutines their programs call, a global subroutine's local call among
/// them, ascending; none of a Private DICT past the font's; and none shared
/// in a name-keyed font. Each glyph's own analysis agrees.
#[test]
fn a_closure_is_its_glyphs_and_components_and_the_subroutines_they_call() {
    let built = seven();
    with_font(&built, |font| {
        let closed = |asked: &[u16]| {
            let (closure, faults, _, _) = close(font, asked, Limits::DEFAULT);
            assert_eq!(faults, []);
            sets(&closure.unwrap(), 2)
        };
        let none: Vec<u16> = vec![];
        let nothing = (vec![], vec![], vec![none.clone(), none.clone()], vec![]);
        assert_eq!(closed(&[]), nothing);
        let one = (vec![1], vec![], vec![vec![0, 1], none.clone()], vec![]);
        assert_eq!(closed(&[1]), one);
        let three = (vec![3], vec![1], vec![vec![0], none.clone()], vec![]);
        assert_eq!(closed(&[3]), three);
        // A `seac`'s components and their calls.
        let four = (
            vec![2, 3, 4],
            vec![0, 1],
            vec![vec![0, 1], none.clone()],
            vec![],
        );
        assert_eq!(closed(&[4]), four);
        let five = (vec![3, 5], vec![1], vec![vec![0], none.clone()], vec![]);
        assert_eq!(closed(&[5]), five);
        // A set, repeated and out of order.
        let calls = vec![vec![0, 1], none.clone()];
        let set = (vec![0, 1, 2, 3, 4, 6], vec![0, 1], calls.clone(), vec![]);
        assert_eq!(closed(&[6, 4, 1, 0, 4, 6]), set);
        let every: Vec<u16> = (0..7).collect();
        assert_eq!(closed(&every), (every.clone(), vec![0, 1], calls, none));

        let mut budget = Budget::default();
        let closure = font.closure(&[6, 4], &mut budget, ()).unwrap();
        for (gid, contained) in [(2, true), (3, true), (4, true), (6, true), (5, false)] {
            assert_eq!(closure.contains(gid), contained, "{gid}");
        }
        assert!(!closure.contains(7) && !closure.contains(u16::MAX));
        assert_eq!(closure.local_subrs(usize::MAX).count(), 0);
        // Each glyph's own analysis names the components the closure holds.
        for gid in closure.glyphs() {
            let glyph = font.glyph(gid, &mut Budget::default(), ()).unwrap();
            if let Some(components) = glyph.components() {
                assert!(closure.contains(components.base));
                assert!(closure.contains(components.accent));
            }
        }
        // Counts, never its sets.
        let debug = format!("{closure:?}");
        let expected = format!(
            "Closure {{ glyphs: 4, global_subrs: 2, shared_global_subrs: 0, \
             local_subrs: 2, masked_subrs: 0, held: {} }}",
            closure.held()
        );
        assert_eq!(debug, expected);
        closure.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
    });
}

/// A global subroutine whose own program makes a local call takes the
/// calling glyph's Font DICT's local subroutines: run by glyphs of two
/// Font DICTs, it's shared, its call marking each one's; run by glyphs of
/// one, it isn't. A local subroutine's own local call is of its own Font
/// DICT's, and marks no global subroutine shared.
#[test]
fn a_global_subroutines_local_calls_for_two_font_dicts_are_shared() {
    let ret = Op(O::Return);
    let end = Op(O::Endchar);
    let global = vec![
        program(&[N(-107), Op(O::Callsubr), ret.clone()]),
        program(&[N(-107), Op(O::Callsubr), ret.clone()]),
        program(&[N(-106), Op(O::Callsubr), ret.clone()]),
    ];
    let local = vec![
        program(core::slice::from_ref(&ret)),
        program(&[N(-107), Op(O::Callsubr), ret]),
    ];
    let calls = |number: i32| program(&[N(number), Op(O::Callgsubr), end.clone()]);
    // Glyphs 1, 3 and 5 take Font DICT 1, 2 and 4 Font DICT 0.
    let glyphs = vec![
        vec![14],
        calls(-107),
        calls(-107),
        calls(-106),
        calls(-105),
        calls(-105),
    ];
    let built = cs::cid_font(glyphs, local, global).build();
    with_font(&built, |font| {
        let closed = |asked: &[u16]| {
            let (closure, faults, _, _) = close(font, asked, Limits::DEFAULT);
            assert_eq!(faults, []);
            sets(&closure.unwrap(), 3)
        };
        let both = vec![vec![0], vec![0], vec![]];
        assert_eq!(
            closed(&[1, 2]),
            (vec![1, 2], vec![0], both.clone(), vec![0])
        );
        assert_eq!(
            closed(&[2, 1]),
            (vec![1, 2], vec![0], both.clone(), vec![0])
        );
        // Glyphs of Font DICT 1 alone; and a global subroutine for each.
        let one = vec![vec![], vec![0], vec![]];
        assert_eq!(closed(&[1, 3]), (vec![1, 3], vec![0, 1], one, vec![]));
        assert_eq!(closed(&[2, 3]), (vec![2, 3], vec![0, 1], both, vec![]));
        // Through local 1, whose own call is of its Font DICT's local 0.
        let through = vec![vec![0, 1], vec![0, 1], vec![]];
        assert_eq!(closed(&[4, 5]), (vec![4, 5], vec![2], through, vec![2]));
    });
}

/// The closure charges the working memory of its sets, then a unit of work
/// for each eight bytes of them, before it makes them: a limit one byte
/// short of them is refused with nothing held and no work charged, and the
/// exact limit reads, the sets and the summary its glyph's run keeps; the
/// closure holds its sets and gives back the rest when it's made, and the
/// summary, and `release` gives back what it holds. Its work is its sets'
/// and each glyph's analysis, once.
#[test]
fn a_closure_charges_its_sets_and_holds_them_until_its_release() {
    let built = seven();
    with_font(&built, |font| {
        // Seven glyphs, three global and three local subroutines: a word
        // each set, two bit sets of the glyphs and three of the global
        // subroutines; a byte each subroutine, and each global subroutine
        // one more; and the table of Private DICTs, of one.
        let kept = 8 * (1 + 2) + 3 + (8 + 3 + size_of::<Locals>());
        let running = 8 * (1 + 1) + 3;
        let bytes = kept + running;
        let sets = u64::try_from(bytes.div_ceil(8)).unwrap();
        let limits = Limits::DEFAULT.with_working(bytes - 1);
        let (short, _, work, held) = close(font, &[1], limits);
        let exhausted = Exhausted::Working {
            used: 0,
            requested: bytes,
            limit: bytes - 1,
        };
        assert_eq!(short, Err(Error::Exhausted(exhausted)));
        assert_eq!((work, held), (0, 0));
        // Glyph 1's second call, of local subroutine 1, is pure, its first
        // deciding the width: the map's first summary, a node.
        let limits = Limits::DEFAULT.with_working(bytes + ROOT);
        let mut budget = Budget::new(limits);
        let closure = font.closure(&[1], &mut budget, ()).unwrap();
        assert_eq!((closure.held(), budget.working_used()), (kept, kept));
        // The sets, the glyph and its 5 bytes, and its two calls and their
        // subroutines' 8 bytes.
        assert_eq!(budget.work_used(), sets + 1 + 5 + 2 + 8);
        closure.release(&mut budget);
        assert_eq!(budget.working_used(), 0);
        // The work of the sets alone, one short and exact.
        let limits = Limits::DEFAULT.with_work(sets - 1);
        let (short, _, work, held) = close(font, &[], limits);
        let exhausted = matches!(short, Err(Error::Exhausted(Exhausted::Work { .. })));
        assert!(exhausted, "{short:?}");
        assert_eq!((work, held), (0, 0));
        let (exact, _, work, held) = close(font, &[], Limits::DEFAULT.with_work(sets));
        assert_eq!((work, held), (sets, kept));
        assert!(exact.is_ok());
    });

    // Many empty subroutines, none called: the closure of a glyph costs
    // their words, and their bytes.
    let returns = |count: usize| vec![program(&[Op(O::Return)]); count];
    let built = cs::font(vec![vec![14], vec![14]], returns(1000), returns(2000)).build();
    with_font(&built, |font| {
        let kept = 8 * (1 + 2 * 32) + 2000 + (8 * 16 + 1000 + size_of::<Locals>());
        let running = 8 * (1 + 32) + 2000;
        let sets = u64::try_from((kept + running).div_ceil(8)).unwrap();
        let (closure, _, work, held) = close(font, &[1], Limits::DEFAULT);
        assert_eq!((work, held), (sets + 1 + 1, kept));
        assert!(sets > 700);
        assert_eq!(closure.unwrap().glyphs().collect::<Vec<_>>(), [1]);
    });
}

/// A closure that fails gives back all it charged, and holds nothing: a
/// glyph refused after others read, and the work run out part way; and a
/// GID past the font's (the first asked) and charstrings not Type 2's are
/// refused before anything's charged.
#[test]
fn a_closure_that_fails_holds_nothing() {
    let refused = program(&[N(1), Op(O::Return)]);
    let built = cs::font(vec![vec![14], vec![14], refused], vec![], vec![]).build();
    with_font(&built, |font| {
        let (closure, _, work, held) = close(font, &[0, 1, 2], Limits::DEFAULT);
        let glyph_2 = matches!(closure, Err(Error::Charstring { glyph: 2, .. }));
        assert!(glyph_2, "{closure:?}");
        assert!(work > 0);
        assert_eq!(held, 0);
        let (_, _, whole, _) = close(font, &[0, 1], Limits::DEFAULT);
        let limits = Limits::DEFAULT.with_work(whole - 1);
        let (closure, _, _, held) = close(font, &[0, 1], limits);
        let exhausted = matches!(closure, Err(Error::Exhausted(Exhausted::Work { .. })));
        assert!(exhausted, "{closure:?}");
        assert_eq!(held, 0);
        let glyphs = font.glyph_count();
        let (closure, _, work, held) = close(font, &[0, 3, 9], Limits::DEFAULT);
        assert_eq!(closure, Err(Error::NoSuchGlyph { glyph: 3, glyphs }));
        assert_eq!((work, held), (0, 0));
    });
    let mut type_1 = cs::font(vec![vec![14]], vec![], vec![]);
    let entry = crate::fixture::entry(&[1], crate::dict::Operator::CharstringType);
    type_1.top.push(entry);
    let built = type_1.build();
    with_font(&built, |font| {
        let (closure, _, work, held) = close(font, &[0], Limits::DEFAULT);
        assert_eq!(closure, Err(Error::CharstringType { found: 1 }));
        assert_eq!((work, held), (0, 0));
    });
}

/// The components of many `seac`s are run once: the closure's work is each
/// glyph's analysis once, however many glyphs name them.
#[test]
fn components_named_by_many_glyphs_are_run_once() {
    let drawn: Vec<T> = [N(0), N(0), Op(O::Rmoveto)]
        .into_iter()
        .chain((0..20).flat_map(|_| [N(5), N(5), Op(O::Rlineto)]))
        .chain([Op(O::Endchar)])
        .collect();
    assert_eq!(program(&drawn).len(), 64);
    let mut glyphs = vec![vec![14], vec![14], program(&drawn), program(&drawn)];
    glyphs.extend((0..60).map(|_| program(&seac(0, 0, 33, 34))));
    let built = cs::font(glyphs, vec![], vec![]).build();
    with_font(&built, |font| {
        let asked: Vec<u16> = (4..64).collect();
        let (closure, _, work, held) = close(font, &asked, Limits::DEFAULT);
        assert_eq!(closure.unwrap().glyphs().count(), 62);
        // A word of 64 glyphs in each of two sets; no subroutine.
        let kept = 8 + size_of::<Locals>();
        assert_eq!(held, kept);
        let sets = u64::try_from((kept + 8).div_ceil(8)).unwrap();
        // Each `seac` and its 5 bytes, and each component and its 64 bytes,
        // once.
        assert_eq!(work, sets + 60 * (1 + 5) + 2 * (1 + 64));
    });
}

/// A subroutine's own masks are read at one width in bytes in a closure,
/// which it keeps: two stem counts of one width read; another width,
/// whether by two calls or by its own masks in one run, a mask of no bytes
/// among them, is refused at the mask (`MaskWidths`), by a local
/// subroutine or a global one. `Font::glyph` reads each glyph whole, and a
/// glyph's own masks aren't held to one width.
#[test]
fn a_subroutines_masks_are_read_at_one_width_in_a_closure() {
    let ret = Op(O::Return);
    let stems = |count: i32, number: i32, call: O| {
        let numbers = (0..2 * count).map(|n| N(n % 100));
        let tail = [
            Op(O::Hstem),
            N(number),
            Op(call),
            N(0),
            Op(O::Hmoveto),
            Op(O::Endchar),
        ];
        program(&numbers.chain(tail).collect::<Vec<T>>())
    };
    // `hintmask`, a byte, then `0` or the second byte, and `return`.
    let mask = program(&[Op(O::Hintmask), Raw(vec![0x80, 139]), ret.clone()]);
    // Two masks of its own: 1 stem's, then 9's, the first a `cntrmask`,
    // which stem hints may follow.
    let own: Vec<T> = [Op(O::Cntrmask), Raw(vec![0x80])]
        .into_iter()
        .chain((0..16).map(N))
        .chain([Op(O::Hstem), Op(O::Hintmask), Raw(vec![0x80, 0]), ret])
        .collect();
    let glyphs = vec![
        vec![14],
        stems(1, -107, O::Callsubr),
        stems(5, -107, O::Callsubr),
        stems(9, -107, O::Callsubr),
        stems(0, -107, O::Callsubr),
        stems(1, -107, O::Callgsubr),
        stems(9, -107, O::Callgsubr),
        stems(1, -106, O::Callsubr),
    ];
    let local = vec![mask.clone(), program(&own)];
    let built = cs::font(glyphs, local, vec![mask]).build();
    let local = SubrRef::Local { fd: 0, index: 0 };
    let global = SubrRef::Global { index: 0 };
    let locals = built.subrs.as_ref().unwrap();
    with_font(&built, |font| {
        // Each glyph read alone, at its own width.
        for gid in 1..8 {
            let read = font.glyph(gid, &mut Budget::default(), ());
            assert!(read.is_ok(), "{gid}: {read:?}");
        }
        // 1 and 5 stems are a byte's.
        let (closure, _, _, _) = close(font, &[1, 2], Limits::DEFAULT);
        let closure = closure.unwrap();
        assert_eq!(closure.mask_bytes(local), Some(1));
        assert_eq!(closure.mask_bytes(global), None);
        assert!(format!("{closure:?}").contains("masked_subrs: 1"));
        let (closure, _, _, _) = close(font, &[5], Limits::DEFAULT);
        assert_eq!(closure.unwrap().mask_bytes(global), Some(1));
        let refused = |asked: &[u16], subr, place, first, then| {
            let (closure, _, _, held) = close(font, asked, Limits::DEFAULT);
            let glyph = *asked.last().unwrap();
            let why = Refusal::MaskWidths { first, then };
            let subr = Some(subr);
            let expected = Error::Charstring {
                glyph,
                subr,
                place,
                why,
            };
            assert_eq!(closure, Err(expected));
            assert_eq!(held, 0);
        };
        // 9 stems are two bytes' and no stem none.
        let at = |gid| Place::new(Structure::LocalSubrIndex, locals.objects[0]).with_glyph(gid);
        refused(&[1, 3], local, at(3), 1, 2);
        refused(&[3, 1], local, at(1), 2, 1);
        refused(&[2, 4], local, at(4), 1, 0);
        let start = built.set.global_subrs.objects[0];
        let place = Place::new(Structure::GlobalSubrIndex, start).with_glyph(6);
        refused(&[5, 6], global, place, 1, 2);
        // Its own two masks, of 1 stem and of 9, in one run.
        let second = locals.objects[1] + cs::places(&own)[19];
        let place = Place::new(Structure::LocalSubrIndex, second).with_glyph(7);
        let own = SubrRef::Local { fd: 0, index: 1 };
        refused(&[7], own, place, 1, 2);
    });
    // A glyph's own masks, a byte's then two bytes', read.
    let tokens: Vec<T> = [N(1), N(2), Op(O::Hstem), Op(O::Cntrmask), Raw(vec![0x80])]
        .into_iter()
        .chain((0..16).map(N))
        .chain([
            Op(O::Hstem),
            Op(O::Hintmask),
            Raw(vec![0x80, 0]),
            Op(O::Endchar),
        ])
        .collect();
    let built = cs::font(vec![vec![14], program(&tokens)], vec![], vec![]).build();
    with_font(&built, |font| {
        let (closure, faults, _, _) = close(font, &[1], Limits::DEFAULT);
        assert!(closure.is_ok());
        // The stems after the mask are out of the hints' order.
        let kinds: Vec<Fault> = faults.iter().map(|(_, fault)| *fault).collect();
        assert_eq!(kinds, [Fault::HintOrder { operator: O::Hstem }]);
    });
}

/// A `seac` whose component is a `seac` itself is refused by the closure,
/// at its `endchar`, in its subroutine where it's in one, whatever order
/// the glyphs are asked in, a `seac` of itself among them; `Font::glyph`
/// reads each.
#[test]
fn a_nested_seac_is_the_closures_refusal_alone() {
    // 2 `exclam` drawn; 3 `quotedbl` a `seac` of 2; 4 `numbersign` a `seac`
    // of 3 and 2; 5 `dollar` the same, in a subroutine; and 6 `percent`,
    // code 37, a `seac` of itself.
    let drawn = program(&[N(0), N(0), Op(O::Rmoveto), Op(O::Endchar)]);
    let glyphs = vec![
        vec![14],
        vec![14],
        drawn,
        program(&seac(0, 0, 33, 33)),
        program(&seac(0, 0, 34, 33)),
        program(&[N(-107), Op(O::Callsubr)]),
        program(&seac(0, 0, 37, 33)),
    ];
    let local = vec![program(&seac(0, 0, 34, 33))];
    let built = cs::font(glyphs, local, vec![]).build();
    with_font(&built, |font| {
        for gid in 0..7 {
            let read = font.glyph(gid, &mut Budget::default(), ());
            assert!(read.is_ok(), "{gid}: {read:?}");
        }
        assert!(close(font, &[3], Limits::DEFAULT).0.is_ok());
        let nested = |glyph: u16, subr, place, component| {
            let why = Refusal::SeacNested { component };
            Err(Error::Charstring {
                glyph,
                subr,
                place,
                why,
            })
        };
        let at_4 = in_glyph(&built, 4, 4);
        for asked in [&[4][..], &[3, 4], &[4, 3], &[2, 3, 4]] {
            let (closure, _, _, held) = close(font, asked, Limits::DEFAULT);
            assert_eq!(closure, nested(4, None, at_4, 3), "{asked:?}");
            assert_eq!(held, 0);
        }
        let local = built.subrs.as_ref().unwrap().objects[0];
        let place = Place::new(Structure::LocalSubrIndex, local + 4).with_glyph(5);
        let subr = Some(SubrRef::Local { fd: 0, index: 0 });
        let closure = close(font, &[5], Limits::DEFAULT).0;
        assert_eq!(closure, nested(5, subr, place, 3));
        let at_6 = in_glyph(&built, 6, 4);
        let closure = close(font, &[6], Limits::DEFAULT).0;
        assert_eq!(closure, nested(6, None, at_6, 6));
    });
}

/// A component is a glyph of the closure as an asked one is, its own
/// analysis's faults given once, with its GID; and the components are
/// those `Font::glyph` names.
#[test]
fn a_components_faults_are_given_once_with_its_glyph() {
    let no_end = program(&[N(0), N(0), Op(O::Rmoveto)]);
    let glyphs = vec![
        vec![14],
        vec![14],
        no_end.clone(),
        no_end,
        program(&seac(0, 0, 33, 34)),
    ];
    let built = cs::font(glyphs, vec![], vec![]).build();
    with_font(&built, |font| {
        let (closure, faults, _, _) = close(font, &[4, 2, 4], Limits::DEFAULT);
        assert!(closure.is_ok());
        let glyphs: Vec<Option<u16>> = faults.iter().map(|(place, _)| place.glyph).collect();
        assert_eq!(glyphs, [Some(2), Some(3)]);
        assert!(faults.iter().all(|(_, fault)| *fault == Fault::NoEnd));
        let glyph: Glyph = font.glyph(4, &mut Budget::default(), ()).unwrap();
        let components = glyph.components().unwrap();
        assert_eq!((components.base, components.accent), (2, 3));
    });
}
