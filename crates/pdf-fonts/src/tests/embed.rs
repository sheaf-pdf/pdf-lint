//! TrueType and CFF-outline OpenType programs opened for embedding, built by hand: the
//! glyphs and codes text is drawn in, widths and heights, what a licence allows, each
//! refusal and what it stands before, and the programs they're cut to, read again by
//! skrifa, and a CFF program's by cff-font; the fonts a CFF program is written as, read
//! back; and the budget a CFF program's reading and cutting spend.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use cff_font::{FontSet, Keying};
use pdf_fixtures::font::{self, Cff, CffKeying, Glyph, OTTO, TRUETYPE, TrueType};
use pdf_objects::limits::{Bounds, BudgetExhausted};
use pdf_objects::{Dict, Object, dict};
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::types::{GlyphId, Tag};
use skrifa::raw::{FontRef, TableProvider};

use super::written::{placed, read};
use crate::embed::cff::{Stage, TOO_LONG, said};
use crate::embed::{
    Embedding, Error, Glyphs, Kind, Level, Options, Outlines, Program, Unmapped, write,
    write_within,
};
use crate::fixture::{
    OpenType, cff_with, cid_cff_with, cs, opentype, opentype_around, opentype_cid_program,
    opentype_program, renumbered_past_cff,
};
use crate::{FontMetrics, GlyphBox};

/// The sample program's glyphs: the character each draws, as `font::sample` lays them.
const SAMPLE: [(char, u16); 20] = [
    (' ', 1),
    ('A', 2),
    ('g', 3),
    ('H', 4),
    ('\u{C4}', 6),
    ('\u{1DE}', 8),
    ('\u{5E9}', 9),
    ('\u{5DC}', 10),
    ('\u{5D5}', 11),
    ('\u{5DD}', 12),
    ('\u{633}', 13),
    ('\u{644}', 14),
    ('\u{627}', 15),
    ('\u{645}', 16),
    ('\u{4E2D}', 300),
    ('\u{6587}', 301),
    ('\u{4E16}', 302),
    ('\u{754C}', 303),
    ('\u{1D11E}', 320),
    ('\u{A8}', 5),
];

/// The sample program at 1000 units an em, opened.
fn sample() -> Program {
    Program::open(font::sample(1000).build(), 0).unwrap()
}

/// What opening `program` refuses it for. Where it's opened, as with a check taken out,
/// it's cut to `drawn`, so that what the check stands before shows (a panic in the
/// subsetter, or a subset's size), and the test fails.
fn refused(program: Vec<u8>, drawn: impl IntoIterator<Item = u16>) -> Error {
    match Program::open(program, 0) {
        Err(error) => error,
        Ok(program) => {
            let mut glyphs = Glyphs::new();
            drawn.into_iter().for_each(|glyph| glyphs.insert(glyph, ""));
            let cut = program.subset(&glyphs).map(|subset| subset.program.len());
            panic!("opened, and cut to {cut:?} bytes");
        }
    }
}

/// `font`'s program with its table `tag` made `data`.
fn with(font: &TrueType, tag: &[u8; 4], data: Vec<u8>) -> Vec<u8> {
    let mut tables = font.tables();
    font::set(&mut tables, *tag, data);
    font::sfnt(TRUETYPE, &tables)
}

/// A program of 65,535 glyphs, each its own box, every glyph's advance in `hmtx`.
fn most_glyphs() -> &'static TrueType {
    static MOST: OnceLock<TrueType> = OnceLock::new();
    MOST.get_or_init(|| {
        let mut font = TrueType::new(1000);
        for i in 1..=65_534u16 {
            let x = (i % 500) as i16;
            font.glyph(Glyph::Box(x, 0, x + 100, 700), 600);
        }
        font
    })
}

/// Every character of the sample is drawn with the glyph `font::sample` gives it, from
/// format 12 where both subtables have it, and from format 4 where it's alone; one past
/// the BMP from format 12 alone.
#[test]
fn characters_are_their_glyphs() {
    let program = sample();
    for (c, glyph) in SAMPLE {
        assert_eq!(program.glyph(c), Some(glyph), "{c:?}");
    }
    let mut bmp = font::sample(1000);
    bmp.format_12 = false;
    let bmp = Program::open(bmp.build(), 0).unwrap();
    for (c, glyph) in SAMPLE {
        let expected = (u32::from(c) <= 0xFFFF).then_some(glyph);
        assert_eq!(bmp.glyph(c), expected, "{c:?}");
    }
    // None for a character it hasn't, a control character, and `.notdef`'s.
    for c in ['\n', 'Z', '\u{FE0F}', '\u{1F600}'] {
        assert_eq!(program.glyph(c), None, "{c:?}");
    }
    let mut zero = font::sample(1000);
    zero.map('Z', 0);
    // A glyph past the count is none too.
    zero.map('Y', 500);
    let zero = Program::open(zero.build(), 0).unwrap();
    assert_eq!((zero.glyph('Z'), zero.glyph('Y')), (None, None));
    assert_eq!(program.glyph_count(), 321);
}

/// Text's codes are two bytes a character, its glyph's number in the program high byte
/// first, a character past the BMP one glyph like any; the same each time, whatever was
/// drawn before.
#[test]
fn codes_are_the_programs_glyphs() {
    let program = sample();
    let text = "Ag 中文 שלום سلام 𝄞Ǟ";
    let codes = program.codes(text).unwrap();
    let expected: Vec<u8> = text
        .chars()
        .flat_map(|c| SAMPLE.iter().find(|s| s.0 == c).unwrap().1.to_be_bytes())
        .collect();
    assert_eq!(codes, expected);
    assert_eq!(codes.len(), 2 * text.chars().count());
    assert_eq!(program.codes("中𝄞").unwrap(), [0x01, 0x2C, 0x01, 0x40]);
    assert_eq!(program.codes("").unwrap(), b"");
    // Kept the same by a `Glyphs`, whatever it keeps already.
    let mut glyphs = Glyphs::new();
    glyphs.add(&program, "Hg").unwrap();
    assert_eq!(glyphs.add(&program, text).unwrap(), expected);
    assert_eq!(program.codes(text).unwrap(), expected);
}

/// A character the program has no glyph for is refused with where it is in bytes, and a
/// `Glyphs` keeps nothing of the text: a code point it hasn't, a variation selector it
/// doesn't map, a line feed.
#[test]
fn an_unmapped_character_is_refused() {
    let program = sample();
    let cases = [
        ("A中Z", 4, 'Z'),
        ("A\u{FE0F}", 1, '\u{FE0F}'),
        ("שלום\nA", 8, '\n'),
        ("𝄞\u{1F600}", 4, '\u{1F600}'),
    ];
    for (text, at, character) in cases {
        let refused = program.codes(text).unwrap_err();
        assert_eq!(refused, Unmapped { at, character }, "{text:?}");
        let mut glyphs = Glyphs::new();
        glyphs.add(&program, "g").unwrap();
        assert_eq!(glyphs.add(&program, text), Err(refused));
        assert_eq!(glyphs.len(), 1, "{text:?}");
        assert_eq!(program.subset(&glyphs).unwrap().glyphs, [0, 3]);
    }
    assert_eq!(
        program.codes("\u{1F600}").unwrap_err().to_string(),
        "U+1F600 at byte 0 has no glyph in the font program"
    );
}

/// A glyph's width is its advance a thousand times over the units per em, to the
/// nearest whole: at 1000 units and at 2048, half a thousandth up; a glyph past `hmtx`'s
/// advances takes the last's, and one past the count is 0.
#[test]
fn widths_are_thousandths_of_an_em() {
    let program = sample();
    let widths = [
        (0, 500.0),
        (1, 250.0),
        (2, 600.0),
        (9, 660.0),
        (300, 1000.0),
        (320, 580.0),
    ];
    for (glyph, width) in widths {
        assert_eq!(program.width(glyph), width, "{glyph}");
    }
    assert_eq!(program.width(321), 0.0);
    assert_eq!(program.width(u16::MAX), 0.0);

    let wide = font::sample(2048);
    let advances: Vec<u16> = wide.glyphs.iter().map(|g| g.1).collect();
    let wide = Program::open(wide.build(), 0).unwrap();
    // 600 at 2048 is 1229 units, and back 600.09765625, so 600.
    assert_eq!(advances[2], 1229);
    assert_eq!(wide.width(2), 600.0);
    for (glyph, &advance) in advances.iter().enumerate() {
        let width = (f64::from(advance) * 1000.0 / 2048.0).round() as f32;
        assert_eq!(wide.width(glyph as u16), width, "{glyph}");
    }
    // 1023 units is 499.51 thousandths, 1 is 0.49, 3 is 1.46 and 1025 is 500.49.
    let mut odd = TrueType::new(2048);
    for advance in [1023, 1, 3, 1025] {
        odd.glyph(Glyph::Empty, advance);
    }
    let odd = Program::open(odd.build(), 0).unwrap();
    assert_eq!([1, 2, 3, 4].map(|g| odd.width(g)), [500.0, 0.0, 1.0, 500.0]);

    let mut short = font::sample(1000);
    short.long_metrics = Some(3);
    let short = Program::open(short.build(), 0).unwrap();
    assert_eq!(
        [0, 1, 2, 3, 300].map(|g| short.width(g)),
        [500.0, 250.0, 600.0, 600.0, 600.0]
    );
}

/// Its heights are its `hhea`'s, or its `OS/2`'s typographic ones where it says to use
/// them, and its box its `head`'s, each in thousandths of an em.
#[test]
fn metrics_are_thousandths_of_an_em() {
    let program = sample();
    let bbox = GlyphBox::new(10.0, -400.0, 960.0, 1100.0);
    assert_eq!(
        program.metrics(),
        FontMetrics::new(800.0, -200.0, Some(bbox))
    );

    let mut typo = font::sample(2048);
    let os2 = typo.os2.as_mut().unwrap();
    os2.fs_selection = 0x0080;
    os2.typo_ascender = 1700;
    os2.typo_descender = -512;
    let typo = Program::open(typo.build(), 0).unwrap();
    let metrics = typo.metrics();
    assert_eq!(
        (metrics.ascent, metrics.descent),
        (1700.0 * 1000.0 / 2048.0, -250.0)
    );
    let bbox = metrics.bbox.unwrap();
    // The sample's box at 2048 units, rounded to them: 20, -819, 1966 and 2253.
    assert_eq!(
        [bbox.x0, bbox.y0],
        [20.0 * 1000.0 / 2048.0, -819.0 * 1000.0 / 2048.0]
    );
    assert_eq!(
        [bbox.x1, bbox.y1],
        [1966.0 * 1000.0 / 2048.0, 2253.0 * 1000.0 / 2048.0]
    );
}

/// What a licence allows is its `OS/2`'s `fsType`: each usage bit its level, the least
/// restrictive where more are set, and the subsetting and bitmap bits apart; a program
/// without an `OS/2` says nothing against it.
#[test]
fn embedding_is_the_fs_type() {
    let cases = [
        (0x0000, Level::Installable, true, false),
        (0x0002, Level::Restricted, true, false),
        (0x0004, Level::Preview, true, false),
        (0x0008, Level::Editable, true, false),
        (0x0006, Level::Preview, true, false),
        (0x000A, Level::Editable, true, false),
        (0x000E, Level::Editable, true, false),
        // Bit 0 is reserved, and says nothing.
        (0x0001, Level::Installable, true, false),
        (0x0100, Level::Installable, false, false),
        (0x0200, Level::Installable, true, true),
        (0x0302, Level::Restricted, false, true),
    ];
    for (fs_type, level, subsetting, bitmaps_only) in cases {
        let mut font = font::sample(1000);
        font.os2.as_mut().unwrap().fs_type = fs_type;
        for version in [0, 1, 2, 5] {
            font.os2.as_mut().unwrap().version = version;
            let program = Program::open(font.build(), 0).unwrap();
            let embedding = program.embedding();
            assert_eq!(embedding.level, level, "{fs_type:#06x}");
            assert_eq!(embedding.subsetting, subsetting, "{fs_type:#06x}");
            assert_eq!(embedding.bitmaps_only, bitmaps_only, "{fs_type:#06x}");
        }
    }
    let mut none = font::sample(1000);
    none.os2 = None;
    let none = Program::open(none.build(), 0).unwrap();
    assert_eq!(none.embedding(), sample().embedding());
    assert_eq!(none.embedding().level, Level::Installable);
}

