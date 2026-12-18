//! The reading as PDFium reads a font ([`Reading::Pdfium`]) held to
//! PDFium's own answers, case by case. Each case is in `tests/pdfium`
//! (`cases.tsv`, its files in `cases/`, written by `cases.py`): a PDF
//! whose page shows one string in a font whose program is one of
//! `programs/`, and beside it a `.show` saying how the font keys the
//! program, the codes it shows, and whether the font gives their advances;
//! with PDFium's answer for it recorded at the build `pdfium-oracle.lock`
//! pins (`chromium-N.txt`, by the pdfium-oracle tool, which its README
//! describes, `fonts-boxes` and `fonts-embedded`): each character's origin
//! and, where the case asks, its box from its origin, and whether the
//! font draws in its program.
//!
//! The test reads the `.show`, never the PDF, and plays the part of a
//! PDF reader around the program, by PDFium's rules, each named here:
//!
//! - **The program.** An OpenType font's (`OTTO`) CFF is its `CFF ` table;
//!   any other program is CFF data whole. Font 0 of it is read by
//!   [`Reading::Pdfium`] under the default [`Limits`]; where that refuses
//!   it, PDFium draws in no program of it. So does PDFium where the font's
//!   encoding is of format 0, has no codes and no supplements, and ends
//!   the program's file, which the crate leaves to a caller who has the
//!   file ([`Reading::Pdfium`]'s docs).
//! - **A code's glyph.** A symbolic font with no `/Encoding`
//!   (`symbolic`) draws a code by the program's encoding
//!   ([`Encoding::gid`](cff_font::Encoding::gid)), `.notdef` where it gives
//!   the code none and in a font with none, a CIDFont. A nonsymbolic one
//!   in WinAnsiEncoding (`winansi`) draws a code by its glyph name in that
//!   encoding: the first glyph of that name ([`Font::glyph_name`]),
//!   `.notdef` where none has it, and no glyph for a code the encoding names
//!   nothing. A Type 0 font by Identity-H (`cid`) draws a code as a CID: a
//!   bare CIDFont's glyph its charset gives the CID
//!   ([`Charset::cid_to_gid`](cff_font::Charset::cid_to_gid)), and the
//!   glyph of that number in a name-keyed font and in an OpenType font's
//!   CIDFont, as FreeType finds a glyph by CID only in a bare CIDFont. A
//!   glyph past the font's last is none.
//! - **A character's box**, in the page's units from its origin, held to
//!   PDFium's exactly: the points of the glyph's outline that a box of
//!   FreeType's is of (each subpath's first point where a line or a curve
//!   follows it, a curve's control points among them, but no line to the
//!   point the path is at, which FreeType leaves out) placed by
//!   [`Font::matrix`] at the font's size; each side in whole units as
//!   FreeType has a point, up to the next unit where within [`UP`] of it,
//!   else down; a CIDFont's top made a 64th higher, cut to whole units; 0
//!   on every side for a glyph of no point; then each side below 0 a unit
//!   nearer 0, as PDFium has a box. For a glyph PDFium draws nothing of
//!   ([`Error::Undrawn`]), or a code of no glyph, -1 on every side in a
//!   simple font and 0 in a CIDFont. Then as a text page gives it: one of
//!   no width its advance wide, and one of no height a unit high.
//! - **A character's advance**, where the font gives none (`widths own`):
//!   the glyph's width ([`Glyph::width`](cff_font::charstring::Glyph::width))
//!   in whole units ([`whole`]), as a point (width, 0) placed by the matrix,
//!   its offset too, as FreeType places an advance, at the font's size; 0
//!   for a glyph PDFium draws nothing of and for a code of no glyph; then
//!   one below 0 a unit nearer 0, as a box's side, and 65,536 more, as a
//!   simple font keeps its widths in 16 bits. Held to the step from the
//!   character's origin to the next's exactly. Where the font gives the
//!   advances (`widths 500`), they're the font's and not held.
//!
//! What PDFium's answer says of the PDF font alone, each character's text
//! and its loose box, isn't held.
//!
//! Each case either agrees in every part held, or is in `differ.tsv`, by
//! its name, with what the test found otherwise, as the test writes it,
//! and why: a rule of the PDF reader's that the test doesn't play, or
//! where this crate reads the program otherwise than PDFium. A row whose
//! case agrees fails, and so does one whose finding isn't the test's, so
//! the list changes only knowingly; the test prints each row as it should
//! be.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path as FilePath, PathBuf};

