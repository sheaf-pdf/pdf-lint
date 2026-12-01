//! Live PDFium (`as of chromium/8152`) + `0–100` rubric oracle suite for `pdf-images`.

use pdf_fixtures::fixture::{self, Body, Xref};
use pdf_images::pdf_ccitt::{self, Align, Coding, DecodeParms, Params, Polarity};
use pdf_images::pdf_filters::{self, Backend, Encoder, Level, Prediction};
use pdf_images::pdf_objects::fault::Place;
use pdf_images::pdf_objects::{Dict, Object, ObjectId, Stream, dict};
use pdf_images::{
    Bilevel, DecodeOptions, Error, Fault, ImageCodec, JpegColorSpace, Limits, decode_xobject,
    decode_xobject_with, encode_ccitt_g4, encode_jpeg,
};
use pdf_raster_oracle::rubric::{
    CaseEvaluation, RgbaImage as OracleRgbaImage, RgbaImageExt, RubricProfile, evaluate_case,
};
use pdf_raster_oracle::{RenderOptions, require_pdfium};
use pdf_structure::read::{Options, Reading};

fn ccitt_group4_8x4_checker() -> Vec<u8> {
    struct BitPack {
        out: Vec<u8>,
        acc: u32,
        bits: u8,
    }
    impl BitPack {
        fn push(&mut self, val: u32, len: u8) {
            self.acc = (self.acc << len) | (val & ((1 << len) - 1));
            self.bits += len;
            while self.bits >= 8 {
                self.bits -= 8;
                self.out.push(((self.acc >> self.bits) & 0xFF) as u8);
            }
        }
        fn finish(mut self) -> Vec<u8> {
            if self.bits > 0 {
                self.out.push(((self.acc << (8 - self.bits)) & 0xFF) as u8);
            }
            self.out
        }
    }

    let mut bp = BitPack {
        out: Vec::new(),
        acc: 0,
        bits: 0,
    };
    bp.push(0b001, 3);
    bp.push(0b0011_0101, 8);
    bp.push(0b011, 3);
    bp.push(0b1, 1);
    bp.push(0b111, 3);
    bp.push(0b0001, 4);
    bp.push(0b001, 3);
    bp.push(0b0011_0101, 8);
    bp.push(0b011, 3);
    bp.push(0b11, 2);
    bp.push(0x001001, 24);
    bp.finish()
}

fn build_jbig2_with_globals_8x4() -> (Vec<u8>, Vec<u8>) {
    let mut pat_mmr = Vec::new();
    pat_mmr.extend_from_slice(&[0x36, 0xFF, 0x00, 0x10, 0x01]);

    let mut globals = Vec::new();
    let pd_len = (7 + pat_mmr.len()) as u32;
    globals.extend_from_slice(&0_u32.to_be_bytes());
    globals.push(0x10);
    globals.push(0x00);
    globals.push(0x00);
    globals.extend_from_slice(&pd_len.to_be_bytes());
    globals.push(0x01);
    globals.push(4);
    globals.push(4);
    globals.extend_from_slice(&1_u32.to_be_bytes());
    globals.extend_from_slice(&pat_mmr);

    let gs_mmr = [0x26_u8, 0xAA, 0x00, 0x20, 0x02];

    let mut page = Vec::new();
    page.extend_from_slice(&1_u32.to_be_bytes());
    page.push(0x30);
    page.push(0x00);
    page.push(0x01);
    page.extend_from_slice(&19_u32.to_be_bytes());
    page.extend_from_slice(&8_u32.to_be_bytes());
    page.extend_from_slice(&4_u32.to_be_bytes());
    page.extend_from_slice(&0_u32.to_be_bytes());
    page.extend_from_slice(&0_u32.to_be_bytes());
    page.push(0x00);
    page.extend_from_slice(&0_u16.to_be_bytes());

    let ht_len = (17 + 1 + 16 + 4 + gs_mmr.len()) as u32;
    page.extend_from_slice(&2_u32.to_be_bytes());
    page.push(0x17);
    page.push(0x20);
    page.push(0x00);
    page.push(0x01);
    page.extend_from_slice(&ht_len.to_be_bytes());
    page.extend_from_slice(&8_u32.to_be_bytes());
    page.extend_from_slice(&4_u32.to_be_bytes());
    page.extend_from_slice(&0_u32.to_be_bytes());
    page.extend_from_slice(&0_u32.to_be_bytes());
    page.push(0x04);
    page.push(0x41);
    page.extend_from_slice(&2_u32.to_be_bytes());
    page.extend_from_slice(&1_u32.to_be_bytes());
    page.extend_from_slice(&0_i32.to_be_bytes());
    page.extend_from_slice(&0_i32.to_be_bytes());
    page.extend_from_slice(&(4_u16 * 256).to_be_bytes());
    page.extend_from_slice(&0_u16.to_be_bytes());
    page.extend_from_slice(&gs_mmr);

    page.extend_from_slice(&3_u32.to_be_bytes());
    page.push(0x31);
    page.push(0x00);
    page.push(0x01);
    page.extend_from_slice(&0_u32.to_be_bytes());

    (globals, page)
}