/// Bytes that aren't an SFNT are refused as such; a face of one with its table
/// directory out of order or cut short for its directory, said so, as a viewer may
/// read it; and a face other than one a program has.
#[test]
fn what_isnt_a_program_or_its_face_is_refused() {
    let program = font::sample(1000).build();
    for bytes in [
        &b""[..],
        b"%!PS-AdobeFont-1.0: Times",
        &program[..10],
        &[0; 64],
    ] {
        assert_eq!(
            Program::open(bytes.to_vec(), 0).unwrap_err(),
            Error::NotSfnt
        );
    }
    // Its tables in the order given: `cvt ` before `cmap`.
    let mut tables = font::sample(1000).tables();
    tables.swap(1, 2);
    let unsorted = font::sfnt(TRUETYPE, &tables);
    assert!(FontRef::new(&unsorted).unwrap().head().is_ok());
    assert_eq!(Program::open(unsorted, 0).unwrap_err(), Error::Directory);
    // A directory counting more tables than it holds.
    let mut short = program.clone();
    short.truncate(12 + 16 * 3);
    assert_eq!(Program::open(short, 0).unwrap_err(), Error::Directory);
    assert_eq!(
        Error::Directory.to_string(),
        "the font program's table directory isn't in order of its tags, is cut short, \
         or isn't where its collection lists it"
    );
    assert_eq!(
        Error::NotSfnt.to_string(),
        "not a TrueType or OpenType font program, nor a collection of them"
    );

    assert_eq!(
        Program::open(program.clone(), 1).unwrap_err(),
        Error::Index { index: 1, faces: 1 }
    );
    let other = font::sample(2048).build();
    let pair = font::collection(&[program, other]);
    // Told apart by their boxes' left: 10 thousandths at 1000 units, 20 units at 2048.
    let left = |program: Program| program.metrics().bbox.unwrap().x0;
    assert_eq!(left(Program::open(pair.clone(), 1).unwrap()), 9.765_625);
    assert_eq!(left(Program::open(pair.clone(), 0).unwrap()), 10.0);
    for index in [2, u32::MAX] {
        let refused = Program::open(pair.clone(), index).unwrap_err();
        assert_eq!(refused, Error::Index { index, faces: 2 });
    }
    assert_eq!(
        Error::Index { index: 2, faces: 2 }.to_string(),
        "face 2 asked of a font program of 2"
    );
}

/// A collection of version 1.1, whose second list of faces read-fonts reads and the
/// subsetter doesn't: where the two lists put the face apart, it's refused, as what's
/// checked wouldn't be what's cut.
#[test]
fn a_face_two_lists_put_apart_is_refused() {
    let first = font::sample(1000).build();
    let second = font::sample(2048).build();
    let header = 12 + 4 + 4 + 4;
    let mut file = b"ttcf".to_vec();
    file.extend(0x0001_0001u32.to_be_bytes());
    file.extend(1u32.to_be_bytes());
    let at_first = header;
    let at_second = (header + first.len()).next_multiple_of(4);
    file.extend((at_first as u32).to_be_bytes());
    file.extend(1u32.to_be_bytes());
    file.extend((at_second as u32).to_be_bytes());
    file.extend(font::moved(&first, at_first));
    file.resize(at_second, 0);
    file.extend(font::moved(&second, at_second));
    // read-fonts takes the second list's face, at 2048 units an em.
    let read = FontRef::from_index(&file, 0).unwrap();
    assert_eq!(read.head().unwrap().units_per_em(), 2048);
    assert_eq!(
        Program::open(file.clone(), 0).unwrap_err(),
        Error::Directory
    );
    // Where both lists put it in one place, it's taken.
    file[12..16].copy_from_slice(&(at_second as u32).to_be_bytes());
    let bbox = Program::open(file, 0).unwrap().metrics().bbox.unwrap();
    assert_eq!(bbox.x0, 9.765_625);
}

/// A program whose outlines are neither TrueType's nor CFF's is refused, saying whose
/// they are; one with none at all lacks its `glyf`; and one whose `CFF ` doesn't read,
/// or is cut short, is malformed.
#[test]
fn outlines_other_than_truetypes_or_cffs_are_refused() {
    let font = font::sample(1000);
    let cases: [(&[[u8; 4]], Error); 6] = [
        (&[*b"CFF "], Error::Malformed { table: "CFF " }),
        (&[*b"CFF2"], Error::Outlines(Outlines::Cff2)),
        (&[*b"CBDT", *b"CBLC"], Error::Outlines(Outlines::Bitmaps)),
        (&[*b"EBDT", *b"EBLC"], Error::Outlines(Outlines::Bitmaps)),
        (&[*b"sbix"], Error::Outlines(Outlines::Bitmaps)),
        (&[], Error::Malformed { table: "glyf" }),
    ];
    for (added, error) in cases {
        let mut tables = font.tables();
        font::remove(&mut tables, *b"glyf");
        font::remove(&mut tables, *b"loca");
        for tag in added {
            font::set(&mut tables, *tag, vec![0, 1, 0, 0, 0, 0, 0, 0]);
        }
        let tag = if added.first() == Some(b"CFF ") {
            *b"OTTO"
        } else {
            TRUETYPE
        };
        let program = font::sfnt(tag, &tables);
        assert_eq!(Program::open(program, 0).unwrap_err(), error, "{added:?}");
    }
    // A `CFF ` beside a `glyf`: TrueType's, as the subsetter takes it.
    let both = with(&font, b"CFF ", vec![1, 0, 4, 4]);
    assert!(Program::open(both, 0).is_ok());
    // A program cut short within its `CFF `, whose record then reaches past it: its
    // `CFF ` malformed, not a `glyf` it never had.
    let cff = font.build_cff(Cff {
        keying: CffKeying::Names,
        subrs: false,
    });
    let Kind::Cff { at, len } = Program::open(cff.clone(), 0).unwrap().outlines else {
        panic!("a CFF program");
    };
    for end in [at + len - 1, at + len / 2, at + 1] {
        let short = Program::open(cff[..end].to_vec(), 0).unwrap_err();
        assert_eq!(short, Error::Malformed { table: "CFF " }, "{end}");
    }
    assert_eq!(
        Error::Outlines(Outlines::Cff2).to_string(),
        "the font program's outlines are CFF2, which aren't embedded"
    );
}

/// A table a program needs that's missing or doesn't read is refused, naming it.
#[test]
fn a_malformed_table_is_refused() {
    let font = font::sample(1000);
    let tables = font.tables();
    let table = |tag: &[u8; 4]| tables.iter().find(|t| &t.0 == tag).unwrap().1.clone();
    let cut = |tag: &[u8; 4], len: usize| {
        let mut data = table(tag);
        data.truncate(len);
        with(&font, tag, data)
    };
    let set = |tag: &[u8; 4], at: usize, value: u16| {
        let mut data = table(tag);
        data[at..at + 2].copy_from_slice(&value.to_be_bytes());
        with(&font, tag, data)
    };
    let missing = |tag: &[u8; 4]| {
        let mut tables = font.tables();
        font::remove(&mut tables, *tag);
        font::sfnt(TRUETYPE, &tables)
    };
    let cases = [
        (cut(b"head", 20), "head"),
        (set(b"head", 18, 0), "head"),
        (missing(b"head"), "head"),
        (cut(b"maxp", 4), "maxp"),
        (set(b"maxp", 4, 0), "maxp"),
        (cut(b"hhea", 10), "hhea"),
        (set(b"hhea", 34, 0), "hhea"),
        (missing(b"hhea"), "hhea"),
        (cut(b"hmtx", 4 * 320 + 2), "hmtx"),
        (missing(b"hmtx"), "hmtx"),
        (missing(b"loca"), "loca"),
    ];
    for (program, table) in cases {
        assert_eq!(
            Program::open(program, 0).unwrap_err(),
            Error::Malformed { table },
            "{table}"
        );
    }
    assert_eq!(
        Error::Malformed { table: "loca" }.to_string(),
        "the font program's `loca` table is missing or malformed"
    );
}

/// Units per em outside the 16 to 16,384 OpenType allows, of which FreeType, and so
/// PDFium, loads no program, are refused as it's opened, so that no font is written
/// whose glyphs a viewer draws in another; each end of the range is taken, its widths
/// a thousand times its advances over it.
#[test]
fn units_per_em_outside_opentypes_range_are_refused() {
    let font = font::sample(1000);
    let head = font
        .tables()
        .into_iter()
        .find(|t| &t.0 == b"head")
        .unwrap()
        .1;
    let at = |units: u16| {
        let mut head = head.clone();
        head[18..20].copy_from_slice(&units.to_be_bytes());
        with(&font, b"head", head)
    };
    for units in [0, 1, 15, 16_385, 65_136, u16::MAX] {
        let refused = Program::open(at(units), 0).unwrap_err();
        assert_eq!(refused, Error::Malformed { table: "head" }, "{units}");
    }
    for (units, width) in [(16, 37_500.0), (16_384, 37.0)] {
        let program = Program::open(at(units), 0).unwrap();
        assert_eq!(program.width(2), width, "{units}");
    }
}

/// A composite naming every glyph number to 65,535, in a program of 65,535 glyphs, is
/// refused as it's opened: cut, the subsetter would number past 65,535 glyphs.
#[test]
fn a_composite_past_the_glyphs_is_refused() {
    let mut font = TrueType::new(1000);
    let mut composite = vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 100, 0, 100];
    for glyph in 0..=u16::MAX {
        // Its offsets bytes, x and y values; more after it but the last.
        let flags: u16 = if glyph < u16::MAX { 0x0022 } else { 0x0002 };
        composite.extend(flags.to_be_bytes());
        composite.extend(glyph.to_be_bytes());
        composite.extend([0, 0]);
    }
    font.glyph(Glyph::Raw(composite), 500);
    while font.glyphs.len() < 65_535 {
        font.glyph(Glyph::Empty, 500);
    }
    let program = font.build();
    let error = refused(program, 0..u16::MAX);
    assert_eq!(error, Error::Malformed { table: "glyf" });

    // One component past the count of a small program is refused alike; one at the
    // count's last glyph isn't.
    for (component, opens) in [(323, false), (322, true)] {
        let mut small = font::sample(1000);
        small.glyph(Glyph::Composite(vec![(2, 0, 0), (component, 0, 0)]), 500);
        small.glyph(Glyph::Box(0, 0, 100, 100), 500);
        let program = small.build();
        match opens {
            true => {
                let program = Program::open(program, 0).unwrap();
                let mut glyphs = Glyphs::new();
                glyphs.insert(321, "x");
                assert_eq!(program.subset(&glyphs).unwrap().glyphs, [0, 2, 321, 322]);
            }
            false => assert_eq!(refused(program, 0..323), Error::Malformed { table: "glyf" }),
        }
    }
}

/// A `loca` placing every even glyph on the same 3 KiB, every odd one backwards, is
/// refused as it's opened: cut to the even glyphs, it would write some 100 MB from a
/// program of 3 KiB's glyphs.
#[test]
fn a_loca_whose_glyphs_overlap_is_refused() {
    let mut font = TrueType::new(1000);
    while font.glyphs.len() < 65_535 {
        font.glyph(Glyph::Empty, 500);
    }
    font.long_loca = true;
    let points: Vec<(i16, i16, bool)> = (0..611).map(|i| (i, i % 7, true)).collect();
    let mut glyph = font::simple(&points);
    glyph.resize(3072, 0);
    let loca: Vec<u8> = (0..=65_535u32)
        .flat_map(|i| (if i % 2 == 0 { 0u32 } else { 3072 }).to_be_bytes())
        .collect();
    let mut tables = font.tables();
    font::set(&mut tables, *b"glyf", glyph);
    font::set(&mut tables, *b"loca", loca);
    let program = font::sfnt(TRUETYPE, &tables);
    assert!(program.len() < 600 << 10);
    let even = (0..u16::MAX).step_by(2);
    assert_eq!(refused(program, even), Error::Malformed { table: "loca" });

    // Glyphs one after another, `loca`'s last entry at `glyf`'s end, aren't.
    let mut exact = font::sample(1000);
    exact.long_loca = true;
    assert!(Program::open(exact.build(), 0).is_ok());
}

/// The sample program with a `name` table of `records` over `storage`.
fn named(records: &[[u16; 6]], storage: &[u8]) -> Vec<u8> {
    with(
        &font::sample(1000),
        b"name",
        font::name_table(records, storage),
    )
}

/// A record the subsetter keeps: Windows' Unicode, US English, name `id`.
fn kept(id: u16, length: u16, offset: u16) -> [u16; 6] {
    [3, 1, 0x409, id, length, offset]
}

/// 65,536 bytes of storage, no two runs of them alike.
fn storage() -> Vec<u8> {
    (0..=0xFFFFu32).map(|i| (i % 251) as u8).collect()
}

