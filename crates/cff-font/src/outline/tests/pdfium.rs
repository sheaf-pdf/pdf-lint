//! A glyph drawn as PDFium draws it, by a font read as PDFium reads one:
//! each rule [`Reading::Pdfium`] lists, on the shape PDFium was asked of,
//! with what PDFium drew typed here from its answers (a box of the points
//! drawn, in the glyph's units, or nothing drawn of the glyph) beside what
//! the note's reading makes of the same bytes; PDFium's two limits reached
//! at their real values and set small; the work of a drawing under every
//! rule; and the analysis, the closure and the subset, which are the note's
//! whatever the font's reading.

use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use super::{Drawn, calls, draw_as, font_of, in_glyph};
use crate::charstring::{Glyph, Operator as O, Recording, Width};
use crate::fixture::FontAt;
use crate::fixture::charstring::{self as cs, program, tokens};
use crate::limits::{Caps, PDFIUM_OPERATIONS, PDFIUM_SUBR_DEPTH};
use crate::subset::Keying;
use crate::{
    Budget, CHARSTRING_BYTES, Error, Fault, FontSet, Limits, Place, Reading, Refusal, SUBR_DEPTH,
};

/// What a reading draws of a glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// The box of its points, in whole units cut down: left, bottom, right
    /// and top. A moveto with no line or curve after it is no point, and a
    /// line of no length is left out, as PDFium's boxes have them.
    Box([i32; 4]),
    /// A glyph of no point.
    Empty,
    /// Nothing: the glyph is refused, for this.
    Fails(Refusal),
}
use Seen::{Box as B, Empty as E, Fails as F};

/// The box of the points `path` was told ([`Seen::Box`]), or `None` for a
/// path of none.
fn boxed(path: &[String]) -> Option<[i32; 4]> {
    let mut points: Vec<[f64; 2]> = Vec::new();
    let (mut at, mut start) = (None, None);
    for call in path {
        if call == "Z" {
            start = None;
        }
        if !matches!(&call[..1], "M" | "L" | "C") {
            continue;
        }
        let numbers: Vec<f64> = (call.split(' ').skip(1))
            .map(|number| number.parse().unwrap())
            .collect();
        let told: Vec<[f64; 2]> = numbers.chunks(2).map(|p| [p[0], p[1]]).collect();
        match &call[..1] {
            "M" => (at, start) = (Some(told[0]), Some(told[0])),
            "L" | "C" if &call[..1] == "C" || at != Some(told[0]) => {
                points.extend(start.take());
                points.extend(&told);
                at = told.last().copied();
            }
            _ => {}
        }
    }
    let side = |pick: fn(f64, f64) -> f64, axis: usize| {
        let side = points.iter().map(|p| p[axis]).reduce(pick);
        side.map(|side| side.floor() as i32)
    };
    Some([
        side(f64::min, 0)?,
        side(f64::min, 1)?,
        side(f64::max, 0)?,
        side(f64::max, 1)?,
    ])
}

/// What `drawn` draws: its box, or the refusal of the error a drawing by
/// `reading` gives, a glyph PDFium draws nothing of ([`Error::Undrawn`])
/// or a charstring the note's reading refuses ([`Error::Charstring`]).
fn seen(drawn: &Drawn, reading: Reading) -> Seen {
    match (&drawn.glyph, reading) {
        (Ok(_), _) => boxed(&drawn.path).map_or(E, B),
        (Err(Error::Undrawn { why, .. }), Reading::Pdfium)
        | (Err(Error::Charstring { why, .. }), Reading::Strict) => F(*why),
        (other, _) => panic!("{reading:?}: {other:?}"),
    }
}

/// Glyph `gid` of `built` drawn by `reading` under the default caps.
fn draw(built: &FontAt, gid: u16, reading: Reading) -> Drawn {
    draw_as(built, gid, reading, Caps::DEFAULT, Limits::DEFAULT)
}

/// The kinds of fault `drawn` told, in order.
fn kinds(drawn: &Drawn) -> Vec<Fault> {
    drawn.faults.iter().map(|&(_, fault)| fault).collect()
}

/// A line across and a line up, and the glyph that draws them from the
/// origin, whose box is [`DRAWN`].
const LINE: &str = "100 0 rlineto 0 200 rlineto";
/// [`LINE`]'s box.
const DRAWN: Seen = B([0, 0, 100, 200]);
/// Sixteen numbers, eight stems'.
const E8: &str = "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16";
/// A mask's meter: twelve 1s for an `hlineto`, each a byte a mask may
/// take instead.
const ONES: &str = "1 1 1 1 1 1 1 1 1 1 1 1 hlineto endchar";

/// The box of a meter of which `left` 1s are left for the `hlineto`, drawn
/// from (`start`, 0).
const fn meter(start: i32, left: i32) -> Seen {
    B([0, 0, start + (left + 1) / 2, left / 2])
}

/// Holds each row, a glyph's charstring with what PDFium draws of it and
/// what the note's reading does, to a drawing by each reading of a font of
/// `local` subroutines whose glyph 1 it is.
fn held(rows: &[(&str, Seen, Seen)], local: &[&str]) {
    for &(glyph, pdfium, note) in rows {
        let built = font_of(&["endchar", glyph], local, &[]);
        for (reading, expected) in [(Reading::Pdfium, pdfium), (Reading::Strict, note)] {
            let drawn = draw(&built, 1, reading);
            assert_eq!(seen(&drawn, reading), expected, "{reading:?}: {glyph}");
        }
    }
}

/// `count` arguments on the stack with which PDFium draws nothing of the
/// glyph, by either reading's drawing and by the analysis.
fn fails(operator: O, count: u8) -> Seen {
    F(Refusal::Arguments { operator, count })
}

