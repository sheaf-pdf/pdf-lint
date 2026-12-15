//! pdf-fonts' reading of a font held to PDFium's own, case by case. Each case is in
//! `tests/pdfium` (`cases.tsv`, its bytes in `cases/`, written by `cases.py`), with
//! PDFium's answer for it recorded beside it at the pinned build (`chromium-N.txt`,
//! by pdfium-oracle (`just pdfium-answers`), whose README describes the kinds); here
//! the same answer is made from [`Font`] over a reading of the file, and the two must
//! agree, but for the cases `differ.tsv` names, which must still differ.
//!
//! A case is a file (`.pdf`) whose page shows one string in one font, object 10. Its
//! answer is what PDFium's text page says of each character: its text and its origin
//! from where the string starts. A kind's `-heights` adds how far the first
//! character's loose box reaches from its origin, for a font whose heights aren't left
//! to a face PDFium substitutes, and its `-boxes` each character's box and loose box,
//! for one whose glyphs are a program it embeds. Here the characters are made as PDFium's
//! text page makes them, which isn't [`Font`]'s to say: a code with no text is its own
//! text, one the same as a code just before it at the same place isn't kept, nor a space
//! after a space, and nothing's kept of a string that takes up no room. A case whose name
//! begins `predefined-` or `program-` wants the feature that reads it.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use pdf_fonts::pdf_content_streams::{ResCx, operations};
use pdf_fonts::{Fault, Font, FontKind, FontProgram, GlyphBox};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::{ObjectId, Resolve, Rules};
use pdf_structure::read::{Options, Reading};

/// The most characters back a text page looks for the same code at the same place
/// (`CPDF_TextPage::ProcessTextObjectItems`).
const SAME_WITHIN: usize = 7;
/// How near that place is at the cases' font size of 1000: 0.07 of it.
const SAME_NEAR: f32 = 70.0;

/// The set's folder.
fn set() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium")
}