/// Each program refused as it's opened for its `name`, as cutting it would overflow;
/// each edge opened and cut, its `name` read again.
fn names_refused(overflows: &[Vec<u8>], edges: &[Vec<u8>]) {
    for program in overflows {
        let error = refused(program.clone(), 0..321);
        assert_eq!(error, Error::Malformed { table: "name" });
    }
    for program in edges {
        let program = Program::open(program.clone(), 0).unwrap();
        let cut = program.whole().unwrap();
        assert!(FontRef::new(&cut.program).unwrap().name().is_ok());
    }
}

/// A record the subsetter keeps reaching past 65,535 bytes, which it adds in 16 bits, is
/// refused, of each Unicode platform it keeps; one reaching 65,535 is taken.
#[test]
fn a_name_record_past_65535_bytes_is_refused() {
    let storage = storage();
    let overflows = [
        named(&[kept(1, 1, 0xFFFF)], &storage),
        named(&[[0, 3, 0, 6, 1, 0xFFFF]], &storage),
        named(&[[3, 10, 0x409, 14, 1, 0xFFFF]], &storage),
    ];
    names_refused(
        &overflows,
        &[named(&[kept(1, 1, 0xFFFE)], &storage[..0xFFFF])],
    );
}

/// More records the subsetter keeps than 65,535 bytes holds, with its header, which it
/// counts in 16 bits, are refused: 5,461; 5,460 are taken, and so are 5,461 it doesn't
/// keep.
#[test]
fn more_name_records_than_a_table_holds_are_refused() {
    let overflows = [named(&[kept(1, 2, 0)].repeat(5461), &[0, 1])];
    let edges = [
        named(&[kept(1, 2, 0)].repeat(5460), &[0, 1]),
        named(&[[1, 0, 0, 1, 2, 0]].repeat(5461), &[0, 1]),
    ];
    names_refused(&overflows, &edges);
}

/// Distinct strings the subsetter keeps past 65,535 bytes together, which it adds in 16
/// bits, are refused; 65,535 are taken, and a string kept twice is counted once.
#[test]
fn name_strings_past_65535_bytes_are_refused() {
    let storage = storage();
    let overflows = [named(
        &[kept(1, 40_000, 0), kept(4, 30_000, 35_535)],
        &storage,
    )];
    let edges = [
        named(
            &[kept(1, 40_000, 0), kept(4, 25_535, 40_000)],
            &storage[..0xFFFF],
        ),
        named(
            &[kept(1, 40_000, 0), kept(4, 40_000, 0)],
            &storage[..40_000],
        ),
    ];
    names_refused(&overflows, &edges);
}

/// A `name` table too short for its header or its records, or with a kept string past
/// it, is refused; records the subsetter doesn't keep aren't read, and a table of a
/// version but 0, which it keeps whole, isn't either.
#[test]
fn a_name_table_cut_short_is_refused() {
    let font = font::sample(1000);
    let short = [
        named(&[kept(1, 2, 0)], &[]),
        with(&font, b"name", vec![0, 0, 0, 3, 0, 42, 0, 3]),
        with(&font, b"name", vec![0]),
        with(&font, b"name", vec![0, 0, 0, 0, 0, 99]),
    ];
    for program in short {
        let error = Program::open(program, 0).unwrap_err();
        assert_eq!(error, Error::Malformed { table: "name" });
    }
    // Macintosh's record, and a name past 14, each past the table.
    let unkept = named(&[[1, 0, 0, 1, 1, 0xFFFF], kept(15, 1, 0xFFFF)], &[]);
    assert!(Program::open(unkept, 0).is_ok());
    assert!(Program::open(with(&font, b"name", vec![0, 1, 0xFF, 0xFF]), 0).is_ok());
}

/// A `Glyphs` holding a glyph past the program's count, as one of another program
/// would, is refused as the program is cut, also beside the 65,535 a program can have.
#[test]
fn glyphs_past_the_count_are_refused() {
    let program = sample();
    let mut glyphs = Glyphs::new();
    glyphs.add(&program, "Ag").unwrap();
    glyphs.insert(321, "x");
    let error = program.subset(&glyphs).unwrap_err();
    assert_eq!(
        error,
        Error::Glyph {
            glyph: 321,
            count: 321
        }
    );
    assert_eq!(
        error.to_string(),
        "glyph 321 is past the font program's 321 glyphs"
    );

    let most = Program::open(most_glyphs().build(), 0).unwrap();
    let mut every = Glyphs::new();
    (0..=u16::MAX).for_each(|glyph| every.insert(glyph, "x"));
    let error = most.subset(&every).unwrap_err();
    assert_eq!(
        error,
        Error::Glyph {
            glyph: 65_535,
            count: 65_535
        }
    );
}

/// A glyph a cut couldn't take, drawn or not, is refused as the program is opened, so
/// that every glyph of a program opened is cut: a composite cut short after its
/// component's number, or before its records; a glyph of one byte; a `loca` without
/// the last glyph's end; and `.notdef`'s entries reversed, which every cut keeps.
#[test]
fn a_glyph_a_cut_couldnt_take_is_refused() {
    let raw = [
        vec![0xFF, 0xFF, 0, 0, 0, 0, 0, 9, 0, 9, 0, 0x21, 0, 2],
        vec![0xFF, 0xFF, 0, 0, 0, 0],
    ];
    for data in raw {
        let mut font = font::sample(1000);
        let glyph = font.glyph(Glyph::Raw(data), 500);
        let error = refused(font.build(), [glyph]);
        assert_eq!(error, Error::Malformed { table: "glyf" });
    }

    let mut font = font::sample(1000);
    font.long_loca = true;
    let tables = font.tables();
    let loca = tables.iter().find(|t| &t.0 == b"loca").unwrap().1.clone();
    // The last glyph one byte long.
    let mut one = loca.clone();
    let start = u32::from_be_bytes(one[4 * 320..4 * 321].try_into().unwrap());
    one[4 * 321..].copy_from_slice(&(start + 1).to_be_bytes());
    let error = refused(with(&font, b"loca", one), [320]);
    assert_eq!(error, Error::Malformed { table: "glyf" });
    // The last glyph has no end.
    let mut short = loca.clone();
    short.truncate(loca.len() - 4);
    let error = refused(with(&font, b"loca", short), [2, 320]);
    assert_eq!(error, Error::Malformed { table: "loca" });
    // `.notdef` starts past where it ends.
    let mut reversed = loca;
    let end = u32::from_be_bytes(reversed[4..8].try_into().unwrap());
    reversed[..4].copy_from_slice(&(end + 2).to_be_bytes());
    let error = refused(with(&font, b"loca", reversed), []);
    assert_eq!(error, Error::Malformed { table: "loca" });
}

/// A table a cut rewrites is refused as the program is opened where the cut would
/// refuse it or write it wrong: an `hmtx` without the last glyph's side bearing; an
/// `hhea` past its 36 bytes, over whose last two the advances' count is written; a
/// `maxp` of version 0.5, written as 1.0 over its six bytes; a `post` too short for
/// its version, its header or its names, or of version 2.0 naming fewer glyphs than
/// the program has. Each as OpenType has it is taken, and a `post` of version 3.
#[test]
fn a_table_a_cut_couldnt_rewrite_is_refused() {
    let mut font = font::sample(1000);
    font.long_metrics = Some(300);
    font.post.names = true;
    let tables = font.tables();
    let table = |tag: &[u8; 4]| tables.iter().find(|t| &t.0 == tag).unwrap().1.clone();
    let mut hmtx = table(b"hmtx");
    assert_eq!(hmtx.len(), 4 * 300 + 2 * 21);
    hmtx.truncate(hmtx.len() - 2);
    let mut hhea = table(b"hhea");
    hhea.extend([0, 0, 0, 0]);
    let mut maxp = table(b"maxp");
    maxp.truncate(6);
    maxp[..4].copy_from_slice(&0x0000_5000u32.to_be_bytes());
    let post = table(b"post");
    let mut fewer = post[..34].to_vec();
    fewer[32..34].copy_from_slice(&3u16.to_be_bytes());
    fewer.extend([0, 0, 0, 1, 0, 2]);
    let mut past = post[..34].to_vec();
    past.extend([0, 0]);
    let cases = [
        (b"hmtx", hmtx, "hmtx"),
        (b"hhea", hhea, "hhea"),
        (b"maxp", maxp, "maxp"),
        (b"post", post[..33].to_vec(), "post"),
        (b"post", past, "post"),
        (b"post", fewer, "post"),
        (b"post", vec![0, 2], "post"),
    ];
    for (tag, data, table) in cases {
        let error = refused(with(&font, tag, data), [2, 4, 320]);
        assert_eq!(error, Error::Malformed { table }, "{table}");
    }
    let mut version_3 = post[..32].to_vec();
    version_3[..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    for program in [font.build(), with(&font, b"post", version_3)] {
        let program = Program::open(program, 0).unwrap();
        assert_eq!(program.whole().unwrap().glyphs.len(), 321);
    }
}

/// A `post` naming more glyphs by names of its own than the 65,278 a cut numbers them
/// to in 16 bits is refused as the program is opened; one naming that many is cut
/// whole.
#[test]
fn a_post_naming_more_than_a_cut_numbers_is_refused() {
    let most = most_glyphs();
    let post = |own: usize| {
        let mut post = 0x0002_0000u32.to_be_bytes().to_vec();
        post.extend([0; 28]);
        post.extend(65_535u16.to_be_bytes());
        // An index past the 258 standard names, a name of its own, then `.notdef`'s.
        let indexes = std::iter::repeat_n(258u16, own).chain(std::iter::repeat(0));
        post.extend(indexes.take(65_535).flat_map(u16::to_be_bytes));
        post
    };
    let error = refused(with(most, b"post", post(65_279)), 0..u16::MAX);
    assert_eq!(error, Error::Malformed { table: "post" });
    let program = Program::open(with(most, b"post", post(65_278)), 0).unwrap();
    assert_eq!(program.whole().unwrap().glyphs.len(), 65_535);
}

/// A pen that keeps each command an outline draws.
#[derive(Default)]
struct Commands(Vec<String>);

impl OutlinePen for Commands {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("M {x} {y}"));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(format!("L {x} {y}"));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.push(format!("Q {cx0} {cy0} {x} {y}"));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.push(format!("C {cx0} {cy0} {cx1} {cy1} {x} {y}"));
    }
    fn close(&mut self) {
        self.0.push("Z".into());
    }
}

/// Glyph `glyph`'s outline in `font`, unscaled, as skrifa draws it.
fn outline(font: &FontRef<'_>, glyph: u16) -> Vec<String> {
    let mut pen = Commands::default();
    let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
    let glyph = font
        .outline_glyphs()
        .get(GlyphId::new(u32::from(glyph)))
        .unwrap();
    glyph.draw(settings, &mut pen).unwrap();
    pen.0
}

/// A program cut to what's drawn holds exactly `.notdef`, the glyphs drawn and their
/// composites' components, two deep, in order of their numbers in the program; each
/// draws as it did, its advance as it was; it has no `cmap`, and the tables a CIDFont's
/// program needs, its hinting tables where the program has them.
#[test]
fn the_subset_is_the_glyphs_drawn() {
    for hinting in [true, false] {
        let mut font = font::sample(1000);
        font.hinting = hinting;
        let program = Program::open(font.build(), 0).unwrap();
        let mut glyphs = Glyphs::new();
        glyphs.add(&program, "\u{1DE}H中").unwrap();
        let subset = program.subset(&glyphs).unwrap();
        assert_eq!(subset.glyphs, [0, 2, 4, 5, 6, 7, 8, 300]);

        let original = FontRef::new(&program.data).unwrap();
        let cut = FontRef::new(&subset.program).unwrap();
        assert_eq!(cut.maxp().unwrap().num_glyphs(), 8);
        let advances = cut.glyph_metrics(Size::unscaled(), LocationRef::default());
        for (new, &old) in subset.glyphs.iter().enumerate() {
            assert_eq!(outline(&cut, new as u16), outline(&original, old), "{old}");
            let advance = advances.advance_width(GlyphId::new(new as u32));
            assert_eq!(advance, Some(program.width(old)), "{old}");
        }
        // Ǟ, now glyph 6, is A's box and two more, each drawn alike.
        assert_eq!(outline(&cut, 6).len(), 3 * outline(&cut, 1).len());
        let has = |tag: &[u8; 4]| cut.table_data(Tag::new(tag)).is_some();
        assert!(!has(b"cmap") && !has(b"OS/2"));
        for tag in [
            b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"name", b"post",
        ] {
            assert!(has(tag), "{tag:?}");
        }
        for tag in [b"cvt ", b"fpgm", b"prep"] {
            assert_eq!(has(tag), hinting, "{tag:?}");
        }
    }
}