fn build_j2c_mid_gray(width: u32, height: u32, components: u16, bit_depth: u8) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xFF, 0x4F]);
    let lsiz = 38 + 3 * components;
    out.extend_from_slice(&[0xFF, 0x51]);
    out.extend_from_slice(&lsiz.to_be_bytes());
    out.extend_from_slice(&0_u16.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());
    out.extend_from_slice(&0_u32.to_be_bytes());
    out.extend_from_slice(&components.to_be_bytes());
    for _ in 0..components {
        out.push(bit_depth - 1);
        out.push(1);
        out.push(1);
    }
    out.extend_from_slice(&[
        0xFF, 0x52, 0x00, 12, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x04, 0x04, 0x00, 0x01,
    ]);
    out.extend_from_slice(&[0xFF, 0x5C, 0x00, 4, 0x40, bit_depth << 3]);
    let psot = 14 + u32::from(components);
    out.extend_from_slice(&[0xFF, 0x90, 0x00, 10, 0x00, 0x00]);
    out.extend_from_slice(&psot.to_be_bytes());
    out.extend_from_slice(&[0x00, 0x01]);
    out.extend_from_slice(&[0xFF, 0x93]);
    out.extend(std::iter::repeat_n(0x00_u8, usize::from(components)));
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn wrap_jp2_container(
    j2c: &[u8],
    width: u32,
    height: u32,
    components: u16,
    bit_depth: u8,
    enum_cs: u32,
    last_channel_is_alpha: bool,
) -> Vec<u8> {
    fn push_box(dst: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        let len = (8 + payload.len()) as u32;
        dst.extend_from_slice(&len.to_be_bytes());
        dst.extend_from_slice(tag);
        dst.extend_from_slice(payload);
    }

    let mut jp2 = Vec::new();
    push_box(&mut jp2, b"jP  ", &[0x0D, 0x0A, 0x87, 0x0A]);
    push_box(&mut jp2, b"ftyp", b"jp2 \x00\x00\x00\x00jp2 ");

    let mut jp2h = Vec::new();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&components.to_be_bytes());
    ihdr.push(bit_depth - 1);
    ihdr.push(7);
    ihdr.push(0);
    ihdr.push(0);
    push_box(&mut jp2h, b"ihdr", &ihdr);

    let mut colr = vec![1_u8, 0, 0];
    colr.extend_from_slice(&enum_cs.to_be_bytes());
    push_box(&mut jp2h, b"colr", &colr);

    if last_channel_is_alpha {
        let mut cdef = Vec::new();
        cdef.extend_from_slice(&components.to_be_bytes());
        for ch in 0..components {
            cdef.extend_from_slice(&ch.to_be_bytes());
            if ch + 1 == components {
                cdef.extend_from_slice(&1_u16.to_be_bytes());
                cdef.extend_from_slice(&0_u16.to_be_bytes());
            } else {
                cdef.extend_from_slice(&0_u16.to_be_bytes());
                cdef.extend_from_slice(&(ch + 1).to_be_bytes());
            }
        }
        push_box(&mut jp2h, b"cdef", &cdef);
    }

    push_box(&mut jp2, b"jp2h", &jp2h);
    push_box(&mut jp2, b"jp2c", j2c);
    jp2
}

fn build_image_page_pdf(w: u32, h: u32, image_stream: Stream, extra_objs: Vec<Stream>) -> Vec<u8> {
    let content = format!("q {w} 0 0 {h} 0 0 cm /Im0 Do Q").into_bytes();
    let resources = dict! {
        "XObject" => dict! { "Im0" => Object::reference(5) },
    };
    let page = dict! {
        "Type" => Object::name("Page"),
        "Parent" => Object::reference(2),
        "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(i64::from(w)), Object::from(i64::from(h))],
        "Contents" => Object::reference(4),
        "Resources" => resources,
    };
    let mut img_dict = image_stream.dict;
    let img_bytes = image_stream.data.bytes().unwrap().to_vec();
    img_dict.set("Length", img_bytes.len() as i64);

    let mut bodies = vec![
        (
            1,
            Body::Object(Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Pages" => Object::reference(2),
            })),
        ),
        (
            2,
            Body::Object(Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
            })),
        ),
        (3, Body::Object(Object::from(page))),
        (
            4,
            Body::stream(dict! { "Length" => content.len() as i64 }, &content),
        ),
        (5, Body::stream(img_dict, &img_bytes)),
    ];
    for (idx, s) in extra_objs.into_iter().enumerate() {
        let mut sd = s.dict;
        let sb = s.data.bytes().unwrap().to_vec();
        sd.set("Length", sb.len() as i64);
        bodies.push((6 + idx as u32, Body::stream(sd, &sb)));
    }
    fixture::file(
        "1.7",
        &bodies,
        dict! { "Root" => Object::reference(1) },
        Xref::Table,
    )
}

fn composite_over_white(img: &pdf_images::RgbaImage) -> OracleRgbaImage {
    let mut out = Vec::with_capacity(img.as_bytes().len());
    for &[r, g, b, a] in img.as_bytes().as_chunks::<4>().0 {
        let af = u32::from(a);
        let inv = 255 - af;
        out.push(((u32::from(r) * af + 255 * inv + 127) / 255) as u8);
        out.push(((u32::from(g) * af + 255 * inv + 127) / 255) as u8);
        out.push(((u32::from(b) * af + 255 * inv + 127) / 255) as u8);
        out.push(255);
    }
    OracleRgbaImage::from_rgba(img.width(), img.height(), out).unwrap()
}

const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

/// Both of `encode_ccitt_g4`'s kinds of one-bit image.
const KINDS: [Bilevel; 2] = [Bilevel::Gray, Bilevel::Stencil];

/// Both bit values a page's black may be.
const POLARITIES: [Polarity; 2] = [Polarity::WhiteIs1, Polarity::BlackIs1];

/// Six capital letters, 5 pixels by 7: a row each, its pixels the low five bits, the leftmost the
/// highest.
#[rustfmt::skip]
const LETTERS: [[u8; 7]; 6] = [
    [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111], // E
    [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001], // H
    [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111], // L
    [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110], // O
    [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100], // T
    [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001], // X
];