/// §4.1's operators given a count their pattern doesn't take: PDFium
/// draws a later moveto by its last arguments, `hhcurveto` and `vvcurveto`
/// past their first two where the count is two or three more than a
/// multiple of four, `hvcurveto` and `vhcurveto` past their first two
/// where it's two more, and not by the last either where it's three more,
/// and `flex` by twelve; every other by its whole groups from its first,
/// as the note's reading does. The counts PDFium draws nothing at are
/// refused by both.
#[test]
fn a_count_a_pattern_does_not_take_is_drawn_as_pdfium_draws_it() {
    let after = "0 0 rmoveto 100 0 rlineto 0 100 rlineto";
    let later = |moveto: &str| format!("{after} {moveto} 50 0 rlineto 0 50 rlineto endchar");
    let rows = [
        (
            later("700 300 400 rmoveto"),
            B([0, 0, 450, 550]),
            B([0, 0, 850, 450]),
        ),
        (
            later("300 400 hmoveto"),
            B([0, 0, 550, 150]),
            B([0, 0, 450, 150]),
        ),
        (
            later("300 400 vmoveto"),
            B([0, 0, 150, 550]),
            B([0, 0, 150, 450]),
        ),
    ];
    for (glyph, pdfium, note) in &rows {
        held(&[(glyph, *pdfium, *note)], &[]);
    }
    held(
        &[
            // A later `hmoveto` of two, by its last and by its first.
            (
                "0 0 rmoveto 10 0 rlineto 0 10 rlineto 300 400 hmoveto 50 0 rlineto 0 50 rlineto \
                 endchar",
                B([0, 0, 460, 60]),
                B([0, 0, 360, 60]),
            ),
            (
                "0 0 rmoveto 100 0 0 200 300 0 400 rrcurveto endchar",
                B([0, 0, 400, 200]),
                B([0, 0, 400, 200]),
            ),
            (
                "0 0 rmoveto 100 0 0 200 300 rrcurveto 0 50 rlineto endchar",
                B([0, 0, 0, 50]),
                B([0, 0, 0, 50]),
            ),
            // `hhcurveto` of six, of seven and of three.
            (
                "0 0 rmoveto 50 100 200 300 400 500 hhcurveto endchar",
                B([0, 0, 1000, 400]),
                B([0, 0, 450, 200]),
            ),
            (
                "0 0 rmoveto 1 2 50 100 200 300 400 hhcurveto endchar",
                B([0, 0, 700, 350]),
                B([0, 0, 103, 50]),
            ),
            (
                "0 0 rmoveto 100 0 rlineto 50 60 70 hhcurveto 0 200 rlineto endchar",
                DRAWN,
                DRAWN,
            ),
            // `vvcurveto` of six: its last four.
            (
                "0 0 rmoveto 50 100 200 300 400 500 vvcurveto endchar",
                B([0, 0, 300, 1100]),
                B([0, 0, 100, 550]),
            ),
            // `hvcurveto` of six and of seven, and `vhcurveto` of seven.
            (
                "0 0 rmoveto 1 2 100 200 300 400 hvcurveto endchar",
                B([0, 0, 300, 700]),
                B([0, 0, 3, 300]),
            ),
            (
                "0 0 rmoveto 1 2 100 200 300 400 50 hvcurveto endchar",
                B([0, 0, 300, 700]),
                B([0, 0, 3, 300]),
            ),
            (
                "0 0 rmoveto 1 2 100 200 300 400 50 vhcurveto endchar",
                B([0, 0, 600, 400]),
                B([0, 0, 202, 101]),
            ),
            (
                "0 0 rmoveto 50 60 rcurveline endchar",
                B([0, 0, 50, 60]),
                B([0, 0, 50, 60]),
            ),
            (
                "0 0 rmoveto 100 0 0 100 100 0 50 60 70 rcurveline endchar",
                B([0, 0, 250, 160]),
                B([0, 0, 250, 160]),
            ),
            (
                "0 0 rmoveto 100 0 0 100 100 0 rlinecurve endchar",
                B([0, 0, 200, 100]),
                B([0, 0, 200, 100]),
            ),
            // `flex` of twelve, with no depth: its curves, or nothing.
            (
                "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 -50 flex 0 300 rlineto endchar",
                B([0, 0, 120, 300]),
                B([0, 0, 0, 300]),
            ),
            (
                "0 0 rmoveto 10 20 80 30 30 20 10 500 hflex endchar",
                B([0, 0, 120, 80]),
                B([0, 0, 120, 80]),
            ),
            (
                "0 0 rmoveto rlineto 100 0 rlineto 0 300 rlineto endchar",
                B([0, 0, 100, 300]),
                B([0, 0, 100, 300]),
            ),
            // A later `endchar` of one draws.
            (
                "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 endchar",
                DRAWN,
                DRAWN,
            ),
        ],
        &[],
    );
    let refused = [
        ("0 0 rmoveto 100 0 0 200 300 rlineto endchar", O::Rlineto, 5),
        (
            "0 0 rmoveto 100 rlineto 0 300 rlineto endchar",
            O::Rlineto,
            1,
        ),
        (
            "100 rmoveto 50 0 rlineto 0 50 rlineto endchar",
            O::Rmoveto,
            1,
        ),
        ("rmoveto 100 0 rlineto 0 300 rlineto endchar", O::Rmoveto, 0),
        (
            "0 0 rmoveto 100 0 rlineto rmoveto 50 0 rlineto endchar",
            O::Rmoveto,
            0,
        ),
        (
            "0 0 rmoveto 100 0 rlineto hmoveto 50 0 rlineto endchar",
            O::Hmoveto,
            0,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 50 hhcurveto endchar",
            O::Hhcurveto,
            1,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 50 vhcurveto endchar",
            O::Vhcurveto,
            1,
        ),
        (
            "0 0 rmoveto 100 0 0 100 100 0 rcurveline endchar",
            O::Rcurveline,
            6,
        ),
        (
            "0 0 rmoveto 50 60 100 0 0 100 100 0 70 rlinecurve endchar",
            O::Rlinecurve,
            9,
        ),
        (
            "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 flex 0 300 rlineto endchar",
            O::Flex,
            11,
        ),
        ("0 0 rmoveto 1 2 3 4 5 6 hflex endchar", O::Hflex, 6),
        ("0 0 rmoveto 1 2 3 4 5 6 7 8 hflex1 endchar", O::Hflex1, 8),
        (
            "0 0 rmoveto 1 2 3 4 5 6 7 8 9 10 flex1 endchar",
            O::Flex1,
            10,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 endchar",
            O::Endchar,
            2,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 7 endchar",
            O::Endchar,
            3,
        ),
        ("5 6 endchar", O::Endchar, 2),
        ("400 100 0 rlineto 0 200 rlineto endchar", O::Rlineto, 3),
        // Where a glyph's program ends without `endchar`, as at one.
        ("0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6", O::Endchar, 2),
        (
            "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 7",
            O::Endchar,
            3,
        ),
        ("5 6", O::Endchar, 2),
        // And where the last of it is a subroutine's, with no `return`.
        (
            "0 0 rmoveto 100 0 rlineto 0 200 rlineto -107 callsubr",
            O::Endchar,
            2,
        ),
    ];
    for (glyph, operator, count) in refused {
        held(
            &[(glyph, fails(operator, count), fails(operator, count))],
            &["5 6"],
        );
        // The analysis refuses it too.
        let built = font_of(&["endchar", glyph], &["5 6"], &[]);
        for reading in [Reading::Pdfium, Reading::Strict] {
            let mut budget = Budget::default();
            let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
            let font = set.font_as(0, reading, &mut budget, ()).unwrap();
            let why = Refusal::Arguments { operator, count };
            let analysed = font.glyph(1, &mut budget, ());
            assert!(
                matches!(analysed, Err(Error::Charstring { why: found, .. }) if found == why),
                "{reading:?}: {glyph}"
            );
        }
    }
    // A program that ends with one number left, or a `seac`'s four, draws.
    held(
        &[("0 0 rmoveto 100 0 rlineto 0 200 rlineto 5", DRAWN, DRAWN)],
        &[],
    );
}

/// The width a glyph states, with [`font_of`]'s `nominalWidthX`; `None`
/// where it states none.
fn width(glyph: &Glyph) -> Option<String> {
    match glyph.width() {
        Width::Stated { delta, .. } => Some(format!("{delta}")),
        Width::Default(_) => None,
    }
}