/// The same glyphs cut to the same bytes whatever order they were drawn in, and
/// however often; `.notdef` alone where nothing is.
#[test]
fn the_subset_is_the_same_in_any_order() {
    let program = sample();
    let texts = ["Ag中𝄞שלום", "𝄞中gA", "םולש", "AAAA𝄞gggg中ש", "לוםש"];
    let mut cut = Vec::new();
    for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
        let mut glyphs = Glyphs::new();
        for i in order {
            glyphs.add(&program, texts[i]).unwrap();
        }
        cut.push(program.subset(&glyphs).unwrap().program);
    }
    let mut glyphs = Glyphs::new();
    glyphs.add(&program, texts[3]).unwrap();
    glyphs.add(&program, texts[4]).unwrap();
    cut.push(program.subset(&glyphs).unwrap().program);
    assert!(cut.iter().all(|c| *c == cut[0]));

    let none = program.subset(&Glyphs::new()).unwrap();
    assert_eq!(none.glyphs, [0]);
    assert_eq!(
        FontRef::new(&none.program)
            .unwrap()
            .maxp()
            .unwrap()
            .num_glyphs(),
        1
    );
}

/// The whole program is every glyph in its own order, each drawn as it was; drawing
/// every glyph cuts the same.
#[test]
fn the_whole_program_is_every_glyph() {
    let program = sample();
    let whole = program.whole().unwrap();
    assert_eq!(whole.glyphs, (0..321).collect::<Vec<_>>());
    let original = FontRef::new(&program.data).unwrap();
    let cut = FontRef::new(&whole.program).unwrap();
    assert_eq!(cut.maxp().unwrap().num_glyphs(), 321);
    for glyph in [0, 2, 6, 8, 300, 320] {
        assert_eq!(outline(&cut, glyph), outline(&original, glyph));
    }
    let mut every = Glyphs::new();
    (0..321).for_each(|glyph| every.insert(glyph, "x"));
    assert_eq!(program.subset(&every).unwrap().program, whole.program);
}

/// A program of 65,535 glyphs, every one drawn, is cut to all of them, and what's
/// written is the program's size and a constant at most: its `hmtx` each glyph's
/// advance and its `loca` long, at most six bytes a glyph more than it had.
#[test]
fn every_glyph_of_the_most_is_cut_within_the_programs_size() {
    let bytes = most_glyphs().build();
    let program = Program::open(bytes.clone(), 0).unwrap();
    assert_eq!(program.glyph_count(), 65_535);
    let mut every = Glyphs::new();
    (0..u16::MAX).for_each(|glyph| every.insert(glyph, "x"));
    let subset = program.subset(&every).unwrap();
    assert_eq!(subset.glyphs.len(), 65_535);
    assert!(subset.program.len() <= bytes.len() + 6 * 65_536);
    let cut = FontRef::new(&subset.program).unwrap();
    assert_eq!(cut.maxp().unwrap().num_glyphs(), 65_535);
    let original = FontRef::new(&bytes).unwrap();
    for glyph in [1, 499, 500, 65_534] {
        assert_eq!(outline(&cut, glyph), outline(&original, glyph));
    }
}

/// A `Glyphs` keeps a glyph's smallest text, as `str` orders them, whatever order the
/// texts came in; text of any length by its number.
#[test]
fn glyphs_keep_the_smallest_text() {
    let program = sample();
    let mut glyphs = Glyphs::new();
    assert!(glyphs.is_empty());
    glyphs.insert(2, "B");
    glyphs.add(&program, "A").unwrap();
    glyphs.insert(2, "C");
    glyphs.insert(3, "fi");
    glyphs.insert(3, "f");
    assert_eq!(glyphs.len(), 2);
    assert_eq!(glyphs.texts.get(&2).map(String::as_str), Some("A"));
    assert_eq!(glyphs.texts.get(&3).map(String::as_str), Some("f"));
}

/// Glyphs gathered apart join to the same whichever is joined into which, and in
/// whatever order: a glyph both keep keeps the smaller text. Read back, they come in
/// the order of their numbers, each with its text.
#[test]
fn glyphs_merge_to_the_same_in_any_order() {
    let program = sample();
    let mut first = Glyphs::new();
    first.add(&program, "Ag").unwrap();
    first.insert(9, "fi");
    let mut second = Glyphs::new();
    second.add(&program, "HA").unwrap();
    second.insert(9, "f");
    second.insert(300, "\u{4E2D}");
    let mut third = Glyphs::new();
    third.insert(2, "a");

    let mut one = first.clone();
    one.merge(&second);
    one.merge(&third);
    let mut other = third.clone();
    other.merge(&second);
    other.merge(&first);
    let read: Vec<(u16, &str)> = (&one).into_iter().collect();
    assert_eq!(read, other.iter().collect::<Vec<_>>());
    assert_eq!(
        read,
        [(2, "A"), (3, "g"), (4, "H"), (9, "f"), (300, "\u{4E2D}")]
    );
    assert_eq!(one.iter().len(), 5);
    assert_eq!(one.iter().next_back(), Some((300, "\u{4E2D}")));
    assert_eq!(one.len(), 5);

    // Nothing joined, nothing changed; joined with itself, the same.
    let mut same = first.clone();
    same.merge(&Glyphs::new());
    same.merge(&first);
    assert_eq!(
        same.iter().collect::<Vec<_>>(),
        first.iter().collect::<Vec<_>>()
    );
    assert!(Glyphs::new().iter().next().is_none());
}

/// `Debug` says how much: a program by its counts, never a byte of it,
/// glyphs drawn by their count, and names and a text of 2,000 bytes never
/// whole (the crate's bound, `hygiene`).
#[test]
fn debug_says_how_much_bounded() {
    let long = crate::hygiene::long();
    let mut font = font::sample(1000);
    font.names = vec![(4, format!("F{long}")), (6, format!("P{long}"))];
    let program = Program::open(font.build(), 0).unwrap();
    let mut glyphs = Glyphs::new();
    glyphs.add(&program, "AgH").unwrap();
    glyphs.insert(7, &long);
    let printed = format!(
        "{program:?} {glyphs:?} {:?} {:?}",
        glyphs.iter(),
        program.clone()
    );
    crate::hygiene::bounded("Program and Glyphs", &printed);
    assert!(
        printed.contains("glyphs: 321") && printed.contains("len: 4"),
        "{printed}"
    );
    let embedding = Embedding::of(0);
    assert!(format!("{embedding:?}").contains("Installable"));

    let cff = Cff {
        keying: CffKeying::Names,
        subrs: false,
    };
    let program = Program::open(font.build_cff(cff), 0).unwrap();
    let printed = format!("{program:?}");
    assert!(!printed.contains("MARKER"), "{printed}");
    assert!(printed.contains("outlines: Cff { at: "), "{printed}");
}

/// A program and the glyphs drawn in it may be shared by threads drawing pages.
#[test]
fn programs_and_glyphs_are_send_and_sync() {
    fn shared<T: Send + Sync>() {}
    shared::<Program>();
    shared::<Glyphs>();
    shared::<crate::embed::GlyphsIter<'static>>();
    shared::<Error>();
    shared::<Arc<Program>>();
}

/// pdf-fixtures' CFF-outline programs, each named, with the TrueType program each is the
/// twin of: each sample under names, and CIDs (never the glyphs' numbers) of two Font
/// DICTs, and, at 2048 units an em, CIDs whose `FontMatrix` is their Font DICTs' and not
/// the Top DICT's; each with subroutines and without.
fn cff_fixtures() -> Vec<(String, TrueType, Vec<u8>)> {
    let mut fixtures = Vec::new();
    for (name, font) in [
        ("sample-1000", font::sample(1000)),
        ("sample-2048", font::sample(2048)),
        ("latin-1000", font::latin(1000)),
    ] {
        let cids = |matrix_in_font_dicts| CffKeying::Cids {
            font_dicts: 2,
            matrix_in_font_dicts,
        };
        let mut keyings = vec![("names", CffKeying::Names), ("cids", cids(false))];
        if font.units_per_em != 1000 {
            keyings.push(("cids-font-dict-matrix", cids(true)));
        }
        for (keying_name, keying) in keyings {
            for subrs in [false, true] {
                let program = font.build_cff(Cff { keying, subrs });
                let name = format!("{name} {keying_name} subrs {subrs}");
                fixtures.push((name, font.clone(), program));
            }
        }
    }
    fixtures
}

/// Every character `font`'s `cmap` maps, in its order.
fn every_character(font: &TrueType) -> String {
    font.cmap.iter().map(|&(c, _)| c).collect()
}

/// The box glyph `glyph` of `font` draws, in thousandths of an em: a box's, a
/// contour's points', or the union of a composite's components', each moved; none for
/// an empty glyph.
pub(super) fn drawn_box(font: &TrueType, glyph: u16) -> Option<GlyphBox> {
    let em = |v: i16| f32::from(v) * 1000.0 / f32::from(font.units_per_em);
    match &font.glyphs[usize::from(glyph)].0 {
        Glyph::Empty | Glyph::Raw(_) => None,
        &Glyph::Box(x0, y0, x1, y1) => Some(GlyphBox::new(em(x0), em(y0), em(x1), em(y1))),
        Glyph::Points(points) => {
            let xs = points.iter().map(|p| em(p.0));
            let ys = points.iter().map(|p| em(p.1));
            Some(GlyphBox::new(
                xs.clone().reduce(f32::min)?,
                ys.clone().reduce(f32::min)?,
                xs.reduce(f32::max)?,
                ys.reduce(f32::max)?,
            ))
        }
        Glyph::Composite(parts) => (parts.iter())
            .filter_map(|&(part, dx, dy)| {
                let b = drawn_box(font, part)?;
                let (dx, dy) = (em(dx), em(dy));
                Some(GlyphBox::new(b.x0 + dx, b.y0 + dy, b.x1 + dx, b.y1 + dy))
            })
            .reduce(|a, b| {
                GlyphBox::new(
                    a.x0.min(b.x0),
                    a.y0.min(b.y0),
                    a.x1.max(b.x1),
                    a.y1.max(b.y1),
                )
            }),
    }
}

/// A CFF program opens as its TrueType twin does: its glyphs, each glyph's width, a
/// text's codes, its heights, box and licence; its `CFF ` where its directory puts it.
/// pdf-fonts' own, of four glyphs and no `OS/2` or `name`, opens too, its `post` naming
/// its glyphs or not.
#[test]
fn cff_programs_open_as_their_truetype_twins() {
    for (name, font, bytes) in cff_fixtures() {
        let program = Program::open(bytes.clone(), 0).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let twin = Program::open(font.build(), 0).unwrap();
        let read = FontRef::new(&bytes).unwrap();
        let table = read.table_data(Tag::new(b"CFF ")).unwrap();
        assert_eq!(
            program.outlines.cff(&bytes),
            Some(table.as_bytes()),
            "{name}"
        );
        assert_eq!(program.glyph_count(), twin.glyph_count(), "{name}");
        for glyph in 0..=program.glyph_count() {
            assert_eq!(program.width(glyph), twin.width(glyph), "{name} {glyph}");
        }
        let text = every_character(&font);
        assert_eq!(program.codes(&text), twin.codes(&text), "{name}");
        assert_eq!(program.metrics(), twin.metrics(), "{name}");
        assert_eq!(program.embedding(), twin.embedding(), "{name}");
    }
    for post_names in [false, true] {
        let bytes = opentype_program(OpenType {
            post_names,
            cmap: true,
        });
        let program = Program::open(bytes, 0).unwrap();
        assert_eq!(program.glyph_count(), 4);
        assert_eq!((program.width(2), program.width(4)), (500.0, 0.0));
        assert_eq!(program.codes("A").unwrap(), [0, 2]);
        assert_eq!(program.embedding(), Embedding::of(0));
    }
}

