//! A glyph's drawing through the public API: each path operator's points,
//! typed here from Technical Note #5177's patterns (§4.1) and never worked
//! out by the drawer's own code; the rules a [`Path`] may rest on, one by
//! one; a `seac`'s components; what a drawing refuses and what it reads
//! where the analysis refuses; a coordinate that wraps; the work; each cap
//! set small; and the font's matrix.

use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use super::{Path, Point};
use crate::charstring::{Components, Fixed, Glyph, Operator as O, Recording, Width};
use crate::dict::{self, Number};
use crate::fixture::charstring::{self as cs, program, tokens};
use crate::fixture::{self, FontAt, FontDict, entry, int, real};
use crate::limits::Caps;
use crate::{
    Budget, Error, Exhausted, Fault, FontSet, Keying, Limits, Place, Reading, Refusal, Sid,
    Structure,
};

mod pdfium;

/// Keeps what a path is told, a line of text a call: `M x y`, `L x y`, `C
/// x1 y1 x2 y2 x y`, `Z`, and a mask's bytes in hex, `H` a `hintmask`'s and
/// `K` a `cntrmask`'s; each coordinate its exact decimal.
#[derive(Debug, Default)]
pub(super) struct Told(pub(super) Vec<String>);

impl Path for Told {
    fn move_to(&mut self, to: Point) {
        self.0.push(format!("M {} {}", to.x, to.y));
    }

    fn line_to(&mut self, to: Point) {
        self.0.push(format!("L {} {}", to.x, to.y));
    }

    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        let [a, b, c] = [c1, c2, to].map(|p| format!("{} {}", p.x, p.y));
        self.0.push(format!("C {a} {b} {c}"));
    }

    fn close(&mut self) {
        self.0.push("Z".into());
    }

    fn hint_mask(&mut self, mask: &[u8]) {
        self.0.push(format!("H {}", hex(mask)));
    }

    fn counter_mask(&mut self, mask: &[u8]) {
        self.0.push(format!("K {}", hex(mask)));
    }
}

/// `bytes` in hex, two digits each.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A name-keyed font of the charstrings `glyphs`, each written as
/// [`tokens`] reads it, with `local` and `global` subroutines: glyph `n` is
/// the Standard Encoding's code 31 + `n` by the font's charset (`space` 32,
/// `exclam` 33, `quotedbl` 34), its Private DICT's `defaultWidthX` 300 and
/// `nominalWidthX` 120.
fn font_of(glyphs: &[&str], local: &[&str], global: &[&str]) -> FontAt {
    let programs = |texts: &[&str]| texts.iter().map(|text| program(&tokens(text))).collect();
    cs::font(programs(glyphs), programs(local), programs(global)).build()
}

/// A font whose glyph 1 is `glyph`, glyph 0 an `endchar`.
fn font(glyph: &str) -> FontAt {
    font_of(&["endchar", glyph], &[], &[])
}

/// What a drawing gave: the glyph or the error, what the path was told, the
/// faults, and the work it took.
#[derive(Debug)]
struct Drawn {
    /// The glyph, or the error.
    glyph: Result<Glyph, Error>,
    /// What the path was told.
    path: Vec<String>,
    /// The faults.
    faults: Vec<(Place, Fault)>,
    /// The work.
    work: u64,
}

/// Holds what `path` was told to the shape every drawing keeps, whatever
/// the bytes: each line and curve in a subpath, each `M` closed by one `Z`
/// before the next, and, where the drawing ended `whole`, none left open.
pub(super) fn shaped(path: &[String], whole: bool) {
    let mut open = false;
    for call in path {
        match &call[..1] {
            "M" => {
                assert!(!open, "a subpath begun in another: {path:?}");
                open = true;
            }
            "L" | "C" => assert!(open, "a segment outside a subpath: {path:?}"),
            "Z" => {
                assert!(open, "a close with no subpath: {path:?}");
                open = false;
            }
            _ => {}
        }
    }
    assert!(!(whole && open), "a subpath left open: {path:?}");
}

/// Glyph `gid` of `built`'s font drawn under `caps`, on a budget of
/// `limits`, as the note has it ([`draw_as`]).
fn draw_within(built: &FontAt, gid: u16, caps: Caps, limits: Limits) -> Drawn {
    draw_as(built, gid, Reading::Strict, caps, limits)
}

/// Glyph `gid` of `built`'s font, read by `reading`, drawn under `caps`,
/// on a budget of `limits`: it holds no working memory, then or ever, its
/// path keeps its shape, and its calls and its faults are no more than its
/// work.
fn draw_as(built: &FontAt, gid: u16, reading: Reading, caps: Caps, limits: Limits) -> Drawn {
    let mut budget = Budget::default();
    let set = FontSet::read_with(&built.data, caps, &mut budget, ()).unwrap();
    let font = set.font_as(0, reading, &mut budget, ()).unwrap();
    let mut budget = Budget::new(limits);
    let mut faults = Vec::new();
    let mut told = Told::default();
    let glyph = font.outline(gid, &mut told, &mut budget, &mut faults);
    assert_eq!(budget.working_peak(), 0, "a drawing holds no memory");
    let work = budget.work_used();
    assert!(work <= limits.work, "{work} units of {}", limits.work);
    assert!(told.0.len() as u64 <= work, "{told:?} on {work} units");
    assert!(faults.len() as u64 <= work, "{faults:?} on {work} units");
    shaped(&told.0, glyph.is_ok());
    let drawn = Drawn {
        glyph,
        path: told.0,
        faults,
        work,
    };
    kept_draws_alike(&font, &built.data, gid, limits, &drawn);
    drawn
}

/// Holds a drawing of glyph `gid` through `font`'s handle, over `data`,
/// the font's own, on a budget of `limits`, to `drawn`, the font's drawing
/// of it: the same glyph or error, path, faults and work, and no working
/// memory but the handle's, which is charged before the drawing and given
/// back whole.
fn kept_draws_alike(font: &crate::Font<'_>, data: &[u8], gid: u16, limits: Limits, drawn: &Drawn) {
    let mut held = Budget::default();
    let outlines = font.outlines(&mut held).unwrap();
    assert_eq!(held.working_used(), outlines.held());
    let mut budget = Budget::new(limits);
    let mut faults = Vec::new();
    let mut told = Told::default();
    let glyph = outlines.draw(data, gid, &mut told, &mut budget, &mut faults);
    assert_eq!(budget.working_peak(), 0, "a drawing holds no memory");
    assert_eq!(glyph, drawn.glyph);
    assert_eq!(told.0, drawn.path);
    assert_eq!(faults, drawn.faults);
    assert_eq!(budget.work_used(), drawn.work);
    outlines.release(&mut held);
    assert_eq!(held.working_used(), 0);
}

/// Glyph `gid` of `built`'s font drawn.
fn draw(built: &FontAt, gid: u16) -> Drawn {
    draw_within(built, gid, Caps::DEFAULT, Limits::DEFAULT)
}

/// What a path is told of the program `glyph`, which draws with no fault.
fn path(glyph: &str) -> Vec<String> {
    let drawn = draw(&font(glyph), 1);
    assert_eq!(drawn.faults, [], "{glyph}");
    drawn
        .glyph
        .unwrap_or_else(|error| panic!("{glyph}: {error}"));
    drawn.path
}

/// What a path is told of the program `glyph`, and the kinds of fault it's
/// read past with, in order.
fn faulted(glyph: &str) -> (Vec<String>, Vec<Fault>) {
    let drawn = draw(&font(glyph), 1);
    drawn
        .glyph
        .unwrap_or_else(|error| panic!("{glyph}: {error}"));
    let faults = drawn.faults.iter().map(|&(_, fault)| fault).collect();
    (drawn.path, faults)
}

/// `calls`, each a `String`.
fn calls(calls: &[&str]) -> Vec<String> {
    calls.iter().map(|&call| call.into()).collect()
}

/// The place `offset` bytes into glyph `gid`'s charstring.
fn in_glyph(built: &FontAt, gid: u16, offset: usize) -> Place {
    let at = built.charstrings.objects[usize::from(gid)] + offset;
    Place::new(Structure::CharStringsIndex, at).with_glyph(gid)
}

/// The integer `n` as a [`Fixed`].
const fn fixed(n: i16) -> Fixed {
    Fixed::from_i16(n)
}

/// `Fault::Arguments` of `operator` given `count`.
const fn arguments(operator: O, count: u8) -> Fault {
    Fault::Arguments { operator, count }
}