/// The width: PDFium takes a first moveto's by its count over what it
/// moves by, not by the count's parity, and moves by its last arguments;
/// an `endchar`'s where it has one argument or five; none after
/// `dotsection`, where the note's reading keeps the number for the next
/// operator; and none after a line drawn before any moveto, where the
/// note's reading takes the `endchar`'s.
#[test]
fn the_width_is_taken_as_pdfium_takes_it() {
    let square = "300 0 rlineto 0 300 rlineto endchar";
    // Each glyph, with PDFium's width and box, and the note's reading's.
    type Row<'a> = (String, (Option<&'a str>, Seen), (Option<&'a str>, Seen));
    let rows: [Row; 9] = [
        (
            format!("5 6 100 200 rmoveto {square}"),
            (Some("5"), B([100, 200, 400, 500])),
            (None, B([5, 6, 305, 306])),
        ),
        (
            format!("5 6 7 100 200 rmoveto {square}"),
            (Some("5"), B([100, 200, 400, 500])),
            (Some("5"), B([6, 7, 306, 307])),
        ),
        (
            format!("5 6 100 hmoveto {square}"),
            (Some("5"), B([100, 0, 400, 300])),
            (None, B([5, 0, 305, 300])),
        ),
        (
            format!("5 6 100 vmoveto {square}"),
            (Some("5"), B([0, 100, 300, 400])),
            (None, B([0, 5, 300, 305])),
        ),
        (
            format!("400 0 0 rmoveto {LINE} endchar"),
            (Some("400"), DRAWN),
            (Some("400"), DRAWN),
        ),
        (
            format!("400 dotsection 0 0 rmoveto {LINE} endchar"),
            (None, DRAWN),
            (Some("400"), DRAWN),
        ),
        ("400 endchar".into(), (Some("400"), E), (Some("400"), E)),
        (
            format!("400 10 20 hintmask #80 0 0 rmoveto {LINE} endchar"),
            (Some("400"), DRAWN),
            (Some("400"), DRAWN),
        ),
        (
            format!("{LINE} 400 endchar"),
            (None, DRAWN),
            (Some("400"), DRAWN),
        ),
    ];
    for (glyph, pdfium, note) in rows {
        let built = font_of(&["endchar", &glyph], &[], &[]);
        for (reading, (stated, expected)) in [(Reading::Pdfium, pdfium), (Reading::Strict, note)] {
            let drawn = draw(&built, 1, reading);
            assert_eq!(seen(&drawn, reading), expected, "{reading:?}: {glyph}");
            let told = width(drawn.glyph.as_ref().unwrap());
            assert_eq!(told.as_deref(), stated, "{reading:?}: {glyph}");
        }
    }
    // What PDFium drops before `dotsection` is told.
    let built = font_of(&["endchar", "400 dotsection 0 0 rmoveto endchar"], &[], &[]);
    let dropped = Fault::Arguments {
        operator: O::Dotsection,
        count: 1,
    };
    assert_eq!(kinds(&draw(&built, 1, Reading::Pdfium)), [dropped]);
    assert_eq!(kinds(&draw(&built, 1, Reading::Strict)), []);
}

/// §4.3's hints: after the first `hintmask` or the first moveto PDFium
/// counts no stem, and empties the stack at a stem hint operator; a mask
/// with two numbers or more before it then reads no byte, and with one
/// its bytes. Each is refused by the note's reading, which would count
/// the stems and read a longer mask. Before either, and after a
/// `cntrmask`, the two count alike. A mask its program's end cuts short
/// is the bytes it has.
#[test]
fn hints_are_counted_as_pdfium_counts_them() {
    let stem = |operator| F(Refusal::HintOrder { operator });
    let rows = [
        (
            format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hstemhm hintmask {ONES}"),
            meter(100, 11),
            stem(O::Hstemhm),
        ),
        (
            format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 vstemhm hintmask {ONES}"),
            meter(100, 11),
            stem(O::Vstemhm),
        ),
        (
            format!("0 hmoveto {E8} hstemhm 17 18 hstemhm 100 0 rlineto hintmask {ONES}"),
            meter(100, 12),
            stem(O::Hstemhm),
        ),
        (
            format!("{E8} hstemhm hintmask #ff 17 18 hstemhm hintmask {ONES}"),
            meter(0, 11),
            stem(O::Hstemhm),
        ),
        (
            format!("{E8} hstemhm cntrmask #ff 17 18 hstemhm hintmask {ONES}"),
            meter(0, 10),
            meter(0, 10),
        ),
        (
            "10 20 hstemhm 0 0 rmoveto 100 0 rlineto 0 200 30 40 hstemhm rlineto 0 300 rlineto \
             endchar"
                .into(),
            B([0, 0, 100, 300]),
            stem(O::Hstemhm),
        ),
        (
            format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hintmask {ONES}"),
            meter(100, 12),
            stem(O::Hintmask),
        ),
        (
            format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 cntrmask {ONES}"),
            meter(100, 12),
            stem(O::Cntrmask),
        ),
        (
            format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 hintmask {ONES}"),
            meter(100, 11),
            meter(100, 11),
        ),
        (
            format!("{E8} hstemhm hintmask #ff 17 18 hintmask {ONES}"),
            meter(0, 12),
            stem(O::Hintmask),
        ),
        (
            format!("{E8} hstemhm cntrmask #ff 17 18 hintmask {ONES}"),
            meter(0, 10),
            meter(0, 10),
        ),
        (
            format!("0 0 rmoveto 100 0 rlineto 17 18 hintmask {ONES}"),
            meter(100, 12),
            stem(O::Hintmask),
        ),
        // A mask of two bytes with one left in its program: the glyph's,
        // and a subroutine's, after which the caller's next byte, 255,
        // begins a number.
        (
            format!("{E8} 17 18 hstemhm 0 0 rmoveto {LINE} hintmask #ff"),
            DRAWN,
            F(Refusal::Truncated),
        ),
        (
            format!(
                "{E8} 17 18 hstemhm 0 0 rmoveto 100 0 rlineto -107 callsubr #ff 0 200 rlineto \
                 endchar"
            ),
            B([0, 0, 100, 0]),
            F(Refusal::Truncated),
        ),
    ];
    for (glyph, pdfium, note) in &rows {
        held(&[(glyph, *pdfium, *note)], &["hintmask #ff"]);
    }
    // The stems PDFium doesn't count, the numbers it drops before a mask
    // and the mask it reads short are each told, and a mask that reads no
    // byte is told as one of none.
    let told = |glyph: &str| {
        let built = font_of(&["endchar", glyph], &[], &[]);
        let drawn = draw(&built, 1, Reading::Pdfium);
        (drawn.path.clone(), kinds(&drawn))
    };
    assert_eq!(
        told("1 2 hstemhm 0 0 rmoveto 3 4 hstemhm 5 hlineto hintmask #80 endchar"),
        (
            calls(&["M 0 0", "L 5 0", "H 80", "Z"]),
            vec![Fault::HintOrder {
                operator: O::Hstemhm
            }]
        )
    );
    assert_eq!(
        told("1 2 hstemhm 0 0 rmoveto 3 4 hintmask 5 hlineto endchar"),
        (
            calls(&["M 0 0", "H ", "L 5 0", "Z"]),
            vec![Fault::HintOrder {
                operator: O::Hintmask
            }]
        )
    );
    assert_eq!(
        told("1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 hstemhm 0 0 rmoveto cntrmask #ff"),
        (
            calls(&["M 0 0", "K ff", "Z"]),
            vec![Fault::ReadPast(Refusal::Truncated), Fault::NoEnd]
        )
    );
}