use cff_font::charstring::Width;
use cff_font::dict::Operator;
use cff_font::{Budget, EncodingFormat, Error, Font, FontSet, Limits, Path, Point, Reading};

/// How many cases the set has, so that one dropped from the generator
/// fails here.
const CASES: usize = 270;

/// How far a side may be below the unit FreeType takes it up to: 32
/// 65,536ths of a unit, or 31 below 0, as the probes
/// `program-cff-draw-numbers` pin (`32 65,536ths below a unit` drawn to the
/// unit, `33` down; `31 below 0` to the unit, `32` down).
const UP: [f64; 2] = [32.0 / 65_536.0, 31.0 / 65_536.0];

/// What a side or an advance placed by a matrix in `f64` may be off by,
/// far below a 65,536th.
const NOISE: f64 = 1e-7;

/// A glyph's width in whole units, as PDFium takes it: a Private DICT's
/// width, `defaultWidthX` or `nominalWidthX`, down to the unit, and a
/// charstring's delta to the nearest, a half up. As the probes
/// `program-cff-draw-widths`, `-widths-real` and `-widths-negative` pin:
/// a default of 300.75 steps 300 and of -300.5 steps 65,236 (-301 a unit
/// nearer 0); a nominal of 100.75 with a delta of 200.25 steps 300, and
/// with 200.5 steps 301; a nominal of -100.5 with a delta of 200 steps 99;
/// and a nominal of 100 with a delta of -150.5 steps 65,487 (-50 a unit
/// nearer 0).
fn whole(width: Width) -> f64 {
    match width {
        Width::Default(width) => width.to_f64().floor(),
        Width::Stated { nominal, delta } => {
            nominal.to_f64().floor() + (delta.to_f64() + 0.5).floor()
        }
    }
}

/// The set's folder.
fn set() -> PathBuf {
    FilePath::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium")
}

/// A file's lines that aren't comments, each cut at its tabs.
fn rows(path: &FilePath) -> Vec<Vec<String>> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (text.lines())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// The answers recorded at the pinned build: the set's one
/// `chromium-N.txt`, whatever the build, so that a set with no record, or
/// with two, fails here and says so.
fn recorded() -> BTreeMap<String, String> {
    let files: Vec<PathBuf> = (fs::read_dir(set()).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("chromium-") && name.ends_with(".txt")
        })
        .collect();
    assert_eq!(files.len(), 1, "one recorded answer file: {files:?}");
    (rows(&files[0]).into_iter())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect()
}

/// How a case's font keys its program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keyed {
    /// A symbolic Type 1 font with no `/Encoding`: by the program's
    /// encoding.
    Symbolic,
    /// A nonsymbolic Type 1 font in WinAnsiEncoding: by each code's glyph
    /// name.
    WinAnsi,
    /// A Type 0 font by Identity-H over a CIDFontType0: each code a CID.
    Cid,
}

/// A case's `.show`: what the test reads of it in place of its PDF.
#[derive(Debug)]
struct Show {
    /// The program's file in `programs/`.
    program: String,
    keyed: Keyed,
    /// Each code's advance where the font gives it; `None` where it gives
    /// none, and each is the program's.
    widths: Option<f64>,
    /// The font's size.
    size: f64,
    /// Where the string starts.
    origin: (f64, f64),
    /// The codes shown.
    codes: Vec<u16>,
    /// Of a [`Keyed::WinAnsi`] font, each code's glyph name, `None` where
    /// the encoding names none.
    names: Vec<Option<String>>,
}

