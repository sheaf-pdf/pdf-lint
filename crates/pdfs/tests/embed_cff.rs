//! Text drawn in an OpenType program whose outlines are a `CFF ` table,
//! embedded in a document, saved and read back: name-keyed and CID-keyed, its
//! glyphs calling subroutines or not; the font's objects as written, a
//! `/CIDFontType0` over its `CFF ` cut; saved again after more is drawn; and a
//! program no cut can keep, refused.

#![cfg(feature = "embed")]

use std::ops::Range;

use pdf_fixtures::font::{Cff, CffKeying, OTTO, sample, set, sfnt};
use pdfs::pdf_content_streams::ResBody;
use pdfs::pdf_fonts::Font;
use pdfs::pdf_fonts::embed::{self, Program};
use pdfs::pdf_objects::{Dict, Object, ObjectId, Resolve as _};
use pdfs::prelude::*;

/// What's drawn, each a script the sample program has, no two of whose
/// characters, in any of them, it draws with one glyph.
const TEXTS: [&str; 5] = [
    "Ag H\u{C4}\u{1DE}",
    "\u{4E2D}\u{6587}\u{4E16}\u{754C}",
    "\u{5E9}\u{5DC}\u{5D5}\u{5DD}",
    "\u{633}\u{644}\u{627}\u{645}",
    "\u{1D11E}",
];

/// The ways the sample program's `CFF ` is written: name-keyed and CID-keyed,
/// of one Font DICT and of two with the `FontMatrix` in each, its glyphs
/// calling subroutines or not; each with the units per em it's drawn at.
fn kinds() -> Vec<(u16, Cff)> {
    let keyings = [
        CffKeying::Names,
        CffKeying::Cids {
            font_dicts: 1,
            matrix_in_font_dicts: false,
        },
        CffKeying::Cids {
            font_dicts: 2,
            matrix_in_font_dicts: true,
        },
    ];
    let mut kinds = Vec::new();
    for (keying, units) in keyings.into_iter().zip([1000, 2048, 2048]) {
        for subrs in [false, true] {
            kinds.push((units, Cff { keying, subrs }));
        }
    }
    kinds
}

/// The sample program at `units_per_em`, its outlines a `CFF ` table written
/// as `cff` says, its bytes.
fn program(units_per_em: u16, cff: Cff) -> Vec<u8> {
    sample(units_per_em).build_cff(cff)
}

/// The number `font` is written at.
fn number(font: &EmbeddedFont) -> ObjectId {
    match font.res().body() {
        ResBody::Written(id) => *id,
        _ => panic!("an embedded font is a number reserved for it"),
    }
}

/// `file`'s pages' text, each joined.
fn texts(file: &[u8]) -> Vec<String> {
    let pdf = pdfs::from_bytes(file).unwrap();
    let pages = pdf.pages().unwrap();
    let read = |page: pdfs::Page<'_, &[u8]>| {
        let text = page.text().unwrap();
        assert!(text.is_whole());
        text.text()
    };
    pages.iter().map(read).collect()
}

/// The font page `index` of `pdf` draws with, its one, as read.
fn page_font<S: pdfs::pdf_structure::read::ByteSource>(
    pdf: &Pdf<S>,
    index: usize,
) -> std::sync::Arc<Font> {
    let pages = pdf.pages().unwrap();
    let fonts = pages.get(index).unwrap().fonts().unwrap();
    assert_eq!(fonts.len(), 1);
    fonts[0].font.clone().unwrap().unwrap()
}

/// Each character of `texts`, read through `read`, `program`'s width, its
/// CID its glyph's number in the program.
fn widths_are_the_programs(read: &Font, program: &Program, texts: &[&str]) {
    for c in texts.iter().flat_map(|text| text.chars()) {
        let glyph = program.glyph(c).unwrap();
        let width = program.width(glyph);
        assert!(width > 0.0);
        assert_eq!(read.width(u32::from(glyph)), width, "{c:?}");
    }
}

/// The glyphs `texts` draw in `program`, `.notdef` with them.
fn glyphs_of(program: &Program, texts: &[&str]) -> usize {
    let glyphs = texts.iter().flat_map(|text| text.chars());
    let glyphs: std::collections::BTreeSet<_> = glyphs
        .map(|c| program.glyph(c).unwrap())
        .chain([0])
        .collect();
    glyphs.len()
}