/// Whether the pixel `x` across and `y` down of a page of text is black: the letters set in
/// cells of 6 by 9 pixels, a column and two rows between them, and one cell in seven a space,
/// so that a row codes against the one above it in more than one of Group 4's modes.
fn text(x: u32, y: u32) -> bool {
    let (column, across) = (x / 6, x % 6);
    let (line, down) = (y / 9, y % 9);
    let letter = (column * 5 + line * 3) % 7;
    across < 5
        && down < 7
        && letter < 6
        && LETTERS[letter as usize][down as usize] >> (4 - across) & 1 == 1
}

/// A page's rows, packed as a one-bit image's are, each `width.div_ceil(8)` bytes: a pixel
/// that `black` says is black a 1 bit under `Polarity::BlackIs1` and a 0 bit under `WhiteIs1`.
fn packed(width: u32, height: u32, polarity: Polarity, black: fn(u32, u32) -> bool) -> Vec<u8> {
    let stride = (width as usize).div_ceil(8);
    let mut rows = vec![0_u8; stride * height as usize];
    for y in 0..height {
        for x in 0..width {
            if black(x, y) == polarity.black_is_1() {
                rows[y as usize * stride + x as usize / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    rows
}

/// The image of `samples` that `encode_ccitt_g4` is to show, written here entry by entry and
/// Flate-encoded as the samples are: a gray image or a stencil, a 1 bit black under
/// `Polarity::BlackIs1` by `/Decode [1 0]` (ISO 32000-2, 8.9.5.2, 8.9.6.2).
fn flate_twin(
    samples: &[u8],
    width: u32,
    height: u32,
    kind: Bilevel,
    polarity: Polarity,
) -> Stream {
    let mut dict = dict! {
        "Type" => Object::name("XObject"),
        "Subtype" => Object::name("Image"),
        "Width" => i64::from(width),
        "Height" => i64::from(height),
    };
    match kind {
        Bilevel::Gray => dict.set("ColorSpace", Object::name("DeviceGray")),
        Bilevel::Stencil => dict.set("ImageMask", true),
        _ => unreachable!(),
    }
    dict.set("BitsPerComponent", 1_i64);
    if polarity == Polarity::BlackIs1 {
        dict.set("Decode", vec![Object::from(1_i64), Object::from(0_i64)]);
    }
    dict.set("Filter", Object::name("FlateDecode"));
    let flate = Encoder::Flate {
        level: Level::DEFAULT,
        predictor: Prediction::None,
    };
    let mut data = Vec::new();
    pdf_filters::encode(samples, &[flate], Backend::MinizOxide, &mut data).unwrap();
    Stream::new(dict, data)
}

/// Panics, naming `what` and the first pixel that differs, unless every pixel of `image` is the
/// color `expected` gives at its place.
fn assert_shows(image: &OracleRgbaImage, expected: impl Fn(u32, u32) -> [u8; 4], what: &str) {
    let width = image.width();
    for (at, &pixel) in image.as_bytes().as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (at as u32 % width, at as u32 / width);
        let want = expected(x, y);
        assert_eq!(pixel, want, "{what}: at {x}, {y}");
    }
}

/// Panics, naming `what` and the first pixel that differs, unless `image` is `other`, pixel for
/// pixel.
fn assert_same(image: &OracleRgbaImage, other: &OracleRgbaImage, what: &str) {
    assert_eq!(
        (image.width(), image.height()),
        (other.width(), other.height()),
        "{what}"
    );
    assert_shows(image, |x, y| other.pixel(x, y).unwrap(), what);
}

#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_oracle_rubric_verifies_all_codecs_and_masks_against_chromium_8152() {
    let pdfium = require_pdfium();

    let mut rgb_grad = Vec::with_capacity(16 * 16 * 3);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            rgb_grad.extend_from_slice(&[x * 16, y * 16, 200 - x * 8]);
        }
    }
    let dct_rgb = encode_jpeg(&rgb_grad, 16, 16, JpegColorSpace::Rgb, 95).unwrap();

    let mut cmyk_blocks = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            let cmyk = match (x >= 8, y >= 8) {
                (false, false) => [220, 20, 10, 0],
                (true, false) => [10, 210, 30, 0],
                (false, true) => [0, 30, 230, 10],
                (true, true) => [80, 60, 40, 120],
            };
            cmyk_blocks.extend_from_slice(&cmyk);
        }
    }
    let dct_cmyk = encode_jpeg(&cmyk_blocks, 16, 16, JpegColorSpace::Cmyk, 95).unwrap();

    let ccitt_stream = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 4,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 1,
            "Filter" => Object::name("CCITTFaxDecode"),
            "DecodeParms" => dict! { "K" => -1, "Columns" => 8, "Rows" => 4 },
        },
        ccitt_group4_8x4_checker(),
    );

    let (jb_globals, jb_page) = build_jbig2_with_globals_8x4();
    let jbig2_stream = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 4,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 1,
            "Filter" => Object::name("JBIG2Decode"),
            "DecodeParms" => dict! { "JBIG2Globals" => Object::reference(6) },
        },
        jb_page,
    );

    let jpx_stream = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 8,
            "Filter" => Object::name("JPXDecode"),
        },
        wrap_jp2_container(&build_j2c_mid_gray(8, 8, 3, 16), 8, 8, 3, 16, 16, false),
    );

    let smask_obj = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 8,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 8,
            "Matte" => vec![Object::from(1.0), Object::from(1.0), Object::from(1.0)],
        },
        (0..64_u8).map(|i| i.saturating_mul(4)).collect(),
    );
    let mut smask_base_rgb = Vec::with_capacity(64 * 3);
    for i in 0..64_u8 {
        let a = f32::from(i.saturating_mul(4)) / 255.0;
        let r = ((1.0 * (1.0 - a) + 0.1 * a) * 255.0).round() as u8;
        let g = ((1.0 * (1.0 - a) + 0.4 * a) * 255.0).round() as u8;
        let b = ((1.0 * (1.0 - a) + 0.9 * a) * 255.0).round() as u8;
        smask_base_rgb.extend_from_slice(&[r, g, b]);
    }
    let smask_base = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 8,
            "ColorSpace" => Object::name("DeviceRGB"),
            "BitsPerComponent" => 8,
            "SMask" => Object::reference(6),
        },
        smask_base_rgb,
    );

    let cases = vec![
        (
            "dct_rgb_16x16",
            16,
            16,
            dct_rgb,
            Vec::new(),
            RubricProfile::ConformingCore,
        ),
        (
            "dct_cmyk_16x16",
            16,
            16,
            dct_cmyk,
            Vec::new(),
            RubricProfile::PdfiumWild,
        ),
        (
            "ccitt_g4_8x4",
            8,
            4,
            ccitt_stream,
            Vec::new(),
            RubricProfile::ConformingCore,
        ),
        (
            "jbig2_globals_8x4",
            8,
            4,
            jbig2_stream,
            vec![Stream::new(Dict::new(), jb_globals)],
            RubricProfile::ConformingCore,
        ),
        (
            "jpx_16bit_8x8",
            8,
            8,
            jpx_stream,
            Vec::new(),
            RubricProfile::ConformingCore,
        ),
        (
            "smask_matte_8x8",
            8,
            8,
            smask_base,
            vec![smask_obj],
            RubricProfile::ConformingCore,
        ),
    ];

    for (name, w, h, img_stream, extra, profile) in cases {
        let pdf_bytes = build_image_page_pdf(w, h, img_stream, extra);
        let pdfium_ref = pdfium
            .render_page(&pdf_bytes, 0, &RenderOptions::crisp_swatches(w, h))
            .unwrap();

        let reading = Reading::open(&pdf_bytes, &Options::DEFAULT).unwrap();
        let xobj_id = ObjectId::new(5, 0);
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let cand_pdfium = composite_over_white(
            &decode_xobject_with(
                &reading,
                xobj_id,
                None,
                &DecodeOptions::PDFIUM,
                &Limits::DEFAULT,
                &mut faults,
            )
            .unwrap(),
        );
        let cand_iso = composite_over_white(
            &decode_xobject(
                &reading,
                xobj_id,
                None,
                &DecodeOptions::ISO,
                &Limits::DEFAULT,
            )
            .unwrap(),
        );

        let mut cfg = profile.config();
        cfg.visual_pdfium_floor = 98.0;
        if profile == RubricProfile::ConformingCore {
            cfg.visual_iso_floor = 98.0;
        }
        let outcome = evaluate_case(
            &cfg,
            &CaseEvaluation {
                candidate_pdfium: Some(&cand_pdfium),
                candidate_iso: Some(&cand_iso),
                pdfium_reference: Some(&pdfium_ref),
                iso_reference: (profile == RubricProfile::ConformingCore).then_some(&pdfium_ref),
                iso_fault_count: faults.len(),
                write_lint_errors: 0,
            },
        )
        .unwrap();
        assert!(outcome.passed, "case `{name}` failed rubric: {outcome:?}");
    }
}