/// The refusal of an error that is a charstring's.
fn refusal(result: &Result<Glyph, Error>) -> Refusal {
    match result {
        Err(Error::Charstring { why, .. }) => *why,
        other => panic!("{other:?}"),
    }
}

/// §4.1's three movetos: each begins a subpath where it moves to, the
/// first from the origin and each later one from the current point, and
/// closes the one before it; `endchar` closes the last.
#[test]
fn a_moveto_begins_a_subpath_where_it_moves_to() {
    assert_eq!(
        path("100 200 rmoveto 50 hmoveto -30 vmoveto endchar"),
        ["M 100 200", "Z", "M 150 200", "Z", "M 150 170", "Z"]
    );
    // The first of them may give the width first, which moves nothing.
    assert_eq!(path("77 100 200 rmoveto endchar"), ["M 100 200", "Z"]);
    assert_eq!(path("77 50 hmoveto endchar"), ["M 50 0", "Z"]);
    assert_eq!(path("77 -30 vmoveto endchar"), ["M 0 -30", "Z"]);
}

/// `rlineto` draws a line each pair; `hlineto` and `vlineto` a line each
/// number, across and up in turn, from across or from up.
#[test]
fn the_line_operators_draw_their_lines() {
    assert_eq!(
        path("10 20 rmoveto 1 2 3 4 -5 -6 rlineto endchar"),
        ["M 10 20", "L 11 22", "L 14 26", "L 9 20", "Z"]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 30 hlineto 10 20 30 40 vlineto endchar"),
        [
            "M 0 0", "L 10 0", "L 10 20", "L 40 20", // across, up, across
            "L 40 30", "L 60 30", "L 60 60", "L 100 60", // up, across, up, across
            "Z"
        ]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 hlineto 5 vlineto endchar"),
        ["M 0 0", "L 10 0", "L 10 20", "L 10 25", "Z"]
    );
}

/// `rrcurveto` draws a curve each six numbers, each pair from the point
/// before it.
#[test]
fn rrcurveto_draws_a_curve_each_six() {
    assert_eq!(
        path("0 0 rmoveto 1 2 3 4 5 6 10 20 30 40 50 60 rrcurveto endchar"),
        ["M 0 0", "C 1 2 4 6 9 12", "C 19 32 49 72 99 132", "Z"]
    );
}

/// `hhcurveto`'s curves begin and end across, the first's start lifted by
/// the odd first argument; `vvcurveto`'s begin and end up, the first's
/// start moved across by it.
#[test]
fn the_aligned_curves_take_an_odd_first_argument() {
    // dxa dxb dyb dxc.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 hhcurveto endchar"),
        ["M 0 0", "C 10 0 30 30 70 30", "Z"]
    );
    // dy1 first, then two curves.
    assert_eq!(
        path("0 0 rmoveto 5 10 20 30 40 1 2 3 4 hhcurveto endchar"),
        ["M 0 0", "C 10 5 30 35 70 35", "C 71 35 73 38 77 38", "Z"]
    );
    // dya dxb dyb dyc.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 vvcurveto endchar"),
        ["M 0 0", "C 0 10 20 40 20 80", "Z"]
    );
    // dx1 first, then two curves.
    assert_eq!(
        path("0 0 rmoveto 5 10 20 30 40 1 2 3 4 vvcurveto endchar"),
        ["M 0 0", "C 5 10 25 40 25 80", "C 25 81 27 84 27 88", "Z"]
    );
}

/// `hvcurveto`'s curves begin across and end up, then begin up and end
/// across, in turn; `vhcurveto`'s the other way; and a last odd argument
/// is the last curve's end's other coordinate.
#[test]
fn the_turning_curves_alternate_and_take_a_last_odd_argument() {
    // dx1 dx2 dy2 dy3.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 hvcurveto endchar"),
        ["M 0 0", "C 10 0 30 30 30 70", "Z"]
    );
    // And dxf.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 5 hvcurveto endchar"),
        ["M 0 0", "C 10 0 30 30 35 70", "Z"]
    );
    // Then dya dxb dyb dxc, and dyf.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 1 2 3 4 hvcurveto endchar"),
        ["M 0 0", "C 10 0 30 30 30 70", "C 30 71 32 74 36 74", "Z"]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 1 2 3 4 7 hvcurveto endchar"),
        ["M 0 0", "C 10 0 30 30 30 70", "C 30 71 32 74 36 81", "Z"]
    );
    // Twelve: across, up, across; thirteen: and dxf.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 1 2 3 4 5 6 7 8 hvcurveto endchar"),
        [
            "M 0 0",
            "C 10 0 30 30 30 70",
            "C 30 71 32 74 36 74",
            "C 41 74 47 81 47 89",
            "Z"
        ]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 1 2 3 4 5 6 7 8 9 hvcurveto endchar"),
        [
            "M 0 0",
            "C 10 0 30 30 30 70",
            "C 30 71 32 74 36 74",
            "C 41 74 47 81 56 89",
            "Z"
        ]
    );
    // dy1 dx2 dy2 dx3.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 vhcurveto endchar"),
        ["M 0 0", "C 0 10 20 40 60 40", "Z"]
    );
    // And dyf.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 5 vhcurveto endchar"),
        ["M 0 0", "C 0 10 20 40 60 45", "Z"]
    );
    // Then dxa dxb dyb dyc, and dxf.
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 1 2 3 4 vhcurveto endchar"),
        ["M 0 0", "C 0 10 20 40 60 40", "C 61 40 63 43 63 47", "Z"]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 30 40 1 2 3 4 7 vhcurveto endchar"),
        ["M 0 0", "C 0 10 20 40 60 40", "C 61 40 63 43 70 47", "Z"]
    );
}

/// `rcurveline` draws its curves and then a line; `rlinecurve` its lines
/// and then a curve.
#[test]
fn the_mixed_operators_draw_curves_and_lines() {
    assert_eq!(
        path("0 0 rmoveto 1 2 3 4 5 6 10 20 rcurveline endchar"),
        ["M 0 0", "C 1 2 4 6 9 12", "L 19 32", "Z"]
    );
    assert_eq!(
        path("0 0 rmoveto 1 2 3 4 5 6 1 2 3 4 5 6 10 20 rcurveline endchar"),
        [
            "M 0 0",
            "C 1 2 4 6 9 12",
            "C 10 14 13 18 18 24",
            "L 28 44",
            "Z"
        ]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 1 2 3 4 5 6 rlinecurve endchar"),
        ["M 0 0", "L 10 20", "C 11 22 14 26 19 32", "Z"]
    );
    assert_eq!(
        path("0 0 rmoveto 10 20 -1 -2 1 2 3 4 5 6 rlinecurve endchar"),
        ["M 0 0", "L 10 20", "L 9 18", "C 10 20 13 24 18 30", "Z"]
    );
}

/// Each flex is its two curves, whatever its depth: `flex` twelve numbers
/// as `rrcurveto` reads them; `hflex` back at the height it began at, its
/// joining point `dy2` from it; `hflex1` ending at the height it began at;
/// and `flex1`'s last number across where its five pairs go further across
/// than up, the end then at the start's height, and else up, the end at
/// the start's x.
#[test]
fn a_flex_is_its_two_curves() {
    for depth in [0, 50, 5000] {
        let glyph = format!("0 0 rmoveto 1 2 3 4 5 6 7 8 9 10 11 12 {depth} flex endchar");
        assert_eq!(
            path(&glyph),
            ["M 0 0", "C 1 2 4 6 9 12", "C 16 20 25 30 36 42", "Z"]
        );
    }
    // dx1 dx2 dy2 dx3 dx4 dx5 dx6.
    assert_eq!(
        path("0 7 rmoveto 10 20 30 40 50 60 70 hflex endchar"),
        ["M 0 7", "C 10 7 30 37 70 37", "C 120 37 180 7 250 7", "Z"]
    );
    // dx1 dy1 dx2 dy2 dx3 dx4 dx5 dy5 dx6.
    assert_eq!(
        path("0 7 rmoveto 1 2 3 4 5 6 7 8 9 hflex1 endchar"),
        ["M 0 7", "C 1 9 4 13 9 13", "C 15 13 22 21 31 7", "Z"]
    );
    // Five pairs that go 50 across and 3 up: the last is 7 across.
    assert_eq!(
        path("100 200 rmoveto 10 1 10 2 10 3 10 -1 10 -2 7 flex1 endchar"),
        [
            "M 100 200",
            "C 110 201 120 203 130 206",
            "C 140 205 150 203 157 200",
            "Z"
        ]
    );
    // 3 across and 50 up: the last is 7 up.
    assert_eq!(
        path("100 200 rmoveto 1 10 2 10 3 10 -1 10 -2 10 7 flex1 endchar"),
        [
            "M 100 200",
            "C 101 210 103 220 106 230",
            "C 105 240 103 250 100 257",
            "Z"
        ]
    );
    // As far across as up, 10 and -10: up.
    assert_eq!(
        path("100 200 rmoveto 10 -10 0 0 0 0 0 0 0 0 7 flex1 endchar"),
        [
            "M 100 200",
            "C 110 190 110 190 110 190",
            "C 110 190 110 190 100 197",
            "Z"
        ]
    );
}