/// A file's lines that aren't comments, each cut at its tabs.
fn rows(path: &Path) -> Vec<Vec<String>> {
    let text = fs::read_to_string(path).unwrap_or_default();
    (text.lines())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// The answers recorded at the pinned build: the set's one `chromium-N.txt`.
fn recorded() -> HashMap<String, String> {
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

/// A character a text page keeps: its code, its text, and its origin.
struct Character {
    code: u32,
    unicode: u32,
    x: f32,
    y: f32,
}

/// The characters PDFium's text page makes of `shown` in `font`, with word spacing
/// `tw`.
fn characters(font: &Font, shown: &[u8], tw: f32) -> Vec<Character> {
    let mut out: Vec<Character> = Vec::new();
    let mut at = 0.0f32;
    for (range, code) in font.codes(shown) {
        let (x, y) = match font.vertical(code) {
            Some(v) => (-v.vx, at - v.vy),
            None => (at, 0.0),
        };
        at += match font.vertical(code) {
            Some(v) => v.w1,
            None => font.width(code),
        };
        if font.word_spaced(code, range.len()) {
            at += tw;
        }
        let same = (out.iter().rev().take(SAME_WITHIN))
            .any(|c| c.code == code && (c.x - x).abs() < SAME_NEAR && (c.y - y).abs() < SAME_NEAR);
        if same {
            continue;
        }
        let units: Vec<u32> = match font.code_text(code) {
            Some(text) => text.chars().map(u32::from).collect(),
            None => vec![code],
        };
        for unicode in units {
            let after_space = out.last().is_some_and(|c| c.unicode == 32) && unicode == 32;
            if !after_space {
                out.push(Character {
                    code,
                    unicode,
                    x,
                    y,
                });
            }
        }
    }
    out
}

/// The box PDFium has for `code`, its glyph's own, where it's known: a Type 3 font's, or
/// that of a program it read.
fn own_box(font: &Font, code: u32) -> Option<GlyphBox> {
    match font.outlined() {
        true => font.char_box(code),
        false => font.glyph_box(code),
    }
}

/// Whether a text page keeps nothing of `shown` in a Type 3 font or one whose program
/// was read, whose glyphs' boxes are all it knows of the room a string takes up
/// (`CPDF_TextObject::CalcPositionDataInternal`).
fn takes_no_room(font: &Font, shown: &[u8]) -> bool {
    if font.kind() != FontKind::Type3 && !font.outlined() {
        return false;
    }
    let (mut low, mut high, mut at) = (f32::INFINITY, f32::NEG_INFINITY, 0.0f32);
    for (_, code) in font.codes(shown) {
        let b = own_box(font, code).unwrap_or_default();
        match font.vertical(code) {
            Some(v) => {
                low = low.min(b.x0 - v.vx);
                high = high.max(b.x1 - v.vx);
            }
            None => {
                low = low.min(at + b.x0);
                high = high.max(at + b.x1);
                at += font.width(code);
            }
        }
    }
    (high - low).abs() < 0.0001
}

/// A character's box on a text page, from its origin (`ProcessTextObjectItems`), and its
/// loose box (`GetLooseBounds`), as left, bottom, right and top; at a font size of 1000 a
/// glyph unit is a unit. A box of no height is one unit high, and one of no width its
/// character's width wide.
fn boxes(font: &Font, code: u32) -> ([f32; 4], [f32; 4]) {
    let glyph = own_box(font, code).unwrap_or_default();
    let width = match font.vertical(code) {
        Some(v) => v.w1,
        None => font.width(code),
    };
    let [mut left, mut bottom, mut right, mut top] = [glyph.x0, glyph.y0, glyph.x1, glyph.y1];
    if (top - bottom).abs() < 0.0001 {
        top = bottom + 1.0;
    }
    if (right - left).abs() < 0.0001 {
        right = left + width;
    }
    // `TransformRect` normalizes it: a vertical advance is below 0.
    if right < left {
        (left, right) = (right, left);
    }
    if top < bottom {
        (bottom, top) = (top, bottom);
    }
    let tight = [left, bottom, right, top];
    if left >= right || bottom >= top {
        return (tight, tight);
    }
    let metrics = font.metrics();
    let spanned = match font.vertical(code) {
        Some(v) => Some([v.vx - 500.0, v.vy + v.w1, v.vx + 500.0, v.vy]),
        // Normalized too: an `/Ascent` below `/Descent` is only the other way up.
        None if metrics.ascent != metrics.descent => Some([
            0.0,
            metrics.descent.min(metrics.ascent),
            width,
            metrics.descent.max(metrics.ascent),
        ]),
        None => None,
    };
    let loose = spanned.map_or(tight, |[l, b, r, t]| {
        [l.min(left), b.min(bottom), r.max(right), t.max(top)]
    });
    (tight, loose)
}

/// The answer for the file `bytes`, of the kind `kind`, over a reading of it.
fn ours(bytes: &[u8], kind: &str) -> String {
    let reading = Reading::open(bytes, &Options::DEFAULT).expect("a case opens");
    let dict = (&reading)
        .resolve(ObjectId::new(10, 0))
        .ok()
        .flatten()
        .and_then(|o| o.as_dict());
    let Some(dict) = dict else {
        return "no font".to_string();
    };
    let content = reading
        .decoded_within(ObjectId::new(4, 0), usize::MAX)
        .expect("a case has its content");
    let mut shown = Vec::new();
    let mut tw = 0.0;
    let none = ResCx::none();
    for operation in operations(&content, &none, Budget::default()) {
        let operation = operation.expect("a case's content reads");
        match operation.name() {
            b"Tw" => tw = operation.arg(0).expect("its operand").number(),
            b"Tj" => {
                let string = operation.arg(0).expect("its operand");
                let string = string.object().expect("a string");
                shown = string.as_bytes().expect("a string").to_vec();
            }
            _ => {}
        }
    }
    // Room for what drawing a font's glyphs costs at the most, all its fuel twice over:
    // a case's glyph of millions of operators is drawn, or found past its fuel.
    let mut budget = Bounds::DEFAULT.with_memory(1 << 25).budget();
    let mut faults = Vec::new();
    let font = Font::read(&reading, dict, Rules::Pdfium, &mut budget, &mut faults)
        .expect("the case's objects read");
    // PDFium doesn't load such a font, and draws nothing in it. Each is told.
    let told =
        (faults.iter()).any(|(_, fault)| matches!(fault, Fault::DescendantFonts | Fault::CMap));
    assert_eq!(font.loaded(), !told, "whether it's loaded, by its faults");
    if !font.loaded() || takes_no_room(&font, &shown) {
        return "none".to_string();
    }
    let characters = characters(&font, &shown, tw);
    let mut words: Vec<String> = (characters.iter())
        .map(|c| {
            let word = format!("{:04x} {} {}", c.unicode, c.x, c.y);
            if kind != "fonts-boxes" {
                return word;
            }
            let (tight, loose) = boxes(&font, c.code);
            let [a, b, c, d] = tight;
            let [e, f, g, h] = loose;
            format!("{word} box {a} {b} {c} {d} loose {e} {f} {g} {h}")
        })
        .collect();
    if words.is_empty() {
        return "none".to_string();
    }
    if kind == "fonts-heights" {
        let metrics = font.metrics();
        if font.approx().heights && metrics.ascent != metrics.descent {
            return "heights guessed".to_string();
        }
        // A character's loose box is the font's heights, or its own box where they're
        // one, over its own box, a line high where that has no height.
        let glyph = own_box(&font, characters[0].code).unwrap_or_default();
        let (bottom, top) = match glyph.y0 == glyph.y1 {
            true => (glyph.y0, glyph.y0 + 1.0),
            false => (glyph.y0, glyph.y1),
        };
        let (bottom, top) = match metrics.ascent != metrics.descent {
            true => (metrics.descent.min(bottom), metrics.ascent.max(top)),
            false => (bottom, top),
        };
        words.push(format!("top {top} bottom {bottom}"));
    }
    if kind == "fonts-embedded" {
        // Whether it draws in the program the file embeds, which PDFium says of a
        // program it loaded.
        let embedded = font.program() == FontProgram::Read;
        words.push(format!("embedded {}", u8::from(embedded)));
    }
    words.join(" ; ")
}

/// Two answers alike, word by word, numbers as 32-bit floats.
fn agree(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| {
            a == b
                || match (a.parse::<f32>(), b.parse::<f32>()) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                }
        })
}

