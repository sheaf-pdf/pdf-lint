//! Live PDFium (`as of chromium/8152`): a font pdf-fonts embeds from an OpenType
//! program whose outlines are a `CFF ` table draws as the font it embeds from the
//! TrueType program of the same glyphs does, pixel for pixel. Both programs are
//! pdf-fixtures' sample, its glyphs drawn by lines from the same points; neither PDFium
//! nor the TrueType path is the CFF writer's, so a glyph cut or keyed wrong, or drawn at
//! another size, shows.

use pdf_fixtures::fixture::{Body, Xref, file};
use pdf_fixtures::font::{self, Cff, CffKeying};
use pdf_fonts::embed::{Glyphs, Options, Program, write};
use pdf_objects::{Object, ObjectId, Value, dict};
use pdf_raster_oracle::rubric::RgbaImage;
use pdf_raster_oracle::{RenderFlags, RenderOptions, require_pdfium};

/// The page's width and height, in points.
const PAGE: [u32; 2] = [216, 96];

/// Pixels a point: the page rendered 864 by 384.
const SCALE: u32 = 4;

/// The size the text is drawn at, in points: a thousandth of an em is 0.192 pixels.
const SIZE: u32 = 48;

/// A `CFF ` table keyed by names.
const NAMES: CffKeying = CffKeying::Names;

/// A `CFF ` table keyed by CIDs, never its glyphs' numbers, over two Font DICTs.
const CIDS: CffKeying = CffKeying::Cids {
    font_dicts: 2,
    matrix_in_font_dicts: false,
};

/// As [`CIDS`], its `FontMatrix`, where it has one, its Font DICTs' and not its Top DICT's.
const CIDS_MATRIX: CffKeying = CffKeying::Cids {
    font_dicts: 2,
    matrix_in_font_dicts: true,
};

/// A program's `CFF `, keyed as `keying`, its glyphs calling subroutines where `subrs`.
const fn cff(keying: CffKeying, subrs: bool) -> Cff {
    Cff { keying, subrs }
}

/// A pair drawn: its name, the sample's units an em, the text, whether the font is
/// embedded whole and whether it has a `/CIDSet`, and how the CFF twin's `CFF ` is
/// keyed and whether its glyphs call subroutines. As pdf-fonts' written cases for
/// PDFium's text page are, at 2048 units an em the `FontMatrix` the Top DICT's where
/// it's keyed by names, and its two Font DICTs' in `cid-2048`.
const PAIRS: [(&str, u16, &str, [bool; 2], Cff); 9] = [
    ("latin", 1000, "Ag HÄǞ", [false, false], cff(NAMES, true)),
    (
        "latin-2048",
        2048,
        "Ag HÄǞ",
        [false, false],
        cff(NAMES, false),
    ),
    (
        "cid-2048",
        2048,
        "Ag HÄǞ",
        [false, false],
        cff(CIDS_MATRIX, true),
    ),
    ("cjk", 1000, "中文世界", [false, false], cff(CIDS, false)),
    ("hebrew", 1000, "שלום", [false, false], cff(NAMES, false)),
    ("arabic", 1000, "سلام", [false, false], cff(CIDS, true)),
    ("clef", 1000, "A𝄞g", [false, false], cff(NAMES, true)),
    ("whole", 1000, "Ag中", [true, false], cff(CIDS, true)),
    ("cid-set", 1000, "Ag中", [false, true], cff(CIDS, false)),
];

/// `objects`, as `write` gives them, numbered from `first`: each reference `(i, 0)`
/// among them made `(first + i, 0)`.
fn placed(objects: &[Object], first: u32) -> Vec<(u32, Body)> {
    fn renumber(object: &mut Object, first: u32) {
        match object.value_mut() {
            Value::Ref(id) => *id = ObjectId::new(first + id.number, 0),
            Value::Array(items) => items.iter_mut().for_each(|o| renumber(o, first)),
            Value::Dict(dict) => dict.iter_mut().for_each(|(_, o)| renumber(o, first)),
            Value::Stream(stream) => stream.dict.iter_mut().for_each(|(_, o)| renumber(o, first)),
            _ => {}
        }
    }
    (first..)
        .zip(objects)
        .map(|(n, object)| {
            let mut object = object.clone();
            renumber(&mut object, first);
            let body = match object.as_stream() {
                Some(stream) => Body::stream(stream.dict.clone(), stream.data.bytes().unwrap()),
                None => Body::Object(object),
            };
            (n, body)
        })
        .collect()
}