/// A coordinate is an exact 16.16 sum: halves and 65,536ths add up, and
/// nothing is rounded.
#[test]
fn coordinates_are_exact_16_16_sums() {
    assert_eq!(
        path("0.5 0.25 rmoveto 0.5 0.75 rlineto -1.5 hlineto endchar"),
        ["M 0.5 0.25", "L 1 1", "L -0.5 1", "Z"]
    );
    let unit = "0.0000152587890625";
    assert_eq!(
        path(&format!("0 0 rmoveto {unit} {unit} hlineto endchar")),
        [
            "M 0 0".into(),
            format!("L {unit} 0"),
            format!("L {unit} {unit}"),
            String::from("Z")
        ]
    );
}

/// The first rule: a line or a curve before any moveto opens a subpath at
/// the current point, the origin, told as a `move_to`; the note has no such
/// path, so it's a fault read past.
#[test]
fn a_segment_before_any_moveto_opens_a_subpath_at_the_origin() {
    assert_eq!(
        faulted("1 2 rlineto endchar"),
        (calls(&["M 0 0", "L 1 2", "Z"]), vec![Fault::NoMoveto])
    );
    assert_eq!(
        faulted("1 2 3 4 5 6 rrcurveto 7 hlineto endchar"),
        (
            calls(&["M 0 0", "C 1 2 4 6 9 12", "L 16 12", "Z"]),
            vec![Fault::NoMoveto, Fault::NoMoveto]
        )
    );
}

/// The second rule: each `move_to` has one `close`, before the next or at
/// the glyph's end, written or not; a moveto alone is the pair; and a
/// glyph that moves nowhere tells nothing.
#[test]
fn each_subpath_is_closed_once() {
    assert_eq!(path("endchar"), [""; 0]);
    assert_eq!(path("77 endchar"), [""; 0]);
    assert_eq!(path("1 2 hstem endchar"), [""; 0]);
    assert_eq!(path("5 6 rmoveto endchar"), ["M 5 6", "Z"]);
    assert_eq!(
        path("5 6 rmoveto 1 hlineto 2 vmoveto 3 hlineto endchar"),
        ["M 5 6", "L 6 6", "Z", "M 6 8", "L 9 8", "Z"]
    );
    // A glyph that ends without its `endchar` ends as at one.
    assert_eq!(
        faulted("5 6 rmoveto 1 hlineto"),
        (calls(&["M 5 6", "L 6 6", "Z"]), vec![Fault::NoEnd])
    );
    // In a subroutine, `endchar` closes it too.
    let built = font_of(
        &["endchar", "5 6 rmoveto -107 callsubr"],
        &["1 hlineto endchar"],
        &[],
    );
    assert_eq!(draw(&built, 1).path, ["M 5 6", "L 6 6", "Z"]);
}

/// The third rule: a mask is told where it stands, before the path, in a
/// subpath or between two, with its bytes; a mask of a glyph with no stems
/// has none.
#[test]
fn a_mask_is_told_where_it_stands() {
    assert_eq!(
        path(
            "1 2 hstemhm 3 4 vstemhm cntrmask #40 10 20 rmoveto hintmask #c0 5 hlineto \
             3 vmoveto hintmask #80 endchar"
        ),
        [
            "K 40", "M 10 20", "H c0", "L 15 20", "Z", "M 15 23", "H 80", "Z"
        ]
    );
    // Nine stems, the ninth implied before the mask: two bytes.
    assert_eq!(
        path("1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 17 18 hintmask #ff80 endchar"),
        ["H ff80"]
    );
    assert_eq!(
        faulted("hintmask 5 6 rmoveto endchar"),
        (calls(&["H ", "M 5 6", "Z"]), vec![Fault::MaskWithoutStems])
    );
}

/// The fourth rule: a count a pattern doesn't take draws the whole groups
/// it has, from the first argument, and nothing for the rest; each is
/// `Fault::Arguments`, read past. A count PDFium draws nothing of the
/// glyph at is refused at its operator, with what was drawn before it told.
#[test]
fn a_count_a_pattern_does_not_take_draws_its_whole_groups() {
    let drawn = |operator: O, numbers: &str| {
        let glyph = format!("0 0 rmoveto {numbers} {} endchar", operator.name());
        let count = numbers.split_whitespace().count() as u8;
        let (path, faults) = faulted(&glyph);
        assert_eq!(faults, [arguments(operator, count)], "{glyph}");
        assert_eq!((&path[0][..], &path[path.len() - 1][..]), ("M 0 0", "Z"));
        path[1..path.len() - 1].to_vec()
    };
    // One curve of seven and of eleven, none of five.
    assert_eq!(drawn(O::Rrcurveto, "1 2 3 4 5 6 7"), ["C 1 2 4 6 9 12"]);
    assert_eq!(
        drawn(O::Rrcurveto, "1 2 3 4 5 6 7 8 9 10 11"),
        ["C 1 2 4 6 9 12"]
    );
    assert_eq!(drawn(O::Rrcurveto, "1 2 3 4 5"), [""; 0]);
    // Six and seven aren't one more than a multiple of four: no first
    // argument apart, a curve of the first four.
    assert_eq!(
        drawn(O::Hhcurveto, "10 20 30 40 1 2"),
        ["C 10 0 30 30 70 30"]
    );
    assert_eq!(
        drawn(O::Hhcurveto, "10 20 30 40 1 2 3"),
        ["C 10 0 30 30 70 30"]
    );
    assert_eq!(
        drawn(O::Vvcurveto, "10 20 30 40 1 2"),
        ["C 0 10 20 40 20 80"]
    );
    assert_eq!(drawn(O::Vvcurveto, "10 20 30"), [""; 0]);
    // A fifth that isn't the last isn't the curve's: six and seven draw
    // the first four alone, and three nothing.
    assert_eq!(
        drawn(O::Hvcurveto, "10 20 30 40 1 2"),
        ["C 10 0 30 30 30 70"]
    );
    assert_eq!(
        drawn(O::Vhcurveto, "10 20 30 40 1 2 3"),
        ["C 0 10 20 40 60 40"]
    );
    assert_eq!(drawn(O::Hvcurveto, "10 20 30"), [""; 0]);
    // Of four a line of the first two, and of nine a curve, a line and
    // one number left.
    assert_eq!(drawn(O::Rcurveline, "1 2 3 4"), ["L 1 2"]);
    assert_eq!(
        drawn(O::Rcurveline, "1 2 3 4 5 6 7 8 9"),
        ["C 1 2 4 6 9 12", "L 16 20"]
    );
    // A curve alone of six.
    assert_eq!(drawn(O::Rlinecurve, "1 2 3 4 5 6"), ["C 1 2 4 6 9 12"]);
    // `flex` of twelve, without its depth, draws nothing; a flex past its
    // count draws its own.
    assert_eq!(drawn(O::Flex, "1 2 3 4 5 6 7 8 9 10 11 12"), [""; 0]);
    assert_eq!(
        drawn(O::Hflex, "10 20 30 40 50 60 70 80"),
        ["C 10 0 30 30 70 30", "C 120 30 180 0 250 0"]
    );
    // A later moveto of four moves by its first two, and one of more than
    // its one by its first.
    assert_eq!(drawn(O::Rmoveto, "1 2 3 4"), ["Z", "M 1 2"]);
    assert_eq!(drawn(O::Hmoveto, "1 2 3"), ["Z", "M 1 0"]);
    assert_eq!(drawn(O::Vmoveto, "1 2"), ["Z", "M 0 1"]);

    // Refused: an odd `rlineto`; `rcurveline` with no line's two; an odd
    // `rlinecurve`, or one short of its curve; a flex short of what it
    // draws by; a moveto short of its move; a curve operator of one.
    for (operator, numbers) in [
        (O::Rlineto, "1 2 3 4 5"),
        (O::Rlineto, "1"),
        (O::Rcurveline, "1 2 3 4 5 6"),
        (O::Rcurveline, "1 2 3 4 5 6 7"),
        (O::Rcurveline, ""),
        (O::Rlinecurve, "1 2 3 4 5 6 7"),
        (O::Rlinecurve, "10 20 1 2 3 4 5 6 7"),
        (O::Rlinecurve, "1 2 3 4"),
        (O::Flex, "1 2 3 4 5 6 7 8 9 10 11"),
        (O::Hflex, "10 20 30 40 50 60"),
        (O::Hflex1, "1 2 3 4 5 6 7 8"),
        (O::Flex1, "1 2 3 4 5 6 7 8 9 10"),
        (O::Rmoveto, "1"),
        (O::Hmoveto, ""),
        (O::Vmoveto, ""),
        (O::Hhcurveto, "1"),
        (O::Vvcurveto, "1"),
        (O::Hvcurveto, "1"),
        (O::Vhcurveto, "1"),
    ] {
        let glyph = format!(
            "0 0 rmoveto 7 hlineto {numbers} {} endchar",
            operator.name()
        );
        let count = numbers.split_whitespace().count() as u8;
        let drawn = draw(&font(&glyph), 1);
        let why = Refusal::Arguments { operator, count };
        assert_eq!(refusal(&drawn.glyph), why, "{glyph}");
        assert_eq!(drawn.path, ["M 0 0", "L 7 0"], "{glyph}");
        assert_eq!(drawn.faults, [], "{glyph}");
    }
}