/// The `.show` at `path`.
fn show(path: &FilePath) -> Show {
    let lines: BTreeMap<String, String> = (rows(path).into_iter())
        .map(|r| {
            assert_eq!(
                r.len(),
                2,
                "{}: a line of a word and its values",
                path.display()
            );
            (r[0].clone(), r[1].clone())
        })
        .collect();
    let line = |word: &str| -> &str {
        let line = lines.get(word);
        line.unwrap_or_else(|| panic!("{}: no {word}", path.display()))
    };
    let number = |word: &str| -> f64 { word.parse().expect("a number") };
    let keyed = match line("keyed") {
        "symbolic" => Keyed::Symbolic,
        "winansi" => Keyed::WinAnsi,
        "cid" => Keyed::Cid,
        other => panic!("{}: keyed {other}", path.display()),
    };
    let codes: Vec<u16> = (line("codes").split(' '))
        .map(|code| u16::from_str_radix(code, 16).expect("a code"))
        .collect();
    let names = match keyed {
        Keyed::WinAnsi => (line("names").split(' '))
            .map(|name| (name != "-").then(|| name.to_string()))
            .collect(),
        Keyed::Symbolic | Keyed::Cid => {
            assert!(!lines.contains_key("names"), "{}", path.display());
            Vec::new()
        }
    };
    assert!(keyed != Keyed::WinAnsi || names.len() == codes.len());
    let origin: Vec<f64> = line("origin").split(' ').map(number).collect();
    Show {
        program: line("program").to_string(),
        keyed,
        widths: match line("widths") {
            "own" => None,
            given => Some(number(given)),
        },
        size: number(line("size")),
        origin: (origin[0], origin[1]),
        codes,
        names,
    }
}

/// One character of PDFium's answer: its origin, from the case's origin,
/// and its box from its origin where the case asks for boxes.
#[derive(Debug)]
struct Character {
    x: f64,
    y: f64,
    sides: Option<[f64; 4]>,
}

/// PDFium's answer for a case: its characters, and whether the font draws
/// in its program where the case asks.
#[derive(Debug)]
struct Answer {
    characters: Vec<Character>,
    embedded: Option<bool>,
}

/// The answer a line of the record gives.
fn answer(line: &str) -> Answer {
    let (mut characters, mut embedded) = (Vec::new(), None);
    for part in line.split(" ; ") {
        let words: Vec<&str> = part.split(' ').collect();
        if words[0] == "embedded" {
            embedded = Some(words[1] == "1");
            continue;
        }
        let number = |word: &str| word.parse::<f64>().expect("a number");
        let sides = (words.iter().position(|w| *w == "box"))
            .map(|at| [1, 2, 3, 4].map(|side| number(words[at + side])));
        characters.push(Character {
            x: number(words[1]),
            y: number(words[2]),
            sides,
        });
    }
    Answer {
        characters,
        embedded,
    }
}

/// A program's CFF: an OpenType font's `CFF ` table, and the offset it
/// begins at in the program; else the program, at 0.
fn cff_of(program: &[u8]) -> (&[u8], usize) {
    if !program.starts_with(b"OTTO") {
        return (program, 0);
    }
    let word = |at: usize| usize::from(u16::from_be_bytes([program[at], program[at + 1]]));
    let long = |at: usize| u32::from_be_bytes(program[at..at + 4].try_into().unwrap()) as usize;
    let record = (0..word(4))
        .map(|t| 12 + 16 * t)
        .find(|&r| &program[r..r + 4] == b"CFF ")
        .expect("an OpenType font's CFF table");
    let (at, len) = (long(record + 8), long(record + 12));
    (&program[at..at + len], at)
}

/// A glyph's outline as the subpaths it's told, each its first point and
/// the points drawn after it: a line's end, and a curve's control points
/// and end; but not a line's that ends where the path is, as the probe
/// `program-cff-draw-path` pins (a line of no length leaves PDFium's box
/// as it was).
#[derive(Debug, Default)]
struct Subpaths(Vec<(Point, Vec<Point>)>);

impl Subpaths {
    /// The points FreeType's box of the glyph is of, as the probes pin: each
    /// subpath's, where anything is drawn after its first point (a moveto
    /// alone leaves PDFium's box as it was).
    fn boxed(&self) -> impl Iterator<Item = Point> + '_ {
        (self.0.iter())
            .filter(|(_, drawn)| !drawn.is_empty())
            .flat_map(|(first, drawn)| std::iter::once(*first).chain(drawn.iter().copied()))
    }

    /// The subpath being told, which a moveto began, as the crate's drawing
    /// begins every subpath.
    fn told(&mut self) -> &mut (Point, Vec<Point>) {
        self.0.last_mut().expect("a moveto begins every subpath")
    }
}