/// §4.4's and §4.5's operators where PDFium parts from the note's
/// reading: `neg` and `abs` of the least number are the most, `div` by 0
/// the most, or the least but one unit for a dividend below 0, `sqrt` is
/// to the nearest unit, `random` is read (here always 1), `index` of an
/// element below the stack takes the bottom, and `roll` of a count below 0
/// rolls nothing.
#[test]
fn the_arithmetic_is_pdfiums() {
    // Each computes a number and draws a line across by it.
    let line = |computed: &str, reading: Reading| {
        let glyph = format!("0 0 rmoveto {computed} 0 rlineto endchar");
        let drawn = draw(&font_of(&["endchar", &glyph], &[], &[]), 1, reading);
        let told = drawn.glyph.as_ref().map(|_| drawn.path[1].clone());
        (told.map_err(Clone::clone), kinds(&drawn))
    };
    let most = "L 32767.9999847412109375 0";
    let least = "L -32767.9999847412109375 0";
    let by_zero = vec![Fault::DivideByZero];
    for (computed, pdfium, note) in [
        ("-32768 neg", most, "L -32768 0"),
        ("-32768 abs", most, "L -32768 0"),
        // The root of 2 is 92,681.9 units of 65,536 to one.
        ("2 sqrt", "L 1.414215087890625 0", "L 1.4141998291015625 0"),
        ("0.5 sqrt", "L 0.7071075439453125 0", "L 0.70709228515625 0"),
        ("9 sqrt", "L 3 0", "L 3 0"),
    ] {
        assert_eq!(line(computed, Reading::Pdfium).0.unwrap(), pdfium);
        assert_eq!(line(computed, Reading::Strict).0.unwrap(), note);
    }
    for (computed, pdfium) in [
        ("300 0 div", most),
        ("0 0 div", most),
        ("-300 0 div", least),
    ] {
        let drawn = (Ok(pdfium.into()), by_zero.clone());
        assert_eq!(line(computed, Reading::Pdfium), drawn);
        let zero = (Ok("L 0 0".into()), by_zero.clone());
        assert_eq!(line(computed, Reading::Strict), zero);
    }
    let read_past = |why| vec![Fault::ReadPast(why)];
    assert_eq!(
        line("random", Reading::Pdfium),
        (Ok("L 1 0".into()), read_past(Refusal::Random))
    );
    assert!(matches!(
        line("random", Reading::Strict).0,
        Err(Error::Charstring {
            why: Refusal::Random,
            ..
        })
    ));

    let index = Refusal::OutOfRange { operator: O::Index };
    let roll = Refusal::OutOfRange { operator: O::Roll };
    held(
        &[
            (
                "0 0 rmoveto 100 0 300 7 index rlineto endchar",
                B([0, 0, 400, 100]),
                F(index),
            ),
            (
                "0 0 rmoveto 100 0 300 -1 index rlineto endchar",
                B([0, 0, 400, 300]),
                B([0, 0, 400, 300]),
            ),
            (
                "0 0 rmoveto 100 300 -1 1 roll rlineto endchar",
                B([0, 0, 100, 300]),
                F(roll),
            ),
            (
                "0 0 rmoveto 0 300 50 0 9 1 roll rlineto endchar",
                F(roll),
                F(roll),
            ),
            (
                "0 0 rmoveto 0 300 50 0 3 4 roll rlineto endchar",
                B([0, 0, 300, 50]),
                B([0, 0, 300, 50]),
            ),
            (
                "0 0 rmoveto 0 300 50 0 3 -1 roll rlineto endchar",
                B([0, 0, 0, 350]),
                B([0, 0, 0, 350]),
            ),
        ],
        &[],
    );
    let built = font_of(
        &["endchar", "0 0 rmoveto 100 0 300 7 index rlineto endchar"],
        &[],
        &[],
    );
    assert_eq!(kinds(&draw(&built, 1, Reading::Pdfium)), read_past(index));
}

/// A number PDFium takes only as it's written, an integer no operator has
/// touched: a subroutine's number, `index`'s element, `roll`'s two,
/// `put`'s and `get`'s element and a `seac`'s codes. One of the 255 form,
/// whole or not, or one an operator left, a copy of `dup`'s among them,
/// and PDFium draws nothing of the glyph; the note's drawing takes each by
/// its integer part. A number `roll` moves is as it was written: an
/// integer still names a subroutine, and one of the 255 form still
/// doesn't.
#[test]
fn a_number_an_operator_takes_is_written_as_an_integer() {
    let operand = |operator| F(Refusal::Operand { operator });
    let subrs = ["100 0 rlineto 0 100 rlineto return"];
    let called = B([0, 0, 100, 100]);
    let rolled = B([0, 0, 150, 100]);
    held(
        &[
            (
                "0 0 rmoveto -107 50 0 3 2 roll callsubr endchar",
                rolled,
                rolled,
            ),
            (
                "0 0 rmoveto -107 50 0 3 -1 roll callsubr endchar",
                rolled,
                rolled,
            ),
            (
                "0 0 rmoveto 50 0 -107 3 3 roll callsubr endchar",
                rolled,
                rolled,
            ),
            (
                "0 0 rmoveto 50.0 0 -107 3 3 roll callsubr endchar",
                rolled,
                rolled,
            ),
            (
                "0 0 rmoveto -107.0 50 0 3 2 roll callsubr endchar",
                operand(O::Callsubr),
                rolled,
            ),
            ("0 0 rmoveto -107 1 0 roll callsubr endchar", called, called),
            (
                "0 0 rmoveto 100 0 300 0 3 3 roll index rlineto endchar",
                B([0, 0, 400, 300]),
                B([0, 0, 400, 300]),
            ),
            ("0 0 rmoveto -107 callsubr endchar", called, called),
            ("0 0 rmoveto #1cff95 callsubr endchar", called, called),
            (
                "0 0 rmoveto -107.0 callsubr endchar",
                operand(O::Callsubr),
                called,
            ),
            (
                "0 0 rmoveto -107.25 callsubr endchar",
                operand(O::Callsubr),
                called,
            ),
            (
                "0 0 rmoveto -108 1 add callsubr endchar",
                operand(O::Callsubr),
                called,
            ),
            (
                "0 0 rmoveto -107 dup drop callsubr endchar",
                operand(O::Callsubr),
                called,
            ),
            (
                "0 0 rmoveto -107 0 put 0 get callsubr endchar",
                operand(O::Callsubr),
                called,
            ),
            (
                "0 0 rmoveto 100 0 300 1.0 index rlineto endchar",
                operand(O::Index),
                B([0, 0, 400, 0]),
            ),
            (
                "0 0 rmoveto 100 0 300 0 1 add index rlineto endchar",
                operand(O::Index),
                B([0, 0, 400, 0]),
            ),
            (
                "0 0 rmoveto 0 300 50 0 2 1 add 1 roll rlineto endchar",
                operand(O::Roll),
                B([0, 0, 300, 50]),
            ),
            (
                "0 0 rmoveto 0 300 50 0 3 1.5 roll rlineto endchar",
                operand(O::Roll),
                B([0, 0, 300, 50]),
            ),
            (
                "0 0 rmoveto 100 0 rlineto 300 2 3 add put 5 get 400 rlineto endchar",
                operand(O::Put),
                B([0, 0, 400, 400]),
            ),
            (
                "0 0 rmoveto 100 0 rlineto 300 5 put 5.0 get 400 rlineto endchar",
                operand(O::Get),
                B([0, 0, 400, 400]),
            ),
            (
                "0 0 rmoveto 100 0 rlineto 300 5 put 5 get 400 rlineto endchar",
                B([0, 0, 400, 400]),
                B([0, 0, 400, 400]),
            ),
        ],
        &subrs,
    );
    // A global subroutine's number the same.
    let global = ["0 0 rmoveto 100 0 rlineto 0 100 rlineto return"];
    for (glyph, pdfium) in [
        ("-107 callgsubr endchar", called),
        ("-107.0 callgsubr endchar", operand(O::Callgsubr)),
    ] {
        let built = font_of(&["endchar", glyph], &[], &global);
        let drawn = draw(&built, 1, Reading::Pdfium);
        assert_eq!(seen(&drawn, Reading::Pdfium), pdfium, "{glyph}");
        let noted = draw(&built, 1, Reading::Strict);
        assert_eq!(seen(&noted, Reading::Strict), called, "{glyph}");
    }
}