/// The fifth rule: a glyph that's refused has told its path up to the
/// error, its last subpath left open.
#[test]
fn a_refused_glyphs_path_is_told_up_to_its_error() {
    let glyph = "10 20 rmoveto 5 hlineto 3 vmoveto 4 hlineto add 9 hlineto endchar";
    let built = font(glyph);
    let drawn = draw(&built, 1);
    let why = Refusal::StackUnderflow { operator: O::Add };
    let error = Error::Charstring {
        glyph: 1,
        subr: None,
        place: in_glyph(&built, 1, 9),
        why,
    };
    assert_eq!(drawn.glyph, Err(error));
    assert_eq!(
        drawn.path,
        ["M 10 20", "L 15 20", "Z", "M 15 23", "L 19 23"]
    );
}

/// The sixth rule: the calls are no more than the work, at their closest:
/// two bytes of a line before any moveto are a `move_to`, a `line_to` and a
/// `close`, on a unit for the glyph, two for the bytes, one for each of
/// its two faults.
#[test]
fn the_calls_are_no_more_than_the_work() {
    let drawn = draw(&font("1 hlineto"), 1);
    assert_eq!(drawn.path, ["M 0 0", "L 1 0", "Z"]);
    assert_eq!(drawn.work, 5);
    // A line a number: 47 lines of 48 bytes.
    let numbers = ["1"; 47].join(" ");
    let drawn = draw(&font(&format!("0 hmoveto {numbers} hlineto endchar")), 1);
    assert_eq!(drawn.path.len(), 2 + 47);
    assert_eq!(drawn.work, 1 + 2 + 48 + 1);
}

/// The `seac` font: glyph 1, `space`, an accented character of `exclam`,
/// glyph 2, and `quotedbl`, glyph 3, the accent at (30, 40); its own
/// program states the width 77, moves and draws a line before its
/// `endchar`. The base states its own width and eight stems; the accent
/// one stem, a mask of one byte, and no width.
fn accented() -> FontAt {
    font_of(
        &[
            "endchar",
            "77 5 6 rmoveto 9 hlineto 30 40 33 34 endchar",
            "11 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstem 100 200 rmoveto 10 vlineto endchar",
            "1 2 hstemhm hintmask #80 7 hmoveto -3 hlineto endchar",
        ],
        &[],
        &[],
    )
}

/// A `seac` is drawn by its components after what its own program drew:
/// the base first, from the glyph's origin whatever the glyph's program
/// moved, then the accent, moved by (`adx`, `ady`); each a glyph of its
/// own, its stems counted from none (the accent's mask is one byte, though
/// the base declared eight stems before it) and its width read and left;
/// and the glyph given is the `seac`'s own, with its own width.
#[test]
fn a_seac_is_drawn_by_its_components() {
    let built = accented();
    let drawn = draw(&built, 1);
    assert_eq!(drawn.faults, []);
    assert_eq!(
        drawn.path,
        [
            // Its own program's.
            "M 5 6",
            "L 14 6",
            "Z",
            // The base's, from the origin, not from (14, 6).
            "M 100 200",
            "L 100 210",
            "Z",
            // The accent's, from (30, 40).
            "H 80",
            "M 37 40",
            "L 34 40",
            "Z"
        ]
    );
    let glyph = drawn.glyph.unwrap();
    assert_eq!((glyph.gid(), glyph.stems()), (1, 0));
    let nominal = Number::Integer(120);
    let delta = fixed(77);
    assert_eq!(glyph.width(), Width::Stated { nominal, delta });
    let (adx, ady) = (fixed(30), fixed(40));
    let components = Components {
        base: 2,
        accent: 3,
        adx,
        ady,
    };
    assert_eq!(glyph.components(), Some(components));
    // The glyph, a unit and its 11 bytes; the base, a unit and its 25; the
    // accent, a unit and its 10.
    assert_eq!(drawn.work, 12 + 26 + 11);
    // Each component draws alone as it does in the `seac`, the accent
    // unmoved.
    assert_eq!(draw(&built, 2).path, ["M 100 200", "L 100 210", "Z"]);
    assert_eq!(draw(&built, 3).path, ["H 80", "M 7 0", "L 4 0", "Z"]);
}

/// A `seac`'s accent that draws before any moveto opens its subpath at its
/// own origin, (`adx`, `ady`); and its faults are placed with it.
#[test]
fn a_seacs_accent_begins_at_its_offset() {
    let built = font_of(
        &["endchar", "30 40 33 34 endchar", "endchar", "5 hlineto"],
        &[],
        &[],
    );
    let drawn = draw(&built, 1);
    assert_eq!(drawn.path, ["M 30 40", "L 35 40", "Z"]);
    assert_eq!(
        drawn.faults,
        [
            (in_glyph(&built, 3, 1), Fault::NoMoveto),
            (in_glyph(&built, 3, 2), Fault::NoEnd)
        ]
    );
    drawn.glyph.unwrap();
}

/// A component that is a `seac` itself is refused at the glyph's `endchar`,
/// once its own program is drawn, the glyph its own base among them; and a
/// component's own refusal names the component.
#[test]
fn a_seac_of_a_seac_is_refused() {
    // Glyph 1's accent, glyph 3, is a `seac` of glyph 2 twice.
    let nested = font_of(
        &[
            "endchar",
            "1 2 rmoveto 0 0 33 34 endchar",
            "3 4 rmoveto endchar",
            "5 6 rmoveto 0 0 33 33 endchar",
        ],
        &[],
        &[],
    );
    let drawn = draw(&nested, 1);
    let refused = |component, place| Error::Charstring {
        glyph: 1,
        subr: None,
        place,
        why: Refusal::SeacNested { component },
    };
    assert_eq!(drawn.glyph, Err(refused(3, in_glyph(&nested, 1, 7))));
    assert_eq!(drawn.path, ["M 1 2", "Z", "M 3 4", "Z", "M 5 6", "Z"]);
    // Glyph 1 is its own base.
    let itself = font_of(
        &["endchar", "1 2 rmoveto 0 0 32 33 endchar", "endchar"],
        &[],
        &[],
    );
    let drawn = draw(&itself, 1);
    assert_eq!(drawn.glyph, Err(refused(1, in_glyph(&itself, 1, 7))));
    assert_eq!(drawn.path, ["M 1 2", "Z", "M 1 2", "Z"]);
    // The accent, glyph 3, is refused in its own program.
    let broken = font_of(
        &[
            "endchar",
            "0 0 33 34 endchar",
            "3 4 rmoveto endchar",
            "5 6 rmoveto add",
        ],
        &[],
        &[],
    );
    let drawn = draw(&broken, 1);
    let why = Refusal::StackUnderflow { operator: O::Add };
    let error = Error::Charstring {
        glyph: 3,
        subr: None,
        place: in_glyph(&broken, 3, 3),
        why,
    };
    assert_eq!(drawn.glyph, Err(error));
    assert_eq!(drawn.path, ["M 3 4", "Z", "M 5 6"]);
}