#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_oracle_verifies_dct_dimension_and_component_mismatch_and_bilevel_bpc_coercion() {
    let pdfium = require_pdfium();

    // 1. DCT image whose JPEG SOF (`8x8`, left half red, right half green) disagrees with
    //    dictionary `/Width 2 /Height 2`: PDFium uses the JPEG's SOF dimensions (`8x8`)!
    let mut split_rgb = Vec::with_capacity(8 * 8 * 3);
    for _y in 0..8 {
        for x in 0..8 {
            if x < 4 {
                split_rgb.extend_from_slice(&[255, 0, 0]);
            } else {
                split_rgb.extend_from_slice(&[0, 255, 0]);
            }
        }
    }
    let jpg_8x8 = encode_jpeg(&split_rgb, 8, 8, JpegColorSpace::Rgb, 100).unwrap();
    let dct_mismatch_stream = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 2,
            "Height" => 2,
            "ColorSpace" => Object::name("DeviceRGB"),
            "BitsPerComponent" => 8,
            "Filter" => Object::name("DCTDecode"),
        },
        jpg_8x8.data.bytes().unwrap().to_vec(),
    );
    let dct_pdf = build_image_page_pdf(16, 16, dct_mismatch_stream, Vec::new());
    let dct_ref = pdfium
        .render_page(&dct_pdf, 0, &RenderOptions::crisp_swatches(16, 16))
        .unwrap();
    assert!(dct_ref.pixel(2, 8).unwrap()[0] > 240 && dct_ref.pixel(2, 8).unwrap()[1] < 15);
    assert!(dct_ref.pixel(13, 8).unwrap()[1] > 240 && dct_ref.pixel(13, 8).unwrap()[0] < 15);

    let dct_reading = Reading::open(&dct_pdf, &Options::DEFAULT).unwrap();
    let mut dct_faults = Vec::new();
    let dct_decoded = decode_xobject_with(
        &dct_reading,
        ObjectId::new(5, 0),
        None,
        &DecodeOptions::PDFIUM,
        &Limits::DEFAULT,
        &mut dct_faults,
    )
    .unwrap();
    assert_eq!((dct_decoded.width(), dct_decoded.height()), (8, 8));
    assert!(
        dct_faults
            .iter()
            .any(|(_, f)| *f == Fault::DimensionMismatch)
    );

    // DCT component mismatch (`1`-channel Gray JPEG declared as `/DeviceRGB`): refused by both!
    let gray_jpg = encode_jpeg(&[64_u8; 16], 4, 4, JpegColorSpace::Gray, 95).unwrap();
    let dct_comp_stream = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 4,
            "Height" => 4,
            "ColorSpace" => Object::name("DeviceRGB"),
            "BitsPerComponent" => 8,
            "Filter" => Object::name("DCTDecode"),
        },
        gray_jpg.data.bytes().unwrap().to_vec(),
    );
    let comp_pdf = build_image_page_pdf(8, 8, dct_comp_stream, Vec::new());
    let comp_ref = pdfium
        .render_page(&comp_pdf, 0, &RenderOptions::crisp_swatches(8, 8))
        .unwrap();
    assert_eq!(comp_ref.pixel(4, 4), Some([255, 255, 255, 255]));
    let comp_reading = Reading::open(&comp_pdf, &Options::DEFAULT).unwrap();
    assert!(
        decode_xobject(
            &comp_reading,
            ObjectId::new(5, 0),
            None,
            &DecodeOptions::PDFIUM,
            &Limits::DEFAULT,
        )
        .is_err()
    );

    // 2. CCITT Group 4 and JBIG2 with `/BitsPerComponent 8`: forced to `1` under `Rules::Pdfium`
    //    (matching PDFium `chromium/8152`) and rejected under `Rules::Iso`!
    let ccitt_bpc8 = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 4,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 8,
            "Filter" => Object::name("CCITTFaxDecode"),
            "DecodeParms" => dict! { "K" => -1, "Columns" => 8, "Rows" => 4 },
        },
        ccitt_group4_8x4_checker(),
    );
    let ccitt_pdf = build_image_page_pdf(8, 4, ccitt_bpc8, Vec::new());
    let ccitt_ref = pdfium
        .render_page(&ccitt_pdf, 0, &RenderOptions::crisp_swatches(8, 4))
        .unwrap();
    assert_eq!(ccitt_ref.pixel(0, 0), Some([0, 0, 0, 255]));
    assert_eq!(ccitt_ref.pixel(7, 0), Some([255, 255, 255, 255]));

    let ccitt_reading = Reading::open(&ccitt_pdf, &Options::DEFAULT).unwrap();
    let mut bpc_faults = Vec::new();
    let ccitt_cand = composite_over_white(
        &decode_xobject_with(
            &ccitt_reading,
            ObjectId::new(5, 0),
            None,
            &DecodeOptions::PDFIUM,
            &Limits::DEFAULT,
            &mut bpc_faults,
        )
        .unwrap(),
    );
    assert_eq!(ccitt_cand.as_bytes(), ccitt_ref.as_bytes());
    assert!(
        bpc_faults
            .iter()
            .any(|(_, f)| *f == Fault::InvalidBitsPerComponent)
    );
    assert!(
        decode_xobject(
            &ccitt_reading,
            ObjectId::new(5, 0),
            None,
            &DecodeOptions::ISO,
            &Limits::DEFAULT,
        )
        .is_err()
    );

    let (jb_globals, jb_page) = build_jbig2_with_globals_8x4();
    let jbig2_bpc8 = Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Image"),
            "Width" => 8,
            "Height" => 4,
            "ColorSpace" => Object::name("DeviceGray"),
            "BitsPerComponent" => 8,
            "Filter" => Object::name("JBIG2Decode"),
            "DecodeParms" => dict! { "JBIG2Globals" => Object::reference(6) },
        },
        jb_page,
    );
    let jb_pdf = build_image_page_pdf(8, 4, jbig2_bpc8, vec![Stream::new(Dict::new(), jb_globals)]);
    let jb_ref = pdfium
        .render_page(&jb_pdf, 0, &RenderOptions::crisp_swatches(8, 4))
        .unwrap();
    let jb_reading = Reading::open(&jb_pdf, &Options::DEFAULT).unwrap();
    let jb_cand = composite_over_white(
        &decode_xobject(
            &jb_reading,
            ObjectId::new(5, 0),
            None,
            &DecodeOptions::PDFIUM,
            &Limits::DEFAULT,
        )
        .unwrap(),
    );
    assert_eq!(jb_cand.as_bytes(), jb_ref.as_bytes());
}