/// `endchar` in a subroutine ends the glyph whatever follows its call,
/// where the note's reading refuses bytes after it; a reserved operator
/// is read past with the stack emptied, but 12 16 and 12 17, which leave
/// it; and `dotsection` empties the stack, where the note leaves it.
#[test]
fn what_the_note_refuses_or_leaves_is_read_as_pdfium_reads_it() {
    let after = Refusal::AfterEndingCall;
    held(
        &[(
            "0 0 rmoveto 100 0 rlineto -107 callsubr 0 700 rlineto endchar",
            DRAWN,
            F(after),
        )],
        &["0 200 rlineto endchar"],
    );
    let glyph = |operator: &str| {
        format!("0 0 rmoveto 100 0 rlineto 0 200 {operator} rlineto 0 300 rlineto endchar")
    };
    let reserved = |escaped, code| F(Refusal::Reserved { escaped, code });
    let (emptied, left) = (B([0, 0, 100, 300]), B([0, 0, 100, 500]));
    for (operator, pdfium, note) in [
        ("#00", emptied, reserved(false, 0)),
        ("#0f", emptied, reserved(false, 15)),
        ("#11", emptied, reserved(false, 17)),
        ("#0c01", emptied, reserved(true, 1)),
        ("#0c26", emptied, reserved(true, 38)),
        ("#0cff", emptied, reserved(true, 255)),
        ("#0c10", left, reserved(true, 16)),
        ("#0c11", left, reserved(true, 17)),
        ("dotsection", emptied, left),
    ] {
        held(&[(&glyph(operator), pdfium, note)], &[]);
    }
    // Each told at its operator: the reserved one, and the numbers
    // `dotsection` drops.
    let built = font_of(&["endchar", &glyph("#0c26")], &[], &[]);
    let drawn = draw(&built, 1, Reading::Pdfium);
    let why = Refusal::Reserved {
        escaped: true,
        code: 38,
    };
    let rlineto = Fault::Arguments {
        operator: O::Rlineto,
        count: 0,
    };
    let place = in_glyph(&built, 1, 9);
    assert_eq!(drawn.faults[0], (place, Fault::ReadPast(why)));
    assert_eq!(kinds(&drawn), [Fault::ReadPast(why), rlineto]);
    let built = font_of(&["endchar", &glyph("dotsection")], &[], &[]);
    let dropped = Fault::Arguments {
        operator: O::Dotsection,
        count: 2,
    };
    assert_eq!(kinds(&draw(&built, 1, Reading::Pdfium)), [dropped, rlineto]);
}

/// A `seac`'s components by PDFium's reading (Appendix C): a code the
/// Standard Encoding doesn't encode is glyph 0; an `endchar` of six or of
/// seven is a `seac` of its last four with no width; a code of the 255
/// form, or one an operator left, and nothing is drawn; a component that
/// is a `seac` and a code with no glyph are refused as the note's are.
#[test]
fn a_seacs_components_are_pdfiums() {
    // `space`, 32, is glyph 1, and `exclam`, 33, glyph 2.
    let glyphs = [
        "endchar",
        "0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
        "0 0 rmoveto 50 0 rlineto 0 50 rlineto endchar",
        "300 400 32 33 endchar",
        "300 400 32 0 endchar",
        "5 400 300 400 32 33 endchar",
        "5 6 7 300 400 32 33 endchar",
        "300 400 32.0 33 endchar",
        "300 400 32 30 3 add endchar",
        "300 400 32 200 endchar",
        "300 400 34 33 endchar",
    ];
    let built = font_of(&glyphs, &[], &[]);
    let both = B([0, 0, 350, 450]);
    let code = |code| Refusal::SeacCode {
        code: crate::charstring::Fixed::from_i16(code),
    };
    let nested = Refusal::SeacNested { component: 3 };
    let endchar = Refusal::Operand {
        operator: O::Endchar,
    };
    let rows = [
        (3, both, both, None, None),
        (4, DRAWN, F(code(0)), None, None),
        (5, both, both, None, None),
        (6, both, both, None, Some("5")),
        (7, F(endchar), both, None, None),
        (8, F(endchar), both, None, None),
        (10, F(nested), F(nested), None, None),
    ];
    for (gid, pdfium, note, pdfium_width, note_width) in rows {
        for (reading, expected, stated) in [
            (Reading::Pdfium, pdfium, pdfium_width),
            (Reading::Strict, note, note_width),
        ] {
            let drawn = draw(&built, gid, reading);
            assert_eq!(seen(&drawn, reading), expected, "{reading:?}: glyph {gid}");
            if let Ok(glyph) = &drawn.glyph {
                assert_eq!(width(glyph).as_deref(), stated, "{reading:?}: glyph {gid}");
            }
        }
    }
    // `Agrave`, 200, is a name the font has no glyph of, by either.
    for reading in [Reading::Pdfium, Reading::Strict] {
        let drawn = draw(&built, 9, reading);
        let refused = matches!(seen(&drawn, reading), F(Refusal::SeacGlyph { .. }));
        assert!(refused, "{reading:?}: {:?}", drawn.glyph);
    }
    let drawn = draw(&built, 4, Reading::Pdfium);
    assert_eq!(kinds(&drawn), [Fault::ReadPast(code(0))]);
    let components = drawn.glyph.unwrap().components().unwrap();
    assert_eq!((components.base, components.accent), (1, 0));
}

/// In a CIDFont PDFium draws a `seac`, its codes' names' SIDs read as
/// CIDs, and runs each component with the `seac` glyph's Font DICT's
/// Local Subrs, not the component's own: here the base, of the first Font
/// DICT, whose subroutine draws wide, is drawn tall, by the second's,
/// under an accented glyph of the second. The note's reading refuses a
/// `seac` in a CIDFont.
#[test]
fn a_cid_fonts_seac_runs_its_components_with_its_own_subroutines() {
    // `exclam`, 33, is SID 2, and `quotedbl`, 34, SID 3: CIDs 2 and 3.
    let glyphs = [
        "endchar",
        "0 0 33 34 endchar",
        "0 0 rmoveto -107 callsubr endchar",
        "0 0 rmoveto 50 0 rlineto 0 50 rlineto endchar",
    ];
    let programs = |texts: &[&str]| texts.iter().map(|text| program(&tokens(text))).collect();
    let wide = programs(&["300 0 rlineto 0 100 rlineto return"]);
    let tall: Vec<Vec<u8>> = programs(&["100 0 rlineto 0 300 rlineto return"]);
    let mut font = cs::cid_font(programs(&glyphs), wide, vec![]);
    font.cid.as_mut().unwrap().font_dicts[1].subrs = tall;
    let built = font.build();
    let alone = draw(&built, 2, Reading::Pdfium);
    assert_eq!(seen(&alone, Reading::Pdfium), B([0, 0, 300, 100]));
    let accented = draw(&built, 1, Reading::Pdfium);
    assert_eq!(seen(&accented, Reading::Pdfium), B([0, 0, 100, 300]));
    let why = Refusal::SeacInCidFont;
    assert_eq!(kinds(&accented), [Fault::ReadPast(why)]);
    let noted = draw(&built, 1, Reading::Strict);
    assert_eq!(seen(&noted, Reading::Strict), F(why));
}

/// A font of a chain of `links` local subroutines, each calling the next,
/// the last drawing [`LINE`]: glyph `d` enters it `d` calls deep.
fn nested(links: usize) -> FontAt {
    let link = |k: usize| format!("{} callsubr return", k as i32 + 1 - 107);
    let mut subrs: Vec<String> = (0..links - 1).map(link).collect();
    subrs.push(format!("{LINE} return"));
    let enter = |d: usize| format!("0 0 rmoveto {} callsubr endchar", (links - d) as i32 - 107);
    let glyphs: Vec<String> = (["endchar".into()].into_iter())
        .chain((1..=links).map(enter))
        .collect();
    let glyphs: Vec<&str> = glyphs.iter().map(String::as_str).collect();
    let subrs: Vec<&str> = subrs.iter().map(String::as_str).collect();
    font_of(&glyphs, &subrs, &[])
}