/// A drawing calls the subroutine the stack's top names where the number
/// isn't written just before the call, a whole one: computed, carried in
/// from the caller, or with a fraction, by its integer part. The analysis
/// refuses each, and so does the tests' listener, which runs as the
/// analysis does.
#[test]
fn a_drawing_calls_a_computed_subroutine() {
    // Subroutine numbers -107, -106 and -105 name the three.
    let local = ["5 hlineto return", "7 vlineto return", "callsubr return"];
    let glyphs = [
        "endchar",
        // -108 + 1: the first.
        "0 0 rmoveto -108 1 add callsubr endchar",
        // -106.5: the second.
        "0 0 rmoveto -106.5 callsubr endchar",
        // The third calls the number its caller left: the second.
        "0 0 rmoveto -106 -105 callsubr endchar",
    ];
    let built = font_of(&glyphs, &local, &[]);
    // The glyph; its bytes; its calls; the bytes of what it called.
    let expected = [
        (
            "L 5 0",
            Refusal::ComputedSubr { by: Some(O::Add) },
            1 + 10 + 1 + 3,
        ),
        ("L 0 7", Refusal::FractionalSubr, 1 + 10 + 1 + 3),
        (
            "L 0 7",
            Refusal::ComputedSubr { by: None },
            1 + 7 + 2 + 2 + 3,
        ),
    ];
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    for (gid, (line, why, work)) in (1..).zip(expected) {
        let drawn = draw(&built, gid);
        assert_eq!(drawn.path, ["M 0 0", line, "Z"], "glyph {gid}");
        assert_eq!((drawn.faults, drawn.work), (vec![], work), "glyph {gid}");
        drawn.glyph.unwrap();
        assert_eq!(refusal(&font.glyph(gid, &mut budget, ())), why);
        let mut recording = Recording::default();
        let run = font.analyse(gid, &mut recording, &mut budget, &mut ());
        assert_eq!(refusal(&run.map(|run| run.glyph)), why);
    }
}

/// Each refusal a drawing meets, as the analysis meets it, with the same
/// error and the same faults before it: a drawing reads a charstring as
/// the analysis does but for a call's number.
#[test]
fn a_drawing_refuses_what_the_analysis_refuses() {
    let subrs = ["endchar", "return"];
    let name_keyed = |glyph: &str| font_of(&["endchar", glyph, "endchar"], &subrs, &[]);
    let (index, roll) = (O::Index, O::Roll);
    let refused: [(&str, Refusal); 16] = [
        ("1 2 hstem hintmask", Refusal::Truncated),
        (
            "0 0 rmoveto #02",
            Refusal::Reserved {
                code: 2,
                escaped: false,
            },
        ),
        (
            "0 0 rmoveto add",
            Refusal::StackUnderflow { operator: O::Add },
        ),
        (
            "0 0 rmoveto dup",
            Refusal::StackUnderflow { operator: O::Dup },
        ),
        (
            "0 0 rmoveto -100 callsubr",
            Refusal::NoSuchSubr { number: -100 },
        ),
        (
            "0 0 rmoveto -107 callgsubr",
            Refusal::NoSuchSubr { number: -107 },
        ),
        (
            "0 0 rmoveto 1 32 put",
            Refusal::TransientIndex { index: 32 },
        ),
        ("0 0 rmoveto -1 get", Refusal::TransientIndex { index: -1 }),
        (
            "0 0 rmoveto 1 5 index",
            Refusal::OutOfRange { operator: index },
        ),
        (
            "0 0 rmoveto 1 2 3 roll",
            Refusal::OutOfRange { operator: roll },
        ),
        ("0 0 rmoveto random", Refusal::Random),
        ("0 0 rmoveto return", Refusal::ReturnInGlyph),
        (
            "0 0 rmoveto -107 callsubr 5 hlineto",
            Refusal::AfterEndingCall,
        ),
        ("0 0 rmoveto -106 callsubr return", Refusal::ReturnInGlyph),
        ("0 0 1 32 endchar", Refusal::SeacCode { code: fixed(1) }),
        (
            "0 0 32 65 endchar",
            Refusal::SeacGlyph { sid: Sid::new(34) },
        ),
    ];
    for (glyph, why) in refused {
        let built = name_keyed(glyph);
        let drawn = draw(&built, 1);
        assert_eq!(refusal(&drawn.glyph), why, "{glyph}");
        let mut budget = Budget::default();
        let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
        let font = set.font(0, &mut budget, ()).unwrap();
        let mut faults = Vec::new();
        let analysed = font.glyph(1, &mut budget, &mut faults);
        assert_eq!(drawn.glyph, analysed, "{glyph}");
        assert_eq!(drawn.faults, faults, "{glyph}");
    }
    // A `seac` in a CIDFont, whose glyphs have no names.
    let seac = program(&tokens("3 4 rmoveto 0 0 32 32 endchar"));
    let built = cs::cid_font(vec![vec![14], seac], vec![], vec![]).build();
    let drawn = draw(&built, 1);
    let error = Error::Charstring {
        glyph: 1,
        subr: None,
        place: in_glyph(&built, 1, 7),
        why: Refusal::SeacInCidFont,
    };
    assert_eq!(drawn.glyph, Err(error));
    assert_eq!(drawn.path, ["M 3 4", "Z"]);
    // Charstrings other than Type 2's, and a glyph past the last: before
    // any work.
    let mut typed = fixture::Font::default();
    typed.top.push(entry(&[1], dict::Operator::CharstringType));
    let drawn = draw(&typed.build(), 0);
    assert_eq!(drawn.glyph, Err(Error::CharstringType { found: 1 }));
    assert_eq!((drawn.path.len(), drawn.work), (0, 0));
    let drawn = draw(&font("endchar"), 2);
    let past = Error::NoSuchGlyph {
        glyph: 2,
        glyphs: 2,
    };
    assert_eq!(drawn.glyph, Err(past));
    assert_eq!((drawn.path.len(), drawn.work), (0, 0));
}

/// A coordinate's sum past what 16.16 holds wraps, and is told so: one
/// fault a glyph, at its charstring's first byte, for a unit of work,
/// however many sums wrapped, a `seac`'s components' among them.
#[test]
fn a_coordinate_that_wraps_is_one_fault() {
    let wrapping = "32767 0 rmoveto 1 hlineto -2 hlineto 2 hlineto endchar";
    let built = font(wrapping);
    let drawn = draw(&built, 1);
    assert_eq!(
        drawn.path,
        ["M 32767 0", "L -32768 0", "L 32766 0", "L -32768 0", "Z"]
    );
    assert_eq!(drawn.faults, [(in_glyph(&built, 1, 0), Fault::Coordinate)]);
    // A unit for the glyph, its 12 bytes, and the fault's.
    assert_eq!(drawn.work, 1 + 12 + 1);
    drawn.glyph.unwrap();
    // One unit short, the fault's is refused, the glyph drawn whole.
    let short = draw_within(&built, 1, Caps::DEFAULT, Limits::DEFAULT.with_work(13));
    assert!(matches!(
        short.glyph,
        Err(Error::Exhausted(Exhausted::Work { .. }))
    ));
    assert_eq!((short.path, short.faults), (drawn.path, vec![]));
    // The largest coordinate is no wrap, and nor is the least.
    let largest = "32767 -32768 rmoveto 0.9999847412109375 hlineto endchar";
    let drawn = draw(&font(largest), 1);
    assert_eq!(drawn.faults, []);
    assert_eq!(
        drawn.path,
        ["M 32767 -32768", "L 32767.9999847412109375 -32768", "Z"]
    );
    // A curve's control point, `flex1`'s end and `hflex1`'s control point.
    for glyph in [
        "0 0 rmoveto 0 0 32767 0 1 0 rrcurveto endchar",
        "32767 0 rmoveto -1 0 0 0 0 0 0 0 0 0 2 flex1 endchar",
        "0 0 rmoveto 1 32767 3 1 5 6 7 8 9 hflex1 endchar",
    ] {
        let (_, faults) = faulted(glyph);
        assert_eq!(faults, [Fault::Coordinate], "{glyph}");
    }
    // A `seac`'s accent's offset that takes its point past the end: the
    // `seac` glyph's fault, once, though its base wraps too.
    let built = font_of(
        &[
            "endchar",
            "20000 0 33 34 endchar",
            wrapping,
            "20000 hmoveto endchar",
        ],
        &[],
        &[],
    );
    let drawn = draw(&built, 1);
    assert_eq!(drawn.faults, [(in_glyph(&built, 1, 0), Fault::Coordinate)]);
    assert_eq!(&drawn.path[5..], ["M -25536 0", "Z"]);
    drawn.glyph.unwrap();
    // Each part's wrap alone is the glyph's: its own program's, its
    // base's and its accent's; and none wraps where none does.
    let wraps = |own: &str, base: &str, accent: &str| {
        let seac = format!("{own} 0 0 33 34 endchar");
        let built = font_of(&["endchar", &seac, base, accent], &[], &[]);
        let drawn = draw(&built, 1);
        drawn.glyph.unwrap();
        match drawn.faults[..] {
            [] => false,
            [fault] => {
                assert_eq!(fault, (in_glyph(&built, 1, 0), Fault::Coordinate));
                true
            }
            _ => panic!("{:?}", drawn.faults),
        }
    };
    let plain = "5 hmoveto endchar";
    assert!(!wraps("", plain, plain));
    assert!(wraps("32767 hmoveto 1 hlineto", plain, plain));
    assert!(wraps("", wrapping, plain));
    assert!(wraps("", plain, wrapping));
}

