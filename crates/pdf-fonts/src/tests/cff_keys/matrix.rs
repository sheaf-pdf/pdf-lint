//! cff-font's matrix for a glyph ([`cff_font::Font::matrix`]), held to the boxes
//! PDFium, as of chromium/8152, recorded of the matrix probes: each glyph's outline
//! as cff-font draws it, placed by that matrix, beside the box PDFium gave the
//! character. The matrix is the Technical Note's and the CIDFont format's, not
//! PDFium's, so where PDFium places a glyph otherwise the probe is listed as one it
//! does ([`CASES`]), which is what the matrix's own words say of PDFium.

use std::collections::BTreeMap;

use cff_font::{Budget, FontSet, Limits, Path, Point};

use super::programs_folder;

/// A probe's program among the oracle's, its recorded case, whether it's a CIDFont,
/// and whether PDFium's boxes are the matrix's.
///
/// - The name-keyed fonts' Top DICT's matrix: one of half the default's scale, one
///   sheared, one moved and the last of two are PDFium's. One of seven numbers isn't
///   read here as a matrix, where PDFium reads its first six; one that maps every
///   point onto a line PDFium draws by the identity.
/// - The CIDFonts': the Top DICT's alone and a Font DICT's alone, each twice the
///   default, and the Top DICT's default with a Font DICT's identity, are PDFium's.
///   The Top DICT's identity with a Font DICT's default PDFium draws larger than
///   their product. Two whose product is a thousandth of the default's scale are
///   boxes of a unit either way, which say nothing of the shear of one of them.
const CASES: &[(&str, &str, bool, bool)] = &[
    (
        "cff-draw-matrix-real",
        "program-cff-draw-matrix-real",
        false,
        true,
    ),
    (
        "cff-draw-matrix-sheared",
        "program-cff-draw-matrix-sheared",
        false,
        true,
    ),
    (
        "cff-draw-matrix-moved",
        "program-cff-draw-matrix-moved",
        false,
        true,
    ),
    (
        "cff-draw-matrix-twice",
        "program-cff-draw-matrix-twice",
        false,
        true,
    ),
    (
        "cff-draw-matrix-seven",
        "program-cff-draw-matrix-seven",
        false,
        false,
    ),
    (
        "cff-draw-matrix-flat",
        "program-cff-draw-matrix-flat",
        false,
        false,
    ),
    ("cid-cff-top", "program-cid-keyed-matrix-top", true, true),
    ("cid-cff-font", "program-cid-keyed-matrix-font", true, true),
    (
        "cid-cff-both-one",
        "program-cid-keyed-matrix-both-one",
        true,
        true,
    ),
    (
        "cid-cff-one-both",
        "program-cid-keyed-matrix-one-both",
        true,
        false,
    ),
    (
        "cid-cff-both-two",
        "program-cid-keyed-matrix-both-two",
        true,
        true,
    ),
    (
        "cid-cff-both-sheared",
        "program-cid-keyed-matrix-both-sheared",
        true,
        true,
    ),
];

/// The points a path is told, its curves' control points among them: what a control
/// box is of.
#[derive(Debug, Default)]
struct Points(Vec<Point>);

impl Path for Points {
    fn move_to(&mut self, to: Point) {
        self.0.push(to);
    }

    fn line_to(&mut self, to: Point) {
        self.0.push(to);
    }

    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        self.0.extend([c1, c2, to]);
    }

    fn close(&mut self) {}
}

/// PDFium's recorded box for each character of a case that has one, by its code.
fn recorded(case: &str) -> Option<Vec<(u16, [f64; 4])>> {
    let folder = programs_folder().parent()?.to_path_buf();
    let text = std::fs::read_to_string(folder.join("chromium-8152.txt")).ok()?;
    let answer = text.lines().find_map(|line| {
        let (name, answer) = line.split_once('\t')?;
        (name == case).then_some(answer)
    });
    let answer = answer.unwrap_or_else(|| panic!("{case}: no recorded answer"));
    let mut boxes = Vec::new();
    for character in answer.split(" ; ") {
        let words: Vec<&str> = character.split(' ').collect();
        let Some(at) = words.iter().position(|word| *word == "box") else {
            continue;
        };
        let code = u16::from_str_radix(words[0], 16).expect("a code");
        let side = |side: usize| words[at + side].parse::<f64>().expect("a number");
        boxes.push((code, [side(1), side(2), side(3), side(4)]));
    }
    Some(boxes)
}

/// Each glyph of each probe, drawn by cff-font and placed by its matrix, has the box
/// PDFium recorded of it, to a unit of a thousand an em, or the probe is listed as
/// one PDFium places otherwise, and then a glyph of it is more than a unit off.
#[test]
fn cff_font_s_matrix_places_a_glyph_as_pdfium_does_or_as_listed() {
    let mut wrong = Vec::new();
    for &(program, case, keyed, same) in CASES {
        let Some(boxes) = recorded(case) else {
            return;
        };
        let data = std::fs::read(programs_folder().join(program)).unwrap();
        let mut budget = Budget::new(Limits::DEFAULT);
        let set = FontSet::read(&data, &mut budget, &mut ()).unwrap();
        let font = set.font(0, &mut budget, &mut ()).unwrap();
        // A name-keyed probe's `A`, `B` and `C` are its glyphs 1 to 3; a CIDFont's
        // character is the first glyph its charset gives the CID.
        let glyph = |code: u16| match keyed {
            false => code.checked_sub(0x40),
            true => {
                (0..font.glyph_count() as u16).find(|&gid| font.charset().cid(gid) == Some(code))
            }
        };
        let mut placed: BTreeMap<u16, bool> = BTreeMap::new();
        for (code, pdfium) in boxes {
            let Some(gid) = glyph(code) else {
                continue;
            };
            let mut points = Points::default();
            font.outline(gid, &mut points, &mut budget, ()).unwrap();
            let [a, b, c, d, tx, ty] = font.matrix(gid).expect("a glyph of the font");
            let mut sides = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for point in &points.0 {
                let (x, y) = (point.x.to_f64(), point.y.to_f64());
                let (x, y) = (a * x + c * y + tx, b * x + d * y + ty);
                let (x, y) = (1000.0 * x, 1000.0 * y);
                sides = [
                    sides[0].min(x),
                    sides[1].min(y),
                    sides[2].max(x),
                    sides[3].max(y),
                ];
            }
            assert!(!points.0.is_empty(), "{program}: glyph {gid} draws nothing");
            // PDFium raises a CIDFont's character's top by a 64th of it.
            if keyed {
                sides[3] += sides[3] / 64.0;
            }
            let near = sides
                .iter()
                .zip(pdfium)
                .all(|(ours, theirs)| (ours - theirs).abs() <= 1.0);
            placed.insert(gid, near);
        }
        assert!(
            placed.len() >= 2,
            "{program}: {} glyphs compared",
            placed.len()
        );
        let all = placed.values().all(|near| *near);
        if all != same {
            wrong.push(format!(
                "{program}: as PDFium places it {placed:?}, listed {same}"
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