/// PDFium nests calls 16 deep, where Appendix B has 10: a drawing as
/// PDFium draws reads to the sixteenth, each call past the tenth told,
/// and draws nothing of a seventeenth; the note's drawing, and the
/// analysis by either reading, refuse the eleventh. Set small through the
/// caps, the limit is reached the same.
#[test]
fn calls_nest_sixteen_deep_as_pdfium_nests_them() {
    assert_eq!((SUBR_DEPTH, PDFIUM_SUBR_DEPTH), (10, 16));
    let built = nested(17);
    let deep = F(Refusal::TooDeep);
    let past = Fault::ReadPast(Refusal::TooDeep);
    for (depth, pdfium, note, told) in [
        (1, DRAWN, DRAWN, 0),
        (10, DRAWN, DRAWN, 0),
        (11, DRAWN, deep, 1),
        (16, DRAWN, deep, 6),
        (17, deep, deep, 6),
    ] {
        let drawn = draw(&built, depth, Reading::Pdfium);
        assert_eq!(seen(&drawn, Reading::Pdfium), pdfium, "{depth} deep");
        assert_eq!(kinds(&drawn), vec![past; told], "{depth} deep");
        let noted = draw(&built, depth, Reading::Strict);
        assert_eq!(seen(&noted, Reading::Strict), note, "{depth} deep");
        // The analysis is the note's by either reading.
        for reading in [Reading::Pdfium, Reading::Strict] {
            let mut budget = Budget::default();
            let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
            let font = set.font_as(0, reading, &mut budget, ()).unwrap();
            let analysed = font.glyph(depth, &mut budget, ());
            let refused = matches!(
                analysed,
                Err(Error::Charstring {
                    why: Refusal::TooDeep,
                    ..
                })
            );
            assert_eq!(refused, depth > 10, "{reading:?}: {depth} deep");
        }
    }
    // Set to 3: the third call is drawn and the fourth isn't, and the
    // note's ten is no fault short of it.
    let caps = Caps::DEFAULT.with_pdfium_subr_depth(3);
    let small = nested(4);
    let drawn = draw_as(&small, 3, Reading::Pdfium, caps, Limits::DEFAULT);
    assert_eq!(
        (seen(&drawn, Reading::Pdfium), kinds(&drawn)),
        (DRAWN, vec![])
    );
    let drawn = draw_as(&small, 4, Reading::Pdfium, caps, Limits::DEFAULT);
    assert_eq!(seen(&drawn, Reading::Pdfium), deep);
    // A cap past PDFium's is PDFium's.
    let caps = Caps::DEFAULT.with_pdfium_subr_depth(40);
    let drawn = draw_as(&built, 17, Reading::Pdfium, caps, Limits::DEFAULT);
    assert_eq!(seen(&drawn, Reading::Pdfium), deep);
}

/// PDFium runs a charstring of any length, where Appendix B has 65,535
/// bytes: one of 65,536 is drawn as PDFium draws, told once, and refused
/// by the note's drawing and by the analysis under either reading.
#[test]
fn a_charstring_past_65535_bytes_is_drawn_as_pdfium_draws_it() {
    // `0 0 rmoveto` twice, 3 bytes each, the lines' 8, and `dotsection`s,
    // 2 bytes each, to the length.
    let pad = (CHARSTRING_BYTES + 1 - 3 - 3 - 8) / 2;
    let glyph = format!(
        "0 0 rmoveto {}0 0 rmoveto {LINE} endchar",
        "dotsection ".repeat(pad)
    );
    let built = font_of(&["endchar", &glyph], &[], &[]);
    let bytes = program(&tokens(&glyph)).len();
    assert_eq!(bytes, CHARSTRING_BYTES + 1);
    let why = Refusal::TooLong { bytes };
    let drawn = draw(&built, 1, Reading::Pdfium);
    assert_eq!(seen(&drawn, Reading::Pdfium), DRAWN);
    assert_eq!(
        drawn.faults,
        [(in_glyph(&built, 1, 0), Fault::ReadPast(why))]
    );
    // Still a unit a byte: the glyph, its bytes, and the fault.
    assert_eq!(drawn.work, 1 + bytes as u64 + 1);
    let noted = draw(&built, 1, Reading::Strict);
    assert_eq!(seen(&noted, Reading::Strict), F(why));
    for reading in [Reading::Pdfium, Reading::Strict] {
        let mut budget = Budget::default();
        let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
        let font = set.font_as(0, reading, &mut budget, ()).unwrap();
        let analysed = font.glyph(1, &mut budget, ());
        assert!(matches!(analysed, Err(Error::Charstring { why: w, .. }) if w == why));
    }
}

/// PDFium draws nothing of a glyph of 20,000,000 numbers and operators,
/// each one, through every call. Set small through the caps: a glyph of
/// nine, four in a subroutine and its call and `return` among them, is
/// drawn at a cap of ten and refused at its ninth at a cap of nine; and
/// each run of a `seac`'s components counts its own.
#[test]
fn a_glyph_of_as_many_numbers_and_operators_as_the_cap_is_not_drawn() {
    assert_eq!(PDFIUM_OPERATIONS, 20_000_000);
    // 0 0 rmoveto, -107 callsubr, [5 hlineto return], endchar: 3 + 2 + 3
    // + 1 = 9.
    let glyphs = [
        "endchar",
        "0 0 rmoveto -107 callsubr endchar",
        "0 0 rmoveto 7 vlineto endchar",
        "0 0 32 33 endchar",
    ];
    let built = font_of(&glyphs, &["5 hlineto return"], &[]);
    let caps = |operations| Caps::DEFAULT.with_pdfium_operations(operations);
    let drawn = draw_as(&built, 1, Reading::Pdfium, caps(10), Limits::DEFAULT);
    assert_eq!(seen(&drawn, Reading::Pdfium), B([0, 0, 5, 0]));
    let drawn = draw_as(&built, 1, Reading::Pdfium, caps(9), Limits::DEFAULT);
    let why = Refusal::TooManyOperations;
    assert_eq!(seen(&drawn, Reading::Pdfium), F(why));
    let Err(Error::Undrawn { place, .. }) = drawn.glyph else {
        panic!("{:?}", drawn.glyph);
    };
    assert_eq!(place, in_glyph(&built, 1, 5));
    assert_eq!(drawn.path, ["M 0 0", "L 5 0"]);
    // The note's drawing counts none.
    let noted = draw_as(&built, 1, Reading::Strict, caps(2), Limits::DEFAULT);
    assert_eq!(seen(&noted, Reading::Strict), B([0, 0, 5, 0]));
    // A `seac` of five, its base of nine and its accent of six, at ten.
    let drawn = draw_as(&built, 3, Reading::Pdfium, caps(10), Limits::DEFAULT);
    assert_eq!(seen(&drawn, Reading::Pdfium), B([0, 0, 5, 7]));
    let drawn = draw_as(&built, 3, Reading::Pdfium, caps(9), Limits::DEFAULT);
    assert_eq!(seen(&drawn, Reading::Pdfium), F(why));
    // A cap past PDFium's is PDFium's, which no glyph here reaches.
    let drawn = draw_as(&built, 1, Reading::Pdfium, caps(u64::MAX), Limits::DEFAULT);
    assert_eq!(seen(&drawn, Reading::Pdfium), B([0, 0, 5, 0]));
}