/// What PDFium draws of the Group 4 images `encode_ccitt_g4` writes, rendered 1:1: a page of
/// text 17 by 5, 1,728 by 32 (a fax's row), 2,550 by 64 (a letter page's row at 300 dpi), and
/// 65,535 by 3 and 3 by 65,535 (PDFium's fax limit, `pdf_ccitt::PDFIUM_MAX_DIMENSION`), each a
/// gray image and a stencil in each polarity. The fax image draws the text black and the ground
/// white, pixel for pixel; a Flate image of the same samples, its dictionary written here under
/// the same `/Decode`, draws the same bitmap, and so does the page's other polarity. And
/// pdf-images reads the fax image, under PDFium's rules and ISO 32000-2's alike and with no
/// fault, to the bitmap PDFium draws.
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_oracle_draws_group_4_images_as_their_flate_twins_and_as_pdf_images_reads_them() {
    let pdfium = require_pdfium();
    let mut limits = Limits::DEFAULT;
    limits.max_width = 65_535;
    limits.max_height = 65_535;
    let shown = |x, y| if text(x, y) { BLACK } else { WHITE };
    for (width, height) in [(17, 5), (1_728, 32), (2_550, 64), (65_535, 3), (3, 65_535)] {
        let options = RenderOptions::crisp_swatches(width, height);
        for kind in KINDS {
            let mut other_polarity: Option<OracleRgbaImage> = None;
            for polarity in POLARITIES {
                let what = format!("{width} by {height}, {kind:?}, {polarity:?}");
                let samples = packed(width, height, polarity, text);
                let fax = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
                let fax_pdf = build_image_page_pdf(width, height, fax, Vec::new());
                let drawn = pdfium.render_page(&fax_pdf, 0, &options).unwrap();
                assert_shows(&drawn, shown, &what);

                let twin = flate_twin(&samples, width, height, kind, polarity);
                let twin_pdf = build_image_page_pdf(width, height, twin, Vec::new());
                let twin_drawn = pdfium.render_page(&twin_pdf, 0, &options).unwrap();
                assert_same(&twin_drawn, &drawn, &format!("{what}: its Flate twin"));
                if let Some(other) = &other_polarity {
                    assert_same(other, &drawn, &format!("{what}: the other polarity"));
                }

                let reading = Reading::open(&fax_pdf, &Options::DEFAULT).unwrap();
                for (rules, decode) in [
                    ("PDFium's rules", DecodeOptions::PDFIUM),
                    ("ISO's rules", DecodeOptions::ISO),
                ] {
                    let mut faults: Vec<(Place, Fault)> = Vec::new();
                    let read = decode_xobject_with(
                        &reading,
                        ObjectId::new(5, 0),
                        None,
                        &decode,
                        &limits,
                        &mut faults,
                    )
                    .unwrap();
                    assert!(faults.is_empty(), "{what}, under {rules}: {faults:?}");
                    let read = composite_over_white(&read);
                    assert_same(&read, &drawn, &format!("{what}: pdf-images under {rules}"));
                }
                other_polarity.get_or_insert(drawn);
            }
        }
    }
}