/// A page of Letter's box drawn as `canvas` is, added to `doc`.
fn add(doc: &mut Document<'_>, canvas: Canvas) {
    *doc.add_page(Rect::LETTER) = canvas.into_writer();
}

/// Each text drawn in its own line by its codes ([`Canvas::text_at`]).
fn drawn_at(font: &EmbeddedFont, texts: &[&str]) -> Canvas {
    let mut canvas = Canvas::new();
    for (i, text) in texts.iter().enumerate() {
        let at = Point::new(72.0, 700.0 - 30.0 * i as f32);
        canvas.text_at(font.res(), 24.0, at, &font.codes(text).unwrap());
    }
    canvas
}

/// The items of the INDEX at `at` in `cff`, a `CFF ` table, each its range
/// of the table's bytes, and where the INDEX ends (Technical Note #5176,
/// §5).
fn index(cff: &[u8], at: usize) -> (Vec<Range<usize>>, usize) {
    let count = usize::from(u16::from_be_bytes([cff[at], cff[at + 1]]));
    if count == 0 {
        return (Vec::new(), at + 2);
    }
    let size = usize::from(cff[at + 2]);
    let offset = |i: usize| {
        let bytes = &cff[at + 3 + i * size..][..size];
        bytes.iter().fold(0, |n, &b| n << 8 | usize::from(b))
    };
    // Offsets count from the byte before the data.
    let data = at + 3 + (count + 1) * size - 1;
    let items = (0..count).map(|i| data + offset(i)..data + offset(i + 1));
    (items.collect(), data + offset(count))
}

/// Where `cff`'s CharStrings INDEX is: its Top DICT's `CharStrings`
/// operand (§§9, 4).
fn charstrings(cff: &[u8]) -> usize {
    let names = index(cff, usize::from(cff[2])).1;
    let top = &cff[index(cff, names).0[0].clone()];
    let (mut at, mut last) = (0, 0i64);
    while at < top.len() {
        let b = top[at];
        match b {
            17 => return usize::try_from(last).unwrap(),
            12 => at += 2,
            0..=21 => at += 1,
            28 => {
                last = i16::from_be_bytes([top[at + 1], top[at + 2]]).into();
                at += 3;
            }
            29 => {
                last = i32::from_be_bytes(top[at + 1..at + 5].try_into().unwrap()).into();
                at += 5;
            }
            // A real, to the byte with a nibble of 0xf.
            30 => {
                at += 1;
                while top[at] >> 4 != 0xf && top[at] & 0xf != 0xf {
                    at += 1;
                }
                at += 1;
            }
            32..=246 => {
                last = i64::from(b) - 139;
                at += 1;
            }
            247..=250 => {
                last = (i64::from(b) - 247) * 256 + i64::from(top[at + 1]) + 108;
                at += 2;
            }
            251..=254 => {
                last = -(i64::from(b) - 251) * 256 - i64::from(top[at + 1]) - 108;
                at += 2;
            }
            _ => panic!("a Top DICT's byte {b} at {at}"),
        }
    }
    panic!("a Top DICT without its CharStrings");
}

/// The glyphs of `cff`, a `CFF ` table: its CharStrings INDEX's count.
fn glyph_count(cff: &[u8]) -> usize {
    index(cff, charstrings(cff)).0.len()
}

/// A font's objects, as a file holds them: walked from its Type 0 font to
/// its program and its `/ToUnicode`, as a page's resources reach them.
struct Walked {
    /// The Type 0 font's, its CIDFont's, its descriptor's, its program's and
    /// its `/ToUnicode`'s numbers.
    numbers: [ObjectId; 5],
    /// The program, its `CFF ` cut, decoded.
    cut: Vec<u8>,
}

