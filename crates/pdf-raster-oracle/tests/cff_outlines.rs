//! Live PDFium (`as of chromium/8152`): the glyphs of pdf-fonts' probes of how a CFF
//! program's charstrings draw, rendered large by this workspace's renderer and by
//! PDFium, glyph by glyph. pdf-fonts' own tests hold each probe glyph's box to
//! PDFium's; a box says nothing of what's drawn inside it, and this does, as far as
//! ink tells it. Each probe is held to a bound on the share of a glyph's ink the two
//! renderings differ by, twice what they differed by when the bound was set: so it
//! holds the drawing to what it was then, and it tells what moves more ink than
//! that. Two tests here show how much it tells: a glyph a tenth of its em out of
//! place is past every probe's bound, and a probe's glyphs a hundredth of an em out
//! of place, some nine units, are past its own. Less isn't told of every probe (three
//! units are within the widest bounds), and what a subpath left out or a curve drawn
//! as a line moves isn't measured here.
//!
//! The probes are read from pdf-fonts' `tests/pdfium/programs`: every `cff-draw-*`
//! and `cff-keys-seac*` program PDFium draws, each shown as pdf-fonts' cases show it.
//! Left out are the two PDFium loads no program of, and none is read of here
//! (`matrix-five`, `bbox-three`); and the two of twenty million numbers and
//! operators, which this workspace's reader stops short of (`operations-*`), and
//! `matrix-flat`, whose degenerate `FontMatrix` the two read otherwise, each a
//! difference pdf-fonts' `tests/pdfium/differ.tsv` lists.

use std::path::PathBuf;
use std::sync::Arc;

use pdf_fixtures::fixture::{Body, Xref, file};
use pdf_raster::pdf_gfx::Rotation;
use pdf_raster::pdf_objects::pdf_tokenizer::Rules;
use pdf_raster::pdf_objects::{Object, dict};
use pdf_raster::{AntiAlias, RenderOpts, Viewport};
use pdf_raster_oracle::require_pdfium_backend;
use pdf_raster_oracle::rubric::{RgbaImage, RgbaImageExt};
use pdfs::RenderBackend;
use pdfs::prelude::RustBackend;

/// Pixels an em: a glyph unit is 0.32 pixels, and the page is drawn a pixel a point.
const SIZE: u32 = 320;

/// A cell's side, in pixels: each glyph is set in its own, its origin a quarter in
/// from the cell's left and bottom.
const CELL: u32 = 400;

/// Cells a row.
const COLUMNS: u32 = 8;

/// The ink a cell needs, in pixels wholly covered, to be held by its share: a glyph
/// some 50 units square. A fainter one is held to [`FAINT`].
const INK: f64 = 256.0;

/// The most a cell of less than [`INK`] may differ by, in pixels wholly covered. A
/// probe's thinnest glyphs are slivers a pixel or two wide, which the two renderers
/// cover by other shares (20.8 at the most, measured over every probe here); a glyph
/// of [`INK`] that one draws and the other doesn't differs by eight times this.
const FAINT: f64 = 32.0;

/// The cells whose glyph has no area, by probe: PDFium inks such a contour a hair
/// wide, and this workspace's renderer fills nothing. `cff-draw-stack`'s is two lines
/// straight up, 350 units.
const NO_AREA: &[(&str, u32)] = &[("cff-draw-stack", 13)];