/// `objects`, a CFF program's font written under `options`, `kept` the glyphs its
/// program holds, are `twins`, its TrueType twin's font written so, but for the
/// program: its CIDFont a CIDFontType0 with no `/CIDToGIDMap`, its descriptor's program
/// its `/FontFile3`, of `/Subtype /CIDFontType0C`, no `/Length1`, and its name its
/// CFF's own, `name 6` here, behind a tag of its own where it's cut. The `/FontFile3`
/// is read by cff-font with no fault: one font, named so, a CIDFont of
/// Adobe-Identity-0 whose charset gives each glyph kept, in order, its number in
/// `source` as its CID; each glyph's charstring analysed as its source glyph's is.
fn written_as_cff(
    name: &str,
    objects: &[Object],
    twins: &[Object],
    source: &[u8],
    kept: &[u16],
    options: Options,
) {
    let dict = |objects: &[Object], i: usize| objects[i].as_dict().unwrap().clone();
    fn data(objects: &[Object], i: usize) -> Option<&[u8]> {
        objects[i].as_stream().unwrap().data.bytes()
    }
    assert_eq!(objects.len(), 5 + usize::from(options.cid_set), "{name}");
    let base_font = dict(objects, 1).get("BaseFont").unwrap().clone();
    let base_name = base_font.as_name().unwrap();
    let twins_name = dict(twins, 0)
        .get("BaseFont")
        .unwrap()
        .as_name()
        .unwrap()
        .to_vec();
    match options.whole {
        true => assert_eq!(base_name, twins_name, "{name}"),
        false => {
            assert!(base_name[..6].iter().all(u8::is_ascii_uppercase), "{name}");
            assert_eq!(base_name[6..], twins_name[6..], "{name}");
            assert_ne!(base_name[..6], twins_name[..6], "{name}");
        }
    }
    // A Type 0 font over a CIDFontType0 named its CIDFont's, a hyphen and its CMap's
    // (ISO 32000-2, 9.7.6.1, Table 119).
    let mut type0 = dict(twins, 0);
    let type0_name = [base_name, b"-Identity-H"].concat();
    type0.set("BaseFont", Object::name(type0_name));
    assert_eq!(dict(objects, 0), type0, "{name}");
    let cid_font = dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("CIDFontType0"),
        "BaseFont" => base_font.clone(),
        "CIDSystemInfo" => dict! {
            "Registry" => Object::text("Adobe"),
            "Ordering" => Object::text("Identity"),
            "Supplement" => 0,
        },
        "FontDescriptor" => Object::reference(2),
        "W" => dict(twins, 1).get("W").unwrap().clone(),
    };
    assert_eq!(dict(objects, 1), cid_font, "{name}");
    let mut descriptor = Dict::new();
    for (key, value) in dict(twins, 2).iter() {
        match key {
            b"FontName" => descriptor.push("FontName", base_font.clone()),
            b"FontFile2" => descriptor.push("FontFile3", Object::reference(3)),
            b"CIDSet" => descriptor.push("CIDSet", Object::reference(5)),
            key => descriptor.push(key.to_vec(), value.clone()),
        }
    }
    assert_eq!(dict(objects, 2), descriptor, "{name}");
    let program = data(objects, 3).unwrap();
    let file = dict! {
        "Subtype" => Object::name("CIDFontType0C"),
        "Length" => program.len() as i64,
    };
    assert_eq!(dict(objects, 3), file, "{name}");
    assert_eq!(objects[4], twins[4], "{name}");
    if options.cid_set {
        let last = usize::from(*kept.last().unwrap());
        let mut bits = vec![0u8; (last + 1).div_ceil(8)];
        kept.iter()
            .for_each(|&g| bits[usize::from(g / 8)] |= 0x80 >> (g % 8));
        assert_eq!(data(objects, 5), Some(&bits[..]), "{name}");
    }

    let mut budget = cff_font::Budget::default();
    let mut faults = Vec::new();
    let set = FontSet::read(program, &mut budget, &mut faults).unwrap();
    assert_eq!(set.font_count(), 1, "{name}");
    let own = if options.whole {
        base_name
    } else {
        &base_name[7..]
    };
    assert_eq!(set.name(0), Some(own), "{name}");
    let font = set.font(0, &mut budget, &mut faults).unwrap();
    assert!(font.is_cid(), "{name}");
    let ros = font.ros().unwrap();
    assert_eq!(font.string(ros.registry), Some(&b"Adobe"[..]), "{name}");
    assert_eq!(font.string(ros.ordering), Some(&b"Identity"[..]), "{name}");
    assert_eq!(ros.supplement.integer(), Some(0), "{name}");
    let cids: Vec<Option<u16>> = (0..font.glyph_count() as u16)
        .map(|g| font.charset().cid(g))
        .collect();
    let expected: Vec<Option<u16>> = kept.iter().copied().map(Some).collect();
    assert_eq!(cids, expected, "{name}");
    let mut source_budget = cff_font::Budget::default();
    let source_set = FontSet::read(source, &mut source_budget, ()).unwrap();
    let source_font = source_set.font(0, &mut source_budget, ()).unwrap();
    for (new, &old) in (0..).zip(kept) {
        let glyph = font.glyph(new, &mut budget, &mut faults).unwrap();
        let given = source_font.glyph(old, &mut source_budget, ()).unwrap();
        let analysed =
            |glyph: cff_font::charstring::Glyph| (glyph.stems(), glyph.width(), glyph.components());
        assert_eq!(analysed(glyph), analysed(given), "{name} glyph {old}");
    }
    assert!(faults.is_empty(), "{name}: {faults:?}");
}

/// A CFF program is written as a Type 0 font over a CIDFontType0 and a `/FontFile3` of
/// `/CIDFontType0C`, cut and whole, with a `/CIDSet` and without, as
/// [`written_as_cff`] holds it to its TrueType twin's; read back by this crate's reader
/// with no fault, each glyph's width and text as drawn, and, with `programs`, each
/// glyph's box the box the fixture drew, which neither cff-font nor the writer made,
/// the same cut as whole. The same glyphs drawn in any order write the same objects.
#[test]
fn cff_programs_are_written_cut_and_whole() {
    for (name, font, bytes) in cff_fixtures() {
        let program = Program::open(bytes.clone(), 0).unwrap();
        let twin = Program::open(font.build(), 0).unwrap();
        let source = program.outlines.cff(&bytes).unwrap();
        let text = every_character(&font);
        let mut glyphs = Glyphs::new();
        let codes = glyphs.add(&program, &text).unwrap();
        let mut boxes = Vec::new();
        for bits in 0..4 {
            let options = Options {
                cid_set: bits & 1 != 0,
                whole: bits & 2 != 0,
                ..Options::default()
            };
            let objects = write(&program, &glyphs, &options).unwrap();
            let twins = write(&twin, &glyphs, &options).unwrap();
            let kept: Vec<u16> = match options.whole {
                true => (0..program.glyph_count()).collect(),
                false => std::iter::once(0)
                    .chain(glyphs.iter().map(|g| g.0))
                    .collect(),
            };
            written_as_cff(&name, &objects, &twins, source, &kept, options);

            let read = read(&placed(&objects, 1), 1);
            let twin_read = super::written::read(&placed(&twins, 1), 1);
            assert_eq!(read.text(&codes).as_deref(), Some(&*text), "{name}");
            let mut drawn = Vec::new();
            for (glyph, text) in &glyphs {
                let code = u32::from(glyph);
                assert_eq!(read.width(code), program.width(glyph), "{name} {glyph}");
                assert_eq!(read.code_text(code).as_deref(), Some(text), "{name}");
                let boxed = read.char_box(code);
                assert_eq!(
                    boxed.is_some(),
                    cfg!(feature = "programs"),
                    "{name} {glyph}"
                );
                // The TrueType twin's, read from its `glyf`; and the box the fixture
                // drew, each side within a 64th of itself and a unit, as PDFium, and
                // so the reader, moves a CIDFont's box's sides by its arithmetic.
                assert_eq!(boxed, twin_read.char_box(code), "{name} glyph {glyph}");
                if let (Some(b), Some(drawn)) = (boxed, drawn_box(&font, glyph)) {
                    let read = [b.x0, b.y0, b.x1, b.y1];
                    let sides = [drawn.x0, drawn.y0, drawn.x1, drawn.y1];
                    for (read, side) in read.into_iter().zip(sides) {
                        let near = (read - side).abs() <= side.abs() / 64.0 + 1.0;
                        assert!(near, "{name} glyph {glyph}: {b:?} drawn {drawn:?}");
                    }
                }
                drawn.push(boxed);
            }
            boxes.push(drawn);
        }
        assert!(boxes.iter().all(|b| *b == boxes[0]), "{name}");

        // Drawn in another order, the same objects.
        let mut again = Glyphs::new();
        for c in text.chars().rev() {
            again.add(&program, &c.to_string()).unwrap();
        }
        let options = Options::default();
        assert_eq!(
            write(&program, &again, &options),
            write(&program, &glyphs, &options),
            "{name}"
        );
    }
}

/// A face of a collection whose outlines are CFF's opens and is written as the same
/// program alone is, its `CFF ` found where the collection holds it: whole, the same
/// objects; cut, the same program and widths, under a tag of its own, as a tag is of
/// the bytes the face is read from and its number. A face past the collection's is
/// refused.
#[test]
fn a_cff_face_of_a_collection_is_written_as_the_face_alone() {
    let cids = CffKeying::Cids {
        font_dicts: 2,
        matrix_in_font_dicts: true,
    };
    let faces = [
        font::sample(1000).build_cff(Cff {
            keying: CffKeying::Names,
            subrs: true,
        }),
        font::sample(2048).build_cff(Cff {
            keying: cids,
            subrs: false,
        }),
    ];
    let collection = font::collection(&faces);
    let whole = Options {
        whole: true,
        ..Options::default()
    };
    for (index, face) in (0..).zip(&faces) {
        let member = Program::open(collection.clone(), index).unwrap();
        let alone = Program::open(face.clone(), 0).unwrap();
        let Kind::Cff { at, .. } = member.outlines else {
            panic!("face {index}: {member:?}");
        };
        assert!(at > face.len() * usize::try_from(index).unwrap(), "{index}");
        assert_eq!(
            member.outlines.cff(&collection),
            alone.outlines.cff(face),
            "{index}"
        );
        let mut glyphs = Glyphs::new();
        let codes = glyphs.add(&member, "Ag H\u{C4}").unwrap();
        assert_eq!(alone.codes("Ag H\u{C4}").unwrap(), codes);
        let written = write(&member, &glyphs, &whole).unwrap();
        assert_eq!(written, write(&alone, &glyphs, &whole).unwrap(), "{index}");
        let cut = write(&member, &glyphs, &Options::default()).unwrap();
        let alone_cut = write(&alone, &glyphs, &Options::default()).unwrap();
        assert_eq!(cut[3], alone_cut[3], "{index}");
        let widths = |objects: &[Object]| objects[1].as_dict().unwrap().get("W").cloned();
        assert_eq!(widths(&cut), widths(&alone_cut), "{index}");
        let name = |objects: &[Object]| {
            let dict = objects[1].as_dict().unwrap();
            dict.get("BaseFont").unwrap().as_name().unwrap().to_vec()
        };
        assert_eq!(name(&cut)[6..], name(&alone_cut)[6..], "{index}");
        let read = read(&placed(&cut, 1), 1);
        assert_eq!(read.text(&codes).as_deref(), Some("Ag H\u{C4}"), "{index}");
    }
    let past = Program::open(collection, 2).unwrap_err();
    assert_eq!(past, Error::Index { index: 2, faces: 2 });
}

/// A font written of `program`, a CFF one, `text` drawn in it, under `options`: its
/// CIDFont's `/BaseFont`, which its descriptor's `/FontName` is too, and its Type 0
/// font's with `-Identity-H` after it.
fn written_name(program: &[u8], text: &str, options: &Options) -> String {
    let program = Program::open(program.to_vec(), 0).unwrap();
    let mut glyphs = Glyphs::new();
    glyphs.add(&program, text).unwrap();
    let objects = write(&program, &glyphs, options).unwrap();
    let name = |i: usize, key: &str| {
        let dict = objects[i].as_dict().unwrap();
        String::from_utf8(dict.get(key).unwrap().as_name().unwrap().to_vec()).unwrap()
    };
    assert_eq!(name(1, "BaseFont"), name(2, "FontName"));
    assert_eq!(name(0, "BaseFont"), name(1, "BaseFont") + "-Identity-H");
    name(1, "BaseFont")
}