impl Path for Subpaths {
    fn move_to(&mut self, to: Point) {
        self.0.push((to, Vec::new()));
    }

    fn line_to(&mut self, to: Point) {
        let (first, drawn) = self.told();
        if *drawn.last().unwrap_or(first) != to {
            drawn.push(to);
        }
    }

    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        self.told().1.extend([c1, c2, to]);
    }

    fn close(&mut self) {}
}

/// An error as the findings say it: its variant, and where it's about a
/// structure or a charstring, what's wrong there, never an offset.
fn said(error: &Error) -> String {
    match error {
        Error::Malformed { place, why } => format!("Malformed {:?} {why:?}", place.structure),
        Error::Truncated { place } => format!("Truncated {:?}", place.structure),
        Error::NoGlyphs { place } => format!("NoGlyphs {:?}", place.structure),
        Error::NoFontDicts { place } => format!("NoFontDicts {:?}", place.structure),
        Error::Missing { operator } => format!("Missing {}", operator.name()),
        Error::Operands {
            place, operator, ..
        } => format!("Operands {:?} {operator:#06x}", place.structure),
        Error::CharsetShort { named, glyphs, .. } => format!("CharsetShort {named} of {glyphs}"),
        Error::Charstring { why, .. } => format!("Charstring {why:?}"),
        Error::Exhausted(exhausted) => format!("Exhausted {exhausted:?}"),
        other => format!("{other:?}"),
    }
}

/// Whether the font's encoding is of format 0, has no codes and no
/// supplements, and ends the program's file, `at` the offset its CFF
/// begins at in the program, `len` the program's length: so PDFium draws
/// in no program of it.
fn ends_the_file(font: &Font<'_>, at: usize, len: usize) -> bool {
    let Some(encoding) = font.encoding() else {
        return false;
    };
    let empty = encoding.format() == EncodingFormat::Format0
        && encoding.entries() == 0
        && !encoding.has_supplements();
    let offset = font.top_dict().integer(Operator::Encoding);
    let offset = offset.and_then(|offset| usize::try_from(offset).ok());
    // Its format's byte and its count's.
    empty && offset.map(|offset| at + offset + 2) == Some(len)
}

/// The glyph code `code`, the `place`th of the string, draws in `font` as
/// `show` keys it, `sfnt` whether the program is an OpenType font's:
/// `None` for none.
fn glyph(font: &Font<'_>, show: &Show, sfnt: bool, place: usize, code: u16) -> Option<u16> {
    let gid = match show.keyed {
        Keyed::Symbolic => Some(
            match font.encoding() {
                Some(encoding) => u8::try_from(code).ok().and_then(|c| encoding.gid(c)),
                None => None,
            }
            .unwrap_or(0),
        ),
        Keyed::WinAnsi => show.names[place].as_ref().map(|name| {
            let glyphs = font.glyph_count() as u16;
            (0..glyphs)
                .find(|&gid| font.glyph_name(gid) == Some(name.as_bytes()))
                .unwrap_or(0)
        }),
        Keyed::Cid => match font.is_cid() && !sfnt {
            true => font.charset().cid_to_gid(code),
            false => Some(code),
        },
    };
    gid.filter(|&gid| usize::from(gid) < font.glyph_count())
}

/// What the reading makes of one character: its box from its origin, as
/// a text page gives it, or what refuses its glyph; and its advance where
/// the program gives it.
struct Drawn {
    sides: Result<[f64; 4], String>,
    advance: f64,
}

