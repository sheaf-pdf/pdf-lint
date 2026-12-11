//! The probes of how a CFF program's charstrings draw ([`draw_probes`]): written among
//! PDFium's oracle's programs for its cases (`tests/pdfium/cases.py`, `cff_draw`) and
//! held to their builders; and tabled here, each glyph with what each way of reading
//! it would draw, PDFium's first. A probe tells by its box, so the readings of a glyph
//! draw boxes a text page tells apart; the tables are held to what PDFium recorded,
//! and this crate to them, but for the glyphs listed as drawn otherwise here. And
//! each probe read by cff-font's strict reading of Technical Notes #5176 and #5177,
//! with the faults it tells of a glyph and the glyphs it refuses.

use std::collections::{BTreeMap, BTreeSet};

use pdf_objects::limits::Budget;
use pdf_objects::object::Stream;
use pdf_objects::{Dict, Object, ObjectId, Rules, Unreadable, Why, WithStreams, dict};

use super::programs_folder;
use crate::fixture::{draw_code, draw_counts, draw_moves, draw_probes, draw_programs};
use crate::{Font, FontProgram, GlyphBox};

/// Writes the probes into `tests/pdfium/programs`: run it when a probe's builder
/// changes, then `oracle/pdfium.py cases --write`.
#[test]
#[ignore = "writes into the source tree"]
fn the_draw_programs_are_written() {
    std::fs::create_dir_all(programs_folder()).unwrap();
    for (name, program) in draw_programs() {
        std::fs::write(programs_folder().join(name), program).unwrap();
    }
}

/// The oracle's probes are what the builders build. A package holds no such folder.
#[test]
fn the_draw_programs_are_the_builders() {
    if !programs_folder().exists() {
        return;
    }
    for (name, program) in draw_programs() {
        let written = std::fs::read(programs_folder().join(&name));
        let written = written.unwrap_or_else(|_| panic!("{name}: no such program"));
        assert!(
            written == program,
            "{name}: run the_draw_programs_are_written"
        );
    }
}

/// What a reading draws of a glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// Its points' box, in glyph units: left, bottom, right and top.
    Box([i32; 4]),
    /// A glyph of no point.
    Empty,
    /// The glyph doesn't load.
    Fails,
    /// The program doesn't load, and another face draws.
    NoProgram,
}
use Seen::{Box as B, Empty as E, Fails as F, NoProgram as N};

/// A glyph of a probe, by what it's of, and each reading of it with what that draws,
/// PDFium's first.
type Row = (&'static str, &'static str, &'static [(&'static str, Seen)]);

/// A [`Row`] of a probe drawn in a font with no `/Widths`, whose advances are its
/// program's: each reading with the advance it gives too, 0 for a glyph that fails.
type WideRow = (
    &'static str,
    &'static str,
    &'static [(&'static str, Seen, i32)],
);

/// A [`Row`] of a probe drawn as a CIDFont, in the case of its name and a suffix, by
/// the glyph's CID.
type KeyedRow = (
    &'static str,
    &'static str,
    u32,
    &'static str,
    &'static [(&'static str, Seen)],
);

/// What PDFium draws of an operator given a count of arguments, each a power of two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Count {
    /// The glyph doesn't load.
    Fails,
    /// The arguments it moved across by and up by, a bit an argument, the first the
    /// lowest: none where it drew nothing.
    Drawn(u16, u16),
}
use Count::{Drawn, Fails};