/// A CFF program is named by its CFF's own name, its CIDFont program's (ISO 32000-2,
/// 9.7.4.1), behind a tag where it's cut: not by its `name` table's PostScript name,
/// where the two differ, as each but the first face of a collection sharing one `CFF `
/// can. Where nothing of the CFF's name is what a PDF name holds unescaped, by its
/// PostScript name; then its full name; then `Unnamed`. pdf-fonts' own, of no `name`
/// table, by its CFF's, `Fix`.
#[test]
fn a_cff_program_is_named_by_its_cff() {
    let font = font::sample(1000);
    let mut tables = font.cff_tables(Cff {
        keying: CffKeying::Names,
        subrs: false,
    });
    let names = font::names_table(&[(4, "Face Full"), (6, "Face-PostScript")]);
    font::set(&mut tables, *b"name", names);
    let whole = Options {
        whole: true,
        ..Options::default()
    };
    let named = |tables: &[([u8; 4], Vec<u8>)], options: &Options| {
        written_name(&font::sfnt(OTTO, tables), "Ag", options)
    };
    assert_eq!(named(&tables, &whole), "FixtureSans-Regular");
    let cut = named(&tables, &Options::default());
    assert!(cut[..6].bytes().all(|b| b.is_ascii_uppercase()), "{cut}");
    assert_eq!(&cut[6..], "+FixtureSans-Regular");

    // The CFF's name the delimiters a name escapes, alone.
    let cff = &mut tables.iter_mut().find(|t| &t.0 == b"CFF ").unwrap().1;
    let own = b"FixtureSans-Regular";
    let at = cff.windows(own.len()).position(|w| w == own).unwrap();
    cff[at..at + own.len()].copy_from_slice(b"()<>[]{}/%#()<>[]{}");
    assert_eq!(named(&tables, &whole), "Face-PostScript");
    assert_eq!(
        &named(&tables, &Options::default())[6..],
        "+Face-PostScript"
    );
    // A name past what a name holds: 109 bytes of it, so that the Type 0 font's, its
    // tag's, its `+` and its `-Identity-H` among it, is 127.
    let long = "P".repeat(200);
    font::set(&mut tables, *b"name", font::names_table(&[(6, &long)]));
    assert_eq!(named(&tables, &whole), long[..109]);
    let cut = named(&tables, &Options::default());
    assert_eq!((cut.len(), &cut[7..]), (116, &long[..109]));
    font::set(
        &mut tables,
        *b"name",
        font::names_table(&[(4, "Face Full")]),
    );
    assert_eq!(named(&tables, &whole), "FaceFull");
    font::remove(&mut tables, *b"name");
    assert_eq!(named(&tables, &whole), "Unnamed");

    let own = opentype_program(OpenType {
        post_names: false,
        cmap: true,
    });
    assert_eq!(written_name(&own, "A", &whole), "Fix");
}

/// A CFF program whose licence asks to be embedded whole is written whole, every glyph,
/// whether it's asked to be cut or not; one restricted to its owner's leave, or to its
/// bitmaps, is refused unless the caller has the right, and written as any is with it.
#[test]
fn a_cff_programs_licence_is_kept() {
    let with = |fs_type: u16| {
        let mut font = font::sample(1000);
        let mut os2 = font::Os2::new(1000);
        os2.fs_type = fs_type;
        font.os2 = Some(os2);
        let cff = Cff {
            keying: CffKeying::Names,
            subrs: true,
        };
        Program::open(font.build_cff(cff), 0).unwrap()
    };
    let whole_only = with(0x0100);
    assert!(!whole_only.embedding().subsetting);
    let mut glyphs = Glyphs::new();
    glyphs.add(&whole_only, "Ag").unwrap();
    let cut = write(&whole_only, &glyphs, &Options::default()).unwrap();
    let whole = Options {
        whole: true,
        ..Options::default()
    };
    assert_eq!(cut, write(&whole_only, &glyphs, &whole).unwrap());
    let program = cut[3].as_stream().unwrap().data.bytes().unwrap();
    let mut budget = cff_font::Budget::default();
    let set = FontSet::read(program, &mut budget, ()).unwrap();
    assert_eq!(set.font(0, &mut budget, ()).unwrap().glyph_count(), 321);
    assert_eq!(set.name(0), Some(&b"FixtureSans-Regular"[..]));

    // Whole, as a cut's tag is of the program's bytes, its `OS/2` among them.
    let licensed = Options {
        licensed: true,
        whole: true,
        ..Options::default()
    };
    for fs_type in [0x0002, 0x0200] {
        let restricted = with(fs_type);
        let refused = write(&restricted, &glyphs, &Options::default());
        assert_eq!(refused, Err(Error::Restricted(restricted.embedding())));
        let given = write(&restricted, &glyphs, &licensed).unwrap();
        assert_eq!(given, write(&with(0), &glyphs, &whole).unwrap());
    }
}

/// pdf-fonts' bare CFF of four glyphs, `.notdef`, the space, `A` and `g`, the space's
/// and `A`'s charstrings `space` and `a`, its local subroutines `subrs`, its Top DICT's
/// first entries `first` and its set of `fonts` fonts, as an OpenType program.
fn cff_of(space: &[u8], a: &[u8], subrs: &[Vec<u8>], first: &[u8], fonts: usize) -> Vec<u8> {
    let line = [cs(&[0, 0]), vec![21], cs(&[10, 10]), vec![5, 14]].concat();
    let charstrings = [vec![14], space.to_vec(), a.to_vec(), line];
    let cff = cff_with(&charstrings, &[1, 34, 72], subrs, first, fonts);
    let of = OpenType {
        post_names: false,
        cmap: true,
    };
    opentype(cff, of)
}

/// `program`'s `CFF ` read by cff-font, every glyph analysed: each fault it tells.
fn faults_of(program: &[u8]) -> Vec<cff_font::Fault> {
    let read = FontRef::new(program).unwrap();
    let table = read.table_data(Tag::new(b"CFF ")).unwrap();
    let mut budget = cff_font::Budget::default();
    let mut faults = Vec::new();
    let set = FontSet::read(table.as_bytes(), &mut budget, &mut faults).unwrap();
    let font = set.font(0, &mut budget, &mut faults).unwrap();
    for glyph in 0..font.glyph_count() as u16 {
        let _ = font.glyph(glyph, &mut budget, &mut faults);
    }
    faults.into_iter().map(|(_, fault)| fault).collect()
}

/// A CFF program is refused as it's opened for what a cut of it would refuse or write
/// wrong: a glyph using `random`, calling a subroutine by a number computed as it runs,
/// or accented by `seac`, whose components a CID-keyed font can't name, each with the
/// glyph and why; charstrings of Type 1; a set of two fonts; a `CFF ` of other than its
/// `maxp`'s glyphs; and one cff-font reads with a fault: a glyph without `endchar`, a
/// CIDFont's Font DICT with no Private DICT, and pdf-fonts' own CIDFont, whose charset
/// gives two glyphs one CID.
#[test]
fn a_cff_program_a_cut_would_refuse_is_refused() {
    let line = |end: &[u8]| [cs(&[0, 0]), vec![21], cs(&[10, 10]), vec![5], end.to_vec()].concat();
    let random = line(&[12, 23, 12, 18, 14]);
    let computed = [cs(&[0, 0]), vec![21], cs(&[-107, 0]), vec![12, 10, 10, 14]].concat();
    let subr = [cs(&[10, 10]), vec![5, 11]].concat();
    let seac = [cs(&[0, 0, 65, 103]), vec![14]].concat();
    let charstring = |glyph, why| Error::Charstring { glyph, why };
    let malformed = Error::Malformed { table: "CFF " };
    let cases = [
        (
            "random",
            cff_of(&[14], &random, &[], &[], 1),
            charstring(2, "it uses `random`, whose numbers no subset can keep"),
        ),
        (
            "computed",
            cff_of(&[14], &computed, &[subr], &[], 1),
            charstring(2, "a subroutine's number is computed as it runs"),
        ),
        (
            "seac",
            cff_of(&seac, &line(&[14]), &[], &[], 1),
            charstring(
                1,
                "it's an accented glyph by `seac`, which a CID-keyed font can't name",
            ),
        ),
        (
            "type-1",
            cff_of(&[14], &line(&[14]), &[], &[140, 12, 6], 1),
            malformed.clone(),
        ),
        (
            "two-fonts",
            cff_of(&[14], &line(&[14]), &[], &[], 2),
            malformed.clone(),
        ),
        (
            "no-endchar",
            cff_of(&[14], &line(&[]), &[], &[], 1),
            malformed.clone(),
        ),
        (
            "cid-twice",
            opentype_cid_program(OpenType {
                post_names: false,
                cmap: true,
            }),
            malformed.clone(),
        ),
    ];
    for (name, program, error) in cases {
        let refused = Program::open(program.clone(), 0).unwrap_err();
        assert_eq!(refused, error, "{name}");
        assert!(!refused.to_string().is_empty());
        match name {
            "no-endchar" => assert_eq!(faults_of(&program), [cff_font::Fault::NoEnd]),
            "cid-twice" => assert!(
                faults_of(&program)
                    .iter()
                    .any(|f| matches!(f, cff_font::Fault::RepeatedGlyph(_))),
                "{name}"
            ),
            _ => assert_eq!(faults_of(&program), [], "{name}"),
        }
    }
    assert_eq!(
        charstring(2, TOO_LONG).to_string(),
        "the font program's glyph 2 can't be embedded: its program, or a subroutine it \
         calls, is past the 65,535 bytes a charstring may be"
    );

    // A `CFF ` of 321 glyphs where its `maxp` counts 320.
    let font = font::sample(1000);
    let cff = Cff {
        keying: CffKeying::Names,
        subrs: false,
    };
    let mut tables = font.cff_tables(cff);
    let mut maxp = 0x0000_5000u32.to_be_bytes().to_vec();
    maxp.extend(320u16.to_be_bytes());
    font::set(&mut tables, *b"maxp", maxp);
    let refused = Program::open(font::sfnt(OTTO, &tables), 0).unwrap_err();
    assert_eq!(refused, Error::Malformed { table: "maxp" });

    // A CIDFont's one Font DICT made empty: its INDEX's last offset its first.
    let cids = Cff {
        keying: CffKeying::Cids {
            font_dicts: 1,
            matrix_in_font_dicts: false,
        },
        subrs: false,
    };
    let mut tables = font.cff_tables(cids);
    let cff = &mut tables.iter_mut().find(|t| &t.0 == b"CFF ").unwrap().1;
    let mut budget = cff_font::Budget::default();
    let set = FontSet::read(cff, &mut budget, ()).unwrap();
    let top = set.font(0, &mut budget, ()).unwrap();
    let at = top
        .top_dict()
        .integer(cff_font::dict::Operator::FdArray)
        .unwrap() as usize;
    drop(top);
    let (count, size) = (&cff[at..at + 2], usize::from(cff[at + 2]));
    assert_eq!(count, [0, 1]);
    let last = at + 3 + size;
    cff[last..last + size - 1].fill(0);
    cff[last + size - 1] = 1;
    let program = font::sfnt(OTTO, &tables);
    assert!(faults_of(&program).contains(&cff_font::Fault::NoPrivate));
    let refused = Program::open(program, 0).unwrap_err();
    assert_eq!(refused, malformed);
}

/// A CFF program whose `FontMatrix` draws its glyphs at other than the units per em its
/// `head` gives is refused as it's opened, as a reader draws the program given by its
/// `head` and the `CFF ` written by its matrix: pdf-fixtures' tables of 1,000 and 2,048
/// units, keyed by names and by CIDs, their matrix in the Top DICT and in the Font
/// DICTs, each under a `head` of its own units and of others. And pdf-fonts' CIDFont of
/// a matrix in its Top DICT, in its Font DICT or in both, opened only where the one it
/// draws by, as PDFium does, is one scale alone, the scale of the `head`'s units: where
/// both give one, the Font DICT's must be the identity.
#[test]
fn a_cff_program_drawn_at_other_than_its_units_per_em_is_refused() {
    let malformed = Err(Error::Malformed { table: "CFF " });
    let opened = |cff: Vec<u8>, glyphs: u16, units: u16| {
        Program::open(opentype_around(cff, glyphs, units, None), 0).map(|p| p.glyph_count())
    };
    for units in [1000u16, 2048] {
        let font = font::sample(units);
        let glyphs = font.glyphs.len() as u16;
        let cids = |matrix_in_font_dicts| CffKeying::Cids {
            font_dicts: 2,
            matrix_in_font_dicts,
        };
        for keying in [CffKeying::Names, cids(false), cids(true)] {
            let tables = font.cff_tables(Cff {
                keying,
                subrs: false,
            });
            let cff = tables.into_iter().find(|t| &t.0 == b"CFF ").unwrap().1;
            for head in [1000u16, 2000, 2048] {
                let expected = match head == units {
                    true => Ok(glyphs),
                    false => malformed.clone(),
                };
                let outcome = opened(cff.clone(), glyphs, head);
                assert_eq!(outcome, expected, "{units} {keying:?} under {head}");
            }
        }
    }

    // pdf-fonts' CIDFont of four glyphs, its charset made to give each a CID of its own.
    let cid = |top: Option<[&str; 6]>, own: Option<[&str; 6]>| {
        let mut cff = cid_cff_with(top, own);
        let charset = [0u8, 0, 5, 0, 5, 0, 7];
        let at = cff
            .windows(charset.len())
            .position(|w| w == charset)
            .unwrap();
        cff[at + 4] = 6;
        cff
    };
    let thousandth = ["0.001", "0", "0", "0.001", "0", "0"];
    let two = ["0.002", "0", "0", "0.002", "0", "0"];
    let one = ["1", "0", "0", "1", "0", "0"];
    let sheared = ["0.001", "0", "0.0005", "0.001", "0", "0"];
    let moved = ["0.001", "0", "0", "0.001", "5", "0"];
    let wide = ["0.002", "0", "0", "0.001", "0", "0"];
    let flipped = ["-0.001", "0", "0", "-0.001", "0", "0"];
    let near = ["0.000488281", "0", "0", "0.000488281", "0", "0"];
    for (top, own, units, opens) in [
        (None, None, 1000, true),
        (None, None, 2000, false),
        (Some(two), None, 500, true),
        (Some(two), None, 1000, false),
        (None, Some(two), 500, true),
        (Some(thousandth), Some(one), 1000, true),
        // Drawn by PDFium as neither their product nor the scale alone.
        (Some(one), Some(thousandth), 1000, false),
        (Some(thousandth), Some(two), 1000, false),
        (Some(thousandth), Some(thousandth), 1000, false),
        (Some(sheared), None, 1000, false),
        (Some(moved), None, 1000, false),
        (None, Some(wide), 1000, false),
        (None, Some(flipped), 1000, false),
        // 1 / 2,048 to six digits.
        (Some(near), None, 2048, true),
    ] {
        let outcome = opened(cid(top, own), 4, units);
        let expected = match opens {
            true => Ok(4),
            false => malformed.clone(),
        };
        assert_eq!(outcome, expected, "{top:?} {own:?} under {units}");
    }
}