/// The Group 3 framings `pdf_ccitt::encode` writes, `width` by `height` with the rows stated,
/// pixels of `polarity`: in the one-dimensional coding, rows with no end-of-line codes, bare or
/// each on a byte, and a code before each row, bare or filled so that it ends on a byte; in the
/// mixed coding, at `k` 2, 4 and `u32::MAX` (the first row coded alone and no other), the two
/// with codes; each with the return to control after the last row and without.
fn group_3_framings(width: u32, height: u32, polarity: Polarity) -> Vec<Params> {
    let forms = [
        (false, Align::Unaligned),
        (false, Align::RowStart),
        (true, Align::Unaligned),
        (true, Align::EndOfLine),
    ];
    let mut framings = Vec::new();
    for coding in [
        Coding::Group3,
        Coding::Group3Mixed { k: 2 },
        Coding::Group3Mixed { k: 4 },
        Coding::Group3Mixed { k: u32::MAX },
    ] {
        for (end_of_line, align) in forms {
            // T.4's tag bit follows an end-of-line code: the mixed coding is written with codes.
            if coding != Coding::Group3 && !end_of_line {
                continue;
            }
            for end_of_block in [false, true] {
                framings.push(
                    Params::new(coding, width, polarity)
                        .with_rows(height)
                        .with_end_of_line(end_of_line)
                        .with_align(align)
                        .with_end_of_block(end_of_block),
                );
            }
        }
    }
    framings
}

/// The image of `samples` that `pdf_ccitt::encode` codes under `params`: a gray image, its
/// dictionary written here entry by entry, its `/DecodeParms` every key of Table 11 as the
/// `Params` given back say it, `/K` within a signed 32-bit integer whatever the cadence, and
/// `/Decode [1 0]` beside `/BlackIs1 true`, under which the filter gives a 1 for black
/// (ISO 32000-2, 7.4.6, 8.9.5.2).
fn group_3_image(samples: &[u8], width: u32, height: u32, params: &Params) -> Stream {
    let mut data = Vec::new();
    let written = pdf_ccitt::encode(samples, params, &mut data).unwrap();
    assert_eq!(written.rows, Some(height), "{params:?}");
    let DecodeParms {
        k,
        end_of_line,
        encoded_byte_align,
        columns,
        rows,
        end_of_block,
        black_is_1,
        damaged_rows_before_error,
    } = written.decode_parms();
    assert!(i32::try_from(k).is_ok(), "{params:?}: /K {k}");
    let parms = dict! {
        "K" => k,
        "EndOfLine" => end_of_line,
        "EncodedByteAlign" => encoded_byte_align,
        "Columns" => columns,
        "Rows" => rows,
        "EndOfBlock" => end_of_block,
        "BlackIs1" => black_is_1,
        "DamagedRowsBeforeError" => damaged_rows_before_error,
    };
    let mut dict = dict! {
        "Type" => Object::name("XObject"),
        "Subtype" => Object::name("Image"),
        "Width" => i64::from(width),
        "Height" => i64::from(height),
        "ColorSpace" => Object::name("DeviceGray"),
        "BitsPerComponent" => 1_i64,
    };
    if black_is_1 {
        dict.set("Decode", vec![Object::from(1_i64), Object::from(0_i64)]);
    }
    dict.set("Filter", Object::name("CCITTFaxDecode"));
    dict.set("DecodeParms", parms);
    Stream::new(dict, data)
}