/// A drawing's work is a unit for the glyph, one for each byte its
/// programs read, one for each call and one for each fault; it summarises
/// no subroutine, so a second call of one is read again; and a budget one
/// unit short refuses it, holding nothing.
#[test]
fn a_drawing_charges_its_bytes_its_calls_and_its_faults() {
    let built = font_of(
        &[
            "endchar",
            "10 20 rmoveto 5 hlineto -107 callsubr -107 callsubr endchar",
        ],
        &["1 vlineto return"],
        &[],
    );
    let drawn = draw(&built, 1);
    assert_eq!(
        drawn.path,
        ["M 10 20", "L 15 20", "L 15 21", "L 15 22", "Z"]
    );
    // The glyph; its own 10 bytes; two calls, and the subroutine's 3 bytes
    // twice.
    let work = 1 + 10 + 2 + 6;
    assert_eq!((drawn.work, &drawn.faults[..]), (work, &[][..]));
    let exact = Limits::DEFAULT.with_work(work).with_working(0);
    let again = draw_within(&built, 1, Caps::DEFAULT, exact);
    assert_eq!((again.glyph, again.path), (drawn.glyph, drawn.path));
    let short = draw_within(&built, 1, Caps::DEFAULT, exact.with_work(work - 1));
    assert!(
        matches!(short.glyph, Err(Error::Exhausted(Exhausted::Work { .. }))),
        "{:?}",
        short.glyph
    );
    assert_eq!(short.path, ["M 10 20", "L 15 20", "L 15 21", "L 15 22"]);
    // The analysis takes the second call's summary: the subroutine's bytes
    // once, and a unit for the call.
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut budget = Budget::default();
    font.glyph(1, &mut budget, ()).unwrap();
    assert_eq!(budget.work_used(), 1 + 10 + 2 + 3);
    // A fault is a unit: a line before the moveto.
    let drawn = draw(&crate::outline::tests::font("1 hlineto endchar"), 1);
    assert_eq!((drawn.work, drawn.faults.len()), (1 + 3 + 1, 1));
}

/// Each of Appendix B's limits, set small, refuses a drawing as it does
/// the analysis, the path told up to it.
#[test]
fn each_cap_set_small_refuses_a_drawing() {
    let default = Caps::DEFAULT;
    let subrs = ["-106 callsubr return", "1 hlineto return"];
    let capped = [
        (
            "0 0 rmoveto 1 2 3 hlineto",
            default.with_argument_stack(2),
            Refusal::StackOverflow,
            vec!["M 0 0"],
        ),
        (
            "1 2 3 4 hstem 5 6 rmoveto",
            default.with_stem_hints(1),
            Refusal::TooManyStems { stems: 2 },
            vec![],
        ),
        (
            "0 0 rmoveto -107 callsubr endchar",
            default.with_subr_depth(1),
            Refusal::TooDeep,
            vec!["M 0 0"],
        ),
        (
            "0 0 rmoveto 1 hlineto endchar",
            default.with_charstring_bytes(5),
            Refusal::TooLong { bytes: 6 },
            vec![],
        ),
        (
            "0 0 rmoveto 1 1 put",
            default.with_transient_array(1),
            Refusal::TransientIndex { index: 1 },
            vec!["M 0 0"],
        ),
    ];
    for (glyph, caps, why, told) in capped {
        let built = font_of(&["endchar", glyph], &subrs, &[]);
        let drawn = draw_within(&built, 1, caps, Limits::DEFAULT);
        assert_eq!(refusal(&drawn.glyph), why, "{glyph}");
        assert_eq!(drawn.path, told, "{glyph}");
        // Under the default caps it's drawn.
        draw(&built, 1).glyph.unwrap();
    }
    // A subroutine past the cap on a charstring's bytes, at its first byte.
    let built = font_of(
        &["endchar", "5 6 rmoveto -106 callsubr"],
        &["1 2 3 4 5 6 rrcurveto return", "1 hlineto return"],
        &[],
    );
    assert_eq!(draw(&built, 1).path, ["M 5 6", "L 6 6", "Z"]);
    let built = font_of(
        &["endchar", "5 6 rmoveto -107 callsubr"],
        &["1 2 3 4 5 6 rrcurveto return", "1 hlineto return"],
        &[],
    );
    let drawn = draw_within(&built, 1, default.with_charstring_bytes(7), Limits::DEFAULT);
    assert_eq!(refusal(&drawn.glyph), Refusal::TooLong { bytes: 8 });
    assert_eq!(drawn.path, ["M 5 6"]);
}

/// The glyph a drawing gives is the analysis's, with its faults and its
/// work, for every glyph of every seed that isn't a `seac`: the analysis
/// run without its summaries, as the tests' listener runs it. A `seac`'s
/// glyph is the analysis's where its components draw.
#[test]
fn a_drawing_gives_the_analysis_glyph_of_every_seed() {
    let computed = |error: &Error| {
        matches!(
            error,
            Error::Charstring {
                why: Refusal::ComputedSubr { .. } | Refusal::FractionalSubr,
                ..
            }
        )
    };
    let (mut glyphs, mut seacs, mut called) = (0, 0, 0);
    for seed in crate::fuzz::seeds() {
        let mut budget = Budget::default();
        let Ok(set) = FontSet::read(&seed.data, &mut budget, ()) else {
            continue;
        };
        for index in 0..set.font_count() {
            let Ok(font) = set.font(index, &mut budget, ()) else {
                continue;
            };
            for gid in 0..u16::try_from(font.glyph_count()).unwrap() {
                let name = format!("{} font {index} glyph {gid}", seed.name);
                let limits = Limits::DEFAULT.with_work(1 << 20);
                let (mut analysis, mut drawing) = (Budget::new(limits), Budget::new(limits));
                let (mut heard, mut told) = (Vec::new(), Vec::new());
                let mut recording = Recording::default();
                let analysed = font.analyse(gid, &mut recording, &mut analysis, &mut heard);
                let mut path = Told::default();
                let drawn = font.outline(gid, &mut path, &mut drawing, &mut told);
                shaped(&path.0, drawn.is_ok());
                assert!(path.0.len() as u64 <= drawing.work_used(), "{name}");
                assert_eq!(drawing.working_peak(), 0, "{name}");
                match (&analysed, &drawn) {
                    // A call's number the analysis refuses, which a drawing
                    // calls.
                    (Err(error), _) if computed(error) => called += 1,
                    (Ok(run), _) if run.seac.is_some() => {
                        if let Ok(glyph) = drawn {
                            assert_eq!(glyph, run.glyph, "{name}");
                        }
                        seacs += 1;
                    }
                    _ => {
                        let wrapped = told.iter().any(|(_, fault)| *fault == Fault::Coordinate);
                        told.retain(|(_, fault)| *fault != Fault::Coordinate);
                        let analysed = analysed.map(|run| run.glyph);
                        assert_eq!((&drawn, &told), (&analysed, &heard), "{name}");
                        let work = analysis.work_used() + u64::from(wrapped);
                        assert_eq!(drawing.work_used(), work, "{name}");
                        glyphs += 1;
                    }
                }
            }
        }
    }
    assert!(
        glyphs >= 200 && seacs >= 2 && called >= 3,
        "{glyphs} glyphs, {seacs} seacs, {called} computed calls"
    );
}