/// How cff-font is asked to cut a program, as the embedder asks: each glyph by its own
/// number, of Adobe-Identity-0.
const KEYING: Keying<'static> = Keying::Cid {
    cids: cff_font::Cids::Gid,
    collection: cff_font::Collection::ADOBE_IDENTITY,
};

/// The work cff-font does reading `program`'s `CFF ` and cutting it to `glyphs`, its
/// faults heard by a sink that keeps the first, as the embedder's does; and the cut's
/// bytes, or the error that stopped it.
fn cff_work(program: &[u8], glyphs: &[u16]) -> (u64, Result<usize, cff_font::Error>) {
    let read = FontRef::new(program).unwrap();
    let table = read.table_data(Tag::new(b"CFF ")).unwrap();
    let mut budget = cff_font::Budget::default();
    let mut first: Option<(cff_font::Place, cff_font::Fault)> = None;
    let set = FontSet::read(table.as_bytes(), &mut budget, &mut first).unwrap();
    let font = set.font(0, &mut budget, &mut first).unwrap();
    let mut out = Vec::new();
    let subset = font.subset(glyphs, KEYING, &mut budget, &mut first, &mut out);
    let cut = subset
        .map(|subset| subset.release(&mut budget))
        .map(|()| out.len());
    font.release(&mut budget);
    assert_eq!(first, None);
    (budget.work_used(), cut)
}

/// The least of `up_to` for which `fits` holds, where it holds of each past it.
fn least(up_to: usize, fits: impl Fn(usize) -> bool) -> usize {
    let (mut low, mut high) = (0, up_to);
    assert!(fits(high));
    while low < high {
        let mid = low + (high - low) / 2;
        match fits(mid) {
            true => high = mid,
            false => low = mid + 1,
        }
    }
    low
}

/// A CFF program's reading and cutting are charged to the budget they're given, the
/// work cff-font does and no more, at `open` and at a write, as the write's stream is
/// charged to its memory; and a refusal's work too. A TrueType program's charge
/// nothing, and are written the same within any budget as without one.
#[test]
fn a_cff_programs_work_is_charged_back() {
    for (name, _, bytes) in cff_fixtures() {
        let mut budget = Bounds::DEFAULT.budget();
        let program = Program::open_within(bytes.clone(), 0, &mut budget).unwrap();
        let all: Vec<u16> = (0..program.glyph_count()).collect();
        let (opened, whole) = cff_work(&bytes, &all);
        assert_eq!(
            (budget.work_used(), budget.memory_used()),
            (opened, 0),
            "{name}"
        );
        let mut glyphs = Glyphs::new();
        glyphs.add(&program, "Ag").unwrap();
        let options = Options::default();
        let objects = write_within(&program, &glyphs, &options, &mut budget).unwrap();
        assert_eq!(
            objects,
            write(&program, &glyphs, &options).unwrap(),
            "{name}"
        );
        // The glyphs drawn, as the writer gives them: cff-font keeps `.notdef`.
        let kept: Vec<u16> = glyphs.iter().map(|g| g.0).collect();
        let (cut_work, cut) = cff_work(&bytes, &kept);
        let file = objects[3].as_stream().unwrap().data.bytes().unwrap().len();
        assert_eq!(cut, Ok(file), "{name}");
        let used = (budget.work_used(), budget.memory_used());
        assert_eq!(used, (opened + cut_work, file), "{name}");
        assert!(whole.unwrap() >= file, "{name}");
    }

    // A refusal's: the work done until `random` was met.
    let random = [
        cs(&[0, 0]),
        vec![21, 12, 23, 12, 18],
        cs(&[10, 10]),
        vec![5, 14],
    ]
    .concat();
    let program = cff_of(&[14], &random, &[], &[], 1);
    let mut budget = Bounds::DEFAULT.budget();
    let refused = Program::open_within(program.clone(), 0, &mut budget);
    assert!(matches!(refused, Err(Error::Charstring { glyph: 2, .. })));
    let (work, cut) = cff_work(&program, &[0, 1, 2, 3]);
    assert!(matches!(
        cut,
        Err(cff_font::Error::Charstring { glyph: 2, .. })
    ));
    assert_eq!((budget.work_used(), budget.memory_used()), (work, 0));

    // A TrueType program's, within nothing at all.
    let font = font::sample(1000);
    let none = Bounds::DEFAULT
        .with_work(0)
        .with_memory(0)
        .with_stream_bytes(0);
    let mut budget = none.budget();
    let program = Program::open_within(font.build(), 0, &mut budget).unwrap();
    assert!(program.outlines == Kind::TrueType);
    let mut glyphs = Glyphs::new();
    glyphs.add(&program, &every_character(&font)).unwrap();
    for bits in 0..4 {
        let options = Options {
            cid_set: bits & 1 != 0,
            whole: bits & 2 != 0,
            ..Options::default()
        };
        let objects = write_within(&program, &glyphs, &options, &mut budget);
        assert_eq!(objects, write(&program, &glyphs, &options));
    }
    assert_eq!((budget.work_used(), budget.memory_used()), (0, 0));
}

/// A CFF program's cut whose glyph's charstring would be past the 65,535 bytes a
/// charstring may be once its subroutines' numbers are written anew for it, which
/// `open`'s whole cut can't find, is written whole, as `Options::whole` writes it, its
/// work the cut's and the whole's, and refused only where the budget can't pay for
/// both: pdf-fonts' program whose glyph 1, the space's, is so cut without glyph 2, the
/// `!`'s, and isn't with it.
#[test]
fn a_cut_too_long_once_renumbered_is_written_whole() {
    let bytes = opentype_around(renumbered_past_cff(3), 3, 1000, None);
    let (opening, whole) = cff_work(&bytes, &[0, 1, 2]);
    assert!(whole.is_ok(), "{whole:?}");
    let (cut_work, cut) = cff_work(&bytes, &[1]);
    assert!(
        matches!(
            cut,
            Err(cff_font::Error::Charstring {
                glyph: 1,
                why: cff_font::Refusal::TooLong { .. },
                ..
            })
        ),
        "{cut:?}"
    );
    let mut budget = Bounds::DEFAULT.budget();
    let program = Program::open_within(bytes.clone(), 0, &mut budget).unwrap();
    assert_eq!(budget.work_used(), opening);
    let drawn = |text: &str| {
        let mut glyphs = Glyphs::new();
        glyphs.add(&program, text).unwrap();
        glyphs
    };
    let space = drawn(" ");
    for cid_set in [false, true] {
        let options = Options {
            cid_set,
            ..Options::default()
        };
        let mut budget = Bounds::DEFAULT.budget();
        let written = write_within(&program, &space, &options, &mut budget).unwrap();
        let whole = Options {
            whole: true,
            ..options
        };
        assert_eq!(written, write(&program, &space, &whole).unwrap());
        let file = written[3].as_stream().unwrap().data.bytes().unwrap().len();
        let used = (budget.work_used(), budget.memory_used());
        assert_eq!(used, (cut_work + opening, file));
        let name = written[1].as_dict().unwrap().get("BaseFont").unwrap();
        assert_eq!(name.as_name(), Some(&b"Fix"[..]));
        let read = read(&placed(&written, 1), 1);
        assert_eq!(read.code_text(1).as_deref(), Some(" "));
    }

    // With glyph 2, a cut, named behind a tag.
    let both = drawn(" !");
    let cut = write(&program, &both, &Options::default()).unwrap();
    let name = cut[1].as_dict().unwrap().get("BaseFont").unwrap();
    let name = name.as_name().unwrap();
    assert_eq!((name.len(), name[6]), (10, b'+'), "{name:?}");

    // Within less work than the cut's and the whole's, refused for it.
    let bounds = Bounds::DEFAULT.with_work(cut_work + opening - 1);
    let refused = write_within(&program, &space, &Options::default(), &mut bounds.budget());
    assert!(
        matches!(refused, Err(Error::Budget(BudgetExhausted::Work { .. }))),
        "{refused:?}"
    );

    // The fuzz body's seed of it: its 95 glyphs that the `cmap` maps, cut without the
    // 96th, too long.
    let seed = opentype_around(renumbered_past_cff(97), 97, 1000, None);
    let mapped: Vec<u16> = (1..96).collect();
    let (_, cut) = cff_work(&seed, &mapped);
    let too_long = matches!(
        cut,
        Err(cff_font::Error::Charstring {
            glyph: 1,
            why: cff_font::Refusal::TooLong { .. },
            ..
        })
    );
    assert!(too_long, "{cut:?}");
    assert!(cff_work(&seed, &[1, 96]).1.is_ok());
}