/// The argument stack and the stems are Appendix B's for PDFium too, each
/// refused as a glyph PDFium draws nothing of: at 49 arguments and 97
/// stems, by either drawing and by the analysis of a font of either
/// reading; and the transient array holds 32 by either.
#[test]
fn the_notes_other_limits_are_pdfiums_too() {
    let tens = |count: usize| "10 ".repeat(count);
    let stems = "1 ".repeat(48) + "hstemhm ";
    let rows = [
        (format!("0 0 rmoveto {}hhcurveto endchar", tens(48)), None),
        (
            format!("0 0 rmoveto 5 {}hhcurveto endchar", tens(48)),
            Some(Refusal::StackOverflow),
        ),
        (
            format!(
                "{}hintmask #ffffffffffffffffffffffff 0 0 rmoveto endchar",
                stems.repeat(4)
            ),
            None,
        ),
        (
            format!("{}1 2 hstem 0 0 rmoveto endchar", stems.repeat(4)),
            Some(Refusal::TooManyStems { stems: 97 }),
        ),
        (
            "0 0 rmoveto 300 31 put 31 get 0 rlineto endchar".into(),
            None,
        ),
    ];
    for (glyph, refused) in rows {
        let built = font_of(&["endchar", &glyph], &[], &[]);
        for reading in [Reading::Pdfium, Reading::Strict] {
            let drawn = draw(&built, 1, reading);
            match (refused, seen(&drawn, reading)) {
                (Some(why), F(found)) => assert_eq!(found, why, "{reading:?}: {glyph}"),
                (None, B(_) | E) => {}
                (_, found) => panic!("{reading:?}: {glyph}: {found:?}"),
            }
            let mut budget = Budget::default();
            let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
            let font = set.font_as(0, reading, &mut budget, ()).unwrap();
            let analysed = match font.glyph(1, &mut budget, ()) {
                Ok(_) => None,
                Err(Error::Charstring { why, .. }) => Some(why),
                Err(other) => panic!("{reading:?}: {glyph}: {other:?}"),
            };
            assert_eq!(analysed, refused, "{reading:?}: {glyph}");
        }
    }
}

/// A number or an escape its program's end cuts short: PDFium reads it
/// with a 0 for each byte it's missing, so a number is a number still and
/// 12 alone is `dotsection`, which empties the stack; told. The note's
/// drawing refuses it.
#[test]
fn a_token_cut_short_is_read_with_zeros_for_its_missing_bytes() {
    let cut = F(Refusal::Truncated);
    let path = "0 0 rmoveto 100 0 rlineto 0 200 rlineto";
    // Each subroutine ends in a cut token; a glyph calls one for the height
    // of its second line.
    let subrs = ["#1c", "#1c01", "#f7", "#fb", "#ff00c8", "#0c", "0 200 #1c"];
    let up = |subr: i32| {
        format!(
            "0 0 rmoveto 100 0 rlineto 0 {} callsubr rlineto endchar",
            subr - 107
        )
    };
    let rows = [
        // A number is one argument more where the glyph ends.
        (format!("{path} #1c"), DRAWN),
        (format!("{path} #1c00"), DRAWN),
        (format!("{path} #f7"), DRAWN),
        (format!("{path} #ff000100"), DRAWN),
        (format!("{path} 5 #1c00"), fails(O::Endchar, 2)),
        (format!("{path} 5 6 #1c"), fails(O::Endchar, 3)),
        ("100 #1c00".into(), fails(O::Endchar, 2)),
        // An escape empties the stack.
        (format!("{path} #0c"), DRAWN),
        (format!("{path} 5 6 #0c"), DRAWN),
        (
            "0 0 rmoveto 100 0 rlineto 7 8 -102 callsubr 0 200 rlineto endchar".into(),
            DRAWN,
        ),
        // Its value is its bytes', the missing ones 0.
        (up(0), B([0, 0, 100, 0])),
        (up(1), B([0, 0, 100, 256])),
        (up(2), B([0, 0, 100, 108])),
        (up(3), B([0, -108, 100, 0])),
        (up(4), B([0, 0, 100, 200])),
        // And it's one number more for the operator after the call.
        (
            "0 0 rmoveto 100 0 rlineto -101 callsubr rlineto endchar".into(),
            fails(O::Rlineto, 3),
        ),
    ];
    for (glyph, pdfium) in &rows {
        held(&[(glyph, *pdfium, cut)], &subrs);
        let built = font_of(&["endchar", glyph], &subrs, &[]);
        let told = kinds(&draw(&built, 1, Reading::Pdfium));
        if matches!(pdfium, B(_) | E) {
            let past = Fault::ReadPast(Refusal::Truncated);
            assert!(told.contains(&past), "{glyph}: {told:?}");
        }
    }
}

/// An element outside the transient array: PDFium's `put` stores nothing
/// and its `get` leaves nothing, each taking its numbers, and the glyph is
/// drawn, told; the note's drawing refuses each, and so does the analysis
/// of a font of either reading.
#[test]
fn an_element_outside_the_transient_array_is_read_past() {
    let outside = |index| Refusal::TransientIndex { index };
    let subrs = ["100 0 rlineto 0 100 rlineto return"];
    let drawn = B([0, 0, 100, 400]);
    let rows = [
        (
            "0 0 rmoveto 100 0 rlineto 300 32 put 0 400 rlineto endchar",
            drawn,
            32,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 300 -1 put 0 400 rlineto endchar",
            drawn,
            -1,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 0 32 get 400 rlineto endchar",
            drawn,
            32,
        ),
        (
            "0 0 rmoveto 100 0 rlineto 0 -1 get 400 rlineto endchar",
            drawn,
            -1,
        ),
        // It leaves no number: the line has one, and PDFium draws nothing
        // of the glyph.
        (
            "0 0 rmoveto 100 0 rlineto 32 get 400 rlineto endchar",
            fails(O::Rlineto, 1),
            32,
        ),
        // Nor stores one for a later `get` of the same element.
        (
            "0 0 rmoveto 100 0 rlineto 300 32 put 32 get 400 rlineto endchar",
            fails(O::Rlineto, 1),
            32,
        ),
        // The number under it is as it was written.
        (
            "0 0 rmoveto -107 32 get callsubr endchar",
            B([0, 0, 100, 100]),
            32,
        ),
    ];
    for (glyph, pdfium, index) in rows {
        held(&[(glyph, pdfium, F(outside(index)))], &subrs);
        let built = font_of(&["endchar", glyph], &subrs, &[]);
        let told = kinds(&draw(&built, 1, Reading::Pdfium));
        assert_eq!(told[0], Fault::ReadPast(outside(index)), "{glyph}");
        for reading in [Reading::Pdfium, Reading::Strict] {
            let mut budget = Budget::default();
            let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
            let font = set.font_as(0, reading, &mut budget, ()).unwrap();
            let analysed = font.glyph(1, &mut budget, ());
            assert!(
                matches!(analysed, Err(Error::Charstring { why, .. }) if why == outside(index)),
                "{reading:?}: {glyph}"
            );
        }
    }
}