/// A file of one page showing `text` in `program`'s font, written under `options`, at
/// [`SIZE`] points from 12 points in and 30 up.
fn page(program: &[u8], text: &str, options: &Options) -> Vec<u8> {
    let program = Program::open(program.to_vec(), 0).unwrap();
    let mut glyphs = Glyphs::new();
    let codes = glyphs.add(&program, text).unwrap();
    let objects = write(&program, &glyphs, options).unwrap();
    let hex: String = codes.iter().map(|b| format!("{b:02X}")).collect();
    let content = format!("BT /F0 {SIZE} Tf 12 30 Td <{hex}> Tj ET");
    let media = [0, 0, PAGE[0], PAGE[1]].map(Object::from).to_vec();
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
    ];
    bodies.extend(placed(&objects, 10));
    let trailer = dict! { "Root" => Object::reference(1) };
    file("1.7", &bodies, trailer, Xref::Table)
}

/// How many of `image`'s pixels aren't the page's white.
fn inked(image: &RgbaImage) -> usize {
    (image.as_bytes().as_chunks::<4>().0.iter())
        .filter(|pixel| **pixel != [255, 255, 255, 255])
        .count()
}

/// How many pixels of `a` and `b` differ, by any channel, and the most a channel does.
fn difference(a: &RgbaImage, b: &RgbaImage) -> (usize, u8) {
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    let pixels = (a.as_bytes().as_chunks::<4>().0.iter()).zip(b.as_bytes().as_chunks::<4>().0);
    pixels.fold((0, 0), |(differing, largest), (a, b)| {
        let most = (a.iter().zip(b))
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        (differing + usize::from(most > 0), largest.max(most))
    })
}

/// PDFium renders each font written of a CFF program as it renders its TrueType twin,
/// at 4 pixels a point, anti-aliased as a viewer draws: every pixel the same, and
/// neither page blank. Measured so: a CFF glyph's lines, at the same points as its
/// TrueType twin's, cover the same pixels by the same shares.
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_draws_each_cff_font_as_its_truetype_twin() {
    let pdfium = require_pdfium();
    let render = RenderOptions {
        width: PAGE[0] * SCALE,
        height: PAGE[1] * SCALE,
        background: [255, 255, 255, 255],
        rotate: 0,
        flags: RenderFlags::NONE,
        forms: false,
        // Without a matrix, PDFium draws the page at a pixel a point into the bitmap's
        // corner, whatever its size: this one scales it to the bitmap.
        matrix_and_clip: Some((
            [SCALE as f32, 0.0, 0.0, SCALE as f32, 0.0, 0.0],
            [0.0, 0.0, (PAGE[0] * SCALE) as f32, (PAGE[1] * SCALE) as f32],
        )),
    };
    let pixels = (render.width * render.height) as usize;
    for (name, units_per_em, text, [whole, cid_set], cff) in PAIRS {
        let sample = font::sample(units_per_em);
        let mut options = Options::default();
        options.whole = whole;
        options.cid_set = cid_set;
        let truetype = page(&sample.build(), text, &options);
        let twin = page(&sample.build_cff(cff), text, &options);
        let truetype = pdfium.render_page(&truetype, 0, &render).unwrap();
        let twin = pdfium.render_page(&twin, 0, &render).unwrap();
        let (differing, largest) = difference(&twin, &truetype);
        let (inked, twins_inked) = (inked(&truetype), inked(&twin));
        println!(
            "{name}: {differing} of {pixels} pixels differ, by {largest} at the most; \
             {inked} inked in TrueType's, {twins_inked} in CFF's"
        );
        assert!(inked > 0 && twins_inked > 0, "{name}: a page blank");
        // More than the page drawn at a pixel a point covers, a 16th of the bitmap.
        assert!(inked > pixels / 16, "{name}: drawn at a pixel a point");
        assert_eq!(
            differing, 0,
            "{name}: pixels differ, by {largest} at the most"
        );
    }
}