/// How a probe's font is keyed, with the codes shown.
#[derive(Debug, Clone, Copy)]
enum Shown {
    /// A symbolic simple font with no `/Encoding`: the glyphs of `A` to `Z` then `a`
    /// to `z`, as a draw probe names its glyphs.
    Letters,
    /// A symbolic simple font with no `/Encoding`, these codes.
    Codes(&'static [u8]),
    /// A CIDFontType0 under Identity-H, these CIDs.
    Cids(&'static [u16]),
}

/// The `seac` probes' codes: a base, two accented characters, an accent and one more.
const SEAC: Shown = Shown::Codes(b"A\xc1\xc0BC");

/// Each probe: its program's name, how it's shown, and the bound on the worst of its
/// glyphs' shares of ink that differ, in thousandths, under the share measured
/// (PDFium `chromium/8152` against this workspace's renderer, both anti-aliased, at
/// [`SIZE`] pixels an em). A bound is twice its measure, and no less than 10.
///
/// The two renderers cover an edge's pixels by slightly different shares, which is
/// all most glyphs differ by: 1 to 4 thousandths of the ink. The larger measures are
/// of two kinds. A figure a tenth of an em wide is a whole pixel wider in PDFium's
/// rendering (`matrix-real`'s square, 32 pixels a side here, is 33, and a `seac`
/// probe's bars are a pixel thicker), at half this size as at this one, so by no
/// difference in the outline's units, and one a fifth of an em wide isn't: PDFium's
/// own, not this renderer's, and its cause not known. And a thin glyph's edges are
/// more of its ink. A glyph a tenth of its em out of place differs by four fifths of
/// its ink or more (818.5 thousandths at the least, measured), which the second test
/// here holds; and with every glyph a hundredth of an em out of place each probe's
/// worst glyph is past the probe's bound (184 thousandths of `matrix-real`'s 120, the
/// widest, and 47 of `matrix-twice`'s 10, the nearest), which the third holds.
const PROBES: &[(&str, Shown, u32)] = &[
    // 22.8 measured.
    ("cff-draw-operators", Shown::Letters, 46),
    // 3.0 measured.
    ("cff-draw-path", Shown::Letters, 10),
    // 22.8 measured.
    ("cff-draw-arguments", Shown::Letters, 46),
    // 3.1 measured.
    ("cff-draw-widths", Shown::Letters, 10),
    // 8.5 measured.
    ("cff-draw-stack", Shown::Letters, 17),
    // 27.8 measured.
    ("cff-draw-numbers", Shown::Letters, 56),
    // 11.2 measured.
    ("cff-draw-arithmetic", Shown::Letters, 23),
    // 3.0 measured.
    ("cff-draw-subrs", Shown::Letters, 10),
    // 0.0 measured.
    ("cff-draw-no-subrs", Shown::Letters, 10),
    // 3.0 measured.
    ("cff-draw-nesting", Shown::Letters, 10),
    // 3.0 measured.
    ("cff-draw-bias", Shown::Letters, 10),
    // 3.0 measured.
    ("cff-draw-hints", Shown::Letters, 10),
    // 2.9 measured.
    ("cff-draw-reserved", Shown::Letters, 10),
    // 13.7 measured.
    ("cff-draw-flex", Shown::Letters, 28),
    // 9.8 measured.
    ("cff-draw-seac", Shown::Letters, 20),
    // 59.7 measured.
    ("cff-draw-matrix-real", Shown::Letters, 120),
    // 0.9 measured.
    ("cff-draw-matrix-sheared", Shown::Letters, 10),
    // 57.8 measured.
    ("cff-draw-matrix-moved", Shown::Letters, 116),
    // 59.7 measured.
    ("cff-draw-matrix-seven", Shown::Letters, 120),
    // 0.1 measured.
    ("cff-draw-matrix-twice", Shown::Letters, 10),
    // 0.9 measured.
    ("cff-draw-widths-real", Shown::Letters, 10),
    // 0.9 measured.
    ("cff-draw-widths-negative", Shown::Letters, 10),
    // 0.9 measured.
    ("cff-draw-bbox-five", Shown::Letters, 10),
    // 2.0 measured.
    ("cff-draw-counts-lines", Shown::Letters, 10),
    // 39.2 measured.
    ("cff-draw-counts-curves", Shown::Letters, 79),
    // 56.0 measured.
    ("cff-draw-counts-turns", Shown::Letters, 112),
    // 4.1 measured.
    ("cff-draw-counts-flexes", Shown::Letters, 10),
    // 0.0 measured.
    ("cff-draw-counts-moves", Shown::Letters, 10),
    // 3.0 measured.
    ("cff-draw-length-65535", Shown::Letters, 10),
    // 3.0 measured.
    ("cff-draw-length-65536", Shown::Letters, 10),
    // 2.7 measured.
    ("cff-draw-seac-cid", Shown::Cids(&[34, 35, 500, 8, 7]), 10),
    // 1.2 measured.
    ("cff-draw-fdarray-only", Shown::Letters, 10),
    // 1.2 measured.
    ("cff-draw-fdarray-only", Shown::Cids(&[1, 2, 3]), 10),
    // 30.3 measured.
    ("cff-keys-seac", SEAC, 61),
    // 30.3 measured.
    ("cff-keys-seac-twice", SEAC, 61),
    // 30.3 measured.
    ("cff-keys-seac-unencoded", SEAC, 61),
    // 30.3 measured.
    ("cff-keys-seac-string", SEAC, 61),
    // 20.2 measured.
    (
        "cff-keys-seac-cid",
        Shown::Cids(&[34, 65, 124, 193, 500, 7]),
        41,
    ),
];

/// A probe's program, from pdf-fonts' oracle's programs.
fn program(name: &str) -> Vec<u8> {
    let folder =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pdf-fonts/tests/pdfium/programs");
    std::fs::read(folder.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Where cell `i`'s glyph has its origin, in points from the page's left and bottom,
/// on a page of `rows` rows.
fn origin(i: u32, rows: u32) -> (u32, u32) {
    let (column, row) = (i % COLUMNS, i / COLUMNS);
    (column * CELL + CELL / 4, (rows - 1 - row) * CELL + CELL / 4)
}

/// A file of one page that shows each of `shown`'s codes in a cell of its own, each
/// `right` points to the right of its place, in a font whose program is `program`,
/// with how many cells and rows it has.
fn page(program: &[u8], shown: Shown, right: u32) -> (Vec<u8>, u32, u32) {
    let codes: Vec<String> = match shown {
        Shown::Letters => (b'A'..=b'Z')
            .chain(b'a'..=b'z')
            .map(|c| format!("{c:02X}"))
            .collect(),
        Shown::Codes(codes) => codes.iter().map(|c| format!("{c:02X}")).collect(),
        Shown::Cids(cids) => cids.iter().map(|c| format!("{c:04X}")).collect(),
    };
    let cells = codes.len() as u32;
    let rows = cells.div_ceil(COLUMNS);
    let mut content = String::new();
    for (i, code) in (0..).zip(&codes) {
        let (x, y) = origin(i, rows);
        let x = x + right;
        content += &format!("BT /F0 {SIZE} Tf 1 0 0 1 {x} {y} Tm <{code}> Tj ET\n");
    }
    let descriptor = dict! {
        "Type" => Object::name("FontDescriptor"), "FontName" => Object::name("Fix"),
        "Flags" => 4,
        "FontBBox" => [0, -200, 700, 800].map(Object::from).to_vec(),
        "ItalicAngle" => 0, "Ascent" => 800, "Descent" => -200, "CapHeight" => 700,
        "StemV" => 80, "FontFile3" => Object::reference(20),
    };
    let font = match shown {
        Shown::Letters | Shown::Codes(_) => dict! {
            "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("Fix"), "FirstChar" => 0, "LastChar" => 255,
            "Widths" => vec![Object::from(500); 256],
            "FontDescriptor" => Object::reference(21),
        },
        Shown::Cids(_) => dict! {
            "Type" => Object::name("Font"), "Subtype" => Object::name("Type0"),
            "BaseFont" => Object::name("Fix"), "Encoding" => Object::name("Identity-H"),
            "DescendantFonts" => vec![Object::reference(22)],
        },
    };
    let descendant = match shown {
        Shown::Letters | Shown::Codes(_) => None,
        Shown::Cids(_) => Some(dict! {
            "Type" => Object::name("Font"), "Subtype" => Object::name("CIDFontType0"),
            "BaseFont" => Object::name("Fix"), "FontDescriptor" => Object::reference(21),
            "DW" => 500,
        }),
    };
    let media = [0, 0, COLUMNS * CELL, rows * CELL]
        .map(Object::from)
        .to_vec();
    let mut bodies: Vec<(u32, Body)> = vec![
        (
            1,
            dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) }.into(),
        ),
        (
            2,
            dict! {
                "Type" => Object::name("Pages"), "Kids" => vec![Object::reference(3)],
                "Count" => 1,
            }
            .into(),
        ),
        (
            3,
            dict! {
                "Type" => Object::name("Page"), "Parent" => Object::reference(2),
                "MediaBox" => media, "Contents" => Object::reference(4),
                "Resources" => dict! { "Font" => dict! { "F0" => Object::reference(10) } },
            }
            .into(),
        ),
        (4, Body::stream(dict! {}, content.as_bytes())),
        (10, font.into()),
        // No `/Subtype`, as pdf-fonts' cases have none.
        (20, Body::stream(dict! {}, program)),
        (21, descriptor.into()),
    ];
    if let Some(descendant) = descendant {
        bodies.push((22, descendant.into()));
    }
    let trailer = dict! { "Root" => Object::reference(1) };
    (file("1.7", &bodies, trailer, Xref::Table), cells, rows)
}

/// `backend`'s rendering of `file`'s page, a pixel a point, anti-aliased, read by
/// PDFium's rules.
fn rendered(backend: &dyn RenderBackend, file: &[u8], width: u32) -> RgbaImage {
    let mut opts = RenderOpts::with_viewport(Viewport::Page {
        width,
        rotation: Rotation::R0,
    });
    opts.anti_alias = AntiAlias::ALL;
    opts.rules = Rules::Pdfium;
    let bytes: Arc<[u8]> = Arc::from(file);
    let doc = backend.open(Arc::new(bytes), &[]).unwrap();
    let (pixmap, _) = doc.render_page(0, &opts).unwrap();
    RgbaImage::from_pixmap(&pixmap).unwrap()
}

/// What two renderings of cell `i` of a page of `rows` rows have: each one's ink and
/// how much they differ by, in pixels wholly covered, black on white.
fn cell(ours: &RgbaImage, theirs: &RgbaImage, i: u32, rows: u32) -> (f64, f64, f64) {
    let (left, bottom) = ((i % COLUMNS) * CELL, (rows - 1 - i / COLUMNS) * CELL);
    let top = rows * CELL - bottom - CELL;
    let width = COLUMNS * CELL;
    let (ours, theirs) = (ours.as_bytes(), theirs.as_bytes());
    let (mut ink_ours, mut ink_theirs, mut differ) = (0_u64, 0_u64, 0_u64);
    for y in top..top + CELL {
        for x in left..left + CELL {
            // A pixel's red: the page is black on white.
            let at = 4 * (y * width + x) as usize;
            let (a, b) = (ours[at], theirs[at]);
            ink_ours += u64::from(255 - a);
            ink_theirs += u64::from(255 - b);
            differ += u64::from(a.abs_diff(b));
        }
    }
    let covered = |sum: u64| sum as f64 / 255.0;
    (covered(ink_ours), covered(ink_theirs), covered(differ))
}

/// The worst of a probe's cells: the largest share of a cell's ink that the two
/// renderings differ by, in thousandths, over the cells of [`INK`] or more, with how
/// many such cells there are. A fainter cell past [`FAINT`] is a failure told at
/// once. With `CFF_OUTLINES_CELLS` set, each cell's measures are printed.
fn worst(name: &str, shown: Shown, rust: &RustBackend, pdfium: &dyn RenderBackend) -> (f64, u32) {
    let (file, cells, rows) = page(&program(name), shown, 0);
    let ours = rendered(rust, &file, COLUMNS * CELL);
    let theirs = rendered(pdfium, &file, COLUMNS * CELL);
    assert_eq!(
        (ours.width(), ours.height()),
        (theirs.width(), theirs.height())
    );
    let (mut share, mut inked) = (0.0_f64, 0);
    for i in 0..cells {
        let (ink_ours, ink_theirs, differ) = cell(&ours, &theirs, i, rows);
        let ink = ink_ours.max(ink_theirs);
        if std::env::var_os("CFF_OUTLINES_CELLS").is_some() {
            // What CFF_OUTLINES_CELLS asks for, to the harness's capture.
            #[allow(clippy::print_stdout)]
            {
                println!(
                    "  {name} cell {i}: ours {ink_ours:.1}, PDFium's {ink_theirs:.1}, differ {differ:.1}"
                );
            }
        }
        if NO_AREA.contains(&(name, i)) {
            // A hair no longer than the cell.
            assert!(
                ink_ours < 1.0 && ink_theirs < f64::from(CELL),
                "{name} {shown:?}: cell {i} has an area: {ink_ours:.1} and {ink_theirs:.1}"
            );
            continue;
        }
        if ink < INK {
            assert!(
                differ <= FAINT,
                "{name} {shown:?}: cell {i} differs by {differ:.1} pixels of {ink:.1}"
            );
            continue;
        }
        inked += 1;
        share = share.max(1000.0 * differ / ink);
    }
    (share, inked)
}

/// PDFium and this workspace's renderer draw each probe's glyphs alike: no glyph's
/// ink differs by a larger share than its probe's bound, and every probe draws
/// something.
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_draws_each_cff_probes_glyphs_as_the_rust_backend_draws_them() {
    let rust = RustBackend::new();
    let pdfium = require_pdfium_backend();
    let mut past = Vec::new();
    for &(name, shown, bound) in PROBES {
        let (share, inked) = worst(name, shown, &rust, &pdfium);
        println!("{name} {shown:?}: {share:.1} thousandths at the most, {inked} cells inked");
        assert!(inked > 0, "{name} {shown:?}: nothing drawn");
        if share > f64::from(bound) {
            past.push(format!("{name} {shown:?}: {share:.1} past {bound}"));
        }
    }
    assert!(past.is_empty(), "\n{}", past.join("\n"));
}

/// The measure tells a probe's glyphs a hundredth of an em out of place, some nine
/// units: PDFium's rendering of each probe against this workspace's of the same page
/// with every glyph three pixels to the right is past the probe's own bound in its
/// worst cell, so the first test would fail of it. It doesn't tell less of every
/// probe: a pixel, three units, is within the widest bounds (`matrix-real`'s, whose
/// worst cell then differs by 63 thousandths of a bound of 120).
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_cff_measure_tells_each_probes_glyphs_a_hundredth_of_an_em_out_of_place() {
    let rust = RustBackend::new();
    let pdfium = require_pdfium_backend();
    let mut within = Vec::new();
    for &(name, shown, bound) in PROBES {
        let program = program(name);
        let (file, cells, rows) = page(&program, shown, 0);
        let (moved, ..) = page(&program, shown, SIZE / 100);
        let theirs = rendered(&pdfium, &file, COLUMNS * CELL);
        let ours = rendered(&rust, &moved, COLUMNS * CELL);
        let mut worst = 0.0_f64;
        for i in 0..cells {
            let (ink_ours, ink_theirs, differ) = cell(&ours, &theirs, i, rows);
            let ink = ink_ours.max(ink_theirs);
            if ink >= INK {
                worst = worst.max(1000.0 * differ / ink);
            }
        }
        println!("{name} {shown:?}: moved, {worst:.1} thousandths at the most, of {bound}");
        if worst <= f64::from(bound) {
            within.push(format!("{name} {shown:?}: {worst:.1} within {bound}"));
        }
    }
    assert!(within.is_empty(), "\n{}", within.join("\n"));
}

/// The measure tells a glyph out of place: PDFium's rendering of a probe against
/// this workspace's of the same page with every glyph a tenth of an em to the right
/// differs by more than any probe's bound.
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_cff_measure_tells_a_glyph_a_tenth_of_its_em_out_of_place() {
    let rust = RustBackend::new();
    let pdfium = require_pdfium_backend();
    let most = PROBES.iter().map(|probe| probe.2).max().unwrap();
    let operators = program("cff-draw-operators");
    let (file, cells, rows) = page(&operators, Shown::Letters, 0);
    let (moved, ..) = page(&operators, Shown::Letters, SIZE / 10);
    let theirs = rendered(&pdfium, &file, COLUMNS * CELL);
    let ours = rendered(&rust, &moved, COLUMNS * CELL);
    let mut least = f64::INFINITY;
    let mut inked = 0;
    for i in 0..cells {
        let (ink_ours, ink_theirs, differ) = cell(&ours, &theirs, i, rows);
        let ink = ink_ours.max(ink_theirs);
        if ink >= INK {
            inked += 1;
            least = least.min(1000.0 * differ / ink);
        }
    }
    println!("moved a tenth of an em: {least:.1} thousandths at the least, {inked} cells inked");
    assert!(inked > 0);
    assert!(least > f64::from(most), "{least:.1} is no more than {most}");
}