/// What PDFium draws of the Group 3 images `pdf_ccitt::encode` writes, rendered 1:1: a page of
/// text 17 by 23, 1,728 by 32, 2,550 by 64, 65,535 by 16 and 3 by 65,535, a gray image in each
/// framing the encoder writes (`group_3_framings`), the mixed coding's at `k` 2, 4 and
/// `u32::MAX`, the last said as `/K 2147483647`: PDFium reads a `/K` past that as below 0, and
/// the data as Group 4. The blank rows of the pages 2,550 and 65,535 wide, some of them coded
/// alone, are runs that take the make-up codes both colors share, and at 65,535 the code of
/// 2,560 repeated (T.4, Table 3b and its note); that page's blank rows have rows of text after
/// them, so that a blank row coded too long, which PDFium draws white to its end as it does one
/// coded right, shows in the rows that follow. Each image draws the text black and the ground
/// white, pixel for pixel, and so does a Flate image of the same samples, its dictionary
/// written here under the same `/Decode`. The page's other polarity draws the same under Table
/// 11's defaults (the one-dimensional coding, no end-of-line codes, the return to control) and
/// under T.4's page in the mixed coding (a code before each row, the return to control).
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_oracle_draws_group_3_images_as_their_flate_twins() {
    let pdfium = require_pdfium();
    let shown = |x, y| if text(x, y) { BLACK } else { WHITE };
    for (width, height) in [
        (17, 23),
        (1_728, 32),
        (2_550, 64),
        (65_535, 16),
        (3, 65_535),
    ] {
        let options = RenderOptions::crisp_swatches(width, height);
        for polarity in POLARITIES {
            let samples = packed(width, height, polarity, text);
            let twin = flate_twin(&samples, width, height, Bilevel::Gray, polarity);
            let twin_pdf = build_image_page_pdf(width, height, twin, Vec::new());
            let twin_drawn = pdfium.render_page(&twin_pdf, 0, &options).unwrap();
            let framings = group_3_framings(width, height, polarity);
            assert_eq!(framings.len(), 20);
            for params in framings {
                let defaults = Params::new(params.coding, width, polarity).with_rows(height);
                let both = match params.coding {
                    Coding::Group3 => params == defaults,
                    _ => params == defaults.with_end_of_line(true),
                };
                if polarity == Polarity::WhiteIs1 && !both {
                    continue;
                }
                let what = format!("{params:?}");
                let fax = group_3_image(&samples, width, height, &params);
                let fax_pdf = build_image_page_pdf(width, height, fax, Vec::new());
                let drawn = pdfium.render_page(&fax_pdf, 0, &options).unwrap();
                assert_shows(&drawn, shown, &what);
                assert_same(&twin_drawn, &drawn, &format!("{what}: its Flate twin"));
            }
        }
    }
}

/// What PDFium draws of a fax image whose `/Columns` and `/Rows` state its own size, as
/// `encode_ccitt_g4` writes them, past its limit, `pdf_ccitt::PDFIUM_MAX_DIMENSION`: nothing. A
/// black Group 4 image 65,536 by 3, 3 by 65,536 or 70,000 by 3, a gray image or a stencil in
/// either polarity, drawn scaled onto a page 256 by 3 (or 3 by 256), since the oracle makes no
/// bitmap past 65,535 a side, leaves every pixel the background's, a color neither black nor
/// white, so that an image drawn white can't pass for none. On the same page the image at
/// 65,535 by 3 and 3 by 65,535 draws black, so the scaling isn't what hides it; and a Flate
/// image of the same samples draws black at every size, so what PDFium refuses is the fax
/// image, not an image that size. pdf-images, its limits raised, refuses the three under
/// PDFium's rules, and reads them under ISO 32000-2's, which set no such limit.
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_oracle_draws_no_fax_image_stated_past_65_535_a_side() {
    let pdfium = require_pdfium();
    let most = pdf_ccitt::PDFIUM_MAX_DIMENSION;
    let mut limits = Limits::DEFAULT;
    limits.max_width = 70_000;
    limits.max_height = 70_000;
    let background = [255, 0, 255, 255];
    let black = |_, _| true;
    for (width, height, drawn) in [
        (most, 3, true),
        (3, most, true),
        (most + 1, 3, false),
        (3, most + 1, false),
        (70_000, 3, false),
    ] {
        let (page_width, page_height) = if width > height { (256, 3) } else { (3, 256) };
        let mut options = RenderOptions::crisp_swatches(page_width, page_height);
        options.background = background;
        for kind in KINDS {
            for polarity in POLARITIES {
                let what = format!("{width} by {height}, {kind:?}, {polarity:?}");
                let samples = packed(width, height, polarity, black);
                let fax = encode_ccitt_g4(&samples, width, height, kind, polarity).unwrap();
                let fax_pdf = build_image_page_pdf(page_width, page_height, fax, Vec::new());
                let shown = pdfium.render_page(&fax_pdf, 0, &options).unwrap();
                let want = if drawn { BLACK } else { background };
                assert_shows(&shown, |_, _| want, &what);

                let twin = flate_twin(&samples, width, height, kind, polarity);
                let twin_pdf = build_image_page_pdf(page_width, page_height, twin, Vec::new());
                let twin_shown = pdfium.render_page(&twin_pdf, 0, &options).unwrap();
                assert_shows(
                    &twin_shown,
                    |_, _| BLACK,
                    &format!("{what}: its Flate twin"),
                );

                let reading = Reading::open(&fax_pdf, &Options::DEFAULT).unwrap();
                let id = ObjectId::new(5, 0);
                let read_black = |read: &OracleRgbaImage, rules: &str| {
                    let what = format!("{what}: pdf-images under {rules}");
                    assert_eq!((read.width(), read.height()), (width, height), "{what}");
                    assert_shows(read, |_, _| BLACK, &what);
                };
                let iso = decode_xobject(&reading, id, None, &DecodeOptions::ISO, &limits).unwrap();
                read_black(&iso, "ISO's rules");
                match decode_xobject(&reading, id, None, &DecodeOptions::PDFIUM, &limits) {
                    Ok(read) if drawn => read_black(&read, "PDFium's rules"),
                    Err(Error::Codec {
                        codec: ImageCodec::CcittFax,
                        detail,
                    }) if !drawn => assert_eq!(
                        detail,
                        format!("dimensions ({width}x{height}) exceed PDFium's fax limit ({most})"),
                        "{what}"
                    ),
                    other => panic!(
                        "{what}: pdf-images under PDFium's rules gave {:?}",
                        other.map(|read| (read.width(), read.height()))
                    ),
                }
            }
        }
    }
}