/// What a drawing gave, and what an analysis gave, of one glyph on one
/// budget: each the glyph or the error, the faults and the work, and the
/// drawing what its path was told.
type Read = (
    (Result<Glyph, Error>, Vec<String>, Vec<(Place, Fault)>, u64),
    (Result<Glyph, Error>, Vec<(Place, Fault)>, u64),
);

/// Glyph `gid` of `font` drawn and analysed, each on a budget of `work`.
fn read_of(font: &crate::Font<'_>, gid: u16, work: u64) -> Read {
    let limits = Limits::DEFAULT.with_work(work);
    let mut budget = Budget::new(limits);
    let (mut told, mut faults) = (Told::default(), Vec::new());
    let glyph = font.outline(gid, &mut told, &mut budget, &mut faults);
    let drawn = (glyph, told.0, faults, budget.work_used());
    let mut budget = Budget::new(limits);
    let mut faults = Vec::new();
    let glyph = font.glyph(gid, &mut budget, &mut faults);
    (drawn, (glyph, faults, budget.work_used()))
}

/// Holds every glyph of the fonts of `data`, read by each reading under
/// `caps`, to the same glyph read with each token of its programs alone
/// (`Caps::token_by_token`), which a run of tokens read at once gives the
/// same of: drawn and analysed, the glyph or the error, the path, the
/// faults and the work; on a budget of 2^16 units, which holds all but
/// the heaviest whole, and on budgets from none to the work it took, so a
/// run is held where the budget stops it: each of them where `every`, and
/// else the last nine and sixteen spread over the rest. And each font's
/// subset of all its glyphs and of each glyph alone, which is written from
/// the calls a run tells, each by the number read before it: the same
/// glyphs, bytes, faults and work, or the same error. Gives how many
/// glyphs it held, and how many of them it subset.
fn alone_alike(name: &str, data: &[u8], caps: Caps, every: bool) -> [usize; 2] {
    let read = |caps| FontSet::read_with(data, caps, &mut Budget::default(), ());
    let (Ok(at_once), Ok(alone)) = (read(caps), read(caps.with_token_by_token())) else {
        return [0; 2];
    };
    let (mut glyphs, mut subsets) = (0, 0);
    for index in 0..at_once.font_count() {
        for reading in [Reading::Strict, Reading::Pdfium] {
            let fonts = (
                at_once.font_as(index, reading, &mut Budget::default(), ()),
                alone.font_as(index, reading, &mut Budget::default(), ()),
            );
            let (at_once, alone) = match fonts {
                (Ok(at_once), Ok(alone)) => (at_once, alone),
                (at_once, alone) => {
                    assert_eq!(at_once.err(), alone.err(), "{name} font {index}");
                    continue;
                }
            };
            let all: Vec<u16> = (0..u16::try_from(at_once.glyph_count()).unwrap()).collect();
            let subset = |font: &crate::Font<'_>, glyphs: &[u16]| {
                let mut budget = Budget::new(Limits::DEFAULT.with_work(1 << 16));
                let (mut out, mut faults) = (Vec::new(), Vec::<(Place, Fault)>::new());
                let made = font.subset(glyphs, Keying::Source, &mut budget, &mut faults, &mut out);
                let made = made.map(|subset| subset.glyphs().to_vec());
                (made, out, faults, budget.work_used())
            };
            let made = (subset(&at_once, &all), subset(&alone, &all));
            assert_eq!(made.0, made.1, "{name} font {index} {reading:?}");
            for &gid in &all {
                let name = format!("{name} font {index} glyph {gid} {reading:?}");
                let made = (subset(&at_once, &[gid]), subset(&alone, &[gid]));
                assert_eq!(made.0, made.1, "{name}");
                subsets += usize::from(made.0.0.is_ok());
                let whole = read_of(&at_once, gid, 1 << 16);
                assert_eq!(whole, read_of(&alone, gid, 1 << 16), "{name}");
                glyphs += 1;
                let used = whole.0.3.max(whole.1.2);
                let step = if every { 1 } else { (used / 16).max(1) };
                for work in (0..=used).filter(|work| work % step == 0 || used - work <= 8) {
                    let (at_once, alone) =
                        (read_of(&at_once, gid, work), read_of(&alone, gid, work));
                    assert_eq!(at_once, alone, "{name} on {work}");
                }
            }
        }
    }
    [glyphs, subsets]
}

/// A run of tokens read at once, a charstring's numbers and the operator
/// after them, is each of them read alone: of every glyph of every seed,
/// drawn by each reading and analysed, the same glyph or error, path,
/// faults and work, on a budget that holds it and on budgets that don't,
/// the error of one its work refuses the same charge refused; and subset,
/// the same bytes.
#[test]
fn a_run_of_tokens_read_at_once_is_each_read_alone() {
    let (mut glyphs, mut subsets) = (0, 0);
    for seed in crate::fuzz::seeds() {
        let [held, subset] = alone_alike(seed.name, &seed.data, Caps::DEFAULT, false);
        glyphs += held;
        subsets += subset;
    }
    assert!(
        glyphs >= 400 && subsets >= 200,
        "{glyphs} glyphs, {subsets} subsets"
    );
}

/// The same on every budget from none to the work a glyph takes, and under
/// each cap a run of tokens is stopped by: the numbers and operators
/// PDFium's reading counts, from one to more than a glyph has, and the
/// argument stack, from none to the note's 48; of glyphs that call, with a
/// number written before the call, one of them in a longer form than it
/// needs, which a subset that renumbers the subroutine rewrites where it
/// stands, one with a fraction and one computed; that fill the stack; that
/// hold reserved operators, masks and a number their end cuts short; that
/// end without `endchar`; and of three runs of 48 numbers, five-byte and
/// mixed, whose work is more than two runs read at once want left, so a
/// budget stops it after a run read at once.
#[test]
fn a_run_of_tokens_is_stopped_where_each_token_alone_is() {
    let stack: String = (1..=50).map(|n| format!("{n} ")).collect();
    let fives: String = (1..=48).map(|n| format!("{n}.5 ")).collect();
    let mixed: String = (1..=24).map(|n| format!("{n}.25 2000 ")).collect();
    let runs = format!("10 20 rmoveto {mixed}rlineto {fives}rrcurveto {fives}rlineto endchar");
    let built = font_of(
        &[
            "endchar",
            "50 1 2 hstemhm 10 20 rmoveto 1 2 3 4 5 6 rrcurveto 7 8 rlineto #1cff96 callsubr \
             1.5 2.5 rlineto 9 hlineto 10 vlineto -105 callsubr -107 callgsubr endchar",
            &format!("{stack}rlineto endchar"),
            "10 20 rmoveto -107.0 callsubr 1 -108 add callsubr 3 4 rlineto endchar",
            "1 2 rmoveto #02 3 4 rlineto #0c10 5 hlineto 6 7 rlineto #1c00",
            "1 2 hstemhm 3 4 vstemhm hintmask #c0 5 6 rmoveto cntrmask #80 7 8 rlineto endchar",
            "1 2 rmoveto 3 4 rlineto 5 6",
            "1 2 add 3 mul 4 rmoveto 5 6 exch rlineto 7 dup rlineto 8 9 10 11 12 13 #0c",
            &runs,
        ],
        &[
            "9 9 rlineto return",
            "3 4 rlineto return",
            "5 -5 rlineto -107 callgsubr return",
        ],
        &["1 1 1 1 1 1 rrcurveto return"],
    );
    // A run read at once wants the bytes of 48 five-byte numbers and an
    // escaped operator left of the budget; the glyph of runs takes more
    // than two of them, so the budgets below its work read some at once.
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let ((_, _, _, work), _) = read_of(&font, 8, 1 << 16);
    assert!(work > 2 * (5 * 48 + 2), "{work}");
    let [mut glyphs, subsets] = alone_alike("default", &built.data, Caps::DEFAULT, true);
    // The glyph of the three calls is subset, by each reading, its first
    // call's number rewritten from three bytes.
    assert!(subsets >= 6, "{subsets} subsets");
    for operations in 1..=160 {
        let caps = Caps::DEFAULT.with_pdfium_operations(operations);
        glyphs += alone_alike(
            &format!("{operations} operations"),
            &built.data,
            caps,
            false,
        )[0];
    }
    for arguments in 0..=48 {
        let caps = Caps::DEFAULT.with_argument_stack(arguments);
        glyphs += alone_alike(&format!("{arguments} arguments"), &built.data, caps, false)[0];
    }
    assert_eq!(glyphs, 210 * 2 * 9);
}