/// A drawing as PDFium draws charges what any run does: a unit for the
/// glyph, one for each byte it reads, a mask's among them, one for each
/// call, and one for each fault it tells; whatever rule it reads by.
#[test]
fn the_work_is_a_unit_a_byte_under_every_rule() {
    // Glyphs that read every byte of their charstrings, with no call.
    let glyphs = [
        "endchar".into(),
        "0 0 rmoveto 100 0 rlineto 0 200 #0c26 rlineto 0 300 rlineto endchar".into(),
        "0 0 rmoveto 100 0 rlineto 0 200 dotsection rlineto endchar".into(),
        format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hstemhm hintmask {ONES}"),
        format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hintmask {ONES}"),
        format!("{E8} 17 18 hstemhm 0 0 rmoveto {LINE} hintmask #ff"),
        "5 6 100 200 rmoveto 1 2 50 100 200 300 400 hhcurveto 1 2 3 hmoveto endchar".into(),
        "0 0 rmoveto 100 0 300 7 index rlineto -32768 neg 1 0 div random 2 sqrt rrcurveto endchar"
            .into(),
        "0 0 rmoveto 1 2 3 4 5 6 7 8 9 10 11 12 flex 100 300 -1 1 roll rlineto endchar".into(),
    ];
    let borrowed: Vec<&str> = glyphs.iter().map(String::as_str).collect();
    let built = font_of(&borrowed, &[], &[]);
    for (gid, glyph) in (1..).zip(&borrowed[1..]) {
        let drawn = draw(&built, gid, Reading::Pdfium);
        drawn
            .glyph
            .as_ref()
            .unwrap_or_else(|error| panic!("{glyph}: {error}"));
        let bytes = program(&tokens(glyph)).len() as u64;
        let faults = drawn.faults.len() as u64;
        assert!(faults > 0, "{glyph}");
        assert_eq!(drawn.work, 1 + bytes + faults, "{glyph}");
    }
    // With calls, to the sixteenth deep: the glyph, its 6 bytes, 16 calls,
    // the 15 links' 3 bytes each (their `return`s read), the last's 8, and
    // the 6 faults of the calls past the tenth.
    let built = nested(17);
    let drawn = draw(&built, 16, Reading::Pdfium);
    assert_eq!(drawn.work, 1 + 6 + 16 + 15 * 3 + 8 + 6);
}

/// The analysis is the note's whatever the font's reading: `Font::glyph`
/// gives the same glyph or refusal, the same faults and the same work, a
/// listener's run hears the same, and `Font::closure` and `Font::subset`
/// give the same, for a font of every shape PDFium draws otherwise than
/// the note's reading, read by each.
#[test]
fn the_analysis_the_closure_and_the_subset_are_the_notes_under_either_reading() {
    let glyphs = [
        "endchar".into(),
        format!("0 0 rmoveto {LINE} endchar"),
        "5 6 100 200 rmoveto 300 0 rlineto endchar".into(),
        "5 6 100 hmoveto 300 0 rlineto endchar".into(),
        "0 0 rmoveto 100 0 rlineto 0 200 #0f rlineto endchar".into(),
        "0 0 rmoveto 100 0 300 7 index rlineto endchar".into(),
        "0 0 rmoveto random 0 rlineto endchar".into(),
        "0 0 rmoveto -106 callsubr 0 700 rlineto endchar".into(),
        "0 0 rmoveto -107.0 callsubr endchar".into(),
        "0 0 rmoveto -107 dup drop callsubr endchar".into(),
        format!("{E8} hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hstemhm hintmask {ONES}"),
        format!("{E8} 17 18 hstemhm 0 0 rmoveto {LINE} hintmask #ff"),
        "0 0 rmoveto 1 2 50 100 200 300 400 hhcurveto 1 2 3 4 5 rlineto endchar".into(),
        "300 400 33 0 endchar".into(),
        "5 6 7 300 400 33 34 endchar".into(),
        "400 dotsection 0 0 rmoveto -105 callsubr endchar".into(),
        "0 0 rmoveto -32768 neg 1 0 div 2 sqrt 0 0 0 rrcurveto endchar".into(),
    ];
    let borrowed: Vec<&str> = glyphs.iter().map(String::as_str).collect();
    let subrs = [
        "100 0 rlineto 0 100 rlineto return",
        "0 200 rlineto endchar",
        "-107 callsubr return",
    ];
    let built = font_of(&borrowed, &subrs, &["3 hlineto return"]);
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let read = |reading| set.font_as(0, reading, &mut Budget::default(), ()).unwrap();
    let (note, pdfium) = (read(Reading::Strict), read(Reading::Pdfium));
    let count = u16::try_from(glyphs.len()).unwrap();
    let (mut read_alike, mut refused, mut parted) = (0, 0, 0);
    for gid in 0..count {
        let analysed = |font: &crate::Font<'_>| {
            let mut budget = Budget::default();
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let glyph = font.glyph(gid, &mut budget, &mut faults);
            (glyph, faults, budget.work_used())
        };
        let (by_note, by_pdfium) = (analysed(&note), analysed(&pdfium));
        assert_eq!(by_note, by_pdfium, "glyph {gid}");
        read_alike += usize::from(by_note.0.is_ok());
        refused += usize::from(by_note.0.is_err());
        let heard = |font: &crate::Font<'_>| {
            let mut budget = Budget::default();
            let mut recording = Recording::default();
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let run = font.analyse(gid, &mut recording, &mut budget, &mut faults);
            (
                run.map(|run| run.glyph),
                recording.heard,
                faults,
                budget.work_used(),
            )
        };
        assert_eq!(heard(&note), heard(&pdfium), "glyph {gid}");
        let closed = |font: &crate::Font<'_>| {
            let mut budget = Budget::default();
            let mut faults: Vec<(Place, Fault)> = Vec::new();
            let closure = font.closure(&[gid], &mut budget, &mut faults);
            (closure, faults, budget.work_used())
        };
        assert_eq!(closed(&note), closed(&pdfium), "glyph {gid}");
        let subset = |font: &crate::Font<'_>| {
            let mut budget = Budget::default();
            let mut out = Vec::new();
            let made = font.subset(&[gid], Keying::Source, &mut budget, (), &mut out);
            (
                made.map(|subset| subset.glyphs().to_vec()),
                out,
                budget.work_used(),
            )
        };
        assert_eq!(subset(&note), subset(&pdfium), "glyph {gid}");
        // And the two drawings part for most of them.
        let seen_by = |reading| {
            let drawn = draw(&built, gid, reading);
            (
                drawn.glyph.is_ok(),
                drawn.path,
                drawn.glyph.ok().map(|g| g.width()),
            )
        };
        parted += usize::from(seen_by(Reading::Strict) != seen_by(Reading::Pdfium));
    }
    assert!(
        read_alike >= 8 && refused >= 6,
        "{read_alike} read, {refused} refused"
    );
    assert!(parted >= 12, "{parted} drawn otherwise");
}

/// PDFium takes a number as written by its form wherever it is on the
/// stack, and a roll moves that with each number it moves: a call by a
/// number written as an integer is drawn, one by a five-byte number or a
/// number an operator left draws nothing. Here each above a number an
/// operator left, or rolled up from below a number, or round from the top
/// to below the one rolled up. Global subroutine 0 returns, and 1 calls by
/// the number below its own.
#[test]
fn a_call_is_by_a_number_as_written_wherever_a_roll_moves_it() {
    let global = ["return", "callgsubr return"];
    let refused = F(Refusal::Operand {
        operator: O::Callgsubr,
    });
    let rows = [
        (
            format!("1 2 add -107.0 callgsubr 0 0 rmoveto {LINE} endchar"),
            refused,
        ),
        (
            format!("0 -107 5 2 1 roll callgsubr rmoveto {LINE} endchar"),
            B([0, 5, 100, 205]),
        ),
        (
            format!("-106 -107 2 1 roll callgsubr 0 0 rmoveto {LINE} endchar"),
            DRAWN,
        ),
        (
            format!("0 -110 3 add -106 2 1 roll callgsubr 0 0 rmoveto {LINE} endchar"),
            refused,
        ),
    ];
    for (glyph, pdfium) in rows {
        let built = font_of(&["endchar", &glyph], &[], &global);
        let drawn = draw(&built, 1, Reading::Pdfium);
        assert_eq!(seen(&drawn, Reading::Pdfium), pdfium, "{glyph}");
    }
}