/// The character `code`, the `place`th of the string, as `font` draws it
/// where `show` shows it, `sfnt` whether the program is an OpenType
/// font's (the module's rules).
fn drawn(font: &Font<'_>, show: &Show, sfnt: bool, place: usize, code: u16) -> Drawn {
    let simple = show.keyed != Keyed::Cid;
    let none = if simple { [-1.0; 4] } else { [0.0; 4] };
    let mut subpaths = Subpaths::default();
    let mut budget = Budget::new(Limits::DEFAULT);
    let (sides, own) = match glyph(font, show, sfnt, place, code) {
        None => (Ok(none), 0.0),
        Some(gid) => match font.outline(gid, &mut subpaths, &mut budget, ()) {
            Ok(drawn) => {
                let [a, b, c, d, tx, ty] = font.matrix(gid).expect("a glyph of the font");
                let size = show.size;
                let mut sides: [f64; 4] = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                let mut points = 0;
                for point in subpaths.boxed() {
                    points += 1;
                    let (x, y) = (point.x.to_f64(), point.y.to_f64());
                    let (x, y) = ((a * x + c * y + tx) * size, (b * x + d * y + ty) * size);
                    sides = [
                        sides[0].min(x),
                        sides[1].min(y),
                        sides[2].max(x),
                        sides[3].max(y),
                    ];
                }
                sides = match points == 0 {
                    true => [0.0; 4],
                    false => sides.map(|side| (side + UP[usize::from(side < 0.0)] + NOISE).floor()),
                };
                if !simple {
                    sides[3] = (sides[3] + sides[3] / 64.0).trunc();
                }
                sides = sides.map(|side| if side < 0.0 { side + 1.0 } else { side });
                let advance = (a * whole(drawn.width()) + tx) * size;
                (
                    Ok(sides),
                    if advance < 0.0 {
                        advance + 1.0 + 65_536.0
                    } else {
                        advance
                    },
                )
            }
            Err(Error::Undrawn { .. }) => (Ok(none), 0.0),
            Err(error) => (Err(said(&error)), 0.0),
        },
    };
    let advance = show.widths.unwrap_or(own);
    let sides = sides.map(|[x0, y0, x1, y1]| {
        let right = if x1 == x0 { x0 + advance } else { x1 };
        let top = if y1 == y0 { y0 + 1.0 } else { y1 };
        [x0, y0, right, top]
    });
    Drawn {
        sides,
        advance: own,
    }
}

/// A number as the findings write it: to a tenth, without a needless
/// fraction or the sign of a 0.
fn num(n: f64) -> String {
    let n = (n * 10.0).round() / 10.0;
    match n == 0.0 {
        true => "0".to_string(),
        false => format!("{n}"),
    }
}

/// A box as the findings write it.
fn boxed(sides: [f64; 4]) -> String {
    sides.map(num).join(" ")
}

/// Whether an advance is PDFium's, but for what a matrix placed it by in
/// `f64` ([`NOISE`]).
fn near(ours: f64, pdfium: f64) -> bool {
    (ours - pdfium).abs() <= NOISE
}

/// What the reading makes of a case otherwise than PDFium's answer, each
/// part of it said, `; ` between them: nothing where it agrees in every
/// part held.
fn found(name: &str, kind: &str, show: &Show, answer: &Answer) -> String {
    assert_eq!(
        answer.characters.len(),
        show.codes.len(),
        "{name}: a character a code"
    );
    let first = &answer.characters[0];
    assert_eq!(
        (first.x, first.y),
        (show.origin.0, show.origin.1 - 100.0),
        "{name}: the string's origin, the oracle's (0, 100) taken from it"
    );
    let data = fs::read(set().join("programs").join(&show.program)).unwrap();
    let (cff, at) = cff_of(&data);
    let mut budget = Budget::new(Limits::DEFAULT);
    let font = FontSet::read(cff, &mut budget, ())
        .and_then(|set| set.font_as(0, Reading::Pdfium, &mut budget, ()));
    let font = match font {
        Ok(font) if ends_the_file(&font, at, data.len()) => {
            Err("an encoding that ends the file".to_string())
        }
        Ok(font) => Ok(font),
        Err(error) => Err(said(&error)),
    };
    let mut parts = Vec::new();
    match (kind, answer.embedded, &font) {
        ("fonts-embedded", Some(true), Err(refused)) => {
            parts.push(format!("embedded 1, refused {refused}"));
        }
        ("fonts-embedded", Some(false), Ok(_)) => parts.push("embedded 0, read".to_string()),
        ("fonts-embedded", Some(_), _) => {}
        ("fonts-boxes", None, Err(refused)) => parts.push(format!("drawn, refused {refused}")),
        ("fonts-boxes", None, Ok(font)) => {
            for (place, (&code, theirs)) in show.codes.iter().zip(&answer.characters).enumerate() {
                let ours = drawn(font, show, at > 0 || data.starts_with(b"OTTO"), place, code);
                let sides = theirs.sides.expect("a box");
                match ours.sides {
                    Ok(ours) if ours == sides => {}
                    Ok(ours) => {
                        parts.push(format!("{place} box {} for {}", boxed(ours), boxed(sides)))
                    }
                    Err(refused) => parts.push(format!("{place} refused {refused}")),
                }
                let next = answer.characters.get(place + 1);
                if let (None, Some(next)) = (show.widths, next) {
                    let step = next.x - theirs.x;
                    if !near(ours.advance, step) {
                        parts.push(format!(
                            "{place} advance {} for {}",
                            num(ours.advance),
                            num(step)
                        ));
                    }
                }
            }
        }
        (kind, embedded, _) => panic!("{name}: a {kind} case answered embedded {embedded:?}"),
    }
    parts.join("; ")
}