/// The four of a [`Budget`]'s bounds a CFF program's reading and cutting may come to,
/// each refusing it there, as [`Error::Budget`], or [`Error::Limit`] for a stream past
/// the stream's own cap, the work the call did charged all the same: the work at
/// `open` and at a write; the memory at `open`, by what cff-font holds as it works
/// and by the whole cut it makes and lets go, which is no stream, so that a program is
/// opened under a `stream_bytes` its whole cut is past; the memory at a write; and the
/// `stream_bytes` at a write, past which the stream alone is refused.
#[test]
fn a_cff_program_is_refused_at_each_bound() {
    // pdf-fixtures' latin face, of long charstrings, whole and cut to the space and
    // `A` and `g`.
    let font = font::latin(1000);
    let cff = Cff {
        keying: CffKeying::Cids {
            font_dicts: 2,
            matrix_in_font_dicts: false,
        },
        subrs: false,
    };
    let bytes = font.build_cff(cff);
    let all: Vec<u16> = (0..font.glyphs.len() as u16).collect();
    let (open_work, whole) = cff_work(&bytes, &all);
    let whole = whole.unwrap();
    let mut glyphs = Glyphs::new();
    let opened = Program::open(bytes.clone(), 0).unwrap();
    glyphs.add(&opened, " Ag").unwrap();
    let kept: Vec<u16> = glyphs.iter().map(|g| g.0).collect();
    let (write_work, cut) = cff_work(&bytes, &kept);
    let cut = cut.unwrap();
    let options = Options::default();
    let open = |bounds: Bounds| {
        let mut budget = bounds.budget();
        let opened = Program::open_within(bytes.clone(), 0, &mut budget);
        (opened, budget)
    };
    let written = |bounds: Bounds| {
        let (opened, mut budget) = open(bounds);
        let written = write_within(&opened.unwrap(), &glyphs, &options, &mut budget);
        (written, budget)
    };

    // The work at `open`, and at a write, the work done until it ran out charged.
    let (refused, budget) = open(Bounds::DEFAULT.with_work(open_work - 1));
    let Err(Error::Budget(BudgetExhausted::Work {
        used,
        requested,
        limit,
    })) = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!((limit, budget.work_used()), (open_work - 1, used));
    assert!(used + requested > limit);
    assert!(open(Bounds::DEFAULT.with_work(open_work)).0.is_ok());
    let both = open_work + write_work;
    let (refused, budget) = written(Bounds::DEFAULT.with_work(both - 1));
    let Err(Error::Budget(BudgetExhausted::Work {
        used,
        requested,
        limit,
    })) = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!((limit, budget.work_used()), (both - 1, used));
    assert!(used >= open_work && used + requested > limit);
    let (fits, budget) = written(Bounds::DEFAULT.with_work(both));
    assert!(fits.is_ok());
    assert_eq!(budget.work_used(), both);

    // The memory at `open`: the least it opens within is what cff-font holds at once
    // as it works, here past the whole cut, which a byte less then comes to first.
    let at_open = least(64 << 20, |memory| {
        open(Bounds::DEFAULT.with_memory(memory)).0.is_ok()
    });
    assert!(at_open > whole, "{at_open} {whole}");
    let (refused, budget) = open(Bounds::DEFAULT.with_memory(at_open - 1));
    let Err(Error::Budget(BudgetExhausted::Memory {
        used,
        requested,
        limit,
    })) = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(limit, at_open - 1);
    assert!(used + requested > limit && requested != whole);
    assert_eq!((budget.memory_used(), budget.work_used() > 0), (0, true));

    // The memory at `open`, by the whole cut, where that's past what cff-font holds as
    // it works: a face of long charstrings.
    let long = [
        cs(&[0, 0]),
        vec![21],
        [cs(&[10, 10]), vec![5]].concat().repeat(2000),
    ]
    .concat();
    let long = [long, vec![14]].concat();
    let program = cff_of(&long, &long, &[], &[], 1);
    let (_, whole) = cff_work(&program, &[0, 1, 2, 3]);
    let whole = whole.unwrap();
    let opens = |memory| {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        Program::open_within(program.clone(), 0, &mut budget)
    };
    assert_eq!(least(64 << 20, |memory| opens(memory).is_ok()), whole);
    let refused = opens(whole - 1);
    assert_eq!(
        refused.unwrap_err(),
        Error::Budget(BudgetExhausted::Memory {
            used: 0,
            requested: whole,
            limit: whole - 1,
        })
    );

    // The memory at a write, past the cut's stream where the memory's the lesser.
    let wrote = |bounds: Bounds| {
        let mut budget = bounds.budget();
        let written = write_within(&opened, &glyphs, &options, &mut budget);
        (written, budget)
    };
    let at_write = least(64 << 20, |memory| {
        wrote(Bounds::DEFAULT.with_memory(memory)).0.is_ok()
    });
    assert!(
        at_write >= cut && at_write < at_open,
        "{at_write} {cut} {at_open}"
    );
    let (refused, budget) = wrote(Bounds::DEFAULT.with_memory(at_write - 1));
    assert!(
        matches!(refused, Err(Error::Budget(BudgetExhausted::Memory { limit, .. })) if limit == at_write - 1),
        "{refused:?}"
    );
    assert_eq!(budget.memory_used(), 0);
    let (_, budget) = wrote(Bounds::DEFAULT.with_memory(at_write));
    assert_eq!(budget.memory_used(), cut);
    // By the stream, of the face of long charstrings, where the memory left is the
    // stream's cap, or less: the memory's.
    let long = Program::open(program.clone(), 0).unwrap();
    let mut a = Glyphs::new();
    a.add(&long, "A").unwrap();
    let long_cut = cff_work(&program, &[2]).1.unwrap();
    for stream_bytes in [long_cut - 1, 64 << 20] {
        let bounds = Bounds::DEFAULT.with_memory(long_cut - 1);
        let mut budget = bounds.with_stream_bytes(stream_bytes).budget();
        let refused = write_within(&long, &a, &options, &mut budget);
        let memory = BudgetExhausted::Memory {
            used: 0,
            requested: long_cut,
            limit: long_cut - 1,
        };
        assert_eq!(refused.unwrap_err(), Error::Budget(memory));
    }

    // The stream's cap at a write, past which the stream alone is refused, of a
    // program opened under the same, which its whole cut is past.
    let capped = Bounds::DEFAULT.with_stream_bytes(cut - 1);
    assert!(whole > cut - 1);
    let (refused, budget) = written(capped);
    assert_eq!(
        refused.unwrap_err(),
        Error::Limit {
            bytes: cut,
            limit: cut - 1,
        }
    );
    assert_eq!(budget.memory_used(), 0);
    assert!(budget.work_used() > open_work);
    let (fits, budget) = written(Bounds::DEFAULT.with_stream_bytes(cut));
    assert!(fits.is_ok());
    assert_eq!(budget.memory_used(), cut);
}

/// A CFF program whose licence asks it to be embedded whole is opened only where its
/// whole cut, which every write of it writes, is within the bytes a stream may be, and
/// refused past them as [`Error::Limit`], where they're less than the memory left, as
/// its writes would be: pdf-fixtures' latin face, whose whole cut is past what its cuts
/// are. The same program free to be cut is opened past them, as only its cuts are
/// written.
#[test]
fn a_cff_program_embedded_whole_is_opened_within_a_stream() {
    let mut font = font::latin(1000);
    let cff = Cff {
        keying: CffKeying::Names,
        subrs: true,
    };
    let free = font.build_cff(cff);
    let all: Vec<u16> = (0..font.glyphs.len() as u16).collect();
    let whole = cff_work(&free, &all).1.unwrap();
    let mut os2 = font::Os2::new(1000);
    os2.fs_type = 0x0100;
    font.os2 = Some(os2);
    let whole_only = font.build_cff(cff);
    assert_eq!(cff_work(&whole_only, &all).1, Ok(whole));
    let open = |bytes: &[u8], bounds: Bounds| {
        let mut budget = bounds.budget();
        let opened = Program::open_within(bytes.to_vec(), 0, &mut budget);
        (opened, budget)
    };

    let past = Bounds::DEFAULT.with_stream_bytes(whole - 1);
    let (refused, budget) = open(&whole_only, past);
    let limit = Error::Limit {
        bytes: whole,
        limit: whole - 1,
    };
    assert_eq!(refused.unwrap_err(), limit);
    assert_eq!(budget.memory_used(), 0);
    let (free, _) = open(&free, past);
    let mut glyphs = Glyphs::new();
    glyphs.add(&free.unwrap(), "Ag").unwrap();

    let fits = Bounds::DEFAULT.with_stream_bytes(whole);
    let (opened, _) = open(&whole_only, fits);
    let program = opened.unwrap();
    assert!(!program.embedding().subsetting);
    let written = write_within(&program, &glyphs, &Options::default(), &mut fits.budget());
    let written = written.unwrap();
    let file = written[3].as_stream().unwrap().data.bytes().unwrap();
    assert_eq!(file.len(), whole);

    // The memory the lesser, as much as the stream may be: the memory's.
    let less = Bounds::DEFAULT
        .with_memory(whole - 1)
        .with_stream_bytes(whole);
    let (refused, _) = open(&whole_only, less);
    assert!(
        matches!(refused, Err(Error::Budget(BudgetExhausted::Memory { .. }))),
        "{refused:?}"
    );
}

/// cff-font's every error, met within what was left of a budget, in this crate's
/// words: its budget's running out as the caller's, what it used beside what the
/// caller had; a stream past the stream's own cap, or past what a CFF holds, refused
/// alone; a glyph's charstring with the glyph and why, a phrase of each refusal's own;
/// and the rest a malformed `CFF `.
#[test]
fn cff_fonts_errors_are_said_in_this_crates_words() {
    use cff_font::charstring::{Fixed, Operator, SubrRef};
    use cff_font::{
        Error as Cff, Exhausted, Malformed, OUTPUT_BYTES, Place, Refusal, Sid, Structure,
    };

    let mut outer = Bounds::DEFAULT
        .with_work(500)
        .with_memory(1000)
        .with_stream_bytes(100)
        .budget();
    outer.charge_work(20).unwrap();
    outer.charge_memory(10).unwrap();
    let mut roomy = Bounds::DEFAULT
        .with_memory(1000)
        .with_stream_bytes(990)
        .budget();
    roomy.charge_memory(10).unwrap();
    let bytes = |used, requested, limit| {
        Error::Budget(BudgetExhausted::Memory {
            used,
            requested,
            limit,
        })
    };
    let ran_out = |exhausted| Cff::Exhausted(exhausted);
    let work = ran_out(Exhausted::Work {
        used: 5,
        requested: 7,
        limit: 480,
    });
    let working = ran_out(Exhausted::Working {
        used: 5,
        requested: 7,
        limit: 990,
    });
    let output = |bytes, limit| ran_out(Exhausted::Output { bytes, limit });
    for stage in [Stage::Open, Stage::Write] {
        let said_work = Error::Budget(BudgetExhausted::Work {
            used: 25,
            requested: 7,
            limit: 500,
        });
        assert_eq!(said(work.clone(), &outer, stage), said_work);
        assert_eq!(said(working.clone(), &outer, stage), bytes(15, 7, 1000));
        let past = Cff::TooLarge {
            bytes: OUTPUT_BYTES + 1,
        };
        let limit = Error::Limit {
            bytes: OUTPUT_BYTES + 1,
            limit: OUTPUT_BYTES,
        };
        assert_eq!(said(past, &outer, stage), limit);
        let refused = Cff::TooLarge { bytes: 2000 };
        assert_eq!(said(refused, &outer, stage), bytes(10, 2000, 1000));
        // The memory left the lesser, or as much: the memory's.
        assert_eq!(
            said(output(1200, 990), &roomy, stage),
            bytes(10, 1200, 1000)
        );
    }
    // The stream's cap the lesser: the stream alone where it's written, and the
    // memory's at `open`, where the cut's a scratch.
    let stream = Error::Limit {
        bytes: 200,
        limit: 100,
    };
    assert_eq!(said(output(200, 100), &outer, Stage::Write), stream);
    assert_eq!(
        said(output(200, 990), &outer, Stage::Open),
        bytes(10, 200, 1000)
    );

    let place = Place::new(Structure::Header, 0);
    let refusals = [
        Refusal::Truncated,
        Refusal::Reserved {
            escaped: false,
            code: 2,
        },
        Refusal::TooLong { bytes: 70_000 },
        Refusal::StackOverflow,
        Refusal::StackUnderflow {
            operator: Operator::Rlineto,
        },
        Refusal::TooDeep,
        Refusal::ComputedSubr {
            by: Some(Operator::Add),
        },
        Refusal::FractionalSubr,
        Refusal::NoSuchSubr { number: 9 },
        Refusal::TransientIndex { index: 40 },
        Refusal::OutOfRange {
            operator: Operator::Roll,
        },
        Refusal::Random,
        Refusal::ReturnInGlyph,
        Refusal::AfterEndingCall,
        Refusal::TooManyStems { stems: 97 },
        Refusal::SeacInCidFont,
        Refusal::SeacCode {
            code: Fixed::from_bits(300 << 16),
        },
        Refusal::SeacGlyph { sid: Sid::new(500) },
        Refusal::SeacNested { component: 3 },
        Refusal::MaskWidths { first: 1, then: 2 },
    ];
    let mut phrases = BTreeSet::new();
    for why in refusals {
        let error = Cff::Charstring {
            glyph: 3,
            subr: Some(SubrRef::Global { index: 1 }),
            place,
            why,
        };
        let Error::Charstring { glyph: 3, why } = said(error, &outer, Stage::Open) else {
            panic!("{why:?}");
        };
        assert!(phrases.insert(why), "{why}");
    }
    assert!(phrases.contains(TOO_LONG));

    let malformed = [
        Cff::Version { major: 2, minor: 0 },
        Cff::Truncated { place },
        Cff::Malformed {
            place,
            why: Malformed::HeaderSize(2),
        },
        Cff::NoFont,
        Cff::NoSuchFont { font: 1, fonts: 1 },
        Cff::NoGlyphs { place },
        Cff::Missing {
            operator: cff_font::dict::Operator::CharStrings,
        },
        Cff::NoFontDicts { place },
        Cff::Synthetic { base: Some(1) },
        Cff::CharstringType { found: 1 },
        Cff::NoSuchGlyph {
            glyph: 9,
            glyphs: 4,
        },
        Cff::Unkeyed { glyph: 2 },
        Cff::CidMap { cids: 1, glyphs: 4 },
        Cff::NotdefCid { cid: 1 },
        Cff::CidTwice {
            cid: 5,
            glyphs: [1, 2],
        },
    ];
    for error in malformed {
        let shown = format!("{error:?}");
        let said = said(error, &outer, Stage::Write);
        assert_eq!(said, Error::Malformed { table: "CFF " }, "{shown}");
    }
}