impl Walked {
    /// The objects of the font `file`'s first page draws in, its one,
    /// reached from its resources: a Type 0 font over `/Identity-H`, its
    /// CIDFont a `/CIDFontType0` of Adobe-Identity-0 without a
    /// `/CIDToGIDMap`, its descriptor's program a `/FontFile3` of
    /// `/Subtype /CIDFontType0C` without a `/Length1`, each stream deflated.
    fn of(file: &[u8]) -> Walked {
        let pdf = pdfs::from_bytes(file).unwrap();
        let reading = pdf.reading();
        let object = |id: ObjectId| reading.resolve(id).unwrap().unwrap();
        let named = |dict: &Dict, key: &str| dict.get(key).and_then(Object::as_reference).unwrap();
        let name =
            |dict: &Dict, key: &str| dict.get(key).and_then(Object::as_name).map(<[u8]>::to_vec);
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap().attributes();
        let resources = page.dict.unwrap().get("Resources").unwrap();
        let fonts = resources.as_dict().unwrap().get("Font").unwrap();
        let fonts = fonts.as_dict().unwrap();
        assert_eq!(fonts.len(), 1);
        let type0 = fonts.iter().next().unwrap().1.as_reference().unwrap();
        let font = object(type0).as_dict().unwrap();
        assert_eq!(name(font, "Subtype").as_deref(), Some(&b"Type0"[..]));
        assert_eq!(name(font, "Encoding").as_deref(), Some(&b"Identity-H"[..]));
        let descendants = font.get("DescendantFonts").unwrap().as_array().unwrap();
        let cid = descendants[0].as_reference().unwrap();
        let cid_font = object(cid).as_dict().unwrap();
        assert_eq!(
            name(cid_font, "Subtype").as_deref(),
            Some(&b"CIDFontType0"[..])
        );
        assert!(cid_font.get("CIDToGIDMap").is_none(), "CIDs are GIDs");
        let info = cid_font.get("CIDSystemInfo").unwrap().as_dict().unwrap();
        let string = |key: &str| info.get(key).and_then(Object::as_bytes).unwrap().to_vec();
        assert_eq!(
            (string("Registry"), string("Ordering")),
            (b"Adobe".to_vec(), b"Identity".to_vec())
        );
        let descriptor = named(cid_font, "FontDescriptor");
        let descriptor_dict = object(descriptor).as_dict().unwrap();
        assert!(descriptor_dict.get("FontFile2").is_none());
        let file3 = named(descriptor_dict, "FontFile3");
        let program = object(file3).as_stream().unwrap();
        assert_eq!(
            name(&program.dict, "Subtype").as_deref(),
            Some(&b"CIDFontType0C"[..])
        );
        assert!(program.dict.get("Length1").is_none());
        let to_unicode = named(font, "ToUnicode");
        for stream in [file3, to_unicode] {
            let dict = &object(stream).as_stream().unwrap().dict;
            let filter = name(dict, "Filter");
            assert_eq!(
                filter.as_deref(),
                Some(&b"FlateDecode"[..]),
                "{stream:?} deflated"
            );
        }
        let cut = pdf.stream(file3).unwrap().into_owned();
        assert_eq!(&cut[..2], [1, 0], "a CFF's major and minor version");
        let cmap = pdf.stream(to_unicode).unwrap();
        assert!(cmap.starts_with(b"/CIDInit /ProcSet findresource begin"));
        Walked {
            numbers: [type0, cid, descriptor, file3, to_unicode],
            cut,
        }
    }
}

/// Text in each script drawn in a CFF program embedded in a new document,
/// each way the program is written, reads back from the file saved as drawn:
/// the page's text, the font's widths the program's, and the font a
/// `/CIDFontType0` over the program cut to the glyphs drawn.
#[test]
fn text_drawn_in_an_embedded_cff_font_reads_back() {
    for (units, cff) in kinds() {
        let mut doc = Document::new();
        let font = doc.embed_font(program(units, cff)).unwrap();
        add(&mut doc, drawn_at(&font, &TEXTS));
        let file = doc.to_bytes().unwrap();
        assert_eq!(texts(&file), [TEXTS.concat()], "{cff:?}");
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let read = page_font(&pdf, 0);
        assert_eq!(read.id(), Some(number(&font)));
        widths_are_the_programs(&read, font.program(), &TEXTS);
        let walked = Walked::of(&file);
        assert_eq!(walked.numbers[0], number(&font));
        let numbers: std::collections::BTreeSet<_> = walked.numbers.into();
        assert_eq!(numbers.len(), 5);
        let drawn = glyphs_of(font.program(), &TEXTS);
        assert_eq!(glyph_count(&walked.cut), drawn, "{cff:?}");
    }
}