/// Each case of the set, by its name, with its kind, as `cases.tsv` lists
/// it, each with its PDF and its `.show`.
fn cases() -> BTreeMap<String, String> {
    let mut cases = BTreeMap::new();
    for row in rows(&set().join("cases.tsv")) {
        let [name, kind, files] = &row[..] else {
            panic!("cases.tsv: {row:?}");
        };
        let expected = format!("{name}.pdf,{name}.show");
        assert_eq!(files, &expected, "{name}: its files");
        assert!(
            cases.insert(name.clone(), kind.clone()).is_none(),
            "{name}: twice"
        );
    }
    cases
}

/// Each case's `.show` names a program of `programs/`, and every program
/// is a case's: so the pins, which read the folder, read it whole
/// (`src/font/encoding.rs`).
#[test]
fn each_program_is_a_case_s() {
    let folder = set().join("programs");
    assert!(folder.is_dir(), "{}", folder.display());
    let mut programs: BTreeSet<String> = (fs::read_dir(&folder).unwrap())
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    let shown: BTreeSet<String> = (cases().keys())
        .map(|name| show(&set().join("cases").join(format!("{name}.show"))).program)
        .collect();
    for program in &shown {
        assert!(programs.remove(program), "{program}: no such program");
    }
    assert!(programs.is_empty(), "programs no case shows: {programs:?}");
}

/// Each case agrees with PDFium's answer in every part held, or is in
/// `differ.tsv` with what the test finds otherwise and why; and no row of
/// it names a case that agrees, or another finding.
#[test]
fn each_case_reads_as_pdfium_did_or_as_listed() {
    let cases = cases();
    assert_eq!(cases.len(), CASES, "the set's cases");
    let recorded = recorded();
    assert!(
        recorded.keys().eq(cases.keys()),
        "the cases recorded, and the cases"
    );
    let mut listed: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut wrong = Vec::new();
    for row in rows(&set().join("differ.tsv")) {
        let [name, finding, why] = &row[..] else {
            wrong.push(format!(
                "differ.tsv: {row:?} isn't a name, a finding and why"
            ));
            continue;
        };
        if why.trim().is_empty() || finding.trim().is_empty() {
            wrong.push(format!("{name}: in differ.tsv without a finding or why"));
        }
        if !cases.contains_key(name) {
            wrong.push(format!("{name}: in differ.tsv, and no case"));
        }
        if listed
            .insert(name.clone(), (finding.clone(), why.clone()))
            .is_some()
        {
            wrong.push(format!("{name}: twice in differ.tsv"));
        }
    }
    let (mut agreeing, mut differing) = (0, 0);
    for (name, kind) in &cases {
        let show = show(&set().join("cases").join(format!("{name}.show")));
        let found = found(name, kind, &show, &answer(&recorded[name]));
        match (found.is_empty(), listed.get(name)) {
            (true, None) => agreeing += 1,
            (true, Some(_)) => wrong.push(format!("{name}: agrees, and is in differ.tsv")),
            (false, Some((finding, _))) if *finding == found => differing += 1,
            (false, Some((_, why))) => wrong.push(format!("{name}\t{found}\t{why}")),
            (false, None) => wrong.push(format!("{name}\t{found}\t(unlisted)")),
        }
    }
    println!("{agreeing} cases agree, {differing} are in differ.tsv, of {CASES}");
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    assert_eq!(agreeing + differing, CASES);
}