#[test]
fn every_case_reads_as_pdfium_reads_it() {
    let recorded = recorded();
    let differ: HashMap<String, String> = (rows(&set().join("differ.tsv")).into_iter())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect();
    let mut wrong = Vec::new();
    let cases = rows(&set().join("cases.tsv"));
    assert!(!cases.is_empty());
    for case in &cases {
        let (name, kind) = (&case[0], &case[1]);
        assert!(
            kind.starts_with("fonts"),
            "{name}: a kind this test doesn't read"
        );
        if name.starts_with("predefined-") && !cfg!(feature = "predefined-cmaps") {
            continue;
        }
        if name.starts_with("program-") && !cfg!(feature = "programs") {
            continue;
        }
        let bytes = fs::read(set().join("cases").join(format!("{name}.pdf"))).unwrap();
        let ours = ours(&bytes, kind);
        let pdfium = recorded
            .get(name)
            .unwrap_or_else(|| panic!("{name}: no answer recorded"));
        match (agree(pdfium, &ours), differ.contains_key(name)) {
            (true, false) | (false, true) => {}
            (false, false) => wrong.push(format!("{name}:\n  PDFium {pdfium}\n  here   {ours}")),
            (true, true) => wrong.push(format!(
                "{name}: read as PDFium reads it, but in differ.tsv"
            )),
        }
    }
    for name in differ.keys() {
        if !cases.iter().any(|c| &c[0] == name) {
            wrong.push(format!("{name}: in differ.tsv but no case"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Where a code of a case whose base encoding is PDFDocEncoding draws another glyph than
/// PDFium's, each code the case shows. PDFium finds each code's glyph by the code's name
/// in a table of its own of the encoding, which has none here, and so draws another at:
/// 0x18, which it names the breve, where no code below the space has a name here, but
/// where both look the code up; 0x80 and 0xAB, which it gives names no glyph has
/// (bullet3, guillemotleft4) and draws `.notdef` for, but 0xAB in a symbol `cmap`, which
/// it looks up by the code; 0xAD, which it names nothing and draws by the code, but from
/// a Type 1 program's Unicode charmap, which it draws nothing from; and 0xA0 in a
/// symbolic Type 1 program whose own encoding has another glyph than the Euro there,
/// which it finds by the Euro's name.
#[cfg(feature = "programs")]
const PDF_DOC_OTHERWISE: [(&str, &[u8]); 6] = [
    ("program-t1-pdfdoc-codes", &[0x18, 0x80, 0xab]),
    ("program-t1-pdfdoc-codes-symbolic", &[0x80, 0xab, 0xad]),
    ("program-t1-pdfdoc-nbsp-symbolic", &[0x80, 0xa0, 0xab, 0xad]),
    (
        "program-t1-pdfdoc-latin1-symbolic",
        &[0x18, 0x80, 0xab, 0xad],
    ),
    ("program-tt-pdfdoc-codes", &[0x18, 0x80, 0xab, 0xad]),
    ("program-tt-pdfdoc-codes-symbol", &[0x80, 0xad]),
];

/// A font whose base encoding is PDFDocEncoding, which pdf-fonts has no table of glyph
/// names of, says no box of its codes' glyphs ([`Font::char_box`]), but draws each code
/// with the glyph it finds for it ([`Font::outline_unhinted`]): held here to the glyph
/// PDFium draws, which its box in the case's answer says (each glyph of the cases'
/// programs a box of its own, `.notdef`'s among them, and a box from -1 none), but for
/// the codes [`PDF_DOC_OTHERWISE`] lists. 0xA0 is the Euro's, as PDFDocEncoding has it
/// (ISO 32000-2, Annex D.2), where the program is looked up by code point.
#[cfg(feature = "programs")]
#[test]
fn a_pdf_doc_code_draws_the_glyph_pdfium_draws() {
    use pdf_fonts::{OutlineOutcome, OutlineVerb};
    let recorded = recorded();
    let cases: Vec<String> = (rows(&set().join("cases.tsv")).into_iter())
        .map(|r| r[0].clone())
        .filter(|name| {
            ["program-t1-pdfdoc-", "program-tt-pdfdoc-"]
                .iter()
                .any(|p| name.starts_with(p))
        })
        .collect();
    assert_eq!(cases.len(), PDF_DOC_OTHERWISE.len(), "{cases:?}");
    let mut wrong = Vec::new();
    for (name, otherwise) in PDF_DOC_OTHERWISE {
        let bytes = fs::read(set().join("cases").join(format!("{name}.pdf"))).unwrap();
        let reading = Reading::open(&bytes[..], &Options::DEFAULT).expect("a case opens");
        let dict = (&reading).resolve(ObjectId::new(10, 0)).ok().flatten();
        let dict = dict.and_then(|o| o.as_dict()).expect("its font");
        let mut budget = Bounds::DEFAULT.with_memory(1 << 25).budget();
        let font = Font::read(&reading, dict, Rules::Pdfium, &mut budget, &mut ()).unwrap();
        let codes = [
            0x09, 0x0a, 0x0d, 0x18, 0x80, 0xa0, 0xa1, 0xa9, 0xab, 0xad, 0xff,
        ];
        let answers: Vec<&str> = recorded[name].split(" ; ").collect();
        assert_eq!(answers.len(), codes.len(), "{name}: a character a code");
        for (code, answer) in codes.into_iter().zip(answers) {
            let words: Vec<&str> = answer.split(' ').collect();
            let pdfium: Vec<f32> = words[4..8].iter().map(|w| w.parse().unwrap()).collect();
            let mut verbs = Vec::new();
            let ours = match font.outline_unhinted(u32::from(code), &mut verbs) {
                OutlineOutcome::Drawn => {
                    let points = verbs.iter().filter_map(|v| match *v {
                        OutlineVerb::MoveTo(x, y) | OutlineVerb::LineTo(x, y) => Some((x, y)),
                        _ => None,
                    });
                    let mut extent = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                    for (x, y) in points {
                        extent = [
                            extent[0].min(x),
                            extent[1].min(y),
                            extent[2].max(x),
                            extent[3].max(y),
                        ];
                    }
                    Some(extent.to_vec())
                }
                _ => None,
            };
            let alike = match &ours {
                Some(extent) => *extent == pdfium,
                None => pdfium[..2] == [-1.0, -1.0],
            };
            if alike == otherwise.contains(&code) {
                wrong.push(format!(
                    "{name} {code:#04x}: here {ours:?}, PDFium {pdfium:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