/// A fax image whose `/DecodeParms` needn't state its own size, and what is made of it.
struct FaxCase {
    /// The image's `/Width` and `/Height`.
    size: (u32, u32),
    /// Its `/Columns`.
    columns: u32,
    /// Its `/Rows`, where it has one.
    rows: Option<u32>,
    /// The width and height its data is coded at.
    coded: (u32, u32),
    /// Whether PDFium draws it.
    draws: bool,
    /// Whether pdf-images reads it under PDFium's rules.
    reads: bool,
}

/// Where PDFium's fax limit lies: on the columns and rows its fax decoder is given, not on the
/// image's own size. The columns are `/Columns`, or the image's width where that is 0; the rows
/// are `/Rows`, or the image's height where that is 0, absent or past 65,535. Past 65,535 of
/// either PDFium draws nothing, nor where a row of that many columns has fewer bytes than a row
/// of the image. So a black Group 4 image 65,536 wide draws under `/Columns 65535`; one 65,536
/// or 70,000 tall draws under `/Rows 65535` or `/Rows 40000`, black to its last row, as PDFium
/// reads the rows the data holds whatever `/Rows` counts; and one 60,000 tall draws under
/// `/Rows 70000`, a count read as not given. Nothing is drawn of one 65,537 or 70,000 wide
/// under `/Columns 65535`, whose rows are a byte or more short of the image's; of one 65,536
/// tall with no `/Rows`; or of one 60,000 wide under `/Columns 70000`. Each is drawn scaled
/// onto a page 256 by 3 (or 3 by 256), over a background neither black nor white.
///
/// pdf-images under PDFium's rules holds the image's own size and its `/Columns` to the limit,
/// so of the five PDFium draws it refuses the four whose size is past it: a known difference,
/// held here as it is, so that it moves on purpose. Under ISO 32000-2's rules it reads all
/// nine.
#[test]
#[ignore = "requires libpdfium (run via `just test-pdfium`)"]
fn pdfium_oracle_holds_a_fax_images_columns_and_rows_to_65_535_not_its_size() {
    let pdfium = require_pdfium();
    let most = pdf_ccitt::PDFIUM_MAX_DIMENSION;
    let mut limits = Limits::DEFAULT;
    limits.max_width = 70_000;
    limits.max_height = 70_000;
    let background = [255, 0, 255, 255];
    let black = |_, _| true;
    let case = |size, columns, rows, coded, draws, reads| FaxCase {
        size,
        columns,
        rows,
        coded,
        draws,
        reads,
    };
    let cases = [
        case((most + 1, 3), most, Some(3), (most, 3), true, false),
        case((3, most + 1), 3, Some(most), (3, most + 1), true, false),
        case((3, 70_000), 3, Some(most), (3, 70_000), true, false),
        case((3, 70_000), 3, Some(40_000), (3, 70_000), true, false),
        case((3, 60_000), 3, Some(70_000), (3, 60_000), true, true),
        case((most + 2, 3), most, Some(3), (most, 3), false, false),
        case((70_000, 3), most, Some(3), (most, 3), false, false),
        case((3, most + 1), 3, None, (3, most + 1), false, false),
        case((60_000, 3), 70_000, Some(3), (70_000, 3), false, false),
    ];
    for FaxCase {
        size: (width, height),
        columns,
        rows,
        coded: (coded_width, coded_height),
        draws,
        reads,
    } in cases
    {
        let (page_width, page_height) = if width > height { (256, 3) } else { (3, 256) };
        let mut options = RenderOptions::crisp_swatches(page_width, page_height);
        options.background = background;
        for polarity in POLARITIES {
            let what =
                format!("{width} by {height}, /Columns {columns}, /Rows {rows:?}, {polarity:?}");
            let samples = packed(coded_width, coded_height, polarity, black);
            let mut fax =
                encode_ccitt_g4(&samples, coded_width, coded_height, Bilevel::Gray, polarity)
                    .unwrap();
            fax.dict.set("Width", i64::from(width));
            fax.dict.set("Height", i64::from(height));
            let parms = fax.dict.get("DecodeParms").and_then(Object::as_dict);
            let mut parms = parms.unwrap().clone();
            parms.set("Columns", i64::from(columns));
            match rows {
                Some(rows) => parms.set("Rows", i64::from(rows)),
                None => drop(parms.remove("Rows")),
            }
            fax.dict.set("DecodeParms", parms);

            let fax_pdf = build_image_page_pdf(page_width, page_height, fax, Vec::new());
            let shown = pdfium.render_page(&fax_pdf, 0, &options).unwrap();
            let want = if draws { BLACK } else { background };
            assert_shows(&shown, |_, _| want, &what);

            let reading = Reading::open(&fax_pdf, &Options::DEFAULT).unwrap();
            let id = ObjectId::new(5, 0);
            let iso = decode_xobject(&reading, id, None, &DecodeOptions::ISO, &limits).unwrap();
            assert_eq!((iso.width(), iso.height()), (width, height), "{what}");
            match decode_xobject(&reading, id, None, &DecodeOptions::PDFIUM, &limits) {
                Ok(read) if reads => {
                    assert_eq!((read.width(), read.height()), (width, height), "{what}");
                    assert_shows(&composite_over_white(&read), |_, _| BLACK, &what);
                }
                Err(Error::Codec {
                    codec: ImageCodec::CcittFax,
                    detail,
                }) if !reads => {
                    let said = if columns > most {
                        format!("/Columns ({columns}) outside PDFium's fax limit (1 to {most})")
                    } else {
                        format!("dimensions ({width}x{height}) exceed PDFium's fax limit ({most})")
                    };
                    assert_eq!(detail, said, "{what}");
                }
                other => panic!(
                    "{what}: pdf-images under PDFium's rules gave {:?}",
                    other.map(|read| (read.width(), read.height()))
                ),
            }
        }
    }
}