/// A second save, after more is drawn on a page added, writes the font
/// again at the same numbers, its program cut to the glyphs both pages
/// draw: the first page still reads as drawn.
#[test]
fn a_second_save_writes_the_cff_font_again_with_more() {
    for (units, cff) in kinds() {
        let mut doc = Document::new();
        let font = doc.embed_font(program(units, cff)).unwrap();
        add(&mut doc, drawn_at(&font, &TEXTS[..1]));
        let first = doc.to_bytes().unwrap();
        add(&mut doc, drawn_at(&font, &TEXTS[1..]));
        let second = doc.to_bytes().unwrap();
        assert_eq!(texts(&first), [TEXTS[0]]);
        assert_eq!(texts(&second), [TEXTS[0].to_owned(), TEXTS[1..].concat()]);

        let (one, two) = (Walked::of(&first), Walked::of(&second));
        assert_eq!(one.numbers[0], number(&font));
        assert_eq!(two.numbers, one.numbers, "the same objects");
        let program = font.program();
        assert_eq!(glyph_count(&one.cut), glyphs_of(program, &TEXTS[..1]));
        assert_eq!(glyph_count(&two.cut), glyphs_of(program, &TEXTS));
        let pdf = pdfs::from_bytes(&second[..]).unwrap();
        for page in 0..2 {
            widths_are_the_programs(&page_font(&pdf, page), program, &TEXTS);
        }
    }
}

/// `cff`, a `CFF ` table pdf-fixtures writes without subroutines, with
/// `glyph`'s charstring made one that uses `random` (Technical Note #5177,
/// §4.4) and as long as it was, so the table's other bytes stay where they
/// are: numbers pushed and dropped, then `random`, `drop` and `endchar`.
fn with_random(mut cff: Vec<u8>, glyph: u16) -> Vec<u8> {
    let at = index(&cff, charstrings(&cff)).0[usize::from(glyph)].clone();
    let tail = [12, 23, 12, 18, 14];
    let mut fill = at.len().checked_sub(tail.len()).unwrap();
    assert!(fill != 1 && fill != 2, "a charstring of {} bytes", at.len());
    let mut charstring = Vec::new();
    while fill > 0 {
        // 0, 108 or 0 pushed, in one, two or three bytes, then dropped: 3, 4
        // or 5 bytes, to fill any count but 1 and 2.
        let unit: &[u8] = match fill {
            3 | 6 => &[139, 12, 18],
            4 | 7 => &[247, 0, 12, 18],
            _ => &[28, 0, 0, 12, 18],
        };
        charstring.extend(unit);
        fill -= unit.len();
    }
    charstring.extend(tail);
    cff[at].copy_from_slice(&charstring);
    cff
}

/// A CFF program one of whose glyphs uses `random`, which no cut can keep,
/// is refused for that glyph, nothing reserved for it.
#[test]
fn a_cff_program_no_cut_keeps_is_refused() {
    let fixture = sample(1000);
    let cff = Cff {
        keying: CffKeying::Names,
        subrs: false,
    };
    let glyph = Program::open(fixture.build_cff(cff), 0)
        .unwrap()
        .glyph('A')
        .unwrap();
    let mut tables = fixture.cff_tables(cff);
    let table = tables
        .iter()
        .find(|(tag, _)| tag == b"CFF ")
        .unwrap()
        .1
        .clone();
    set(&mut tables, *b"CFF ", with_random(table, glyph));
    let program = sfnt(OTTO, &tables);

    let mut doc = Document::new();
    let before = doc.structure().max_id();
    let refused = doc
        .embed_font_with(program, 0, &embed::Options::default())
        .unwrap_err();
    match &refused {
        Error::Embed(embed::Error::Charstring { glyph: at, why }) => {
            assert_eq!(*at, glyph);
            assert!(why.contains("random"), "{why}");
        }
        other => panic!("refused as {other:?}"),
    }
    assert_eq!(doc.structure().max_id(), before, "nothing reserved");
}