/// An operator of a probe of counts ([`draw_counts`], [`draw_moves`]), and what
/// PDFium draws of each count of arguments.
type CountRow = (&'static str, &'static str, &'static [(usize, Count)]);

/// The glyphs of the probes drawn in a symbolic font that gives its widths.
const BOXED: &[Row] = &[
    (
        "operators",
        "rmoveto and rlineto",
        &[
            ("as the note says", B([100, 200, 400, 600])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "hmoveto",
        &[
            ("as the note says", B([100, 0, 300, 300])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "vmoveto",
        &[
            ("as the note says", B([0, 100, 300, 300])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "hlineto",
        &[
            ("as the note says", B([0, 0, 400, 200])),
            ("every line across", B([0, 0, 600, 0])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "vlineto",
        &[
            ("as the note says", B([0, 0, 200, 400])),
            ("every line up", B([0, 0, 0, 600])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "rrcurveto of two curves",
        &[
            ("as the note says", B([0, 0, 520, 660])),
            ("its first curve alone", B([0, 0, 400, 600])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "hhcurveto with dy1",
        &[
            ("as the note says", B([0, 0, 700, 350])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "vvcurveto with dx1",
        &[
            ("as the note says", B([0, 0, 250, 800])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "hvcurveto of nine",
        &[
            ("as the note says", B([0, 0, 440, 910])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "vhcurveto of nine",
        &[
            ("as the note says", B([0, 0, 800, 550])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "hvcurveto of five",
        &[
            ("as the note says", B([0, 0, 350, 700])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "vhcurveto of five",
        &[
            ("as the note says", B([0, 0, 600, 450])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "rcurveline",
        &[
            ("as the note says", B([0, 0, 250, 160])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "rlinecurve",
        &[
            ("as the note says", B([0, 0, 250, 160])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "a second subpath",
        &[
            ("as the note says", B([0, 0, 450, 450])),
            ("the glyph fails", F),
        ],
    ),
    (
        "operators",
        "a curve's control points",
        &[
            ("boxed with the curve", B([0, 0, 300, 300])),
            ("the curve's own box", B([0, 0, 300, 225])),
            ("the glyph fails", F),
        ],
    ),
    (
        "path",
        "a line before any moveto",
        &[
            ("from the origin, a point of the path", B([0, 0, 100, 200])),
            (
                "from the origin, no point of the path",
                B([100, 0, 100, 200]),
            ),
            ("the glyph fails", F),
            ("nothing drawn", E),
        ],
    ),
    (
        "path",
        "a moveto alone",
        &[("no point", E), ("a point", B([300, 400, 300, 400]))],
    ),
    (
        "path",
        "a moveto last",
        &[
            ("no point", B([0, 0, 100, 100])),
            ("a point", B([0, 0, 800, 900])),
        ],
    ),
    (
        "path",
        "a line of no length",
        &[("left out", E), ("a point", B([100, 100, 100, 100]))],
    ),
    (
        "path",
        "an hlineto of no length",
        &[("left out", E), ("a point", B([100, 100, 100, 100]))],
    ),
    (
        "path",
        "a line of no length after a mask",
        &[
            ("left out", E),
            ("a point", B([100, 100, 100, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "path",
        "a line of no length after a line and a mask",
        &[
            ("drawn or not, the same box", B([100, 100, 150, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "path",
        "a curve of no length",
        &[("a point", B([100, 100, 100, 100])), ("left out", E)],
    ),
    (
        "path",
        "no endchar",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "path",
        "a line after endchar",
        &[
            ("ends at endchar", B([0, 0, 100, 200])),
            ("read on", B([0, 0, 100, 900])),
            ("the glyph fails", F),
        ],
    ),
    (
        "path",
        "endchar in a subroutine",
        &[
            ("ends the glyph", B([0, 0, 100, 200])),
            ("returns", B([0, 0, 100, 900])),
            ("the glyph fails", F),
        ],
    ),
    (
        "path",
        "a charstring of no byte",
        &[("a glyph of no point", E), ("the glyph fails", F)],
    ),
    (
        "arguments",
        "rlineto of five",
        &[
            ("the glyph fails", F),
            ("pairs from the first, the last left", B([0, 0, 100, 200])),
            ("pairs to the last, the first left", B([0, 0, 200, 300])),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "rlineto of one",
        &[
            ("the glyph fails", F),
            ("left undrawn", B([0, 0, 0, 300])),
            ("kept for the next", B([0, 0, 100, 0])),
        ],
    ),
    (
        "arguments",
        "a first rmoveto of one",
        &[
            ("the glyph fails", F),
            ("no move", B([0, 0, 50, 50])),
            ("a move across by it", B([100, 0, 150, 50])),
        ],
    ),
    (
        "arguments",
        "a later rmoveto of three",
        &[
            ("its last two", B([0, 0, 450, 550])),
            ("its first two", B([0, 0, 850, 450])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arguments",
        "a later hmoveto of two",
        &[
            ("its last", B([0, 0, 460, 60])),
            ("its first", B([0, 0, 360, 60])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arguments",
        "a later rmoveto of none",
        &[("the glyph fails", F), ("no move", B([0, 0, 150, 150]))],
    ),
    (
        "arguments",
        "rrcurveto of seven",
        &[
            ("its first six", B([0, 0, 400, 200])),
            ("its last six", B([0, 0, 200, 700])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "rrcurveto of five",
        &[
            ("nothing drawn by it", B([0, 0, 0, 50])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arguments",
        "what rrcurveto leaves",
        &[
            ("dropped", B([0, 0, 400, 700])),
            ("kept for the next, which fails", F),
        ],
    ),
    (
        "arguments",
        "hhcurveto of six",
        &[
            ("its last four", B([0, 0, 1000, 400])),
            ("its first four", B([0, 0, 450, 200])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "hhcurveto of seven",
        &[
            ("its last five", B([0, 0, 700, 350])),
            ("its first, then four", B([0, 0, 352, 101])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "hhcurveto of one",
        &[
            ("the glyph fails", F),
            ("nothing drawn by it", B([0, 0, 100, 200])),
        ],
    ),
    (
        "arguments",
        "hhcurveto of three",
        &[
            ("nothing drawn by it", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arguments",
        "hvcurveto of six",
        &[
            ("its last four", B([0, 0, 300, 700])),
            ("its first four", B([0, 0, 3, 300])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "hvcurveto of seven",
        &[
            ("its third to its sixth", B([0, 0, 300, 700])),
            ("its last five", B([0, 0, 350, 700])),
            ("its first five", B([0, 0, 103, 300])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "vhcurveto of seven",
        &[
            ("its third to its sixth", B([0, 0, 600, 400])),
            ("its last five", B([0, 0, 600, 450])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "rcurveline of six",
        &[
            ("the glyph fails", F),
            ("a curve and no line", B([0, 0, 200, 100])),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "rcurveline of two",
        &[
            ("a line", B([0, 0, 50, 60])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "rcurveline of nine",
        &[
            ("its first eight", B([0, 0, 250, 160])),
            ("its last eight", B([0, 0, 200, 230])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arguments",
        "rlinecurve of six",
        &[
            ("a curve and no line", B([0, 0, 200, 100])),
            ("the glyph fails", F),
            ("nothing drawn by it", E),
        ],
    ),
    (
        "arguments",
        "rlinecurve of nine",
        &[
            ("the glyph fails", F),
            ("its first eight", B([0, 0, 250, 160])),
        ],
    ),
    (
        "arguments",
        "flex of twelve",
        &[
            ("its curves drawn", B([0, 0, 120, 300])),
            ("the glyph fails", F),
            ("nothing drawn by it", B([0, 0, 0, 300])),
        ],
    ),
    (
        "arguments",
        "flex of eleven",
        &[
            ("the glyph fails", F),
            ("nothing drawn by it", B([0, 0, 0, 300])),
        ],
    ),
    (
        "arguments",
        "hflex of eight",
        &[
            ("its first seven", B([0, 0, 120, 80])),
            ("its last seven", B([0, 0, 690, 30])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arguments",
        "a later endchar of one",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "arguments",
        "a later endchar of two",
        &[("the glyph fails", F), ("drawn", B([0, 0, 100, 200]))],
    ),
    (
        "arguments",
        "a later endchar of three",
        &[("the glyph fails", F), ("drawn", B([0, 0, 100, 200]))],
    ),
    (
        "stack",
        "48 arguments",
        &[("drawn", B([0, 0, 360, 120])), ("the glyph fails", F)],
    ),
    (
        "stack",
        "49 arguments",
        &[
            ("the glyph fails", F),
            ("drawn", B([0, 0, 360, 125])),
            ("the 49th left out", B([0, 0, 355, 120])),
        ],
    ),
    (
        "stack",
        "a 49th dropped at once",
        &[("the glyph fails", F), ("drawn", B([0, 0, 360, 120]))],
    ),
    (
        "stack",
        "dup of the 48th",
        &[("the glyph fails", F), ("drawn", B([0, 0, 360, 120]))],
    ),
    (
        "stack",
        "drop of none",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "stack",
        "add of one",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "stack",
        "rlineto of none",
        &[("read past", B([0, 0, 100, 300])), ("the glyph fails", F)],
    ),
    (
        "stack",
        "a first rmoveto of none",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "stack",
        "callsubr of none",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "stack",
        "index below 0",
        &[("the top", B([0, 0, 400, 300])), ("the glyph fails", F)],
    ),
    (
        "stack",
        "index of 0",
        &[("the top", B([0, 0, 400, 300])), ("the glyph fails", F)],
    ),
    (
        "stack",
        "index past the stack",
        &[
            ("the bottom", B([0, 0, 400, 100])),
            ("the glyph fails", F),
            ("0", B([0, 0, 400, 0])),
            ("the top", B([0, 0, 400, 300])),
        ],
    ),
    (
        "stack",
        "roll by more than its count",
        &[
            ("by the remainder", B([0, 0, 300, 50])),
            ("not rolled", B([0, 0, 50, 300])),
            ("the other way", B([0, 0, 0, 350])),
            ("the glyph fails", F),
        ],
    ),
    (
        "stack",
        "roll by less than 0",
        &[
            ("the other way", B([0, 0, 0, 350])),
            ("not rolled", B([0, 0, 50, 300])),
            ("the glyph fails", F),
        ],
    ),
    (
        "stack",
        "roll of more than the stack",
        &[("the glyph fails", F), ("not rolled", B([0, 0, 50, 300]))],
    ),
    (
        "stack",
        "roll of none",
        &[("not rolled", B([0, 0, 100, 300])), ("the glyph fails", F)],
    ),
    (
        "stack",
        "roll of fewer than none",
        &[("not rolled", B([0, 0, 100, 300])), ("the glyph fails", F)],
    ),
    (
        "numbers",
        "fractions",
        &[
            ("cut down to whole units", B([0, 0, 100, 200])),
            ("rounded", B([0, 0, 101, 201])),
        ],
    ),
    (
        "numbers",
        "fractions below 0",
        &[
            ("cut down", B([-101, -201, 0, 0])),
            ("cut toward 0", B([-100, -200, 0, 0])),
        ],
    ),
    (
        "numbers",
        "128 lines of a 128th",
        &[
            ("each kept whole", B([0, 0, 1, 100])),
            ("each cut to a 64th", B([0, 0, 0, 100])),
            ("each rounded to a 64th", B([0, 0, 2, 100])),
        ],
    ),
    (
        "numbers",
        "32 65,536ths below a unit",
        &[
            ("the unit", B([0, 0, 101, 100])),
            ("cut down", B([0, 0, 100, 100])),
        ],
    ),
    (
        "numbers",
        "33 65,536ths below a unit",
        &[
            ("cut down", B([0, 0, 100, 100])),
            ("the unit", B([0, 0, 101, 100])),
        ],
    ),
    (
        "numbers",
        "a 128th below a unit",
        &[
            ("cut down", B([0, 0, 100, 100])),
            ("the unit", B([0, 0, 101, 100])),
        ],
    ),
    (
        "numbers",
        "31 65,536ths below a unit below 0",
        &[
            ("the unit", B([-6, 0, -5, 100])),
            ("cut down", B([-7, 0, -5, 100])),
        ],
    ),
    (
        "numbers",
        "32 65,536ths below a unit below 0",
        &[
            ("cut down", B([-7, 0, -5, 100])),
            ("the unit", B([-6, 0, -5, 100])),
        ],
    ),
    (
        "numbers",
        "a sum past 32,767",
        &[
            ("wrapped", B([-32536, 0, 32000, 100])),
            ("held", B([0, 0, 33000, 100])),
            ("held at the most", B([0, 0, 32767, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "a sum below -32,768",
        &[
            ("wrapped", B([-32000, 0, 32536, 100])),
            ("held", B([-33000, 0, 0, 100])),
            ("held at the least", B([-32768, 0, 0, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "32,767",
        &[
            ("as the note says", B([0, 0, 32767, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "add past 32,767",
        &[
            ("wrapped", B([-32536, 0, 0, 100])),
            ("held at the most", B([0, 0, 32767, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "sub below -32,768",
        &[
            ("wrapped", B([0, 0, 32536, 100])),
            ("held at the least", B([-32768, 0, 0, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "mul past 32,767",
        &[
            ("wrapped", B([0, 0, 24464, 100])),
            ("held at the most", B([0, 0, 32767, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "div past 32,767",
        &[
            ("wrapped", B([-11072, 0, 0, 100])),
            ("held at the most", B([0, 0, 32767, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "neg of -32,768",
        &[
            ("the most, a 65,536th below 32,768", B([0, 0, 32768, 100])),
            ("-32,768", B([-32768, 0, 0, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "abs of -32,768",
        &[
            ("the most, a 65,536th below 32,768", B([0, 0, 32768, 100])),
            ("-32,768", B([-32768, 0, 0, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "div by 0",
        &[
            ("the most, a 65,536th below 32,768", B([0, 0, 29999, 100])),
            ("32,767", B([0, 0, 0, 100])),
            ("0", B([0, 0, 5360, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "div of less than 0 by 0",
        &[
            ("the least but a 65,536th", B([-30000, 0, 0, 100])),
            ("-32,767", B([0, 0, 0, 100])),
            ("the least", B([-24176, 0, 0, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "div of 0 by 0",
        &[
            ("the most, a 65,536th below 32,768", B([0, 0, 29999, 100])),
            ("0", B([0, 0, 5360, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "random",
        &[
            ("above 0", B([0, 0, 100, 400])),
            ("0", B([0, 0, 400, 400])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "random against 1",
        &[
            ("1 at the most", B([0, 0, 100, 400])),
            ("above 1", B([0, 0, 100, 300])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "get before put",
        &[("0", B([0, 0, 100, 400])), ("the glyph fails", F)],
    ),
    (
        "numbers",
        "put and get at 31",
        &[("held", B([0, 0, 400, 400])), ("the glyph fails", F)],
    ),
    (
        "numbers",
        "put and get at 32",
        &[
            ("the glyph fails", F),
            ("held", B([0, 0, 400, 400])),
            ("0", B([0, 0, 100, 400])),
        ],
    ),
    (
        "numbers",
        "get at -1",
        &[("the glyph fails", F), ("0", B([0, 0, 100, 400]))],
    ),
    (
        "numbers",
        "sqrt of -900",
        &[
            ("0", B([0, 0, 100, 400])),
            ("the glyph fails", F),
            ("its size's root", B([0, 0, 130, 400])),
        ],
    ),
    (
        "numbers",
        "sqrt of 2",
        &[
            ("to the nearest 65,536th", B([0, 0, 146, 100])),
            ("cut", B([0, 0, 145, 100])),
        ],
    ),
    (
        "numbers",
        "sqrt of 3",
        &[
            ("to the nearest 65,536th", B([0, 0, 208, 100])),
            ("cut", B([0, 0, 207, 100])),
        ],
    ),
    (
        "numbers",
        "sqrt of a half",
        &[
            ("to the nearest 65,536th", B([0, 0, 573, 100])),
            ("cut", B([0, 0, 572, 100])),
        ],
    ),
    (
        "numbers",
        "div of two thirds",
        &[
            ("rounded", B([0, 0, 20000, 100])),
            ("cut", B([0, 0, 19999, 100])),
        ],
    ),
    (
        "numbers",
        "div of half a 65,536th",
        &[("up", B([0, 0, 16384, 100])), ("cut", B([0, 0, 0, 100]))],
    ),
    (
        "numbers",
        "div of half a 65,536th below 0",
        &[
            ("away from 0", B([-16384, 0, 0, 100])),
            ("toward 0", B([0, 0, 0, 100])),
        ],
    ),
    (
        "numbers",
        "mul to half a 65,536th",
        &[("up", B([0, 0, 16384, 100])), ("cut", B([0, 0, 0, 100]))],
    ),
    (
        "numbers",
        "mul to half a 65,536th below 0",
        &[
            ("away from 0", B([-16384, 0, 0, 100])),
            ("toward 0", B([0, 0, 0, 100])),
        ],
    ),
    (
        "numbers",
        "eq of 3 and 3 as 16.16",
        &[
            ("equal", B([0, 0, 150, 50])),
            ("unequal", B([0, 0, 50, 50])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "not and and of a half",
        &[
            ("a half is true", B([0, 0, 50, 150])),
            ("a half is false", B([0, 0, 150, 50])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "ifelse of equals",
        &[
            ("its first", B([0, 0, 100, 50])),
            ("its second", B([0, 0, 400, 50])),
            ("the glyph fails", F),
        ],
    ),
    (
        "numbers",
        "index by 1 as 16.16",
        &[("the glyph fails", F), ("taken", B([0, 0, 400, 0]))],
    ),
    (
        "numbers",
        "index by 1 computed",
        &[("the glyph fails", F), ("taken", B([0, 0, 400, 0]))],
    ),
    (
        "numbers",
        "roll of 3 computed",
        &[("the glyph fails", F), ("rolled", B([0, 0, 300, 50]))],
    ),
    (
        "numbers",
        "roll by 1 and a half",
        &[("the glyph fails", F), ("rolled by 1", B([0, 0, 300, 50]))],
    ),
    (
        "numbers",
        "put at 5 computed",
        &[("the glyph fails", F), ("held", B([0, 0, 400, 400]))],
    ),
    (
        "numbers",
        "get at 5 as 16.16",
        &[("the glyph fails", F), ("held", B([0, 0, 400, 400]))],
    ),
    (
        "arithmetic",
        "abs, neg, add, sub",
        &[
            ("as the note says", B([0, 0, 175, 250])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arithmetic",
        "div, mul",
        &[
            ("as the note says", B([0, 0, 75, 150])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arithmetic",
        "sqrt",
        &[
            ("as the note says", B([0, 0, 30, 141])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arithmetic",
        "exch, drop, dup, index, roll",
        &[
            ("as the note says", B([0, 0, 300, 180])),
            ("roll the other way", B([0, 0, 290, 190])),
            ("the glyph fails", F),
        ],
    ),
    (
        "arithmetic",
        "or, eq, not, ifelse, and",
        &[
            ("as the note says", B([0, 0, 150, 510])),
            ("ifelse the other way", B([0, 0, 150, 610])),
            ("the glyph fails", F),
        ],
    ),
    (
        "subrs",
        "callsubr",
        &[
            ("as the note says", B([0, 0, 100, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "subrs",
        "callgsubr",
        &[
            ("as the note says", B([0, 0, 400, 50])),
            ("the glyph fails", F),
        ],
    ),
    (
        "subrs",
        "an index past the subroutines",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "subrs",
        "an index below 0",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "subrs",
        "a global index past the subroutines",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "subrs",
        "an index of three bytes",
        &[("called", B([0, 0, 100, 100])), ("the glyph fails", F)],
    ),
    (
        "subrs",
        "an index computed",
        &[("the glyph fails", F), ("called", B([0, 0, 100, 100]))],
    ),
    (
        "subrs",
        "a global index computed",
        &[("the glyph fails", F), ("called", B([0, 0, 400, 50]))],
    ),
    (
        "subrs",
        "an index duplicated",
        &[("the glyph fails", F), ("called", B([0, 0, 100, 100]))],
    ),
    (
        "subrs",
        "an index put and got",
        &[("the glyph fails", F), ("called", B([0, 0, 100, 100]))],
    ),
    (
        "subrs",
        "a whole index as 16.16",
        &[("the glyph fails", F), ("called", B([0, 0, 100, 100]))],
    ),
    (
        "subrs",
        "index 0 and a quarter",
        &[
            ("the glyph fails", F),
            ("subroutine 0", B([0, 0, 100, 100])),
            ("subroutine 1", B([0, 0, 200, 200])),
        ],
    ),
    (
        "subrs",
        "index 0 and a half",
        &[
            ("the glyph fails", F),
            ("subroutine 0", B([0, 0, 100, 100])),
            ("subroutine 1", B([0, 0, 200, 200])),
        ],
    ),
    (
        "subrs",
        "index 0 and three quarters",
        &[
            ("the glyph fails", F),
            ("subroutine 0", B([0, 0, 100, 100])),
            ("subroutine 1", B([0, 0, 200, 200])),
        ],
    ),
    (
        "subrs",
        "return in the glyph",
        &[
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 200])),
            ("read past", B([0, 0, 100, 900])),
        ],
    ),
    (
        "subrs",
        "a subroutine with no return",
        &[
            ("returns at its end", B([0, 0, 100, 900])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 200])),
        ],
    ),
    (
        "subrs",
        "no endchar after a subroutine with no return",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "subrs",
        "a subroutine that calls itself",
        &[
            ("the glyph fails", F),
            ("what it drew stays", B([0, 0, 10, 0])),
        ],
    ),
    (
        "subrs",
        "div by 0 for an index",
        &[
            ("the glyph fails", F),
            ("0, subroutine 107", B([0, 0, 300, 100])),
        ],
    ),
    (
        "subrs",
        "get before put for an index",
        &[
            ("the glyph fails", F),
            ("0, subroutine 107", B([0, 0, 300, 100])),
        ],
    ),
    (
        "subrs",
        "sqrt of -900 for an index",
        &[
            ("the glyph fails", F),
            ("0, subroutine 107", B([0, 0, 300, 100])),
        ],
    ),
    (
        "subrs",
        "subroutine 107",
        &[
            ("as the note says", B([0, 0, 300, 100])),
            ("the glyph fails", F),
        ],
    ),
    (
        "no-subrs",
        "callsubr with no Subrs",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "no-subrs",
        "callgsubr with no global subroutine",
        &[("the glyph fails", F), ("read past", B([0, 0, 100, 300]))],
    ),
    (
        "nesting",
        "1 deep",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "nesting",
        "10 deep",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "nesting",
        "11 deep",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "nesting",
        "16 deep",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "nesting",
        "17 deep",
        &[("the glyph fails", F), ("drawn", B([0, 0, 100, 200]))],
    ),
    (
        "bias",
        "the first of 1,240",
        &[("by 1,131", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "bias",
        "the last of 1,240",
        &[("by 1,131", B([0, 0, 300, 400])), ("the glyph fails", F)],
    ),
    (
        "bias",
        "-107 of 1,240",
        &[
            ("by 1,131, one that draws nothing", E),
            ("by 107, the first", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "bias",
        "the first global of 1,240",
        &[("by 1,131", B([0, 0, 200, 100])), ("the glyph fails", F)],
    ),
    (
        "bias",
        "the last global of 1,240",
        &[("by 1,131", B([0, 0, 400, 300])), ("the glyph fails", F)],
    ),
    (
        "bias",
        "past the last of 1,240",
        &[("the glyph fails", F), ("nothing drawn", E)],
    ),
    (
        "hints",
        "stems and a hintmask",
        &[
            ("as the note says", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "vstems implied by a hintmask",
        &[
            ("as the note says", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "vstems implied by a cntrmask",
        &[
            ("as the note says", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a cntrmask and a hintmask",
        &[
            ("as the note says", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "hstem and vstem",
        &[
            ("as the note says", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "dotsection",
        &[
            ("as the note says", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "eight stems' mask",
        &[
            ("one byte", B([0, 0, 6, 5])),
            ("two", B([0, 0, 5, 5])),
            ("none", B([0, 0, 6, 6])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "eight stems and five implied",
        &[
            ("thirteen stems, two bytes", B([0, 0, 5, 5])),
            ("eight, one byte", B([0, 0, 6, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a mask's bits past its stems",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "hints",
        "a hintmask with no stems",
        &[
            ("no byte", B([0, 0, 106, 6])),
            ("one byte", B([0, 0, 106, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a cntrmask with no stems",
        &[
            ("no byte", B([0, 0, 106, 6])),
            ("one byte", B([0, 0, 106, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a mask cut by the end",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "hints",
        "a mask cut by a subroutine's end",
        &[
            ("ends there, the next byte the caller's", B([0, 0, 100, 0])),
            ("goes on in the caller", B([0, 0, 100, 200])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "96 stems",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "hints",
        "97 stems",
        &[
            ("the glyph fails", F),
            ("97 counted, thirteen bytes", B([0, 0, 100, 200])),
            ("96 counted, twelve bytes", E),
        ],
    ),
    (
        "hints",
        "97 stems, the last implied",
        &[
            ("the glyph fails", F),
            ("97 counted, thirteen bytes", B([0, 0, 100, 200])),
            ("96 counted, twelve bytes", E),
        ],
    ),
    (
        "hints",
        "97 stems and no mask",
        &[("the glyph fails", F), ("drawn", B([0, 0, 100, 200]))],
    ),
    (
        "hints",
        "a later hstemhm of fifteen",
        &[
            ("seven more stems, one byte", B([0, 0, 6, 5])),
            ("eight more, two bytes", B([0, 0, 5, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "fifteen implied by a mask",
        &[
            ("seven more stems, one byte", B([0, 0, 6, 5])),
            ("eight more, two bytes", B([0, 0, 5, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a stem after the moveto",
        &[
            ("not counted, one byte", B([0, 0, 106, 5])),
            ("counted, two bytes", B([0, 0, 105, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a vstem after the moveto",
        &[
            ("not counted, one byte", B([0, 0, 106, 5])),
            ("counted, two bytes", B([0, 0, 105, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "stems after a moveto alone",
        &[
            ("none counted, no byte", B([0, 0, 106, 6])),
            ("nine counted, two bytes", B([0, 0, 105, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a stem after a hintmask",
        &[
            ("not counted, one byte", B([0, 0, 6, 5])),
            ("counted, two bytes", B([0, 0, 5, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "a stem after a cntrmask",
        &[
            ("counted, two bytes", B([0, 0, 5, 5])),
            ("not counted, one byte", B([0, 0, 6, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "what a late stem's operator leaves",
        &[
            ("nothing", B([0, 0, 100, 300])),
            ("what it didn't take", B([0, 0, 100, 500])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "two numbers before a hintmask after the moveto",
        &[
            ("dropped, and no mask byte read", B([0, 0, 106, 6])),
            ("a stem not counted, one byte", B([0, 0, 106, 5])),
            ("a stem counted, two bytes", B([0, 0, 105, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "two numbers before a cntrmask after the moveto",
        &[
            ("dropped, and no mask byte read", B([0, 0, 106, 6])),
            ("a stem not counted, one byte", B([0, 0, 106, 5])),
            ("a stem counted, two bytes", B([0, 0, 105, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "one number before a hintmask after the moveto",
        &[
            ("dropped, the mask one byte", B([0, 0, 106, 5])),
            ("no mask byte read", B([0, 0, 106, 6])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "two numbers before a second hintmask",
        &[
            ("dropped, and no mask byte read", B([0, 0, 6, 6])),
            ("a stem not counted, one byte", B([0, 0, 6, 5])),
            ("a stem counted, two bytes", B([0, 0, 5, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "two numbers before a hintmask after a cntrmask",
        &[
            ("a stem counted, two bytes", B([0, 0, 5, 5])),
            ("dropped, and no mask byte read", B([0, 0, 6, 6])),
            ("a stem not counted, one byte", B([0, 0, 6, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "hints",
        "two numbers before a mask and no stems",
        &[
            ("dropped, and no mask byte read", B([0, 0, 106, 6])),
            ("a stem counted, one byte", B([0, 0, 106, 5])),
            ("the glyph fails", F),
        ],
    ),
    (
        "reserved",
        "operator 0",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 2",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 9",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 13",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 15",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 16",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 17",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 0",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 1",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 2",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 6",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 7",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 8",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 13",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 16",
        &[
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 17",
        &[
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 19",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 25",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 31",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 32",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 33",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 38",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "reserved",
        "operator 12 255",
        &[
            ("read past, the stack emptied", B([0, 0, 100, 300])),
            ("read past, the stack left", B([0, 0, 100, 500])),
            ("the glyph fails", F),
            ("ends the glyph", B([0, 0, 100, 0])),
        ],
    ),
    (
        "flex",
        "flex",
        &[
            ("two curves", B([0, 0, 120, 80])),
            ("a line", B([0, 0, 120, 0])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "flex of a depth of 10,000",
        &[
            ("two curves", B([0, 0, 120, 80])),
            ("a line", B([0, 0, 120, 0])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "a flex two units high of a depth of 50",
        &[
            ("two curves", B([0, 0, 120, 2])),
            ("a line", B([0, 0, 120, 0])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "hflex",
        &[
            ("as the note says", B([0, 0, 120, 80])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "hflex1",
        &[
            ("as the note says", B([0, 0, 120, 80])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "flex1 across",
        &[
            ("its last across", B([0, 0, 120, 80])),
            ("its last up", B([0, 0, 110, 80])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "flex1 up",
        &[
            ("its last up", B([0, 0, 80, 120])),
            ("its last across", B([0, 0, 80, 110])),
            ("the glyph fails", F),
        ],
    ),
    (
        "flex",
        "flex1 of as far across as up",
        &[
            ("its last up", B([0, 0, 90, 95])),
            ("its last across", B([0, 0, 95, 80])),
            ("the glyph fails", F),
        ],
    ),
    (
        "bbox-five",
        "a glyph",
        &[("drawn", B([0, 0, 400, 600])), ("no program", N)],
    ),
    (
        "length-65535",
        "a charstring of 65,535 bytes",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "length-65536",
        "a charstring of 65,536 bytes",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "operations-19999999",
        "19,999,999 numbers and operators",
        &[("drawn", B([0, 0, 100, 200])), ("the glyph fails", F)],
    ),
    (
        "operations-20000000",
        "20,000,000 numbers and operators",
        &[("the glyph fails", F), ("drawn", B([0, 0, 100, 200]))],
    ),
];

/// The glyphs of the probes drawn in a symbolic font with no `/Widths`.
const WIDE: &[WideRow] = &[
    (
        "widths",
        "no width",
        &[
            ("the default", B([0, 0, 100, 200]), 300),
            ("the nominal", B([0, 0, 100, 200]), 100),
        ],
    ),
    (
        "widths",
        "rmoveto of three",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "hstem of three",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "vmoveto of two",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "hmoveto of two",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "endchar of one",
        &[
            ("as the note says", E, 500),
            ("the default", E, 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "endchar alone",
        &[("as the note says", E, 300), ("the glyph fails", F, 0)],
    ),
    (
        "widths",
        "hintmask first, of three",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "cntrmask first, of three",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "hstemhm of three, then a mask",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "a width in a subroutine",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "a width computed",
        &[
            ("as the note says", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "a width below 0",
        &[
            (
                "-150, which the page takes for 65,387",
                B([0, 0, 100, 200]),
                65387,
            ),
            ("0", B([0, 0, 100, 200]), 0),
            ("the default", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "a width and a half",
        &[
            ("rounded up", B([0, 0, 100, 200]), 301),
            ("cut", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "widths",
        "a width and a quarter",
        &[
            ("rounded", B([0, 0, 100, 200]), 300),
            ("raised", B([0, 0, 100, 200]), 301),
        ],
    ),
    (
        "widths",
        "a width below 0 and a half",
        &[
            (
                "-50, which the page takes for 65,487",
                B([0, 0, 100, 200]),
                65487,
            ),
            ("-51, as 65,486", B([0, 0, 100, 200]), 65486),
        ],
    ),
    (
        "widths",
        "the second stems of three",
        &[
            ("no width", B([0, 0, 100, 200]), 300),
            ("a width", B([0, 0, 100, 200]), 500),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "stems of four then of three",
        &[
            ("no width", B([0, 0, 100, 200]), 300),
            ("a width", B([0, 0, 100, 200]), 500),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "a width before dotsection",
        &[
            ("dropped", B([0, 0, 100, 200]), 300),
            ("the width", B([0, 0, 100, 200]), 500),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "a second width",
        &[
            ("the first stays", B([0, 0, 410, 510]), 500),
            ("the second", B([0, 0, 410, 510]), 177),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "rmoveto of four",
        &[
            (
                "its first the width, its last two the move",
                B([100, 200, 400, 500]),
                105,
            ),
            (
                "no width, its last two the move",
                B([100, 200, 400, 500]),
                300,
            ),
            (
                "its first the width, its next two the move",
                B([6, 100, 306, 400]),
                105,
            ),
            ("no width, its first two the move", B([5, 6, 305, 306]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "rmoveto of five",
        &[
            (
                "its first the width, its last two the move",
                B([100, 200, 400, 500]),
                105,
            ),
            (
                "its third the width, its last two the move",
                B([100, 200, 400, 500]),
                107,
            ),
            (
                "its first the width, its next two the move",
                B([6, 7, 306, 307]),
                105,
            ),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "hmoveto of three",
        &[
            (
                "its first the width, its last the move",
                B([100, 0, 300, 300]),
                105,
            ),
            (
                "its second the width, its last the move",
                B([100, 0, 300, 300]),
                106,
            ),
            ("no width, its last the move", B([100, 0, 300, 300]), 300),
            (
                "its first the width, its second the move",
                B([6, 0, 206, 300]),
                105,
            ),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "vmoveto of three",
        &[
            (
                "its first the width, its last the move",
                B([0, 100, 300, 300]),
                105,
            ),
            (
                "its second the width, its last the move",
                B([0, 100, 300, 300]),
                106,
            ),
            ("no width, its last the move", B([0, 100, 300, 300]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "widths",
        "a first endchar of two",
        &[
            ("the glyph fails", F, 0),
            ("no width", E, 300),
            ("its first the width", E, 105),
        ],
    ),
    (
        "widths",
        "a first endchar of three",
        &[("the glyph fails", F, 0), ("its first the width", E, 105)],
    ),
    (
        "widths",
        "a first rlineto of three",
        &[
            ("the glyph fails", F, 0),
            ("its first the width", B([0, 0, 100, 200]), 500),
        ],
    ),
    (
        "widths",
        "hstem of one",
        &[
            ("the width", B([0, 0, 100, 200]), 500),
            ("the default", B([0, 0, 100, 200]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "the base",
        &[
            ("as the note says", B([0, 0, 100, 200]), 700),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "the accent",
        &[
            ("as the note says", B([0, 0, 50, 50]), 800),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "endchar of five",
        &[
            ("both, the width its own", B([0, 0, 350, 450]), 500),
            ("both, the width the base's", B([0, 0, 350, 450]), 700),
            ("both, the width the accent's", B([0, 0, 350, 450]), 800),
            ("the accent not moved", B([0, 0, 100, 200]), 500),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "endchar of four",
        &[
            ("both, the default width", B([0, 0, 350, 450]), 300),
            ("both, the width the base's", B([0, 0, 350, 450]), 700),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "an accent that is one itself",
        &[
            ("the glyph fails", F, 0),
            ("drawn whole", B([0, 0, 950, 550]), 300),
            ("its accent left out", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "seac",
        "a base that is one itself",
        &[
            ("the glyph fails", F, 0),
            ("drawn whole", B([0, 0, 350, 450]), 300),
        ],
    ),
    (
        "seac",
        "itself its base",
        &[
            ("the glyph fails", F, 0),
            ("its accent alone", B([300, 400, 350, 450]), 300),
        ],
    ),
    (
        "seac",
        "in a subroutine",
        &[
            ("both", B([0, 0, 350, 450]), 300),
            ("the glyph fails", F, 0),
            ("nothing drawn", E, 300),
        ],
    ),
    (
        "seac",
        "after a moveto",
        &[
            ("from the glyph's origin", B([0, 0, 350, 450]), 300),
            ("from the current point", B([700, 800, 1050, 1250]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "after a subpath",
        &[
            (
                "the subpath stays, both from the origin",
                B([-500, -500, 350, 450]),
                300,
            ),
            ("the subpath alone", B([-500, -500, -400, -400]), 300),
            ("both alone", B([0, 0, 350, 450]), 300),
            ("both from the current point", B([-500, -500, -50, 50]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "a base of one stem under eight stems",
        &[
            ("the base's stems its own", B([0, 0, 50, 50]), 300),
            ("the glyph's stems carried", B([0, 0, 130, 50]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "a glyph of one stem, a mask of two bytes",
        &[
            ("one byte, then endchar", E, 300),
            ("two bytes", B([0, 0, 130, 50]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "an accent the font has no glyph for",
        &[
            ("the glyph fails", F, 0),
            ("the base alone", B([0, 0, 100, 200]), 300),
        ],
    ),
    (
        "seac",
        "an accent of code 0",
        &[
            ("the base and .notdef", B([0, 0, 100, 200]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "endchar of six",
        &[
            ("its last four, no width", B([0, 0, 350, 450]), 300),
            (
                "its last four, its first the width",
                B([0, 0, 350, 450]),
                105,
            ),
            (
                "its last four, its second the width",
                B([0, 0, 350, 450]),
                500,
            ),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "endchar of seven",
        &[
            ("its last four, no width", B([0, 0, 350, 450]), 300),
            (
                "its last four, its first the width",
                B([0, 0, 350, 450]),
                105,
            ),
            (
                "its last four, its third the width",
                B([0, 0, 350, 450]),
                107,
            ),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "a code and a half",
        &[
            ("the glyph fails", F, 0),
            ("cut to 65", B([0, 0, 350, 450]), 300),
        ],
    ),
    (
        "seac",
        "a code computed",
        &[
            ("the glyph fails", F, 0),
            ("taken", B([0, 0, 350, 450]), 300),
        ],
    ),
    (
        "seac",
        "a base that begins off the origin",
        &[
            ("as it draws alone", B([0, 0, 510, 510]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "a glyph that begins off the origin",
        &[
            ("as the note says", B([500, 500, 510, 510]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "an accent that begins off the origin",
        &[
            ("moved from where it draws alone", B([0, 0, 810, 910]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "seac",
        "an offset and three quarters",
        &[
            ("kept or cut, the same box", B([0, 0, 350, 450]), 300),
            ("rounded", B([0, 0, 351, 451]), 300),
            ("the glyph fails", F, 0),
        ],
    ),
    (
        "matrix-real",
        "no width",
        &[
            ("scaled, its advance too", B([0, 0, 200, 300]), 150),
            ("not scaled", B([0, 0, 400, 600]), 300),
            ("scaled, its advance not", B([0, 0, 200, 300]), 300),
        ],
    ),
    (
        "matrix-real",
        "a width of 400 over 100",
        &[
            ("scaled, its advance too", B([0, 0, 200, 300]), 250),
            ("not scaled", B([0, 0, 400, 600]), 500),
            ("scaled, its advance not", B([0, 0, 200, 300]), 500),
        ],
    ),
    (
        "matrix-sheared",
        "no width",
        &[
            ("sheared", B([0, 0, 700, 600]), 300),
            ("not sheared", B([0, 0, 400, 600]), 300),
        ],
    ),
    (
        "matrix-sheared",
        "a width of 400 over 100",
        &[
            ("sheared", B([0, 0, 700, 600]), 500),
            ("not sheared", B([0, 0, 400, 600]), 500),
        ],
    ),
    (
        "matrix-moved",
        "no width",
        &[
            (
                "scaled and moved, its advance too",
                B([50, 100, 250, 400]),
                200,
            ),
            ("scaled, not moved", B([0, 0, 200, 300]), 150),
            (
                "scaled and moved, its advance not",
                B([50, 100, 250, 400]),
                150,
            ),
        ],
    ),
    (
        "matrix-moved",
        "a width of 400 over 100",
        &[
            (
                "scaled and moved, its advance too",
                B([50, 100, 250, 400]),
                300,
            ),
            ("scaled, not moved", B([0, 0, 200, 300]), 250),
            (
                "scaled and moved, its advance not",
                B([50, 100, 250, 400]),
                250,
            ),
        ],
    ),
    (
        "matrix-seven",
        "no width",
        &[
            ("its first six", B([0, 0, 200, 300]), 150),
            ("no program", N, 0),
            ("the default matrix", B([0, 0, 400, 600]), 300),
        ],
    ),
    (
        "matrix-seven",
        "a width of 400 over 100",
        &[
            ("its first six", B([0, 0, 200, 300]), 250),
            ("no program", N, 0),
            ("the default matrix", B([0, 0, 400, 600]), 500),
        ],
    ),
    (
        "matrix-twice",
        "no width",
        &[
            ("the last", B([0, 0, 800, 1200]), 600),
            ("the first", B([0, 0, 200, 300]), 150),
            ("no program", N, 0),
        ],
    ),
    (
        "matrix-twice",
        "a width of 400 over 100",
        &[
            ("the last", B([0, 0, 800, 1200]), 1000),
            ("the first", B([0, 0, 200, 300]), 250),
            ("no program", N, 0),
        ],
    ),
    (
        "matrix-flat",
        "no width",
        &[
            ("a unit a thousand", B([0, 0, 400000, 600000]), 37856),
            ("flat", B([0, 0, 400, 0]), 300),
            ("the default matrix", B([0, 0, 400, 600]), 300),
            ("no program", N, 0),
        ],
    ),
    (
        "matrix-flat",
        "a width of 400 over 100",
        &[
            ("a unit a thousand", B([0, 0, 400000, 600000]), 41248),
            ("flat", B([0, 0, 400, 0]), 500),
            ("the default matrix", B([0, 0, 400, 600]), 500),
            ("no program", N, 0),
        ],
    ),
    (
        "widths-real",
        "no width",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                300,
            ),
            ("rounded", B([0, 0, 400, 600]), 301),
        ],
    ),
    (
        "widths-real",
        "a width of 200",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                300,
            ),
            (
                "the nominal kept, the sum rounded",
                B([0, 0, 400, 600]),
                301,
            ),
        ],
    ),
    (
        "widths-real",
        "a width of 200 and a quarter",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                300,
            ),
            (
                "the nominal kept, the sum rounded",
                B([0, 0, 400, 600]),
                301,
            ),
        ],
    ),
    (
        "widths-real",
        "a width of 200 and a half",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                301,
            ),
            ("the nominal rounded", B([0, 0, 400, 600]), 302),
            ("the sum cut", B([0, 0, 400, 600]), 300),
        ],
    ),
    (
        "widths-real",
        "a width of 200 and three quarters",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                301,
            ),
            (
                "the nominal kept, the sum rounded",
                B([0, 0, 400, 600]),
                302,
            ),
            ("the sum cut", B([0, 0, 400, 600]), 300),
        ],
    ),
    (
        "widths-negative",
        "no width",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                65236,
            ),
            ("cut toward 0", B([0, 0, 400, 600]), 65237),
        ],
    ),
    (
        "widths-negative",
        "a width of 200",
        &[
            ("cut down, then the sum rounded up", B([0, 0, 400, 600]), 99),
            ("the nominal cut toward 0", B([0, 0, 400, 600]), 100),
        ],
    ),
    (
        "widths-negative",
        "a width of 200 and a quarter",
        &[
            ("cut down, then the sum rounded up", B([0, 0, 400, 600]), 99),
            (
                "the nominal kept, the sum rounded",
                B([0, 0, 400, 600]),
                100,
            ),
        ],
    ),
    (
        "widths-negative",
        "a width of 200 and a half",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                100,
            ),
            ("the nominal cut toward 0", B([0, 0, 400, 600]), 101),
        ],
    ),
    (
        "widths-negative",
        "a width of 200 and three quarters",
        &[
            (
                "cut down, then the sum rounded up",
                B([0, 0, 400, 600]),
                100,
            ),
            ("the nominal cut toward 0", B([0, 0, 400, 600]), 101),
        ],
    ),
    (
        "fdarray-only",
        "a width of 50",
        &[
            ("by the Top DICT's Private DICT", B([0, 0, 300, 100]), 150),
            (
                "by the Font DICT's, and its matrix",
                B([0, 0, 50, 150]),
                225,
            ),
            (
                "by the Font DICT's Private DICT alone",
                B([0, 0, 100, 300]),
                450,
            ),
        ],
    ),
    (
        "fdarray-only",
        "no width",
        &[
            ("by the Top DICT's Private DICT", B([0, 0, 300, 100]), 300),
            (
                "by the Font DICT's, and its matrix",
                B([0, 0, 50, 150]),
                300,
            ),
            (
                "by the Font DICT's Private DICT alone",
                B([0, 0, 100, 300]),
                600,
            ),
        ],
    ),
];

/// The glyphs of the probes drawn as CIDFonts.
const KEYED: &[KeyedRow] = &[
    (
        "seac-cid",
        "",
        34,
        "a base of the second Font DICT",
        &[("as the note says", B([0, 0, 100, 300])), ("not drawn", E)],
    ),
    (
        "seac-cid",
        "",
        35,
        "an accent of the second Font DICT",
        &[("as the note says", B([0, 0, 50, 50])), ("not drawn", E)],
    ),
    (
        "seac-cid",
        "",
        500,
        "their accented character in the first",
        &[
            ("by its own Font DICT's subroutines", B([0, 0, 300, 100])),
            ("by its components'", B([0, 0, 100, 300])),
            ("not drawn", E),
        ],
    ),
    (
        "seac-cid",
        "",
        8,
        "a glyph of the first Font DICT",
        &[("as the note says", B([0, 0, 300, 100])), ("not drawn", E)],
    ),
    (
        "fdarray-only",
        "-cid",
        1,
        "a width of 50",
        &[
            ("by the Top DICT's Private DICT", B([0, 0, 300, 100])),
            ("by the Font DICT's, and its matrix", B([0, 0, 50, 150])),
            ("by the Font DICT's Private DICT alone", B([0, 0, 100, 300])),
            ("not drawn", E),
        ],
    ),
    (
        "fdarray-only",
        "-cid",
        2,
        "no width",
        &[
            ("by the Top DICT's Private DICT", B([0, 0, 300, 100])),
            ("by the Font DICT's, and its matrix", B([0, 0, 50, 150])),
            ("by the Font DICT's Private DICT alone", B([0, 0, 100, 300])),
            ("not drawn", E),
        ],
    ),
];

/// The glyphs of the probes whose cases ask whether the program loaded.
const UNLOADED: &[Row] = &[
    (
        "matrix-five",
        "a glyph",
        &[
            ("no program", N),
            ("the default matrix", B([0, 0, 400, 600])),
            ("a sixth of 0", B([0, 0, 200, 300])),
        ],
    ),
    (
        "bbox-three",
        "a glyph",
        &[("no program", N), ("drawn", B([0, 0, 400, 600]))],
    ),
];

/// What PDFium draws of each count of arguments of a path operator.
const COUNTS: &[CountRow] = &[
    (
        "counts-lines",
        "rlineto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Fails),
            (2, Drawn(0b1, 0b10)),
            (3, Fails),
            (4, Drawn(0b101, 0b1010)),
            (5, Fails),
            (6, Drawn(0b10101, 0b101010)),
            (7, Fails),
            (8, Drawn(0b1010101, 0b10101010)),
            (9, Fails),
            (10, Drawn(0b101010101, 0b1010101010)),
            (11, Fails),
            (12, Drawn(0b10101010101, 0b101010101010)),
            (13, Fails),
            (14, Drawn(0b1010101010101, 0b10101010101010)),
        ],
    ),
    (
        "counts-lines",
        "hlineto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Drawn(0b1, 0b0)),
            (2, Drawn(0b1, 0b10)),
            (3, Drawn(0b101, 0b10)),
            (4, Drawn(0b101, 0b1010)),
            (5, Drawn(0b10101, 0b1010)),
            (6, Drawn(0b10101, 0b101010)),
            (7, Drawn(0b1010101, 0b101010)),
            (8, Drawn(0b1010101, 0b10101010)),
            (9, Drawn(0b101010101, 0b10101010)),
            (10, Drawn(0b101010101, 0b1010101010)),
            (11, Drawn(0b10101010101, 0b1010101010)),
            (12, Drawn(0b10101010101, 0b101010101010)),
            (13, Drawn(0b1010101010101, 0b101010101010)),
            (14, Drawn(0b1010101010101, 0b10101010101010)),
        ],
    ),
    (
        "counts-lines",
        "vlineto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Drawn(0b0, 0b1)),
            (2, Drawn(0b10, 0b1)),
            (3, Drawn(0b10, 0b101)),
            (4, Drawn(0b1010, 0b101)),
            (5, Drawn(0b1010, 0b10101)),
            (6, Drawn(0b101010, 0b10101)),
            (7, Drawn(0b101010, 0b1010101)),
            (8, Drawn(0b10101010, 0b1010101)),
            (9, Drawn(0b10101010, 0b101010101)),
            (10, Drawn(0b1010101010, 0b101010101)),
            (11, Drawn(0b1010101010, 0b10101010101)),
            (12, Drawn(0b101010101010, 0b10101010101)),
            (13, Drawn(0b101010101010, 0b1010101010101)),
            (14, Drawn(0b10101010101010, 0b1010101010101)),
        ],
    ),
    (
        "counts-curves",
        "rrcurveto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Drawn(0b0, 0b0)),
            (2, Drawn(0b0, 0b0)),
            (3, Drawn(0b0, 0b0)),
            (4, Drawn(0b0, 0b0)),
            (5, Drawn(0b0, 0b0)),
            (6, Drawn(0b10101, 0b101010)),
            (7, Drawn(0b10101, 0b101010)),
            (8, Drawn(0b10101, 0b101010)),
            (9, Drawn(0b10101, 0b101010)),
            (10, Drawn(0b10101, 0b101010)),
            (11, Drawn(0b10101, 0b101010)),
            (12, Drawn(0b10101010101, 0b101010101010)),
            (13, Drawn(0b10101010101, 0b101010101010)),
            (14, Drawn(0b10101010101, 0b101010101010)),
        ],
    ),
    (
        "counts-curves",
        "hhcurveto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Fails),
            (2, Drawn(0b0, 0b0)),
            (3, Drawn(0b0, 0b0)),
            (4, Drawn(0b1011, 0b100)),
            (5, Drawn(0b10110, 0b1001)),
            (6, Drawn(0b101100, 0b10000)),
            (7, Drawn(0b1011000, 0b100100)),
            (8, Drawn(0b10111011, 0b1000100)),
            (9, Drawn(0b101110110, 0b10001001)),
            (10, Drawn(0b1011101100, 0b100010000)),
            (11, Drawn(0b10111011000, 0b1000100100)),
            (12, Drawn(0b101110111011, 0b10001000100)),
            (13, Drawn(0b1011101110110, 0b100010001001)),
            (14, Drawn(0b10111011101100, 0b1000100010000)),
        ],
    ),
    (
        "counts-curves",
        "vvcurveto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Fails),
            (2, Drawn(0b0, 0b0)),
            (3, Drawn(0b0, 0b0)),
            (4, Drawn(0b10, 0b1101)),
            (5, Drawn(0b101, 0b11010)),
            (6, Drawn(0b1000, 0b110100)),
            (7, Drawn(0b10100, 0b1101000)),
            (8, Drawn(0b100010, 0b11011101)),
            (9, Drawn(0b1000101, 0b110111010)),
            (10, Drawn(0b10001000, 0b1101110100)),
            (11, Drawn(0b100010100, 0b11011101000)),
            (12, Drawn(0b1000100010, 0b110111011101)),
            (13, Drawn(0b10001000101, 0b1101110111010)),
            (14, Drawn(0b100010001000, 0b11011101110100)),
        ],
    ),
    (
        "counts-turns",
        "hvcurveto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Fails),
            (2, Drawn(0b0, 0b0)),
            (3, Drawn(0b0, 0b0)),
            (4, Drawn(0b11, 0b1100)),
            (5, Drawn(0b10011, 0b1100)),
            (6, Drawn(0b1100, 0b110000)),
            (7, Drawn(0b1100, 0b110000)),
            (8, Drawn(0b10100011, 0b1011100)),
            (9, Drawn(0b10100011, 0b101011100)),
            (10, Drawn(0b1010001100, 0b101110000)),
            (11, Drawn(0b1010001100, 0b101110000)),
            (12, Drawn(0b1110100011, 0b110001011100)),
            (13, Drawn(0b1001110100011, 0b110001011100)),
            (14, Drawn(0b111010001100, 0b11000101110000)),
        ],
    ),
    (
        "counts-turns",
        "vhcurveto",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Fails),
            (2, Drawn(0b0, 0b0)),
            (3, Drawn(0b0, 0b0)),
            (4, Drawn(0b1010, 0b101)),
            (5, Drawn(0b1010, 0b10101)),
            (6, Drawn(0b101000, 0b10100)),
            (7, Drawn(0b101000, 0b10100)),
            (8, Drawn(0b111010, 0b11000101)),
            (9, Drawn(0b100111010, 0b11000101)),
            (10, Drawn(0b11101000, 0b1100010100)),
            (11, Drawn(0b11101000, 0b1100010100)),
            (12, Drawn(0b101000111010, 0b10111000101)),
            (13, Drawn(0b101000111010, 0b1010111000101)),
            (14, Drawn(0b10100011101000, 0b1011100010100)),
        ],
    ),
    (
        "counts-turns",
        "rcurveline",
        &[
            (0, Fails),
            (1, Fails),
            (2, Drawn(0b1, 0b10)),
            (3, Drawn(0b1, 0b10)),
            (4, Drawn(0b1, 0b10)),
            (5, Drawn(0b1, 0b10)),
            (6, Fails),
            (7, Fails),
            (8, Drawn(0b1010101, 0b10101010)),
            (9, Drawn(0b1010101, 0b10101010)),
            (10, Drawn(0b1010101, 0b10101010)),
            (11, Drawn(0b1010101, 0b10101010)),
            (12, Fails),
            (13, Fails),
            (14, Drawn(0b1010101010101, 0b10101010101010)),
        ],
    ),
    (
        "counts-flexes",
        "rlinecurve",
        &[
            (0, Drawn(0b0, 0b0)),
            (1, Fails),
            (2, Fails),
            (3, Fails),
            (4, Fails),
            (5, Fails),
            (6, Drawn(0b10101, 0b101010)),
            (7, Fails),
            (8, Drawn(0b1010101, 0b10101010)),
            (9, Fails),
            (10, Drawn(0b101010101, 0b1010101010)),
            (11, Fails),
            (12, Drawn(0b10101010101, 0b101010101010)),
            (13, Fails),
            (14, Drawn(0b1010101010101, 0b10101010101010)),
        ],
    ),
    (
        "counts-flexes",
        "flex",
        &[
            (11, Fails),
            (12, Drawn(0b10101010101, 0b101010101010)),
            (13, Drawn(0b10101010101, 0b101010101010)),
            (14, Drawn(0b10101010101, 0b101010101010)),
        ],
    ),
    (
        "counts-flexes",
        "hflex",
        &[
            (6, Fails),
            (7, Drawn(0b1111011, 0b100)),
            (8, Drawn(0b1111011, 0b100)),
            (9, Drawn(0b1111011, 0b100)),
        ],
    ),
    (
        "counts-flexes",
        "hflex1",
        &[
            (8, Fails),
            (9, Drawn(0b101110101, 0b10001010)),
            (10, Drawn(0b101110101, 0b10001010)),
            (11, Drawn(0b101110101, 0b10001010)),
        ],
    ),
    (
        "counts-flexes",
        "flex1",
        &[
            (10, Fails),
            (11, Drawn(0b101010101, 0b11010101010)),
            (12, Drawn(0b101010101, 0b11010101010)),
            (13, Drawn(0b101010101, 0b11010101010)),
        ],
    ),
];

/// What PDFium draws of each count of arguments of a moveto after a subpath.
const MOVES: &[CountRow] = &[
    (
        "counts-moves",
        "rmoveto",
        &[
            (0, Fails),
            (1, Fails),
            (2, Drawn(0b1, 0b10)),
            (3, Drawn(0b10, 0b100)),
            (4, Drawn(0b100, 0b1000)),
            (5, Drawn(0b1000, 0b10000)),
            (6, Drawn(0b10000, 0b100000)),
        ],
    ),
    (
        "counts-moves",
        "hmoveto",
        &[
            (0, Fails),
            (1, Drawn(0b1, 0b0)),
            (2, Drawn(0b10, 0b0)),
            (3, Drawn(0b100, 0b0)),
            (4, Drawn(0b1000, 0b0)),
            (5, Drawn(0b10000, 0b0)),
            (6, Drawn(0b100000, 0b0)),
        ],
    ),
    (
        "counts-moves",
        "vmoveto",
        &[
            (0, Fails),
            (1, Drawn(0b0, 0b1)),
            (2, Drawn(0b0, 0b10)),
            (3, Drawn(0b0, 0b100)),
            (4, Drawn(0b0, 0b1000)),
            (5, Drawn(0b0, 0b10000)),
            (6, Drawn(0b0, 0b100000)),
        ],
    ),
];

/// The glyphs this crate draws otherwise than PDFium, each by its case and what it's
/// of, with what is drawn here: its CFF outlines are read-fonts', which reads past
/// much that fails a glyph in PDFium, stops where PDFium reads on, and whose failed
/// glyph has no box known here where PDFium's is -1 on every side.
const OTHERWISE: &[(&str, &str, Here)] = &[
    (
        "path",
        "a line of no length after a mask",
        Here::Box([100.0, 100.0, 100.0, 100.0]),
    ),
    (
        "path",
        "endchar in a subroutine",
        Here::Box([0.0, 0.0, 100.0, 900.0]),
    ),
    (
        "arguments",
        "rlineto of five",
        Here::Box([0.0, 0.0, 400.0, 200.0]),
    ),
    (
        "arguments",
        "rlineto of one",
        Here::Box([0.0, 0.0, 100.0, 300.0]),
    ),
    (
        "arguments",
        "a first rmoveto of one",
        Here::Box([100.0, 100.0, 150.0, 150.0]),
    ),
    (
        "arguments",
        "a later rmoveto of none",
        Here::Box([0.0, 0.0, 150.0, 150.0]),
    ),
    (
        "arguments",
        "hhcurveto of one",
        Here::Box([0.0, 0.0, 100.0, 250.0]),
    ),
    (
        "arguments",
        "rcurveline of six",
        Here::Box([0.0, 0.0, 200.0, 100.0]),
    ),
    (
        "arguments",
        "rlinecurve of nine",
        Here::Box([0.0, 0.0, 150.0, 60.0]),
    ),
    (
        "arguments",
        "flex of eleven",
        Here::Box([0.0, 0.0, 120.0, 350.0]),
    ),
    (
        "arguments",
        "a later endchar of two",
        Here::Box([0.0, 0.0, 100.0, 200.0]),
    ),
    (
        "arguments",
        "a later endchar of three",
        Here::Box([0.0, 0.0, 100.0, 200.0]),
    ),
    ("stack", "49 arguments", Here::Box([0.0, 0.0, 360.0, 125.0])),
    (
        "stack",
        "a 49th dropped at once",
        Here::Box([0.0, 0.0, 360.0, 120.0]),
    ),
    (
        "stack",
        "dup of the 48th",
        Here::Box([0.0, 0.0, 360.0, 120.0]),
    ),
    ("stack", "drop of none", Here::Box([0.0, 0.0, 100.0, 300.0])),
    ("stack", "add of one", Here::Box([0.0, 0.0, 100.0, 600.0])),
    (
        "stack",
        "a first rmoveto of none",
        Here::Box([0.0, 0.0, 100.0, 300.0]),
    ),
    ("stack", "callsubr of none", Here::Unknown),
    ("stack", "roll of more than the stack", Here::Unknown),
    ("numbers", "random", Here::Box([0.0, 0.0, 400.0, 400.0])),
    (
        "numbers",
        "random against 1",
        Here::Box([0.0, 0.0, 101.0, 0.0]),
    ),
    (
        "numbers",
        "put and get at 32",
        Here::Box([0.0, 0.0, 500.0, 0.0]),
    ),
    ("numbers", "get at -1", Here::Box([0.0, 0.0, 500.0, 0.0])),
    ("numbers", "index by 1 as 16.16", Here::Unknown),
    ("numbers", "index by 1 computed", Here::Unknown),
    ("numbers", "roll of 3 computed", Here::Unknown),
    ("numbers", "roll by 1 and a half", Here::Unknown),
    ("numbers", "put at 5 computed", Here::Unknown),
    ("numbers", "get at 5 as 16.16", Here::Unknown),
    ("subrs", "an index past the subroutines", Here::Unknown),
    ("subrs", "an index below 0", Here::Unknown),
    (
        "subrs",
        "a global index past the subroutines",
        Here::Unknown,
    ),
    ("subrs", "an index computed", Here::Unknown),
    ("subrs", "a global index computed", Here::Unknown),
    ("subrs", "an index duplicated", Here::Unknown),
    ("subrs", "an index put and got", Here::Unknown),
    ("subrs", "a whole index as 16.16", Here::Unknown),
    ("subrs", "index 0 and a quarter", Here::Unknown),
    ("subrs", "index 0 and a half", Here::Unknown),
    ("subrs", "index 0 and three quarters", Here::Unknown),
    (
        "subrs",
        "return in the glyph",
        Here::Box([0.0, 0.0, 100.0, 200.0]),
    ),
    ("subrs", "a subroutine that calls itself", Here::Unknown),
    ("subrs", "div by 0 for an index", Here::Unknown),
    ("subrs", "get before put for an index", Here::Unknown),
    ("subrs", "sqrt of -900 for an index", Here::Unknown),
    ("no-subrs", "callsubr with no Subrs", Here::Unknown),
    (
        "no-subrs",
        "callgsubr with no global subroutine",
        Here::Unknown,
    ),
    ("nesting", "11 deep", Here::Unknown),
    ("nesting", "16 deep", Here::Unknown),
    ("nesting", "17 deep", Here::Unknown),
    ("bias", "past the last of 1,240", Here::Unknown),
    ("hints", "a mask cut by the end", Here::Unknown),
    ("hints", "a mask cut by a subroutine's end", Here::Unknown),
    ("hints", "97 stems", Here::Box([0.0, 0.0, 100.0, 200.0])),
    (
        "hints",
        "97 stems, the last implied",
        Here::Box([0.0, 0.0, 100.0, 200.0]),
    ),
    (
        "hints",
        "97 stems and no mask",
        Here::Box([0.0, 0.0, 100.0, 200.0]),
    ),
    (
        "hints",
        "a stem after the moveto",
        Here::Box([0.0, 0.0, 105.0, 5.0]),
    ),
    (
        "hints",
        "a vstem after the moveto",
        Here::Box([0.0, 0.0, 105.0, 5.0]),
    ),
    (
        "hints",
        "stems after a moveto alone",
        Here::Box([0.0, 0.0, 105.0, 5.0]),
    ),
    (
        "hints",
        "a stem after a hintmask",
        Here::Box([0.0, 0.0, 5.0, 5.0]),
    ),
    (
        "hints",
        "two numbers before a hintmask after the moveto",
        Here::Box([0.0, 0.0, 105.0, 5.0]),
    ),
    (
        "hints",
        "two numbers before a cntrmask after the moveto",
        Here::Box([0.0, 0.0, 105.0, 5.0]),
    ),
    (
        "hints",
        "two numbers before a second hintmask",
        Here::Box([0.0, 0.0, 5.0, 5.0]),
    ),
    (
        "hints",
        "two numbers before a mask and no stems",
        Here::Box([0.0, 0.0, 106.0, 5.0]),
    ),
    (
        "reserved",
        "operator 13",
        Here::Box([0.0, 0.0, 100.0, 500.0]),
    ),
    ("reserved", "operator 15", Here::Unknown),
    ("reserved", "operator 16", Here::Unknown),
    (
        "reserved",
        "operator 12 0",
        Here::Box([0.0, 0.0, 100.0, 500.0]),
    ),
    ("reserved", "operator 12 6", Here::Unknown),
    (
        "reserved",
        "operator 12 7",
        Here::Box([0.0, 0.0, 100.0, 500.0]),
    ),
    (
        "reserved",
        "operator 12 16",
        Here::Box([0.0, 0.0, 100.0, 300.0]),
    ),
    (
        "reserved",
        "operator 12 33",
        Here::Box([0.0, 0.0, 100.0, 500.0]),
    ),
    (
        "operations-19999999",
        "19,999,999 numbers and operators",
        Here::Unknown,
    ),
    (
        "operations-20000000",
        "20,000,000 numbers and operators",
        Here::Unknown,
    ),
    (
        "widths",
        "a first endchar of two",
        Here::Box([0.0, 0.0, 0.0, 0.0]),
    ),
    (
        "widths",
        "a first endchar of three",
        Here::Box([0.0, 0.0, 0.0, 0.0]),
    ),
    (
        "widths",
        "a first rlineto of three",
        Here::Box([0.0, 0.0, 400.0, 300.0]),
    ),
    ("seac", "an accent that is one itself", Here::Unknown),
    ("seac", "a base that is one itself", Here::Unknown),
    ("seac", "itself its base", Here::Unknown),
    (
        "seac",
        "after a moveto",
        Here::Box([300.0, 400.0, 800.0, 1000.0]),
    ),
    ("seac", "an accent the font has no glyph for", Here::Unknown),
    ("seac", "a code and a half", Here::Unknown),
    ("seac", "a code computed", Here::Unknown),
    (
        "matrix-twice",
        "no width",
        Here::Box([0.0, 0.0, 200.0, 300.0]),
    ),
    (
        "matrix-twice",
        "a width of 400 over 100",
        Here::Box([0.0, 0.0, 200.0, 300.0]),
    ),
    (
        "matrix-flat",
        "no width",
        Here::Box([0.0, 0.0, 400.0, 600.0]),
    ),
    (
        "matrix-flat",
        "a width of 400 over 100",
        Here::Box([0.0, 0.0, 400.0, 600.0]),
    ),
    (
        "fdarray-only",
        "a width of 50",
        Here::Box([0.0, 0.0, 50.0, 150.0]),
    ),
    (
        "fdarray-only",
        "no width",
        Here::Box([0.0, 0.0, 50.0, 150.0]),
    ),
    ("matrix-five", "a glyph", Here::Read),
    ("bbox-three", "a glyph", Here::Read),
    (
        "fdarray-only-cid",
        "a width of 50",
        Here::Box([0.0, 0.0, 50.0, 152.0]),
    ),
    (
        "fdarray-only-cid",
        "no width",
        Here::Box([0.0, 0.0, 50.0, 152.0]),
    ),
    (
        "counts-lines",
        "rlineto of 1",
        Here::Box([-1.0, -1.0, 2.0, 0.0]),
    ),
    (
        "counts-lines",
        "rlineto of 3",
        Here::Box([-1.0, -1.0, 10.0, 4.0]),
    ),
    (
        "counts-lines",
        "rlineto of 5",
        Here::Box([-1.0, -1.0, 42.0, 20.0]),
    ),
    (
        "counts-lines",
        "rlineto of 7",
        Here::Box([-1.0, -1.0, 170.0, 84.0]),
    ),
    (
        "counts-lines",
        "rlineto of 9",
        Here::Box([-1.0, -1.0, 682.0, 340.0]),
    ),
    (
        "counts-lines",
        "rlineto of 11",
        Here::Box([-1.0, -1.0, 2730.0, 1364.0]),
    ),
    (
        "counts-lines",
        "rlineto of 13",
        Here::Box([-1.0, -1.0, 10922.0, 5460.0]),
    ),
    (
        "counts-curves",
        "hhcurveto of 1",
        Here::Box([-1.0, -1.0, 2.0, 2.0]),
    ),
    (
        "counts-curves",
        "vvcurveto of 1",
        Here::Box([-1.0, -1.0, 2.0, 2.0]),
    ),
    (
        "counts-turns",
        "hvcurveto of 1",
        Here::Box([-1.0, -1.0, 4.0, 0.0]),
    ),
    (
        "counts-turns",
        "vhcurveto of 1",
        Here::Box([-1.0, -1.0, 2.0, 2.0]),
    ),
    (
        "counts-turns",
        "rcurveline of 0",
        Here::Box([-1.0, -1.0, 0.0, 0.0]),
    ),
    (
        "counts-turns",
        "rcurveline of 1",
        Here::Box([-1.0, -1.0, 2.0, 0.0]),
    ),
    (
        "counts-turns",
        "rcurveline of 6",
        Here::Box([-1.0, -1.0, 42.0, 84.0]),
    ),
    (
        "counts-turns",
        "rcurveline of 7",
        Here::Box([-1.0, -1.0, 170.0, 84.0]),
    ),
    (
        "counts-turns",
        "rcurveline of 12",
        Here::Box([-1.0, -1.0, 2730.0, 5460.0]),
    ),
    (
        "counts-turns",
        "rcurveline of 13",
        Here::Box([-1.0, -1.0, 10922.0, 5460.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 1",
        Here::Box([-1.0, -1.0, 0.0, 0.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 2",
        Here::Box([-1.0, -1.0, 0.0, 0.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 3",
        Here::Box([-1.0, -1.0, 0.0, 0.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 4",
        Here::Box([-1.0, -1.0, 0.0, 0.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 5",
        Here::Box([-1.0, -1.0, 0.0, 0.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 7",
        Here::Box([-1.0, -1.0, 2.0, 4.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 9",
        Here::Box([-1.0, -1.0, 10.0, 20.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 11",
        Here::Box([-1.0, -1.0, 42.0, 84.0]),
    ),
    (
        "counts-flexes",
        "rlinecurve of 13",
        Here::Box([-1.0, -1.0, 170.0, 340.0]),
    ),
    (
        "counts-flexes",
        "flex of 11",
        Here::Box([-1.0, -1.0, 2730.0, 1364.0]),
    ),
    (
        "counts-flexes",
        "hflex of 6",
        Here::Box([-1.0, -1.0, 118.0, 8.0]),
    ),
    (
        "counts-flexes",
        "hflex1 of 8",
        Here::Box([-1.0, -1.0, 234.0, 276.0]),
    ),
    (
        "counts-flexes",
        "flex1 of 10",
        Here::Box([-1.0, -1.0, 682.0, 1364.0]),
    ),
    (
        "counts-moves",
        "rmoveto of 0",
        Here::Box([0.0, 0.0, 2.0, 2.0]),
    ),
    (
        "counts-moves",
        "rmoveto of 1",
        Here::Box([0.0, 0.0, 6.0, 6.0]),
    ),
    (
        "counts-moves",
        "hmoveto of 0",
        Here::Box([0.0, 0.0, 2.0, 2.0]),
    ),
    (
        "counts-moves",
        "vmoveto of 0",
        Here::Box([0.0, 0.0, 2.0, 2.0]),
    ),
];

/// The probes and glyphs cff-font's strict reading faults or refuses, each with what
/// it tells: a probe's own faults by no glyph, a glyph's the faults it's read past
/// with, or what refuses it.
const STRICT: &[(&str, &str, &str)] = &[
    ("path", "a line before any moveto", "NoMoveto"),
    ("path", "no endchar", "NoEnd"),
    ("path", "a line after endchar", "AfterEnd"),
    ("path", "endchar in a subroutine", "refused AfterEndingCall"),
    ("path", "a charstring of no byte", "NoEnd"),
    (
        "arguments",
        "rlineto of five",
        "refused Arguments { operator: Rlineto, count: 5 }",
    ),
    (
        "arguments",
        "rlineto of one",
        "refused Arguments { operator: Rlineto, count: 1 }",
    ),
    (
        "arguments",
        "a first rmoveto of one",
        "refused Arguments { operator: Rmoveto, count: 1 }",
    ),
    (
        "arguments",
        "a later rmoveto of three",
        "Arguments { operator: Rmoveto, count: 3 }",
    ),
    (
        "arguments",
        "a later hmoveto of two",
        "Arguments { operator: Hmoveto, count: 2 }",
    ),
    (
        "arguments",
        "a later rmoveto of none",
        "refused Arguments { operator: Rmoveto, count: 0 }",
    ),
    (
        "arguments",
        "rrcurveto of seven",
        "Arguments { operator: Rrcurveto, count: 7 }",
    ),
    (
        "arguments",
        "rrcurveto of five",
        "Arguments { operator: Rrcurveto, count: 5 }",
    ),
    (
        "arguments",
        "what rrcurveto leaves",
        "Arguments { operator: Rrcurveto, count: 7 }",
    ),
    (
        "arguments",
        "hhcurveto of six",
        "Arguments { operator: Hhcurveto, count: 6 }",
    ),
    (
        "arguments",
        "hhcurveto of seven",
        "Arguments { operator: Hhcurveto, count: 7 }",
    ),
    (
        "arguments",
        "hhcurveto of one",
        "refused Arguments { operator: Hhcurveto, count: 1 }",
    ),
    (
        "arguments",
        "hhcurveto of three",
        "Arguments { operator: Hhcurveto, count: 3 }",
    ),
    (
        "arguments",
        "hvcurveto of six",
        "Arguments { operator: Hvcurveto, count: 6 }",
    ),
    (
        "arguments",
        "hvcurveto of seven",
        "Arguments { operator: Hvcurveto, count: 7 }",
    ),
    (
        "arguments",
        "vhcurveto of seven",
        "Arguments { operator: Vhcurveto, count: 7 }",
    ),
    (
        "arguments",
        "rcurveline of six",
        "refused Arguments { operator: Rcurveline, count: 6 }",
    ),
    (
        "arguments",
        "rcurveline of two",
        "Arguments { operator: Rcurveline, count: 2 }",
    ),
    (
        "arguments",
        "rcurveline of nine",
        "Arguments { operator: Rcurveline, count: 9 }",
    ),
    (
        "arguments",
        "rlinecurve of six",
        "Arguments { operator: Rlinecurve, count: 6 }",
    ),
    (
        "arguments",
        "rlinecurve of nine",
        "refused Arguments { operator: Rlinecurve, count: 9 }",
    ),
    (
        "arguments",
        "flex of twelve",
        "Arguments { operator: Flex, count: 12 }",
    ),
    (
        "arguments",
        "flex of eleven",
        "refused Arguments { operator: Flex, count: 11 }",
    ),
    (
        "arguments",
        "hflex of eight",
        "Arguments { operator: Hflex, count: 8 }",
    ),
    (
        "arguments",
        "a later endchar of one",
        "Arguments { operator: Endchar, count: 1 }",
    ),
    (
        "arguments",
        "a later endchar of two",
        "refused Arguments { operator: Endchar, count: 2 }",
    ),
    (
        "arguments",
        "a later endchar of three",
        "refused Arguments { operator: Endchar, count: 3 }",
    ),
    (
        "widths",
        "the second stems of three",
        "Arguments { operator: Vstem, count: 3 }",
    ),
    (
        "widths",
        "stems of four then of three",
        "Arguments { operator: Vstem, count: 3 }",
    ),
    (
        "widths",
        "a second width",
        "Arguments { operator: Rmoveto, count: 3 }",
    ),
    (
        "widths",
        "rmoveto of four",
        "Arguments { operator: Rmoveto, count: 4 }",
    ),
    (
        "widths",
        "rmoveto of five",
        "Arguments { operator: Rmoveto, count: 4 }",
    ),
    (
        "widths",
        "hmoveto of three",
        "Arguments { operator: Hmoveto, count: 3 }",
    ),
    (
        "widths",
        "vmoveto of three",
        "Arguments { operator: Vmoveto, count: 3 }",
    ),
    (
        "widths",
        "a first endchar of two",
        "refused Arguments { operator: Endchar, count: 2 }",
    ),
    (
        "widths",
        "a first endchar of three",
        "refused Arguments { operator: Endchar, count: 3 }",
    ),
    (
        "widths",
        "a first rlineto of three",
        "refused Arguments { operator: Rlineto, count: 3 }",
    ),
    (
        "widths",
        "hstem of one",
        "Arguments { operator: Hstem, count: 0 }",
    ),
    ("stack", "49 arguments", "refused StackOverflow"),
    ("stack", "a 49th dropped at once", "refused StackOverflow"),
    ("stack", "dup of the 48th", "refused StackOverflow"),
    (
        "stack",
        "drop of none",
        "refused StackUnderflow { operator: Drop }",
    ),
    (
        "stack",
        "add of one",
        "refused StackUnderflow { operator: Add }",
    ),
    (
        "stack",
        "rlineto of none",
        "Arguments { operator: Rlineto, count: 0 }",
    ),
    (
        "stack",
        "a first rmoveto of none",
        "refused Arguments { operator: Rmoveto, count: 0 }",
    ),
    (
        "stack",
        "callsubr of none",
        "refused StackUnderflow { operator: Callsubr }",
    ),
    (
        "stack",
        "index past the stack",
        "refused OutOfRange { operator: Index }",
    ),
    (
        "stack",
        "roll of more than the stack",
        "refused OutOfRange { operator: Roll }",
    ),
    (
        "stack",
        "roll of fewer than none",
        "refused OutOfRange { operator: Roll }",
    ),
    ("numbers", "div by 0", "DivideByZero"),
    ("numbers", "div of less than 0 by 0", "DivideByZero"),
    ("numbers", "div of 0 by 0", "DivideByZero"),
    ("numbers", "random", "refused Random"),
    ("numbers", "random against 1", "refused Random"),
    ("numbers", "get before put", "TransientUnset"),
    (
        "numbers",
        "put and get at 32",
        "refused TransientIndex { index: 32 }",
    ),
    (
        "numbers",
        "get at -1",
        "refused TransientIndex { index: -1 }",
    ),
    ("numbers", "sqrt of -900", "NegativeSqrt"),
    (
        "subrs",
        "an index past the subroutines",
        "refused NoSuchSubr { number: 5 }",
    ),
    (
        "subrs",
        "an index below 0",
        "refused NoSuchSubr { number: -108 }",
    ),
    (
        "subrs",
        "a global index past the subroutines",
        "refused NoSuchSubr { number: 5 }",
    ),
    (
        "subrs",
        "an index computed",
        "refused ComputedSubr { by: Some(Add) }",
    ),
    (
        "subrs",
        "a global index computed",
        "refused ComputedSubr { by: Some(Add) }",
    ),
    (
        "subrs",
        "an index duplicated",
        "refused ComputedSubr { by: Some(Drop) }",
    ),
    (
        "subrs",
        "an index put and got",
        "refused ComputedSubr { by: Some(Get) }",
    ),
    ("subrs", "index 0 and a quarter", "refused FractionalSubr"),
    ("subrs", "index 0 and a half", "refused FractionalSubr"),
    (
        "subrs",
        "index 0 and three quarters",
        "refused FractionalSubr",
    ),
    ("subrs", "return in the glyph", "refused ReturnInGlyph"),
    ("subrs", "a subroutine with no return", "NoEnd"),
    (
        "subrs",
        "no endchar after a subroutine with no return",
        "NoEnd",
    ),
    ("subrs", "a subroutine that calls itself", "refused TooDeep"),
    (
        "subrs",
        "div by 0 for an index",
        "refused ComputedSubr { by: Some(Div) }",
    ),
    (
        "subrs",
        "get before put for an index",
        "refused ComputedSubr { by: Some(Get) }",
    ),
    (
        "subrs",
        "sqrt of -900 for an index",
        "refused ComputedSubr { by: Some(Sqrt) }",
    ),
    (
        "no-subrs",
        "callsubr with no Subrs",
        "refused NoSuchSubr { number: -107 }",
    ),
    (
        "no-subrs",
        "callgsubr with no global subroutine",
        "refused NoSuchSubr { number: -107 }",
    ),
    ("nesting", "11 deep", "refused TooDeep"),
    ("nesting", "16 deep", "refused TooDeep"),
    ("nesting", "17 deep", "refused TooDeep"),
    (
        "bias",
        "past the last of 1,240",
        "refused NoSuchSubr { number: 109 }",
    ),
    ("hints", "eight stems' mask", "NoMoveto"),
    ("hints", "eight stems and five implied", "MaskBits NoMoveto"),
    ("hints", "a mask's bits past its stems", "MaskBits"),
    ("hints", "a hintmask with no stems", "MaskWithoutStems"),
    ("hints", "a cntrmask with no stems", "MaskWithoutStems"),
    ("hints", "a mask cut by the end", "refused Truncated"),
    (
        "hints",
        "a mask cut by a subroutine's end",
        "refused Truncated",
    ),
    ("hints", "97 stems", "refused TooManyStems { stems: 97 }"),
    (
        "hints",
        "97 stems, the last implied",
        "refused TooManyStems { stems: 97 }",
    ),
    (
        "hints",
        "97 stems and no mask",
        "refused TooManyStems { stems: 97 }",
    ),
    (
        "hints",
        "a later hstemhm of fifteen",
        "Arguments { operator: Hstemhm, count: 15 } NoMoveto",
    ),
    (
        "hints",
        "fifteen implied by a mask",
        "Arguments { operator: Hintmask, count: 15 } NoMoveto",
    ),
    (
        "hints",
        "a stem after the moveto",
        "refused HintOrder { operator: Hstemhm }",
    ),
    (
        "hints",
        "a vstem after the moveto",
        "refused HintOrder { operator: Vstemhm }",
    ),
    (
        "hints",
        "stems after a moveto alone",
        "refused HintOrder { operator: Hstemhm }",
    ),
    (
        "hints",
        "a stem after a hintmask",
        "refused HintOrder { operator: Hstemhm }",
    ),
    (
        "hints",
        "a stem after a cntrmask",
        "HintOrder { operator: Hstemhm } MaskBits NoMoveto",
    ),
    (
        "hints",
        "what a late stem's operator leaves",
        "refused HintOrder { operator: Hstemhm }",
    ),
    (
        "hints",
        "two numbers before a hintmask after the moveto",
        "refused HintOrder { operator: Hintmask }",
    ),
    (
        "hints",
        "two numbers before a cntrmask after the moveto",
        "refused HintOrder { operator: Cntrmask }",
    ),
    (
        "hints",
        "one number before a hintmask after the moveto",
        "HintOrder { operator: Hintmask } Arguments { operator: Hintmask, count: 1 }",
    ),
    (
        "hints",
        "two numbers before a second hintmask",
        "refused HintOrder { operator: Hintmask }",
    ),
    (
        "hints",
        "two numbers before a hintmask after a cntrmask",
        "HintOrder { operator: Hintmask } MaskBits NoMoveto",
    ),
    (
        "hints",
        "two numbers before a mask and no stems",
        "refused HintOrder { operator: Hintmask }",
    ),
    (
        "reserved",
        "operator 0",
        "refused Reserved { escaped: false, code: 0 }",
    ),
    (
        "reserved",
        "operator 2",
        "refused Reserved { escaped: false, code: 2 }",
    ),
    (
        "reserved",
        "operator 9",
        "refused Reserved { escaped: false, code: 9 }",
    ),
    (
        "reserved",
        "operator 13",
        "refused Reserved { escaped: false, code: 13 }",
    ),
    (
        "reserved",
        "operator 15",
        "refused Reserved { escaped: false, code: 15 }",
    ),
    (
        "reserved",
        "operator 16",
        "refused Reserved { escaped: false, code: 16 }",
    ),
    (
        "reserved",
        "operator 17",
        "refused Reserved { escaped: false, code: 17 }",
    ),
    (
        "reserved",
        "operator 12 1",
        "refused Reserved { escaped: true, code: 1 }",
    ),
    (
        "reserved",
        "operator 12 2",
        "refused Reserved { escaped: true, code: 2 }",
    ),
    (
        "reserved",
        "operator 12 6",
        "refused Reserved { escaped: true, code: 6 }",
    ),
    (
        "reserved",
        "operator 12 7",
        "refused Reserved { escaped: true, code: 7 }",
    ),
    (
        "reserved",
        "operator 12 8",
        "refused Reserved { escaped: true, code: 8 }",
    ),
    (
        "reserved",
        "operator 12 13",
        "refused Reserved { escaped: true, code: 13 }",
    ),
    (
        "reserved",
        "operator 12 16",
        "refused Reserved { escaped: true, code: 16 }",
    ),
    (
        "reserved",
        "operator 12 17",
        "refused Reserved { escaped: true, code: 17 }",
    ),
    (
        "reserved",
        "operator 12 19",
        "refused Reserved { escaped: true, code: 19 }",
    ),
    (
        "reserved",
        "operator 12 25",
        "refused Reserved { escaped: true, code: 25 }",
    ),
    (
        "reserved",
        "operator 12 31",
        "refused Reserved { escaped: true, code: 31 }",
    ),
    (
        "reserved",
        "operator 12 32",
        "refused Reserved { escaped: true, code: 32 }",
    ),
    (
        "reserved",
        "operator 12 33",
        "refused Reserved { escaped: true, code: 33 }",
    ),
    (
        "reserved",
        "operator 12 38",
        "refused Reserved { escaped: true, code: 38 }",
    ),
    (
        "reserved",
        "operator 12 255",
        "refused Reserved { escaped: true, code: 255 }",
    ),
    (
        "seac",
        "a glyph of one stem, a mask of two bytes",
        "AfterEnd",
    ),
    (
        "seac",
        "an accent the font has no glyph for",
        "refused SeacGlyph { sid: Sid(131) }",
    ),
    (
        "seac",
        "an accent of code 0",
        "refused SeacCode { code: Fixed(0) }",
    ),
    (
        "seac",
        "endchar of six",
        "Arguments { operator: Endchar, count: 6 }",
    ),
    (
        "seac",
        "endchar of seven",
        "Arguments { operator: Endchar, count: 6 }",
    ),
    (
        "seac",
        "a code and a half",
        "refused SeacCode { code: Fixed(4292608) }",
    ),
    ("matrix-five", "", "Operands(FontMatrix)"),
    ("matrix-seven", "", "Operands(FontMatrix)"),
    ("matrix-twice", "", "Repeated(FontMatrix)"),
    ("bbox-three", "", "Operands(FontBBox)"),
    ("bbox-five", "", "Operands(FontBBox)"),
    (
        "counts-lines",
        "rlineto of 0",
        "Arguments { operator: Rlineto, count: 0 }",
    ),
    (
        "counts-lines",
        "rlineto of 1",
        "refused Arguments { operator: Rlineto, count: 1 }",
    ),
    (
        "counts-lines",
        "rlineto of 3",
        "refused Arguments { operator: Rlineto, count: 3 }",
    ),
    (
        "counts-lines",
        "rlineto of 5",
        "refused Arguments { operator: Rlineto, count: 5 }",
    ),
    (
        "counts-lines",
        "rlineto of 7",
        "refused Arguments { operator: Rlineto, count: 7 }",
    ),
    (
        "counts-lines",
        "rlineto of 9",
        "refused Arguments { operator: Rlineto, count: 9 }",
    ),
    (
        "counts-lines",
        "rlineto of 11",
        "refused Arguments { operator: Rlineto, count: 11 }",
    ),
    (
        "counts-lines",
        "rlineto of 13",
        "refused Arguments { operator: Rlineto, count: 13 }",
    ),
    (
        "counts-lines",
        "hlineto of 0",
        "Arguments { operator: Hlineto, count: 0 }",
    ),
    (
        "counts-lines",
        "vlineto of 0",
        "Arguments { operator: Vlineto, count: 0 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 0",
        "Arguments { operator: Rrcurveto, count: 0 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 1",
        "Arguments { operator: Rrcurveto, count: 1 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 2",
        "Arguments { operator: Rrcurveto, count: 2 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 3",
        "Arguments { operator: Rrcurveto, count: 3 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 4",
        "Arguments { operator: Rrcurveto, count: 4 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 5",
        "Arguments { operator: Rrcurveto, count: 5 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 7",
        "Arguments { operator: Rrcurveto, count: 7 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 8",
        "Arguments { operator: Rrcurveto, count: 8 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 9",
        "Arguments { operator: Rrcurveto, count: 9 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 10",
        "Arguments { operator: Rrcurveto, count: 10 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 11",
        "Arguments { operator: Rrcurveto, count: 11 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 13",
        "Arguments { operator: Rrcurveto, count: 13 }",
    ),
    (
        "counts-curves",
        "rrcurveto of 14",
        "Arguments { operator: Rrcurveto, count: 14 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 0",
        "Arguments { operator: Hhcurveto, count: 0 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 1",
        "refused Arguments { operator: Hhcurveto, count: 1 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 2",
        "Arguments { operator: Hhcurveto, count: 2 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 3",
        "Arguments { operator: Hhcurveto, count: 3 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 6",
        "Arguments { operator: Hhcurveto, count: 6 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 7",
        "Arguments { operator: Hhcurveto, count: 7 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 10",
        "Arguments { operator: Hhcurveto, count: 10 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 11",
        "Arguments { operator: Hhcurveto, count: 11 }",
    ),
    (
        "counts-curves",
        "hhcurveto of 14",
        "Arguments { operator: Hhcurveto, count: 14 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 0",
        "Arguments { operator: Vvcurveto, count: 0 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 1",
        "refused Arguments { operator: Vvcurveto, count: 1 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 2",
        "Arguments { operator: Vvcurveto, count: 2 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 3",
        "Arguments { operator: Vvcurveto, count: 3 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 6",
        "Arguments { operator: Vvcurveto, count: 6 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 7",
        "Arguments { operator: Vvcurveto, count: 7 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 10",
        "Arguments { operator: Vvcurveto, count: 10 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 11",
        "Arguments { operator: Vvcurveto, count: 11 }",
    ),
    (
        "counts-curves",
        "vvcurveto of 14",
        "Arguments { operator: Vvcurveto, count: 14 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 0",
        "Arguments { operator: Hvcurveto, count: 0 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 1",
        "refused Arguments { operator: Hvcurveto, count: 1 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 2",
        "Arguments { operator: Hvcurveto, count: 2 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 3",
        "Arguments { operator: Hvcurveto, count: 3 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 6",
        "Arguments { operator: Hvcurveto, count: 6 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 7",
        "Arguments { operator: Hvcurveto, count: 7 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 10",
        "Arguments { operator: Hvcurveto, count: 10 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 11",
        "Arguments { operator: Hvcurveto, count: 11 }",
    ),
    (
        "counts-turns",
        "hvcurveto of 14",
        "Arguments { operator: Hvcurveto, count: 14 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 0",
        "Arguments { operator: Vhcurveto, count: 0 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 1",
        "refused Arguments { operator: Vhcurveto, count: 1 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 2",
        "Arguments { operator: Vhcurveto, count: 2 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 3",
        "Arguments { operator: Vhcurveto, count: 3 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 6",
        "Arguments { operator: Vhcurveto, count: 6 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 7",
        "Arguments { operator: Vhcurveto, count: 7 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 10",
        "Arguments { operator: Vhcurveto, count: 10 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 11",
        "Arguments { operator: Vhcurveto, count: 11 }",
    ),
    (
        "counts-turns",
        "vhcurveto of 14",
        "Arguments { operator: Vhcurveto, count: 14 }",
    ),
    (
        "counts-turns",
        "rcurveline of 0",
        "refused Arguments { operator: Rcurveline, count: 0 }",
    ),
    (
        "counts-turns",
        "rcurveline of 1",
        "refused Arguments { operator: Rcurveline, count: 1 }",
    ),
    (
        "counts-turns",
        "rcurveline of 2",
        "Arguments { operator: Rcurveline, count: 2 }",
    ),
    (
        "counts-turns",
        "rcurveline of 3",
        "Arguments { operator: Rcurveline, count: 3 }",
    ),
    (
        "counts-turns",
        "rcurveline of 4",
        "Arguments { operator: Rcurveline, count: 4 }",
    ),
    (
        "counts-turns",
        "rcurveline of 5",
        "Arguments { operator: Rcurveline, count: 5 }",
    ),
    (
        "counts-turns",
        "rcurveline of 6",
        "refused Arguments { operator: Rcurveline, count: 6 }",
    ),
    (
        "counts-turns",
        "rcurveline of 7",
        "refused Arguments { operator: Rcurveline, count: 7 }",
    ),
    (
        "counts-turns",
        "rcurveline of 9",
        "Arguments { operator: Rcurveline, count: 9 }",
    ),
    (
        "counts-turns",
        "rcurveline of 10",
        "Arguments { operator: Rcurveline, count: 10 }",
    ),
    (
        "counts-turns",
        "rcurveline of 11",
        "Arguments { operator: Rcurveline, count: 11 }",
    ),
    (
        "counts-turns",
        "rcurveline of 12",
        "refused Arguments { operator: Rcurveline, count: 12 }",
    ),
    (
        "counts-turns",
        "rcurveline of 13",
        "refused Arguments { operator: Rcurveline, count: 13 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 0",
        "Arguments { operator: Rlinecurve, count: 0 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 1",
        "refused Arguments { operator: Rlinecurve, count: 1 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 2",
        "refused Arguments { operator: Rlinecurve, count: 2 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 3",
        "refused Arguments { operator: Rlinecurve, count: 3 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 4",
        "refused Arguments { operator: Rlinecurve, count: 4 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 5",
        "refused Arguments { operator: Rlinecurve, count: 5 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 6",
        "Arguments { operator: Rlinecurve, count: 6 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 7",
        "refused Arguments { operator: Rlinecurve, count: 7 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 9",
        "refused Arguments { operator: Rlinecurve, count: 9 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 11",
        "refused Arguments { operator: Rlinecurve, count: 11 }",
    ),
    (
        "counts-flexes",
        "rlinecurve of 13",
        "refused Arguments { operator: Rlinecurve, count: 13 }",
    ),
    (
        "counts-flexes",
        "flex of 11",
        "refused Arguments { operator: Flex, count: 11 }",
    ),
    (
        "counts-flexes",
        "flex of 12",
        "Arguments { operator: Flex, count: 12 }",
    ),
    (
        "counts-flexes",
        "flex of 14",
        "Arguments { operator: Flex, count: 14 }",
    ),
    (
        "counts-flexes",
        "hflex of 6",
        "refused Arguments { operator: Hflex, count: 6 }",
    ),
    (
        "counts-flexes",
        "hflex of 8",
        "Arguments { operator: Hflex, count: 8 }",
    ),
    (
        "counts-flexes",
        "hflex of 9",
        "Arguments { operator: Hflex, count: 9 }",
    ),
    (
        "counts-flexes",
        "hflex1 of 8",
        "refused Arguments { operator: Hflex1, count: 8 }",
    ),
    (
        "counts-flexes",
        "hflex1 of 10",
        "Arguments { operator: Hflex1, count: 10 }",
    ),
    (
        "counts-flexes",
        "hflex1 of 11",
        "Arguments { operator: Hflex1, count: 11 }",
    ),
    (
        "counts-flexes",
        "flex1 of 10",
        "refused Arguments { operator: Flex1, count: 10 }",
    ),
    (
        "counts-flexes",
        "flex1 of 12",
        "Arguments { operator: Flex1, count: 12 }",
    ),
    (
        "counts-flexes",
        "flex1 of 13",
        "Arguments { operator: Flex1, count: 13 }",
    ),
    (
        "counts-moves",
        "rmoveto of 0",
        "refused Arguments { operator: Rmoveto, count: 0 }",
    ),
    (
        "counts-moves",
        "rmoveto of 1",
        "refused Arguments { operator: Rmoveto, count: 1 }",
    ),
    (
        "counts-moves",
        "rmoveto of 3",
        "Arguments { operator: Rmoveto, count: 3 }",
    ),
    (
        "counts-moves",
        "rmoveto of 4",
        "Arguments { operator: Rmoveto, count: 4 }",
    ),
    (
        "counts-moves",
        "rmoveto of 5",
        "Arguments { operator: Rmoveto, count: 5 }",
    ),
    (
        "counts-moves",
        "rmoveto of 6",
        "Arguments { operator: Rmoveto, count: 6 }",
    ),
    (
        "counts-moves",
        "hmoveto of 0",
        "refused Arguments { operator: Hmoveto, count: 0 }",
    ),
    (
        "counts-moves",
        "hmoveto of 2",
        "Arguments { operator: Hmoveto, count: 2 }",
    ),
    (
        "counts-moves",
        "hmoveto of 3",
        "Arguments { operator: Hmoveto, count: 3 }",
    ),
    (
        "counts-moves",
        "hmoveto of 4",
        "Arguments { operator: Hmoveto, count: 4 }",
    ),
    (
        "counts-moves",
        "hmoveto of 5",
        "Arguments { operator: Hmoveto, count: 5 }",
    ),
    (
        "counts-moves",
        "hmoveto of 6",
        "Arguments { operator: Hmoveto, count: 6 }",
    ),
    (
        "counts-moves",
        "vmoveto of 0",
        "refused Arguments { operator: Vmoveto, count: 0 }",
    ),
    (
        "counts-moves",
        "vmoveto of 2",
        "Arguments { operator: Vmoveto, count: 2 }",
    ),
    (
        "counts-moves",
        "vmoveto of 3",
        "Arguments { operator: Vmoveto, count: 3 }",
    ),
    (
        "counts-moves",
        "vmoveto of 4",
        "Arguments { operator: Vmoveto, count: 4 }",
    ),
    (
        "counts-moves",
        "vmoveto of 5",
        "Arguments { operator: Vmoveto, count: 5 }",
    ),
    (
        "counts-moves",
        "vmoveto of 6",
        "Arguments { operator: Vmoveto, count: 6 }",
    ),
    (
        "length-65536",
        "a charstring of 65,536 bytes",
        "refused TooLong { bytes: 65536 }",
    ),
    (
        "seac-cid",
        "their accented character in the first",
        "refused SeacInCidFont",
    ),
    ("fdarray-only", "", "Misplaced(FdArray) Misplaced(FdSelect)"),
];

/// A glyph this crate draws otherwise than PDFium, by its case (the probe, and the
/// suffix of a CIDFont's) and what it's of: what is drawn here.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Here {
    /// This box, as [`Font::char_box`] gives it.
    Box([f32; 4]),
    /// No box known.
    Unknown,
    /// The program is read, where PDFium loads none.
    Read,
}

/// A glyph of a case with its readings, PDFium's first: one row of a table.
#[derive(Debug)]
struct Asked {
    /// The case, `program-cff-draw-` aside: the probe, and a suffix.
    case: String,
    probe: &'static str,
    glyph: String,
    /// Where it is among the case's characters, and the code that draws it.
    place: usize,
    code: u32,
    /// Whether the case is a CIDFont's, has no `/Widths`, or asks only whether the
    /// program loaded.
    keyed: bool,
    wide: bool,
    unloaded: bool,
    /// Each reading: what it's called, what it draws and the advance it gives, 500
    /// where the case gives the widths.
    readings: Vec<(&'static str, Seen, i32)>,
}

/// Every row of every table.
fn asked() -> Vec<Asked> {
    let probes = draw_probes();
    let place = |probe: &str, glyph: &str| -> usize {
        let found = probes.iter().find(|p| p.name == probe);
        let found = found.unwrap_or_else(|| panic!("{probe}: no such probe"));
        let place = found.glyphs.iter().position(|g| g == glyph);
        place.unwrap_or_else(|| panic!("{probe}: no glyph {glyph}"))
    };
    let row = |probe: &'static str, glyph: &str, readings: Vec<(&'static str, Seen, i32)>| {
        let place = place(probe, glyph);
        Asked {
            case: probe.to_string(),
            probe,
            glyph: glyph.to_string(),
            place,
            code: draw_code(place).into(),
            keyed: false,
            wide: false,
            unloaded: false,
            readings,
        }
    };
    let given = |readings: &[(&'static str, Seen)]| -> Vec<(&'static str, Seen, i32)> {
        readings
            .iter()
            .map(|&(name, seen)| (name, seen, 500))
            .collect()
    };
    let mut out = Vec::new();
    out.extend(
        BOXED
            .iter()
            .map(|&(probe, glyph, r)| row(probe, glyph, given(r))),
    );
    out.extend(WIDE.iter().map(|&(probe, glyph, r)| Asked {
        wide: true,
        ..row(probe, glyph, r.to_vec())
    }));
    out.extend(UNLOADED.iter().map(|&(probe, glyph, r)| Asked {
        unloaded: true,
        ..row(probe, glyph, given(r))
    }));
    out.extend(KEYED.iter().map(|&(probe, suffix, cid, glyph, r)| Asked {
        case: format!("{probe}{suffix}"),
        code: cid,
        keyed: true,
        ..row(probe, glyph, given(r))
    }));
    // A count's glyph: what PDFium draws of it alone, which its arguments tell.
    let sum = |arguments: u16, first: u32| -> i32 {
        (0..16)
            .filter(|bit| arguments >> bit & 1 == 1)
            .map(|bit| 1 << (bit + first))
            .sum()
    };
    for (rows, moves) in [(COUNTS, false), (MOVES, true)] {
        for &(probe, operator, counts) in rows {
            for &(count, drawn) in counts {
                let seen = match (drawn, moves) {
                    (Fails, _) => F,
                    (Drawn(x, y), false) => B([-2, -2, sum(x, 1), sum(y, 1)]),
                    (Drawn(x, y), true) => B([0, 0, 2 + sum(x, 2), 2 + sum(y, 2)]),
                };
                let glyph = format!("{operator} of {count}");
                out.push(row(probe, &glyph, vec![("as PDFium draws it", seen, 500)]));
            }
        }
    }
    out
}

/// The box PDFium has for a glyph a reading draws, in glyph units, in a simple font or
/// a CIDFont's: its points' box, a side below 0 a unit nearer it, a CIDFont's top
/// raised by a 64th; -1 on every side for a simple font's glyph that fails, and 0 for
/// one of no point and for a CIDFont's that fails. None where the program doesn't
/// load.
fn glyph_box(seen: Seen, keyed: bool) -> Option<[i32; 4]> {
    match (seen, keyed) {
        (Seen::NoProgram, _) => None,
        (Seen::Empty, _) | (Seen::Fails, true) => Some([0; 4]),
        (Seen::Fails, false) => Some([-1; 4]),
        (Seen::Box(sides), _) => {
            let [x0, y0, x1, y1] = sides.map(|v| if v < 0 { v + 1 } else { v });
            Some([x0, y0, x1, if keyed { y1 + y1 / 64 } else { y1 }])
        }
    }
}

/// A glyph's box as a text page gives its character's: one of no height a unit high,
/// and one of no width its advance wide.
fn page_box([x0, y0, x1, y1]: [i32; 4], advance: i32) -> [i32; 4] {
    let top = if y1 == y0 { y0 + 1 } else { y1 };
    let right = if x1 == x0 { x0 + advance } else { x1 };
    [x0, y0, right, top]
}

/// What a text page shows of a reading: its character's box and its advance, or that
/// no program loaded.
fn shown(&(_, seen, advance): &(&'static str, Seen, i32), keyed: bool) -> Option<([i32; 4], i32)> {
    glyph_box(seen, keyed).map(|sides| (page_box(sides, advance), advance))
}

/// Every glyph of every probe is tabled, and each glyph's readings draw what a text
/// page tells apart: a probe gives no answer its readings share. A count's glyph is
/// given arguments of distinct powers of two, so any two ways of drawing by them
/// differ; what PDFium drew by is some of them, none both across and up.
#[test]
fn each_probe_tells_its_readings_apart() {
    let asked = asked();
    let tabled: BTreeSet<(&str, &str)> = asked.iter().map(|a| (a.probe, &a.glyph[..])).collect();
    for probe in draw_probes() {
        for glyph in &probe.glyphs {
            assert!(
                tabled.contains(&(&probe.name[..], &glyph[..])),
                "{}: {glyph} isn't tabled",
                probe.name
            );
        }
    }
    let counted: BTreeSet<&str> = COUNTS.iter().chain(MOVES).map(|row| row.0).collect();
    for row in asked.iter().filter(|a| !counted.contains(a.probe)) {
        assert!(
            row.readings.len() >= 2,
            "{} / {}: one reading",
            row.case,
            row.glyph
        );
        for (at, reading) in row.readings.iter().enumerate() {
            for other in &row.readings[..at] {
                let (a, b) = (shown(reading, row.keyed), shown(other, row.keyed));
                let alike = match row.wide {
                    true => a == b,
                    false => a.map(|s| s.0) == b.map(|s| s.0),
                };
                assert!(
                    !alike,
                    "{} / {}: {} and {} draw alike",
                    row.case, row.glyph, other.0, reading.0
                );
            }
        }
    }
    let operators = draw_counts()
        .into_iter()
        .flat_map(|(_, operators)| operators);
    let operators: Vec<_> = operators.chain(draw_moves()).collect();
    assert_eq!(operators.len(), COUNTS.len() + MOVES.len());
    for (&(_, operator, counts), (built, built_counts)) in
        COUNTS.iter().chain(MOVES).zip(&operators)
    {
        assert_eq!(operator, *built);
        assert!(
            counts.iter().map(|c| c.0).eq(built_counts.iter().copied()),
            "{operator}"
        );
        for &(count, drawn) in counts {
            if let Drawn(across, up) = drawn {
                assert_eq!(across & up, 0, "{operator} of {count}");
                assert_eq!((across | up) >> count, 0, "{operator} of {count}");
            }
        }
    }
}

/// PDFium's recorded answer for a case: each character's place across, its box where
/// the case asks for boxes, and whether the program was embedded where it asks for
/// that.
type Recorded = (Vec<(f64, Option<[f64; 4]>)>, Option<bool>);

/// PDFium's recorded answer for each case of a probe, by the case's name. None where
/// no answers are recorded here (a package holds none).
fn recorded() -> Option<BTreeMap<String, Recorded>> {
    let folder = programs_folder().parent()?.to_path_buf();
    let text = std::fs::read_to_string(folder.join("chromium-8152.txt")).ok()?;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some((name, answer)) = line.split_once('\t') else {
            continue;
        };
        let Some(case) = name.strip_prefix("program-cff-draw-") else {
            continue;
        };
        let (mut characters, mut embedded) = (Vec::new(), None);
        for character in answer.split(" ; ") {
            let words: Vec<&str> = character.split(' ').collect();
            if words[0] == "embedded" {
                embedded = Some(words[1] == "1");
                continue;
            }
            let number = |word: &str| word.parse::<f64>().expect("a number");
            let sides = words
                .iter()
                .position(|w| *w == "box")
                .map(|at| [1, 2, 3, 4].map(|side| number(words[at + side])));
            characters.push((number(words[1]), sides));
        }
        out.insert(case.to_string(), (characters, embedded));
    }
    Some(out)
}

/// Each table's first reading of a glyph is what PDFium recorded of it: its box, its
/// advance where the case gives no widths, and no program where the table says none
/// loads. And every recorded case of a probe is tabled.
#[test]
fn pdfium_draws_each_glyph_as_its_first_reading() {
    let Some(recorded) = recorded() else {
        return;
    };
    let asked = asked();
    let cases: BTreeSet<&str> = asked.iter().map(|a| &a.case[..]).collect();
    assert!(
        recorded.keys().map(|k| &k[..]).eq(cases.iter().copied()),
        "the cases recorded and tabled"
    );
    let mut wrong = Vec::new();
    for row in &asked {
        let (characters, embedded) = &recorded[&row.case];
        let said = shown(&row.readings[0], row.keyed);
        if row.unloaded {
            if said.is_some() || *embedded != Some(false) {
                wrong.push(format!(
                    "{} / {}: embedded {embedded:?}",
                    row.case, row.glyph
                ));
            }
            continue;
        }
        let (at, sides) = characters[row.place];
        let advance = characters[row.place + 1].0 - at;
        let said = said.map(|(sides, advance)| (sides.map(f64::from), f64::from(advance)));
        let same = match (said, sides) {
            (Some((said, advances)), Some(sides)) => {
                said == sides && (!row.wide || advances == advance)
            }
            _ => false,
        };
        if !same {
            wrong.push(format!(
                "{} / {}: PDFium {sides:?} by {advance}, the table {said:?}",
                row.case, row.glyph
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A font embedding `program` as its `/FontFile3`, as the oracle's cases build one: a
/// symbolic Type 1 font with no `/Encoding`, or a Type 0 font over a CIDFontType0 by
/// Identity-H.
fn read_as(program: &[u8], keyed: bool) -> Font {
    let (stream, descriptor, descendant) = (
        ObjectId::new(1, 0),
        ObjectId::new(2, 0),
        ObjectId::new(3, 0),
    );
    let mut objects = BTreeMap::from([
        (
            stream,
            Object::from(Stream::new(dict! {}, program.to_vec())),
        ),
        (
            descriptor,
            Object::from(dict! {
                "Type" => Object::name("FontDescriptor"), "FontName" => Object::name("Probe"),
                "Flags" => 4, "ItalicAngle" => 0, "Ascent" => 800, "Descent" => -200,
                "CapHeight" => 700, "StemV" => 80, "FontFile3" => stream,
                "FontBBox" => [0, -200, 700, 800].map(Object::from).to_vec(),
            }),
        ),
    ]);
    let font: Dict = match keyed {
        true => {
            objects.insert(
                descendant,
                Object::from(dict! {
                    "Type" => Object::name("Font"), "Subtype" => Object::name("CIDFontType0"),
                    "BaseFont" => Object::name("Probe"), "FontDescriptor" => descriptor,
                    "DW" => 500,
                }),
            );
            dict! {
                "Type" => Object::name("Font"), "Subtype" => Object::name("Type0"),
                "BaseFont" => Object::name("Probe"), "Encoding" => Object::name("Identity-H"),
                "DescendantFonts" => vec![Object::from(descendant)],
            }
        }
        false => dict! {
            "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("Probe"), "FirstChar" => 0, "LastChar" => 255,
            "Widths" => vec![Object::from(500); 256], "FontDescriptor" => descriptor,
        },
    };
    let streams = WithStreams::new(&objects, |id, _| {
        let data = objects.get(&id).and_then(Object::as_stream);
        let data = data
            .and_then(|stream| stream.data.bytes())
            .map(<[u8]>::to_vec);
        data.ok_or_else(|| Unreadable::new(id, Why::Damaged, "no such stream"))
    });
    Font::read(
        streams,
        &font,
        Rules::Pdfium,
        &mut Budget::default(),
        &mut (),
    )
    .expect("a probe's font reads")
}

/// Each glyph is drawn here as PDFium draws it, by its box, but those of
/// [`OTHERWISE`], each of which is drawn as it says: a glyph taken off that list is
/// one this crate has come to draw as PDFium does.
#[test]
fn each_glyph_draws_here_as_pdfium_draws_it_or_as_listed() {
    let programs: BTreeMap<String, Vec<u8>> = draw_probes()
        .into_iter()
        .map(|p| (p.name, p.program))
        .collect();
    let mut fonts: BTreeMap<(&str, bool), Font> = BTreeMap::new();
    let listed: BTreeMap<(&str, &str), Here> = OTHERWISE
        .iter()
        .map(|&(case, glyph, here)| ((case, glyph), here))
        .collect();
    assert_eq!(listed.len(), OTHERWISE.len(), "a glyph listed twice");
    let asked = asked();
    let (mut wrong, mut met) = (Vec::new(), BTreeSet::new());
    for row in &asked {
        let font = fonts
            .entry((row.probe, row.keyed))
            .or_insert_with(|| read_as(&programs[row.probe], row.keyed));
        let pdfium = glyph_box(row.readings[0].1, row.keyed);
        let here = match (font.program() == FontProgram::Read, font.char_box(row.code)) {
            (true, _) if pdfium.is_none() => Some(Here::Read),
            (true, Some(GlyphBox { x0, y0, x1, y1 })) => {
                let sides = [x0, y0, x1, y1];
                (pdfium.map(|p| p.map(|v| v as f32)) != Some(sides)).then_some(Here::Box(sides))
            }
            (false, _) if pdfium.is_none() => None,
            _ => Some(Here::Unknown),
        };
        let key = (&row.case[..], &row.glyph[..]);
        met.insert(key);
        if here != listed.get(&key).copied() {
            let line = match here {
                Some(here) => format!("    ({:?}, {:?}, Here::{here:?}),", row.case, row.glyph),
                None => format!(
                    "{} / {}: drawn as PDFium draws it, and listed",
                    row.case, row.glyph
                ),
            };
            wrong.push(line);
        }
    }
    for key in listed.keys().filter(|key| !met.contains(*key)) {
        wrong.push(format!(
            "{} / {}: listed, and no glyph of a table",
            key.0, key.1
        ));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// What cff-font's strict reading (Technical Notes #5176 and #5177) tells of each
/// probe's first font: the error that stops it, or its faults; and of each of its
/// glyphs, by GID, the error that refuses its charstring, or the faults it's read
/// past with, each kind once.
fn analysed(program: &[u8], glyphs: usize) -> Vec<(usize, String)> {
    use cff_font::{Budget, Error, Fault, FontSet, Limits, Place};
    let said = |error: &Error| match error {
        Error::Malformed { place, why } => format!("Malformed {:?} {why:?}", place.structure),
        Error::Charstring { why, .. } => format!("refused {why:?}"),
        other => format!("{other:?}"),
    };
    let kinds = |faults: &[(Place, Fault)]| {
        let mut kinds: Vec<String> = Vec::new();
        for (_, fault) in faults {
            let kind = format!("{fault:?}");
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        kinds.join(" ")
    };
    let mut budget = Budget::new(Limits::DEFAULT);
    let mut faults: Vec<(Place, Fault)> = Vec::new();
    let font = FontSet::read(program, &mut budget, &mut faults)
        .and_then(|set| set.font(0, &mut budget, &mut faults));
    let font = match font {
        Ok(font) => font,
        Err(error) => return vec![(0, said(&error))],
    };
    let mut out = Vec::new();
    if !faults.is_empty() {
        out.push((0, kinds(&faults)));
    }
    for gid in 1..=glyphs {
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        match font.glyph(gid as u16, &mut budget, &mut faults) {
            Ok(_) if faults.is_empty() => {}
            Ok(_) => out.push((gid, kinds(&faults))),
            Err(error) => out.push((gid, said(&error))),
        }
    }
    font.release(&mut budget);
    out
}

/// cff-font's strict reading reads each probe, and each glyph of it, with no fault,
/// but those of [`STRICT`], each of which it reads past with the faults listed or
/// refuses as listed: where a probe departs from the Technical Notes, and what the
/// strict reading makes of it, beside what PDFium draws of it.
#[test]
fn the_strict_reading_tells_each_departure_as_listed() {
    let mut wrong = Vec::new();
    let mut met = 0;
    for probe in draw_probes() {
        for (gid, told) in analysed(&probe.program, probe.glyphs.len()) {
            let glyph = match gid {
                0 => "",
                gid => &probe.glyphs[gid - 1],
            };
            let listed = STRICT
                .iter()
                .find(|row| row.0 == probe.name && row.1 == glyph);
            met += 1;
            if listed.map(|row| row.2) != Some(&told[..]) {
                wrong.push(format!("    ({:?}, {glyph:?}, {told:?}),", probe.name));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    assert_eq!(met, STRICT.len(), "a glyph listed that reads with no fault");
}