/// The font's matrix: a name-keyed font's Top DICT's, or Table 9's
/// default; a CIDFont's glyph's Font DICT's and then the Top DICT's, one
/// that isn't written the identity; and none past the glyphs.
#[test]
fn a_glyphs_matrix_is_its_font_dicts_then_the_top_dicts() {
    let matrix = |numbers: [&str; 6]| {
        let operands: Vec<Vec<u8>> = (numbers.iter())
            .map(|text| match text.parse::<i32>() {
                Ok(n) => int(n),
                Err(_) => real(text),
            })
            .collect();
        [operands.concat(), fixture::op(dict::Operator::FontMatrix)].concat()
    };
    let of = |font: fixture::Font, gid: u16| {
        let built = font.build();
        let mut budget = Budget::default();
        let mut faults = Vec::new();
        let set = FontSet::read(&built.data, &mut budget, &mut faults).unwrap();
        let font = set.font(0, &mut budget, &mut faults).unwrap();
        assert_eq!(faults, []);
        font.matrix(gid)
    };
    // A name-keyed font: the default, and its own, a shear and an offset
    // among its numbers.
    let default = Some([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
    assert_eq!(of(fixture::Font::default(), 0), default);
    assert_eq!(of(fixture::Font::default(), 1), default);
    assert_eq!(of(fixture::Font::default(), 2), None);
    let mut own = fixture::Font::default();
    own.top
        .push(matrix(["0.002", "0", "0.0005", "0.004", "10", "-20"]));
    assert_eq!(of(own, 1), Some([0.002, 0.0, 0.0005, 0.004, 10.0, -20.0]));

    // A CIDFont of two Font DICTs, glyph `n` taking Font DICT `n % 2`.
    let cid = |top: Option<Vec<u8>>, dicts: [Option<Vec<u8>>; 2]| {
        let glyphs = vec![vec![14]; 4];
        let mut font = cs::cid_font(glyphs, vec![], vec![]);
        font.top.extend(top);
        let font_dicts = &mut font.cid.as_mut().unwrap().font_dicts;
        for (font_dict, matrix) in font_dicts.iter_mut().zip(dicts) {
            let FontDict { entries, .. } = font_dict;
            entries.extend(matrix);
        }
        font
    };
    // Neither written: the default.
    assert_eq!(of(cid(None, [None, None]), 3), default);
    assert_eq!(of(cid(None, [None, None]), 4), None);
    // The Top DICT's alone, for every glyph.
    let doubled = ["0.002", "0", "0", "0.002", "0", "0"];
    let top = cid(Some(matrix(doubled)), [None, None]);
    assert_eq!(of(top, 2), Some([0.002, 0.0, 0.0, 0.002, 0.0, 0.0]));
    // A Font DICT's alone, for its glyphs; the other's glyphs have none
    // written, so the default.
    let one = || cid(None, [None, Some(matrix(doubled))]);
    assert_eq!(of(one(), 1), Some([0.002, 0.0, 0.0, 0.002, 0.0, 0.0]));
    assert_eq!(of(one(), 3), Some([0.002, 0.0, 0.0, 0.002, 0.0, 0.0]));
    assert_eq!(of(one(), 2), default);
    // Both: the Font DICT's first. Twice as wide and moved by (10, 20),
    // then a thousandth: 0.002 wide, moved by (0.01, 0.02).
    let wide = ["2", "0", "0", "1", "10", "20"];
    let thousandth = ["0.001", "0", "0", "0.001", "0", "0"];
    let both = || cid(Some(matrix(thousandth)), [Some(matrix(wide)), None]);
    let product = of(both(), 0).unwrap();
    let expected = [0.002, 0.0, 0.0, 0.001, 0.01, 0.02];
    for (number, expected) in product.iter().zip(expected) {
        assert!((number - expected).abs() < 1e-15, "{product:?}");
    }
    // A glyph of the other Font DICT takes the Top DICT's alone.
    assert_eq!(of(both(), 1), Some([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]));
    // The order shows where the Top DICT's moves: twice as wide and then
    // moved by (5, 7) is moved by (5, 7), where moved and then widened
    // would be by (10, 7).
    let moved = ["1", "0", "0", "1", "5", "7"];
    let plain = ["2", "0", "0", "1", "0", "0"];
    let ordered = cid(Some(matrix(moved)), [Some(matrix(plain)), None]);
    assert_eq!(of(ordered, 0), Some([2.0, 0.0, 0.0, 1.0, 5.0, 7.0]));
    // A shear in the Font DICT's, scaled by the Top DICT's.
    let sheared = ["1", "0", "0.5", "1", "0", "0"];
    let scaled = ["4", "0", "0", "2", "0", "0"];
    let shear = cid(Some(matrix(scaled)), [Some(matrix(sheared)), None]);
    assert_eq!(of(shear, 2), Some([4.0, 0.0, 2.0, 2.0, 0.0, 0.0]));
    // Every number of each at work, the product worked by hand: [2 3 5 7
    // 11 13] then [17 19 23 29 31 37].
    let own = ["2", "3", "5", "7", "11", "13"];
    let top = ["17", "19", "23", "29", "31", "37"];
    let general = cid(Some(matrix(top)), [Some(matrix(own)), None]);
    let product = [103.0, 125.0, 246.0, 298.0, 517.0, 623.0];
    assert_eq!(of(general, 0), Some(product));
}

/// Counts what it's told but a mask, which it leaves to the provided
/// methods.
struct Unmasked(usize);

impl Path for Unmasked {
    fn move_to(&mut self, _: Point) {
        self.0 += 1;
    }

    fn line_to(&mut self, _: Point) {
        self.0 += 1;
    }

    fn curve_to(&mut self, _: Point, _: Point, _: Point) {
        self.0 += 1;
    }

    fn close(&mut self) {
        self.0 += 1;
    }
}

/// A point is its two numbers, and a path lent by `&mut` is told what the
/// lender would be, a `dyn` one too; a path that wants no mask is told
/// none.
#[test]
fn a_path_is_lent_to_a_drawing() {
    let point = Point::new(fixed(3), fixed(-4));
    assert_eq!((point.x, point.y), (fixed(3), fixed(-4)));
    assert_eq!(Point::default(), Point::new(Fixed::ZERO, Fixed::ZERO));
    let built = font("1 2 hstem 3 4 rmoveto hintmask #80 1 2 3 4 5 6 rrcurveto endchar");
    let mut budget = Budget::default();
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut told = Told::default();
    let lent: &mut dyn Path = &mut told;
    font.outline(1, lent, &mut budget, ()).unwrap();
    let mut again = Told::default();
    font.outline(1, &mut &mut again, &mut budget, ()).unwrap();
    let expected = ["M 3 4", "H 80", "C 4 6 7 10 12 16", "Z"];
    assert_eq!((told.0, again.0), (calls(&expected), calls(&expected)));
    let mut unmasked = Unmasked(0);
    font.outline(1, &mut unmasked, &mut budget, ()).unwrap();
    assert_eq!(unmasked.0, 3);
    // A line and a `cntrmask`, lent.
    let glyph = "1 2 hstem cntrmask #80 3 4 rmoveto 5 0 rlineto endchar";
    let built = font_of(&["endchar", glyph], &[], &[]);
    let set = FontSet::read(&built.data, &mut budget, ()).unwrap();
    let font = set.font(0, &mut budget, ()).unwrap();
    let mut lent = Told::default();
    font.outline(1, &mut &mut lent, &mut budget, ()).unwrap();
    assert_eq!(lent.0, calls(&["K 80", "M 3 4", "L 8 4", "Z"]));
}

/// A mask's bytes are a unit of work each, wherever in its program the
/// mask is: here two, nine stems', past the program's middle.
#[test]
fn a_masks_bytes_are_a_unit_each() {
    let stems = "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 hstemhm";
    let glyph = format!("{stems} hintmask #ff80 0 0 rmoveto 10 0 rlineto endchar");
    let drawn = draw(&font(&glyph), 1);
    assert_eq!(drawn.faults, []);
    assert_eq!(drawn.path, calls(&["H ff80", "M 0 0", "L 10 0", "Z"]));
    let bytes = program(&tokens(&glyph)).len() as u64;
    assert_eq!(bytes, 18 + 2 + 2 + 7);
    assert_eq!(drawn.work, 1 + bytes);
}
