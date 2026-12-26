//! Integration tests for `pdf-raster`.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;

use pdf_fixtures::fixture::{Body as FixtureBody, Xref, file as write_fixture_file};
use pdf_fixtures::font::{Glyph as FixtureGlyph, TrueType};
use pdf_raster::pdf_annots::{AnnotColor, AnnotFlags, BuiltAnnot, ShapeKind};
use pdf_raster::pdf_content_streams::{Color, Concat, Reserved};
use pdf_raster::pdf_fonts::Std14;
use pdf_raster::pdf_gfx::{Canvas, PageGeom, Rect, Rotation};
use pdf_raster::pdf_objects::fault::Place;
use pdf_raster::pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_raster::pdf_objects::pdf_tokenizer::Rules;
use pdf_raster::pdf_objects::{
    Dict, Object, ObjectId, Resolve, Stream, Streams, Unreadable, Value, Why, dict,
};
use pdf_raster::pdf_semantics::ocg;
use pdf_raster::pdf_semantics::pages::pages;
use pdf_raster::{
    AntiAlias, Appearances, Draw, Error, LimitKind, PixelFormat, Pixmap, RenderCache, RenderMedium,
    RenderOpts, Viewport, render_content, render_page, render_page_with,
};
use pdf_structure::{Options as OpenOptions, Reading};

/// Helper: serializes an object map `(id >= 1, id 1 = Catalog)` into valid PDF
/// bytes, opens it through `pdf_structure::Reading::open`, and renders page `0`
/// via `pdf_raster::render_page_with`.
fn build_pdf_bytes(objects: Vec<(u32, Object)>) -> Vec<u8> {
    let bodies: Vec<(u32, FixtureBody)> = objects
        .into_iter()
        .map(|(id, obj)| match obj.into_value() {
            Value::Stream(s) => (
                id,
                FixtureBody::Stream(s.dict, s.data.bytes().unwrap_or(&[]).to_vec()),
            ),
            other => (id, FixtureBody::Object(Object::from(other))),
        })
        .collect();
    write_fixture_file(
        "1.7",
        &bodies,
        dict! { "Root" => Object::reference(1) },
        Xref::Table,
    )
}

fn render_pdf_bytes(
    pdf_bytes: &[u8],
    opts: &RenderOpts,
) -> (Pixmap, pdf_raster::RenderSummary, Vec<pdf_raster::Fault>) {
    let mut open = OpenOptions::DEFAULT;
    open.rules = opts.rules;
    let reading = Reading::open(pdf_bytes, &open).expect("valid test PDF");
    let catalog_obj = reading.trailer().dict().get(b"Root").expect("Root ref");
    let catalog = (&reading)
        .resolve(catalog_obj.as_reference().unwrap())
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, catalog, opts.rules, &mut ()).unwrap();
    let page = tbl.get(0).expect("page 0");
    let cache = RenderCache::new();
    let mut raw_faults = Vec::new();
    let (pix, sum) = render_page_with(
        &reading,
        Some(catalog),
        page,
        &cache,
        None,
        opts,
        &mut Budget::default(),
        &mut raw_faults,
    )
    .expect("render_page_with succeeds");
    let faults = raw_faults.into_iter().map(|(_, f)| f).collect();
    (pix, sum, faults)
}

// ---------------------------------------------------------------------------
// 1. Vector Paths, Fills (`NonZero` vs `EvenOdd`), Strokes, Dashes & Clips
// ---------------------------------------------------------------------------

#[test]
fn vector_paths_even_odd_winding_anisotropic_strokes_and_clips() {
    // Nested concentric squares `[10, 10, 90, 90]` and `[30, 30, 70, 70]` (same
    // winding): `f*` (`EvenOdd`) leaves a white hole in the center, whereas `f`
    // (`NonZero`) fills solid!
    let even_odd_stream = b"\
        0 0.4 0.8 rg \
        10 10 80 80 re 30 30 40 40 re f*\n";
    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(dict! {}, even_odd_stream.to_vec())),
        ),
    ]);

    let mut opts = RenderOpts::with_viewport(Viewport::Page {
        width: 100,
        rotation: Rotation::R0,
    });
    opts.anti_alias = AntiAlias::NONE;
    let (pix, _, faults) = render_pdf_bytes(&pdf, &opts);
    assert!(faults.is_empty());
    // Border ring `(20, 50)` is painted blue; center `(50, 50)` is untouched white!
    assert_eq!(pix.pixel_rgba8(20, 50), Some([0, 102, 204, 255]));
    assert_eq!(pix.pixel_rgba8(50, 50), Some([255, 255, 255, 255]));

    // Anisotropic CTM stroke: `4 0 0 1 0 0 cm 4 w`: vertical stroke (along y,
    // spanning x) has thickness `4 * 4 = 16` px, horizontal stroke (along x,
    // spanning y) has thickness `4 * 1 = 4` px!
    let aniso_stream = b"\
        q \
        20 20 60 60 re W n \
        1 0 0 RG \
        4 0 0 1 0 0 cm \
        4 w \
        12.5 10 m 12.5 90 l S \
        Q\n";
    let geom = PageGeom::new(Rect::new(0.0, 0.0, 100.0, 100.0), None, Rotation::R0);
    let concat = Concat::new(&[&aniso_stream[..]]);
    let empty = std::collections::BTreeMap::<ObjectId, Object>::new();
    let prov = pdf_raster::pdf_objects::WithStreams::new(&empty, |id, _| {
        Err(pdf_raster::pdf_objects::Unreadable::new(
            id,
            pdf_raster::pdf_objects::Why::Damaged,
            "none",
        ))
    });
    let (apix, _) = render_content(
        prov,
        &concat,
        None,
        &geom,
        &RenderCache::new(),
        None,
        &opts,
        &mut Budget::default(),
    )
    .unwrap();
    // Vertical line centered at `x = 4 * 12.5 = 50`, width `4 * 4 = 16` (`42..58`),
    // clipped to `y in 20..80` (`ViewSpace y in 20..80`):
    assert_eq!(apix.pixel_rgba8(50, 50), Some([255, 0, 0, 255]));
    assert_eq!(apix.pixel_rgba8(44, 50), Some([255, 0, 0, 255]));
    assert_eq!(apix.pixel_rgba8(38, 50), Some([255, 255, 255, 255]));
    // Clipped above `y = 20` (`y = 10` is outside `[20..80]` clip!):
    assert_eq!(apix.pixel_rgba8(50, 10), Some([255, 255, 255, 255]));
}

// ---------------------------------------------------------------------------
// 2. Embedded TrueType, Type 3 (`d0` & `d1`), Text Clipping (`7 Tr`), & Fallback
// ---------------------------------------------------------------------------

fn build_fixture_ttf() -> Vec<u8> {
    let mut tt = TrueType::new(1000);
    // Glyph 1 ('A'): solid block `[100, 0, 700, 750]`, advance 800.
    let g_a = tt.glyph(FixtureGlyph::Box(100, 0, 700, 750), 800);
    tt.map('A', g_a);
    // Glyph 2 ('B'): two horizontal bars via composite, advance 800.
    let g_bar = tt.glyph(FixtureGlyph::Box(100, 0, 700, 300), 800);
    let g_b = tt.glyph(
        FixtureGlyph::Composite(vec![(g_bar, 0, 0), (g_bar, 0, 450)]),
        800,
    );
    tt.map('B', g_b);
    // Glyph 3 (' '): empty space, advance 400.
    let g_sp = tt.glyph(FixtureGlyph::Empty, 400);
    tt.map(' ', g_sp);
    tt.build()
}

#[cfg(feature = "programs")]
#[test]
fn embedded_truetype_text_clipping_and_type3_d0_d1_glyphs() {
    let ttf_bytes = build_fixture_ttf();

    // Test `7 Tr` glyph-outline clipping: clip to `'A'` at `(10, 10)` size `100`
    // (`x in [10 + 10, 10 + 70] = [20, 80]`, `y in [10, 85]`), then paint full-page
    // green! Only pixels inside `'A'`'s outline become green.
    let content = b"\
        q \
        BT /F1 100 Tf 7 Tr 10 10 Td (A) Tj ET \
        0 0.75 0.25 rg 0 0 100 100 re f \
        Q \
        0.8 0.1 0.1 rg \
        BT /F3 50 Tf 10 10 Td (XY) Tj ET\n";

    // Type 3 font `/F3`:
    // - `'X'` (`88`): `d1` uncolored stencil `[0.1, 0.1, 0.9, 0.9]` -> takes caller red `[0.8, 0.1, 0.1]`!
    // - `'Y'` (`89`): `d0` colored glyph setting its own blue `0 0 1 rg`!
    let charproc_x = b"1 0 0.1 0.1 0.9 0.9 d1 0.1 0.1 0.8 0.8 re f";
    let charproc_y = b"1 0 d0 0 0 1 rg 0.1 0.1 0.8 0.8 re f";

    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(120), Object::from(100)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Font" => dict! {
                        "F1" => Object::reference(5),
                        "F3" => Object::reference(8),
                    },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
        (
            5,
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("TrueType"),
                "BaseFont" => Object::name("FixtureSans-Regular"),
                "Encoding" => Object::name("WinAnsiEncoding"),
                "FirstChar" => 32,
                "LastChar" => 66,
                "Widths" => {
                    let mut w = vec![Object::from(500); 35];
                    w[0] = Object::from(400); // ' '
                    w[33] = Object::from(800); // 'A'
                    w[34] = Object::from(800); // 'B'
                    w
                },
                "FontDescriptor" => Object::reference(6),
            }),
        ),
        (
            6,
            Object::from(dict! {
                "Type" => Object::name("FontDescriptor"),
                "FontName" => Object::name("FixtureSans-Regular"),
                "Flags" => 32,
                "FontBBox" => vec![Object::from(0), Object::from(-200), Object::from(1000), Object::from(800)],
                "ItalicAngle" => 0,
                "Ascent" => 800,
                "Descent" => -200,
                "CapHeight" => 750,
                "StemV" => 80,
                "FontFile2" => Object::reference(7),
            }),
        ),
        (
            7,
            Object::from(Stream::new(
                dict! { "Length1" => ttf_bytes.len() as i64 },
                ttf_bytes,
            )),
        ),
        (
            8,
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("Type3"),
                "FontBBox" => vec![Object::from(0), Object::from(0), Object::from(1), Object::from(1)],
                "FontMatrix" => vec![
                    Object::from(1), Object::from(0), Object::from(0),
                    Object::from(1), Object::from(0), Object::from(0),
                ],
                "Encoding" => dict! {
                    "Type" => Object::name("Encoding"),
                    "Differences" => vec![Object::from(88), Object::name("gx"), Object::name("gy")],
                },
                "CharProcs" => dict! {
                    "gx" => Object::reference(9),
                    "gy" => Object::reference(10),
                },
                "FirstChar" => 88,
                "LastChar" => 89,
                "Widths" => vec![Object::from(1), Object::from(1)],
            }),
        ),
        (9, Object::from(Stream::new(dict! {}, charproc_x.to_vec()))),
        (10, Object::from(Stream::new(dict! {}, charproc_y.to_vec()))),
    ]);

    let mut opts = RenderOpts::with_viewport(Viewport::Page {
        width: 120,
        rotation: Rotation::R0,
    });
    opts.anti_alias = AntiAlias::NONE;
    opts.hint_fonts = false;
    let (pix, sum, _) = render_pdf_bytes(&pdf, &opts);
    assert_eq!(sum.substituted_glyphs, 0);

    // Upper part of `'A'` clip (`x = 50, page_y = 75 -> dev_y = 25`, above Type 3 glyphs): green!
    assert_eq!(pix.pixel_rgba8(50, 25), Some([0, 191, 64, 255]));
    // Outside `'A'` clip (`x = 5, dev_y = 25`): untouched white!
    assert_eq!(pix.pixel_rgba8(5, 25), Some([255, 255, 255, 255]));
    // Type 3 `'X'` (`d1` uncolored stencil at `x in [15, 55], page_y in [15, 55] -> dev_y in [45, 85]`): caller red!
    assert_eq!(pix.pixel_rgba8(35, 65), Some([204, 26, 26, 255]));
    // Type 3 `'Y'` (`d0` colored glyph at `x in [65, 105], dev_y in [45, 85]`): own blue!
    assert_eq!(pix.pixel_rgba8(85, 65), Some([0, 0, 255, 255]));
}

#[test]
fn caller_font_fallback_and_builtin_glyphs_render_unembedded_text() {
    let ttf_bytes: Arc<[u8]> = Arc::from(build_fixture_ttf());
    let content = b"0 0 0 rg BT /F1 40 Tf 10 20 Td (AB) Tj ET\n";
    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(80)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Font" => dict! { "F1" => Std14::Helvetica.dict() },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
    ]);

    let reading = Reading::open(&pdf[..], &OpenOptions::DEFAULT).unwrap();
    let cat = (&reading)
        .resolve(
            reading
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, cat, Rules::Pdfium, &mut ()).unwrap();
    let page = tbl.get(0).unwrap();
    let opts = RenderOpts::with_viewport(Viewport::Page {
        width: 100,
        rotation: Rotation::R0,
    });

    // 1. Built-in vector fallback (`fallback = None`): renders non-white ink!
    let (pix_builtin, sum_builtin) = render_page(
        &reading,
        Some(cat),
        page,
        &RenderCache::new(),
        None,
        &opts,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(sum_builtin.substituted_glyphs, 2);
    assert!(sum_builtin.approximated);
    let non_white_builtin = pix_builtin
        .as_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|&&px| px != [255, 255, 255, 255])
        .count();
    assert!(non_white_builtin > 50, "built-in glyphs must paint ink");

    // 2. Caller `FontFallback` (`Some(&|_| Some(ttf_bytes.clone()))`): uses caller face!
    #[cfg(feature = "programs")]
    {
        let fb = move |_: &pdf_raster::FontQuery| Some(ttf_bytes.clone());
        let (pix_fb, sum_fb) = render_page(
            &reading,
            Some(cat),
            page,
            &RenderCache::new(),
            Some(&fb),
            &opts,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(sum_fb.substituted_glyphs, 2);
        assert_ne!(pix_builtin, pix_fb);
    }
    #[cfg(not(feature = "programs"))]
    let _ = ttf_bytes;
}

// ---------------------------------------------------------------------------
// 3. Tile Stitching, Rotations, PixelFormats, Transparent Backdrop, & Limits
// ---------------------------------------------------------------------------

#[test]
fn tile_viewport_stitches_identically_to_full_page_and_pixel_formats_roundtrip() {
    let mut canvas = Canvas::new();
    canvas.fill_color(Color::rgb8([30, 120, 210]));
    canvas.fill_rect(Rect::from_xywh(10.0, 15.0, 55.0, 40.0));
    canvas.fill_color(Color::rgb8([240, 160, 20]));
    canvas.fill_rect(Rect::from_xywh(45.0, 35.0, 45.0, 50.0));
    let (content_bytes, _) = canvas.finish(&Reserved::default());

    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content_bytes))),
    ]);

    for rot in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
        let mut full_opts = RenderOpts::with_viewport(Viewport::Page {
            width: 80,
            rotation: rot,
        });
        full_opts.anti_alias = AntiAlias::NONE;
        let (full, _, _) = render_pdf_bytes(&pdf, &full_opts);
        assert_eq!((full.width(), full.height()), (80, 80));

        // Render as four 40×40 tiles and verify pixel-for-pixel agreement with `full`!
        for (tx, ty) in [(0, 0), (40, 0), (0, 40), (40, 40)] {
            let mut tile_opts = RenderOpts::with_viewport(Viewport::Tile {
                page_width: 80,
                page_height: 80,
                x: tx,
                y: ty,
                w: 40,
                h: 40,
                rotation: rot,
            });
            tile_opts.anti_alias = AntiAlias::NONE;
            let (tile, _, _) = render_pdf_bytes(&pdf, &tile_opts);
            for y in 0..40 {
                for x in 0..40 {
                    assert_eq!(
                        tile.pixel_rgba8(x, y),
                        full.pixel_rgba8(tx + x, ty + y),
                        "tile ({tx},{ty}) mismatch at ({x},{y}) under {rot:?}"
                    );
                }
            }
        }
    }

    // Check transparent backdrop (`background = None`) + `Bgra8` / `Rgba8Premul`
    let mut trans_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 80,
        rotation: Rotation::R0,
    });
    trans_opts.background = None;
    trans_opts.format = PixelFormat::Bgra8;
    let (bgra, _, _) = render_pdf_bytes(&pdf, &trans_opts);
    // Untouched corner `(2, 2)` is transparent `[0, 0, 0, 0]`:
    assert_eq!(bgra.pixel_rgba8(2, 2), Some([0, 0, 0, 0]));
    // Painted blue region `(20, 60)`: raw BGRA bytes have `B = 210` first!
    let raw_idx = (60 * 80 + 20) * 4;
    assert_eq!(&bgra.as_bytes()[raw_idx..raw_idx + 4], &[210, 120, 30, 255]);
    assert_eq!(bgra.pixel_rgba8(20, 60), Some([30, 120, 210, 255]));

    // A width past 65,535 pixels is resolved, as the area is within
    // `MAX_PIXELS`, and refused by the pure-Rust engine alone:
    let wide = RenderOpts::with_viewport(Viewport::Page {
        width: 70_000,
        rotation: Rotation::R0,
    });
    let strip = PageGeom::new(Rect::new(0.0, 0.0, 70_000.0, 4.0), None, Rotation::R0);
    let resolved = wide.viewport.resolve(&strip).unwrap();
    assert_eq!((resolved.width, resolved.height), (70_000, 4));
}

/// A render draws at most `MAX_PIXELS`, 7680 × 4320, by area, whatever its
/// shape: one pixel more is refused as the viewport is resolved, before
/// anything is allocated, as is an area that could never be.
#[test]
fn a_viewport_past_the_area_of_8k_is_refused_before_allocating() {
    let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
    let at = |w, h| Viewport::Tile {
        page_width: w,
        page_height: h,
        x: 0,
        y: 0,
        w,
        h,
        rotation: Rotation::R0,
    };
    assert_eq!(pdf_raster::MAX_PIXELS, 7680 * 4320);
    for (w, h) in [(7680, 4320), (4320, 7680), (1_000_000, 33)] {
        let vp = at(w, h).resolve(&geom).unwrap();
        assert_eq!((vp.width, vp.height), (w, h));
    }
    for (w, h) in [
        (7681, 4320),
        (4320, 7681),
        (1_000_000, 34),
        (u32::MAX, u32::MAX),
    ] {
        for rules in [Rules::Iso, Rules::Pdfium] {
            assert!(
                matches!(
                    at(w, h).resolve_with_rules(&geom, rules),
                    Err(Error::Limit(LimitKind::Pixels))
                ),
                "{w} x {h}"
            );
        }
    }
    // As a page fit: a letter page 7,681 pixels wide is 9,941 high.
    assert!(matches!(
        Viewport::Page {
            width: 7681,
            rotation: Rotation::R0,
        }
        .resolve(&geom),
        Err(Error::Limit(LimitKind::Pixels))
    ));

    // A render asked for it is refused the same way, before its canvas is
    // made (a 2^64-byte one never could be).
    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)],
            }),
        ),
        (
            3,
            Object::from(
                dict! { "Type" => Object::name("Page"), "Parent" => Object::reference(2) },
            ),
        ),
    ]);
    let reading = Reading::open(&pdf[..], &OpenOptions::DEFAULT).unwrap();
    let catalog = (&reading)
        .resolve(
            reading
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, catalog, Rules::Pdfium, &mut ()).unwrap();
    for (w, h) in [(7681, 4320), (u32::MAX, u32::MAX)] {
        let opts = RenderOpts::with_viewport(at(w, h));
        let mut budget = Budget::default();
        assert!(matches!(
            render_page(
                &reading,
                Some(catalog),
                tbl.get(0).unwrap(),
                &RenderCache::new(),
                None,
                &opts,
                &mut budget,
            ),
            Err(Error::Limit(LimitKind::Pixels))
        ));
        assert_eq!(budget, Budget::default(), "nothing was spent");
    }

    // A strip 70,000 × 4 is within the area, and past the 65,535 pixels a
    // side the pure-Rust engine draws.
    let opts = RenderOpts::with_viewport(at(70_000, 4));
    assert!(matches!(
        render_page(
            &reading,
            Some(catalog),
            tbl.get(0).unwrap(),
            &RenderCache::new(),
            None,
            &opts,
            &mut Budget::default(),
        ),
        Err(Error::Limit(LimitKind::Dimensions))
    ));
}

// ---------------------------------------------------------------------------
// 4. OCG (`/OCProperties`), Annotations, & AcroForm Widget Synthesis
// ---------------------------------------------------------------------------

/// A layer panel's `/Order`, or a visibility expression, that a few objects
/// name one another in so often that it's beyond reading runs the render's
/// budget out, and is no render that never ends.
#[test]
fn layers_a_few_objects_write_beyond_reading_run_the_budget_out() {
    let levels = 60;
    let file = |op: Option<&str>| {
        let order = if op.is_none() {
            vec![Object::reference(20)]
        } else {
            vec![]
        };
        let mut objects = vec![
            (
                1,
                Object::from(dict! {
                    "Type" => Object::name("Catalog"),
                    "Pages" => Object::reference(2),
                    "OCProperties" => dict! {
                        "OCGs" => vec![Object::reference(5)],
                        "D" => dict! { "Order" => order },
                    },
                }),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(9), Object::from(9)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Resources" => dict! { "Properties" => dict! { "L" => Object::reference(6) } },
                    "Contents" => Object::reference(4),
                }),
            ),
            (
                4,
                Object::from(Stream::new(
                    dict! {},
                    b"/OC /L BDC 0 0 9 9 re f EMC".to_vec(),
                )),
            ),
            (
                5,
                Object::from(dict! { "Type" => Object::name("OCG"), "Name" => Object::text("x") }),
            ),
            (
                6,
                Object::from(
                    dict! { "Type" => Object::name("OCMD"), "VE" => Object::reference(20) },
                ),
            ),
        ];
        for level in 0..levels {
            let next = if level + 1 < levels { 21 + level } else { 5 };
            let mut array: Vec<Object> = op.map(Object::name).into_iter().collect();
            array.extend((0..3).map(|_| Object::reference(next)));
            objects.push((20 + level, Object::from(array)));
        }
        build_pdf_bytes(objects)
    };
    for (op, bounds) in [
        (None, Bounds::DEFAULT.with_work(100_000)),
        (None, Bounds::DEFAULT.with_memory(1 << 20)),
        (Some("And"), Bounds::DEFAULT.with_work(100_000)),
        (Some("Or"), Bounds::DEFAULT.with_memory(1 << 20)),
    ] {
        let bytes = file(op);
        let reading = Reading::open(&bytes[..], &OpenOptions::DEFAULT).unwrap();
        let root = reading.trailer().dict().get(b"Root").unwrap();
        let catalog = (&reading).resolve(root.as_reference().unwrap());
        let catalog = catalog.unwrap().unwrap().as_dict().unwrap();
        let tbl = pages(&reading, catalog, Rules::Iso, &mut ()).unwrap();
        let rendered = render_page(
            &reading,
            Some(catalog),
            tbl.get(0).unwrap(),
            &RenderCache::new(),
            None,
            &RenderOpts::dpi(72.0),
            &mut bounds.budget(),
        );
        assert!(
            matches!(rendered, Err(Error::OptionalContent(ocg::Error::Budget(_)))),
            "{op:?}: {:?}",
            rendered.err()
        );
    }
}

#[test]
fn ocg_visibility_annotations_and_acroform_widgets_respect_draw_and_appearances() {
    // Base content draws a blue bar inside `/OC /LayerOff BDC ... EMC` (hidden
    // on screen, visible on print via `/Usage /Print << /PrintState /ON >>`),
    // plus a synthesized `/Square` annotation and a synthesized `/Tx` form widget!
    let content = b"\
        /OC /L1 BDC \
        0 0 1 rg 10 10 80 20 re f \
        EMC\n";

    let sq = BuiltAnnot::shape(
        ShapeKind::Square,
        Rect::from_xywh(10.0, 40.0, 30.0, 20.0),
        &pdf_raster::pdf_annots::PaintStyle::new(
            Some(AnnotColor::Rgb([0.0, 0.8, 0.0])),
            Some(AnnotColor::Rgb([0.0, 0.8, 0.0])),
        ),
    );
    // Strip `/AP` from `sq.dict` so we specifically test `Appearances::Synthesize` vs `WrittenOnly`!
    let mut sq_dict = sq.dict;
    sq_dict.remove(b"AP");
    sq_dict.set("F", AnnotFlags::PRINT.bits() as i64);

    let widget_dict = dict! {
        "Type" => Object::name("Annot"),
        "Subtype" => Object::name("Widget"),
        "FT" => Object::name("Btn"),
        "T" => Object::text("chk"),
        "V" => Object::name("Yes"),
        "AS" => Object::name("Yes"),
        "DA" => Object::text("/ZaDb 0 Tf 0.8 0 0 rg"),
        "MK" => dict! {
            "BG" => vec![Object::from(1.0), Object::from(1.0), Object::from(0.8)],
            "CA" => Object::text("4"),
        },
        "F" => AnnotFlags::PRINT.bits() as i64,
        "Rect" => vec![Object::from(55), Object::from(40), Object::from(85), Object::from(70)],
    };

    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Pages" => Object::reference(2),
                "OCProperties" => dict! {
                    "OCGs" => vec![Object::reference(5)],
                    "D" => dict! {
                        "BaseState" => Object::name("ON"),
                        "OFF" => vec![Object::reference(5)],
                    },
                },
                "AcroForm" => dict! {
                    "Fields" => vec![Object::reference(7)],
                },
            }),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Properties" => dict! { "L1" => Object::reference(5) },
                },
                "Contents" => Object::reference(4),
                "Annots" => vec![Object::reference(6), Object::reference(7)],
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
        (
            5,
            Object::from(dict! {
                "Type" => Object::name("OCG"),
                "Name" => Object::text("PrintOnlyBanner"),
                "Usage" => dict! {
                    "Print" => dict! { "PrintState" => Object::name("ON") },
                },
            }),
        ),
        (6, Object::from(sq_dict)),
        (7, Object::from(widget_dict)),
    ]);

    // 1. Default `Display` + `Draw::ALL` + `Appearances::Synthesize`:
    //    - OCG `L1` is OFF on screen (`(50, 80)` stays white),
    //    - `/Square` annotation (`(25, 50)`) is synthesized green,
    //    - CheckBox widget (`(70, 45)`) is synthesized!
    let opts_disp = RenderOpts::with_viewport(Viewport::Page {
        width: 100,
        rotation: Rotation::R0,
    });
    let (pix_disp, sum_disp, _) = render_pdf_bytes(&pdf, &opts_disp);
    assert_eq!(pix_disp.pixel_rgba8(50, 80), Some([255, 255, 255, 255]));
    assert_eq!(pix_disp.pixel_rgba8(25, 50), Some([0, 204, 0, 255]));
    assert_eq!(sum_disp.annots_drawn, 1);
    #[cfg(feature = "text-layout")]
    assert_eq!(sum_disp.forms_drawn, 1);

    // 2. `Appearances::WrittenOnly`: neither un-synthesized annot nor widget draws!
    let mut opts_written = opts_disp.clone();
    opts_written.appearances = Appearances::WrittenOnly;
    let (pix_wo, sum_wo, _) = render_pdf_bytes(&pdf, &opts_written);
    assert_eq!(sum_wo.annots_drawn, 0);
    assert_eq!(sum_wo.forms_drawn, 0);
    assert_eq!(pix_wo.pixel_rgba8(25, 50), Some([255, 255, 255, 255]));

    // 3. `RenderMedium::Print` + `Draw::CONTENT_ONLY`: by ISO 32000-2's rules
    //    `/Usage` applies only through the configuration's `/AS` (8.11.4.4),
    //    which this file has none of, so the banner stays OFF; as PDFium reads
    //    it, OCG `/PrintState /ON` turns the blue banner ON, while
    //    annotations/forms are suppressed!
    let mut opts_print = opts_disp.clone();
    opts_print.medium = RenderMedium::Print;
    opts_print.draw = Draw::CONTENT_ONLY;
    let (pix_iso, _, _) = render_pdf_bytes(&pdf, &opts_print);
    assert_eq!(pix_iso.pixel_rgba8(50, 80), Some([255, 255, 255, 255]));
    opts_print.rules = Rules::Pdfium;
    let (pix_pr, sum_pr, _) = render_pdf_bytes(&pdf, &opts_print);
    assert_eq!(pix_pr.pixel_rgba8(50, 80), Some([0, 0, 255, 255]));
    assert_eq!(pix_pr.pixel_rgba8(25, 50), Some([255, 255, 255, 255]));
    assert_eq!(sum_pr.annots_drawn, 0);
}

/// A page drawn in a font that tells faults, and a text field with no appearance whose
/// `/DA` names the same font object, are drawn alike with `&mut ()` and with a sink that
/// wants faults: the same pixels and summary, the same spent, over one cache in either
/// order or each over a cache of its own, and drawn within the same least memory. So a
/// render's outcome rests neither on its sink nor on an earlier render's.
#[cfg(feature = "text-layout")]
#[test]
fn a_page_and_a_made_field_in_one_font_render_alike_whatever_the_sink() {
    let content = b"BT /F1 12 Tf 4 4 Td (Hi) Tj ET";
    let font = dict! { "F1" => Object::reference(5) };
    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Pages" => Object::reference(2),
                "AcroForm" => dict! {
                    "Fields" => vec![Object::reference(6)],
                    "DR" => dict! { "Font" => font.clone() },
                    "DA" => Object::text("/F1 12 Tf 0 g"),
                },
            }),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(200), Object::from(100)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Contents" => Object::reference(4),
                "Resources" => dict! { "Font" => font },
                "Annots" => vec![Object::reference(6)],
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
        // Its `/Widths` short of `/LastChar`, which is told.
        (
            5,
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("Type1"),
                "BaseFont" => Object::name("Helvetica"),
                "FirstChar" => 32,
                "LastChar" => 126,
                "Widths" => vec![Object::from(600), Object::from(600)],
            }),
        ),
        (
            6,
            Object::from(dict! {
                "Type" => Object::name("Annot"),
                "Subtype" => Object::name("Widget"),
                "FT" => Object::name("Tx"),
                "T" => Object::text("t"),
                "V" => Object::text("Hello"),
                "Rect" => vec![Object::from(10), Object::from(30), Object::from(150), Object::from(60)],
                "DA" => Object::text("/F1 12 Tf 0 g"),
                "P" => Object::reference(3),
            }),
        ),
    ]);
    let reading = Reading::open(&pdf, &OpenOptions::DEFAULT).expect("valid test PDF");
    let root = reading.trailer().dict().get(b"Root").expect("Root ref");
    let catalog = (&reading)
        .resolve(root.as_reference().unwrap())
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, catalog, Rules::Iso, &mut ()).unwrap();
    let page = tbl.get(0).expect("page 0");
    let opts = RenderOpts::page_width(32);
    // A render, with a sink that wants faults or `()`, within `memory`: what's drawn or
    // why not, what it spent, and how many faults it told.
    let render = |cache: &RenderCache, loud: bool, memory: usize| {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        let mut faults = Vec::new();
        let drawn = if loud {
            render_page_with(
                &reading,
                Some(catalog),
                page,
                cache,
                None,
                &opts,
                &mut budget,
                &mut faults,
            )
        } else {
            render_page(
                &reading,
                Some(catalog),
                page,
                cache,
                None,
                &opts,
                &mut budget,
            )
        };
        (
            drawn.map_err(|error| error.to_string()),
            budget.memory_used(),
            faults.len(),
        )
    };
    // Each arrangement of a loud and a quiet render: each over a cache of its own, and over
    // one cache in either order; the two of each alike.
    let alike = |memory: usize| {
        let own = (
            render(&RenderCache::new(), true, memory),
            render(&RenderCache::new(), false, memory),
        );
        let cache = RenderCache::new();
        let loud = render(&cache, true, memory);
        let loud_first = (loud, render(&cache, false, memory));
        let cache = RenderCache::new();
        let quiet = render(&cache, false, memory);
        let quiet_first = (render(&cache, true, memory), quiet);
        for (loud, quiet) in [&own, &loud_first, &quiet_first] {
            assert!(loud.0 == quiet.0, "{memory}: {:?} {:?}", loud.0, quiet.0);
            assert_eq!(loud.1, quiet.1, "{memory}");
        }
        assert!(
            own.0.0 == loud_first.0.0 && own.0.1 == loud_first.0.1,
            "{memory}"
        );
        own.1.0.is_ok()
    };

    let room = 1 << 30;
    let (drawn, _, told) = render(&RenderCache::new(), true, room);
    let (_, summary) = drawn.expect("drawn");
    assert_eq!(summary.forms_drawn, 1);
    assert!(told > 0, "the font's faults told");
    assert!(alike(room));
    // The least memory it's drawn within, whatever the sink.
    let (mut short, mut enough) = (0, room);
    while enough - short > 1 {
        let mid = short + (enough - short) / 2;
        if alike(mid) {
            enough = mid;
        } else {
            short = mid;
        }
    }
    assert!(!alike(enough - 1) && alike(enough));
}

/// A form of text fields with no appearances and no default resources, on as many pages as
/// `pages` has, each field a `/DA` font name and the field's place on its page, 200 by 100; each
/// field's value is `iiiiii`, whose glyphs are some three times as wide in Courier as in
/// Helvetica.
#[cfg(feature = "text-layout")]
fn text_fields(pages: &[&[(&str, [i64; 4])]]) -> BTreeMap<ObjectId, Object> {
    let mut objects = BTreeMap::new();
    let mut kids = Vec::new();
    let mut fields = Vec::new();
    let mut next = 3;
    for page in pages {
        let page_id = ObjectId::new(next, 0);
        next += 1;
        let mut annots = Vec::new();
        for &(font, rect) in *page {
            let id = ObjectId::new(next, 0);
            next += 1;
            let widget = dict! {
                "Type" => Object::name("Annot"),
                "Subtype" => Object::name("Widget"),
                "FT" => Object::name("Tx"),
                "T" => Object::text(&format!("f{}", id.number)),
                "V" => Object::text("iiiiii"),
                "Rect" => rect.iter().map(|&n| Object::from(n)).collect::<Vec<_>>(),
                "DA" => Object::text(&format!("/{font} 12 Tf 0 g")),
                "P" => Object::from(page_id),
            };
            objects.insert(id, Object::from(widget));
            annots.push(Object::from(id));
            fields.push(Object::from(id));
        }
        let page = dict! {
            "Type" => Object::name("Page"),
            "Parent" => Object::reference(2),
            "Annots" => annots,
        };
        objects.insert(page_id, Object::from(page));
        kids.push(Object::from(page_id));
    }
    let count = i64::try_from(kids.len()).unwrap();
    let catalog = dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => Object::reference(2),
        "AcroForm" => dict! { "Fields" => fields },
    };
    let tree = dict! {
        "Type" => Object::name("Pages"),
        "Kids" => kids,
        "Count" => count,
        "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(200), Object::from(100)],
    };
    objects.insert(ObjectId::new(1, 0), Object::from(catalog));
    objects.insert(ObjectId::new(2, 0), Object::from(tree));
    objects
}

/// Page `index` of `objects` drawn over `cache`, by each rules, 200 pixels wide.
#[cfg(feature = "text-layout")]
fn drawn_over(
    objects: &BTreeMap<ObjectId, Object>,
    index: usize,
    cache: &RenderCache,
    rules: Rules,
) -> Pixmap {
    let store = Failing {
        objects,
        object: None,
        data: None,
    };
    let catalog = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
    let tbl = pages(store, catalog, rules, &mut ()).unwrap();
    let mut opts = RenderOpts::page_width(200);
    opts.rules = rules;
    let (pix, summary) = render_page(
        store,
        Some(catalog),
        tbl.get(index).unwrap(),
        cache,
        None,
        &opts,
        &mut Budget::default(),
    )
    .expect("drawn");
    assert!(summary.forms_drawn > 0);
    pix
}

/// Whether `a` and `b` are the same within the rows from `top` down to `bottom`.
#[cfg(feature = "text-layout")]
fn same_rows(a: &Pixmap, b: &Pixmap, top: u32, bottom: u32) -> bool {
    let row = a.width() as usize * 4;
    let (from, to) = (top as usize * row, bottom as usize * row);
    a.as_bytes()[from..to] == b.as_bytes()[from..to]
}

/// One text field of `entries` on a page 200 by 100, its widget 3 0 R's merged field, with no
/// appearance written, the form's `form` entries more, and `more` objects.
#[cfg(feature = "text-layout")]
fn a_text_field(entries: Dict, form: Dict, more: Vec<(u32, Object)>) -> BTreeMap<ObjectId, Object> {
    let mut objects = text_fields(&[&[("Helv", [10, 10, 190, 90])]]);
    let widget = objects
        .get_mut(&ObjectId::new(4, 0))
        .unwrap()
        .as_dict_mut()
        .unwrap();
    for (key, value) in entries.iter() {
        widget.set(key, value.clone());
    }
    let catalog = objects
        .get_mut(&ObjectId::new(1, 0))
        .unwrap()
        .as_dict_mut()
        .unwrap();
    let acroform = catalog.get_mut(b"AcroForm").unwrap().as_dict_mut().unwrap();
    for (key, value) in form.iter() {
        acroform.set(key, value.clone());
    }
    for (number, object) in more {
        objects.insert(ObjectId::new(number, 0), object);
    }
    objects
}

/// Whether `error` is the budget run out, whichever crate's arm holds it.
#[cfg(feature = "text-layout")]
fn is_budget(error: &Error) -> bool {
    matches!(
        error,
        Error::Budget(_)
            | Error::Gfx(pdf_raster::pdf_gfx::Error::Budget(_))
            | Error::Annot(pdf_raster::pdf_annots::Error::Budget(_))
            | Error::Form(pdf_raster::pdf_forms::Error::Budget(_))
    )
}

/// A widget whose appearance is made is never dropped for the budget: under each bound on the
/// work below what its page takes, and on the memory, the render fails on the budget, wherever
/// it ran out (in the appearance, or in what's drawn after), or the widget is drawn.
#[cfg(feature = "text-layout")]
#[test]
fn a_made_widget_is_never_dropped_for_the_budget() {
    let drawn_or_spent = |objects: &BTreeMap<ObjectId, Object>, budget: &mut Budget, what: &str| {
        match render_failing_within(objects, None, None, budget).0 {
            Ok((_, summary)) => assert_eq!(summary.forms_drawn, 1, "{what}"),
            Err(error) => assert!(is_budget(&error), "{what}: {error:?}"),
        }
    };
    let objects = a_text_field(dict! {}, dict! {}, Vec::new());
    let mut budget = Budget::default();
    drawn_or_spent(&objects, &mut budget, "unbounded");
    let work = budget.work_used();
    assert!(work > 0);
    for bound in 0..work {
        let what = format!("work {bound} of {work}");
        drawn_or_spent(
            &objects,
            &mut Bounds::DEFAULT.with_work(bound).budget(),
            &what,
        );
    }
    // A value long enough that its text is past what's left of the memory while the page's
    // other charges fit.
    let long = "i".repeat(20_000);
    let objects = a_text_field(dict! { "V" => Object::text(&long) }, dict! {}, Vec::new());
    for shift in 8..24 {
        for bound in [1 << shift, (1 << shift) + (1 << (shift - 1))] {
            let what = format!("memory {bound}");
            drawn_or_spent(
                &objects,
                &mut Bounds::DEFAULT.with_memory(bound).budget(),
                &what,
            );
        }
    }
}

/// A field that is a widget too and has `/Kids`, none here or a widget no page lists: its
/// appearance is made by ISO 32000-2's rules, and by PDFium's none is, as PDFium (as of
/// chromium/8152) makes none; a `/Kids` that is `null` is no `/Kids`.
#[cfg(feature = "text-layout")]
#[test]
fn a_made_widget_with_kids_is_drawn_by_isos_rules_alone() {
    let kid = dict! {
        "Parent" => Object::reference(4),
        "Subtype" => Object::name("Widget"),
        "Rect" => [10, 10, 20, 20].into_iter().map(Object::from).collect::<Vec<_>>(),
    };
    for (kids, pdfium) in [
        (Object::from(Vec::<Object>::new()), 0),
        (Object::from(vec![Object::reference(20)]), 0),
        (Object::null(), 1),
    ] {
        let more = vec![(20, Object::from(kid.clone()))];
        let objects = a_text_field(dict! { "Kids" => kids.clone() }, dict! {}, more);
        let store = Failing {
            objects: &objects,
            object: None,
            data: None,
        };
        let catalog = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
        for (rules, drawn) in [(Rules::Iso, 1), (Rules::Pdfium, pdfium)] {
            let table = pages(store, catalog, rules, &mut ()).unwrap();
            let mut opts = RenderOpts::page_width(16);
            opts.rules = rules;
            let (_, summary) = render_page(
                store,
                Some(catalog),
                table.get(0).unwrap(),
                &RenderCache::new(),
                None,
                &opts,
                &mut Budget::default(),
            )
            .unwrap();
            assert_eq!(summary.forms_drawn, drawn, "{kids:?} {rules:?}");
        }
    }
}

/// A widget in no field `/Fields` reaches, with no appearance written, is drawn with one made for it
/// by PDFium's rules, whether the form has other fields or the file no form; by ISO's it's drawn as
/// nothing, and told. A widget of another page's isn't told: the page drawn is the one read.
#[cfg(feature = "text-layout")]
#[test]
fn a_widget_outside_the_tree_is_drawn_by_pdfiums_rules_alone() {
    let mut objects = a_text_field(dict! {}, dict! {}, Vec::new());
    let set = |objects: &mut BTreeMap<ObjectId, Object>, form: Option<Dict>| {
        let catalog = objects.get_mut(&ObjectId::new(1, 0)).unwrap();
        let catalog = catalog.as_dict_mut().unwrap();
        match form {
            Some(form) => {
                catalog.set("AcroForm", form);
            }
            None => {
                catalog.remove(b"AcroForm");
            }
        }
    };
    let empty = dict! { "Fields" => Vec::<Object>::new() };
    for form in [Some(empty), Some(dict! {}), None] {
        set(&mut objects, form.clone());
        for (rules, drawn) in [(Rules::Iso, 0), (Rules::Pdfium, 1)] {
            let store = Failing {
                objects: &objects,
                object: None,
                data: None,
            };
            let catalog = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
            let table = pages(store, catalog, rules, &mut ()).unwrap();
            let mut opts = RenderOpts::page_width(64);
            opts.rules = rules;
            let mut told = Vec::new();
            let (_, summary) = render_page_with(
                store,
                Some(catalog),
                table.get(0).unwrap(),
                &RenderCache::new(),
                None,
                &opts,
                &mut Budget::default(),
                &mut told,
            )
            .unwrap();
            assert_eq!(summary.forms_drawn, drawn, "{form:?} {rules:?}");
            let loose = pdf_raster::Fault::Form(pdf_forms::Fault::WidgetInNoField);
            let told = told.iter().filter(|(_, fault)| *fault == loose).count();
            assert_eq!(told, 1, "{form:?} {rules:?}");
        }
    }
}

/// A widget whose appearance can't be made for a reason of the widget's, here a font of the
/// default resources the appearance can't name, is drawn as nothing, told at the widget, and the
/// render marked approximated whatever the sink.
#[cfg(feature = "text-layout")]
#[test]
fn a_widget_whose_appearance_cant_be_made_is_told_and_approximated() {
    let font = dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Helvetica"),
        "FontDescriptor" => Object::reference(20),
    };
    let objects = a_text_field(
        dict! { "DA" => Object::text("/F1 12 Tf 0 g") },
        dict! { "DR" => dict! { "Font" => dict! { "F1" => font } } },
        vec![(
            20,
            Object::from(dict! { "Type" => Object::name("FontDescriptor") }),
        )],
    );
    let (drawn, told) = render_failing(&objects, None, None);
    let summary = drawn.unwrap();
    assert_eq!(summary.forms_drawn, 0);
    assert!(summary.approximated);
    // Told with why: a font the appearance's resources can't name.
    let skipped = (
        Place::new(Some(ObjectId::new(4, 0)), None),
        pdf_raster::Fault::SkippedWidget(pdf_forms::appearance::Unmade::FontNotBindable),
    );
    assert_eq!(
        told.iter()
            .filter(|(_, fault)| matches!(fault, pdf_raster::Fault::SkippedWidget(_)))
            .collect::<Vec<_>>(),
        [&skipped]
    );
    // Whatever the sink.
    let store = Failing {
        objects: &objects,
        object: None,
        data: None,
    };
    let catalog = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
    let tbl = pages(store, catalog, Rules::Iso, &mut ()).unwrap();
    let mut opts = RenderOpts::page_width(16);
    opts.rules = Rules::Iso;
    let (_, quiet) = render_page(
        store,
        Some(catalog),
        tbl.get(0).unwrap(),
        &RenderCache::new(),
        None,
        &opts,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(quiet, summary);
}

/// A text field whose value is a text stream whose data the file broke, damaged or through a
/// filter the reader doesn't take, is drawn with no value, told; any other reason its data
/// doesn't read fails the render, the resolver's words and why.
#[cfg(feature = "text-layout")]
#[test]
fn a_value_stream_that_doesnt_decode_is_drawn_as_no_value_only_where_the_file_broke_it() {
    let value = ObjectId::new(20, 0);
    let objects = a_text_field(
        dict! { "V" => Object::from(value) },
        dict! {},
        vec![(20, Object::from(Stream::new(dict! {}, b"iiiiii".to_vec())))],
    );
    let widget = Place::new(Some(ObjectId::new(4, 0)), None);
    let (drawn, good) = render_failing(&objects, None, None);
    assert_eq!(drawn.unwrap().forms_drawn, 1);
    for why in EVERY_WHY {
        let (drawn, told) = render_failing(&objects, None, Some((value, why)));
        let fault = match why {
            Why::Damaged => pdf_raster::pdf_forms::Fault::DamagedObject(value),
            Why::Filter => pdf_raster::pdf_forms::Fault::Undecoded(value),
            _ => {
                let Err(Error::Unreadable(error)) = &drawn else {
                    panic!("{why:?}: {drawn:?}");
                };
                assert_eq!((error.id, error.why), (value, why));
                continue;
            }
        };
        assert_eq!(drawn.unwrap().forms_drawn, 1, "{why:?}");
        let said = (widget, pdf_raster::Fault::Form(fault));
        let more: Vec<_> = told.iter().filter(|told| !good.contains(told)).collect();
        assert_eq!(more, [&said], "{why:?}");
    }
}

/// Two made appearances whose made fonts differ, a field in Courier and one in Helvetica, each
/// drawn in its own font over one cache: on one page, and on two pages drawn in turn. Each is
/// held to the same field drawn alone over a cache of its own.
#[cfg(feature = "text-layout")]
#[test]
fn made_appearances_over_one_cache_are_each_drawn_in_their_own_font() {
    // Courier's field at the top of the page, rows 0 to 50; Helvetica's at the bottom.
    let (top, bottom) = ([10, 55, 190, 90], [10, 10, 190, 45]);
    for rules in [Rules::Iso, Rules::Pdfium] {
        let courier = text_fields(&[&[("Cour", top)]]);
        let helvetica = text_fields(&[&[("Helv", bottom)]]);
        let courier = drawn_over(&courier, 0, &RenderCache::new(), rules);
        let helvetica = drawn_over(&helvetica, 0, &RenderCache::new(), rules);
        // The two fonts draw the value apart, so a field drawn in the other's font is seen.
        let courier_below = text_fields(&[&[("Cour", bottom)]]);
        let courier_below = drawn_over(&courier_below, 0, &RenderCache::new(), rules);
        assert!(!same_rows(&courier_below, &helvetica, 50, 100), "{rules:?}");

        // Both on one page, in either order.
        for both in [
            text_fields(&[&[("Cour", top), ("Helv", bottom)]]),
            text_fields(&[&[("Helv", bottom), ("Cour", top)]]),
        ] {
            let drawn = drawn_over(&both, 0, &RenderCache::new(), rules);
            assert!(
                same_rows(&drawn, &courier, 0, 50),
                "{rules:?}: Courier's field"
            );
            assert!(
                same_rows(&drawn, &helvetica, 50, 100),
                "{rules:?}: Helvetica's field"
            );
        }

        // On two pages drawn in turn over one cache, in either order.
        let two = text_fields(&[&[("Cour", top)], &[("Helv", bottom)]]);
        let cache = RenderCache::new();
        assert!(drawn_over(&two, 0, &cache, rules).as_bytes() == courier.as_bytes());
        assert!(
            drawn_over(&two, 1, &cache, rules).as_bytes() == helvetica.as_bytes(),
            "{rules:?}: Helvetica's page after Courier's"
        );
        let cache = RenderCache::new();
        assert!(drawn_over(&two, 1, &cache, rules).as_bytes() == helvetica.as_bytes());
        assert!(
            drawn_over(&two, 0, &cache, rules).as_bytes() == courier.as_bytes(),
            "{rules:?}: Courier's page after Helvetica's"
        );
    }
}

#[test]
fn nested_pattern_and_type3_cycles_and_exponential_dags_are_bounded_and_cached() {
    // 1. Self-recursive tiling pattern (`P1` paints a rect using `/P1` itself)
    //    must refuse the cycle cleanly and emit `Fault::InvalidPattern`.
    {
        let page_content = b"/Pattern cs /P1 scn 0 0 64 64 re f\n";
        let pat_content = b"1 0 0 rg 0 0 8 8 re f /Pattern cs /P1 scn 8 0 8 8 re f\n";
        let pdf = build_pdf_bytes(vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Resources" => dict! {
                        "Pattern" => dict! { "P1" => Object::reference(5) },
                    },
                    "Contents" => Object::reference(4),
                }),
            ),
            (
                4,
                Object::from(Stream::new(dict! {}, page_content.to_vec())),
            ),
            (
                5,
                Object::from(Stream::new(
                    dict! {
                        "Type" => Object::name("Pattern"),
                        "PatternType" => 1,
                        "PaintType" => 1,
                        "TilingType" => 1,
                        "BBox" => vec![Object::from(0), Object::from(0), Object::from(16), Object::from(16)],
                        "XStep" => 16,
                        "YStep" => 16,
                        "Resources" => dict! {
                            "Pattern" => dict! { "P1" => Object::reference(5) },
                        },
                    },
                    pat_content.to_vec(),
                )),
            ),
        ]);
        let opts = RenderOpts::with_viewport(Viewport::Page {
            width: 64,
            rotation: Rotation::R0,
        });
        let (pix, _sum, faults) = render_pdf_bytes(&pdf, &opts);
        assert!(
            faults.contains(&pdf_raster::Fault::InvalidPattern),
            "expected cycle fault on self-recursive tiling pattern: {faults:?}"
        );
        // The non-recursive left half of the pattern cell (`x = 2, y = 58`) still painted red!
        assert_eq!(pix.pixel_rgba8(2, 58), Some([255, 0, 0, 255]));
    }

    // 2. Self-recursive Type 3 `CharProc` (`'A'` invokes `BT /F3 1 Tf (AA) Tj ET`)
    //    must refuse the cycle immediately without recursing to `LAYER_DEPTH`.
    {
        let page_content = b"0 0 1 rg BT /F3 32 Tf 8 8 Td (A) Tj ET\n";
        let cp_a = b"1 0 d0 0 0.6 0 rg 0 0 0.5 0.5 re f BT /F3 1 Tf (AA) Tj ET";
        let pdf = build_pdf_bytes(vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Resources" => dict! {
                        "Font" => dict! { "F3" => Object::reference(5) },
                    },
                    "Contents" => Object::reference(4),
                }),
            ),
            (
                4,
                Object::from(Stream::new(dict! {}, page_content.to_vec())),
            ),
            (
                5,
                Object::from(dict! {
                    "Type" => Object::name("Font"),
                    "Subtype" => Object::name("Type3"),
                    "FontBBox" => vec![Object::from(0), Object::from(0), Object::from(1), Object::from(1)],
                    "FontMatrix" => vec![
                        Object::from(1), Object::from(0), Object::from(0),
                        Object::from(1), Object::from(0), Object::from(0),
                    ],
                    "CharProcs" => dict! { "a" => Object::reference(6) },
                    "Encoding" => dict! {
                        "Type" => Object::name("Encoding"),
                        "Differences" => vec![Object::from(65), Object::name("a")],
                    },
                    "FirstChar" => 65,
                    "LastChar" => 65,
                    "Widths" => vec![Object::from(1)],
                    "Resources" => dict! {
                        "Font" => dict! { "F3" => Object::reference(5) },
                    },
                }),
            ),
            (6, Object::from(Stream::new(dict! {}, cp_a.to_vec()))),
        ]);
        let opts = RenderOpts::with_viewport(Viewport::Page {
            width: 64,
            rotation: Rotation::R0,
        });
        let (pix, _sum, _faults) = render_pdf_bytes(&pdf, &opts);
        assert_eq!(pix.pixel_rgba8(12, 52), Some([0, 153, 0, 255]));
    }

    // 3. 20-level `4^20` (`~1.1e12` leaf uses) acyclic tiling-pattern DAG
    //    finishes instantaneously via `tile_cache`!
    {
        let mut objects = vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Resources" => dict! {
                        "Pattern" => dict! { "P0" => Object::reference(10) },
                    },
                    "Contents" => Object::reference(4),
                }),
            ),
            (
                4,
                Object::from(Stream::new(
                    dict! {},
                    b"/Pattern cs /P0 scn 0 0 64 64 re f\n".to_vec(),
                )),
            ),
        ];
        for level in 0..20_u32 {
            let id = 10 + level;
            let (body, res) = if level == 19 {
                (b"0 0.4 0.8 rg 0 0 16 16 re f\n".to_vec(), dict! {})
            } else {
                let next_id = id + 1;
                let s = b"/Pattern cs /Pn scn \
                    0 0 8 8 re f \
                    8 0 8 8 re f \
                    0 8 8 8 re f \
                    8 8 8 8 re f\n"
                    .to_vec();
                (
                    s,
                    dict! { "Pattern" => dict! { "Pn" => Object::reference(next_id) } },
                )
            };
            objects.push((
                id,
                Object::from(Stream::new(
                    dict! {
                        "Type" => Object::name("Pattern"),
                        "PatternType" => 1,
                        "PaintType" => 1,
                        "TilingType" => 1,
                        "BBox" => vec![Object::from(0), Object::from(0), Object::from(16), Object::from(16)],
                        "XStep" => 16,
                        "YStep" => 16,
                        "Resources" => res,
                    },
                    body,
                )),
            ));
        }
        let pdf = build_pdf_bytes(objects);
        let opts = RenderOpts::with_viewport(Viewport::Page {
            width: 64,
            rotation: Rotation::R0,
        });
        let (pix, sum, _faults) = render_pdf_bytes(&pdf, &opts);
        assert_eq!(pix.pixel_rgba8(32, 32), Some([0, 102, 204, 255]));
        // 1 page fill + 19 levels * 4 fills = 77 pattern draws, rendered in O(20) via tile_cache!
        assert_eq!(sum.patterns_drawn, 77);
    }

    // 4. 20-level `4^20` acyclic Type 3 `CharProc` fan-out (`'A'` draws `(BBBB)`,
    //    `'B'` draws `(CCCC)`, ..., `'T'` draws a rect) must hit the shared page-wide
    //    `gfx.operators` budget immediately instead of hanging!
    {
        let mut char_procs = pdf_raster::pdf_objects::Dict::new();
        let mut diffs: Vec<Object> = vec![Object::from(65)];
        let mut widths: Vec<Object> = Vec::new();
        let mut extra_streams = Vec::new();
        for i in 0..20_u32 {
            let name = format!("g{i}");
            let stream_id = 20 + i;
            char_procs.set(name.clone(), Object::reference(stream_id));
            diffs.push(Object::name(name));
            widths.push(Object::from(1));
            let body = if i == 19 {
                b"1 0 d0 1 0 0 rg 0 0 1 1 re f".to_vec()
            } else {
                let next_ch = char::from(b'A' + (i as u8) + 1);
                format!("1 0 d0 BT /F3 1 Tf ({next_ch}{next_ch}{next_ch}{next_ch}) Tj ET")
                    .into_bytes()
            };
            extra_streams.push((stream_id, Object::from(Stream::new(dict! {}, body))));
        }
        let mut objs = vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Resources" => dict! {
                        "Font" => dict! { "F3" => Object::reference(5) },
                    },
                    "Contents" => Object::reference(4),
                }),
            ),
            (
                4,
                Object::from(Stream::new(
                    dict! {},
                    b"BT /F3 16 Tf 4 4 Td (A) Tj ET\n".to_vec(),
                )),
            ),
            (
                5,
                Object::from(dict! {
                    "Type" => Object::name("Font"),
                    "Subtype" => Object::name("Type3"),
                    "FontBBox" => vec![Object::from(0), Object::from(0), Object::from(1), Object::from(1)],
                    "FontMatrix" => vec![
                        Object::from(1), Object::from(0), Object::from(0),
                        Object::from(1), Object::from(0), Object::from(0),
                    ],
                    "CharProcs" => char_procs,
                    "Encoding" => dict! {
                        "Type" => Object::name("Encoding"),
                        "Differences" => diffs,
                    },
                    "FirstChar" => 65,
                    "LastChar" => 84,
                    "Widths" => widths,
                    "Resources" => dict! {
                        "Font" => dict! { "F3" => Object::reference(5) },
                    },
                }),
            ),
        ];
        objs.extend(extra_streams);
        let pdf = build_pdf_bytes(objs);

        let reading = Reading::open(&pdf, &OpenOptions::DEFAULT).unwrap();
        let catalog_id = reading
            .trailer()
            .dict()
            .get(b"Root")
            .unwrap()
            .as_reference()
            .unwrap();
        let catalog = (&reading)
            .resolve(catalog_id)
            .unwrap()
            .unwrap()
            .as_dict()
            .unwrap();
        let tbl = pages(&reading, catalog, Rules::Pdfium, &mut ()).unwrap();
        let page = tbl.get(0).unwrap();

        let opts = RenderOpts::with_viewport(Viewport::Page {
            width: 64,
            rotation: Rotation::R0,
        });
        let err = render_page(
            &reading,
            Some(catalog),
            page,
            &RenderCache::new(),
            None,
            &opts,
            &mut Bounds::DEFAULT.with_work(500).budget(),
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                Error::Gfx(pdf_raster::pdf_gfx::Error::Budget(BudgetExhausted::Work {
                    limit: 500,
                    ..
                }))
            ),
            "expected the shared work run out on Type 3 DAG fan-out, got: {err:?}"
        );
    }
}

#[test]
fn bgra8_transparent_semi_opaque_pixels_and_large_shading_downsampling() {
    // 1. Semi-opaque fill (`0.5 ca`, red `[200, 0, 0]`) over `background: None` in `PixelFormat::Bgra8`:
    //    must be unpremultiplied ONCE (`[200, 0, 0, 128]`), never twice (`[255, 0, 0, 128]`)!
    let content = b"/GS1 gs 0.7843137 0 0 rg 10 10 20 20 re f\n";
    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(40), Object::from(40)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "ExtGState" => dict! { "GS1" => dict! { "ca" => 0.5019608 } },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
    ]);

    let mut bgra_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 40,
        rotation: Rotation::R0,
    });
    bgra_opts.background = None;
    bgra_opts.format = PixelFormat::Bgra8;
    let (bgra, _, _) = render_pdf_bytes(&pdf, &bgra_opts);
    let px = bgra.pixel_rgba8(20, 20).unwrap();
    assert!(
        (i16::from(px[0]) - 200).abs() <= 2 && px[1] == 0 && px[2] == 0 && px[3] == 128,
        "expected straight [~200, 0, 0, 128], got {px:?}"
    );
    let vec_rgba = bgra.to_rgba8_vec();
    let idx = (20 * 40 + 20) * 4;
    assert_eq!(&vec_rgba[idx..idx + 4], &px);

    // 2. Full-page axial shading rendered at `1200 × 1000 = 1,200,000` pixels (>
    //    `SHADING_SAMPLES = 1,048,576`): must succeed with `summary.approximated == true`
    //    rather than failing the page!
    let sh_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(120), Object::from(100)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Shading" => dict! { "Sh1" => Object::reference(5) },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(dict! {}, b"/Sh1 sh\n".to_vec())),
        ),
        (
            5,
            Object::from(dict! {
                "ShadingType" => 2,
                "ColorSpace" => Object::name("DeviceRGB"),
                "Coords" => vec![Object::from(0), Object::from(0), Object::from(120), Object::from(0)],
                "Extend" => vec![Object::from(true), Object::from(true)],
                "Function" => dict! {
                    "FunctionType" => 2,
                    "Domain" => vec![Object::from(0), Object::from(1)],
                    "C0" => vec![Object::from(1), Object::from(0), Object::from(0)],
                    "C1" => vec![Object::from(0), Object::from(0), Object::from(1)],
                    "N" => 1,
                },
            }),
        ),
    ]);
    let large_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 1200,
        rotation: Rotation::R0,
    });
    let (sh_pix, sh_sum, _) = render_pdf_bytes(&sh_pdf, &large_opts);
    assert_eq!((sh_pix.width(), sh_pix.height()), (1200, 1000));
    assert!(sh_sum.approximated);
    let left_px = sh_pix.pixel_rgba8(10, 500).unwrap();
    let right_px = sh_pix.pixel_rgba8(1190, 500).unwrap();
    assert!(left_px[0] > 240 && left_px[2] < 15, "{left_px:?}");
    assert!(right_px[2] > 240 && right_px[0] < 15, "{right_px:?}");
}

#[test]
fn nested_form_pattern_matrix_and_soft_mask_ctm_backdrop_and_transfer_cache() {
    // 1. Pattern inside `Fm2` inside `Fm1` where `Fm1` translates by `(+13, +0)` and `Fm2`
    //    is identity: pattern has `XStep = 20`, red in `x = 0..10`, blue in `x = 10..20`.
    //    In PageSpace, `Fm2`'s origin is at `x = 13`:
    //    - Correct single application of `Fm1` shift (`+13`): at PageSpace `x = 15` (`pat_x = 2`),
    //      pixel MUST be RED `[255, 0, 0, 255]`!
    //    - Buggy double application (`+26`): at PageSpace `x = 15`, `15 - 26 = -11 -> +9`? Wait:
    //      at PageSpace `x = 18`: single shift `+13` gives `pat_x = 5` (RED `[255, 0, 0]`),
    //      whereas double shift `+26` gives `18 - 26 = -8 == 12 mod 20` (BLUE `[0, 0, 255]`)!
    let pat_body = b"1 0 0 rg 0 0 10 20 re f 0 0 1 rg 10 0 10 20 re f\n";
    let fm2_body = b"/Pattern cs /P1 scn 0 0 40 40 re f\n";
    let fm1_body = b"/Fm2 Do\n";
    let page_body = b"/Fm1 Do\n";
    let nested_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(60), Object::from(40)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "XObject" => dict! { "Fm1" => Object::reference(5) },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, page_body.to_vec()))),
        (
            5,
            Object::from(Stream::new(
                dict! {
                    "Subtype" => Object::name("Form"),
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(50), Object::from(40)],
                    "Matrix" => vec![
                        Object::from(1), Object::from(0), Object::from(0),
                        Object::from(1), Object::from(13), Object::from(0),
                    ],
                    "Resources" => dict! {
                        "XObject" => dict! { "Fm2" => Object::reference(6) },
                    },
                },
                fm1_body.to_vec(),
            )),
        ),
        (
            6,
            Object::from(Stream::new(
                dict! {
                    "Subtype" => Object::name("Form"),
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(40), Object::from(40)],
                    "Resources" => dict! {
                        "Pattern" => dict! { "P1" => Object::reference(7) },
                    },
                },
                fm2_body.to_vec(),
            )),
        ),
        (
            7,
            Object::from(Stream::new(
                dict! {
                    "Type" => Object::name("Pattern"),
                    "PatternType" => 1,
                    "PaintType" => 1,
                    "TilingType" => 1,
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(20), Object::from(20)],
                    "XStep" => 20,
                    "YStep" => 20,
                },
                pat_body.to_vec(),
            )),
        ),
    ]);
    let mut nested_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 60,
        rotation: Rotation::R0,
    });
    nested_opts.anti_alias = AntiAlias::NONE;
    let (npix, _, _) = render_pdf_bytes(&nested_pdf, &nested_opts);
    assert_eq!(
        npix.pixel_rgba8(18, 20),
        Some([255, 0, 0, 255]),
        "nested Form pattern applied outer matrix twice!"
    );

    // 2. Soft-mask CTM at `gs` (`q 0.5 0 0 0.5 40 0 cm /GS1 gs`) + distinct `/BC` on the same `/G`:
    //    `/G` paints white (`1 g`) in `[0, 0, 40, 40]` over a `100 × 40` page.
    //    - Under `q 0.5 0 0 0.5 40 0 cm /GSBlack gs` (`/BC [0]`): the white square lands at
    //      PageSpace `[40..60] × [0..20]` (`y_px = 20..40`). Painting solid red (`1 0 0 rg`)
    //      over the whole page turns `(50, 30)` red while `(10, 30)` stays white!
    //    - Next, under identity CTM, `/GSWhite gs` references the SAME `/G` stream with `/BC [1]`
    //      (white backdrop = luminosity 1 everywhere): painting solid blue (`0 0 1 rg`) at
    //      `[70, 0, 20, 40]` (outside `/G`'s `[0..40]` box!) MUST paint blue because `/BC [1]`
    //      rebuilt the mask instead of reusing `/GSBlack`'s cached mask!
    let smask_g = b"1 g 0 0 40 40 re f\n";
    let sm_page = b"\
        q 0.5 0 0 0.5 40 0 cm /GSBlack gs 1 0 0 rg -80 0 200 80 re f Q \
        q /GSWhite gs 0 0 1 rg 70 0 20 40 re f Q\n";
    let sm_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(40)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "ExtGState" => dict! {
                        "GSBlack" => dict! {
                            "SMask" => dict! {
                                "S" => Object::name("Luminosity"),
                                "G" => Object::reference(5),
                                "BC" => vec![Object::from(0.0)],
                            },
                        },
                        "GSWhite" => dict! {
                            "SMask" => dict! {
                                "S" => Object::name("Luminosity"),
                                "G" => Object::reference(5),
                                "BC" => vec![Object::from(1.0)],
                            },
                        },
                    },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, sm_page.to_vec()))),
        (
            5,
            Object::from(Stream::new(
                dict! {
                    "Subtype" => Object::name("Form"),
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(40)],
                    "Group" => dict! {
                        "S" => Object::name("Transparency"),
                        "CS" => Object::name("DeviceGray"),
                    },
                },
                smask_g.to_vec(),
            )),
        ),
    ]);
    let mut sm_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 100,
        rotation: Rotation::R0,
    });
    sm_opts.anti_alias = AntiAlias::NONE;
    let (smpix, _, _) = render_pdf_bytes(&sm_pdf, &sm_opts);
    // `(10, 30)` was NOT covered when `GSBlack` was shifted to `x = 40..60`, so it stays white!
    assert_eq!(smpix.pixel_rgba8(10, 30), Some([255, 255, 255, 255]));
    // `(50, 30)` WAS inside `GSBlack`'s shifted `[40..60] × [0..20]` box, so it is red!
    assert_eq!(smpix.pixel_rgba8(50, 30), Some([255, 0, 0, 255]));
    // `(80, 20)` is outside `/G`'s `0..40` rect, where `GSWhite` has `/BC [1.0]`, so it is blue!
    assert_eq!(smpix.pixel_rgba8(80, 20), Some([0, 0, 255, 255]));
}

#[test]
fn type4_and_type5_gouraud_meshes_byte_alignment_parametric_interp_and_caps() {
    fn pack_vertex_records(records: &[&[(u32, u8)]]) -> Vec<u8> {
        let mut out = Vec::new();
        for rec in records {
            let mut acc = 0_u64;
            let mut nb = 0_u8;
            for &(val, width) in *rec {
                acc = (acc << width) | u64::from(val & ((1_u32 << width) - 1));
                nb += width;
                while nb >= 8 {
                    nb -= 8;
                    out.push(((acc >> nb) & 0xFF) as u8);
                }
            }
            if nb > 0 {
                out.push(((acc << (8 - nb)) & 0xFF) as u8);
            }
        }
        out
    }

    // 1. Type 4 free-form Gouraud mesh with `BitsPerFlag = 2`, `BitsPerCoordinate = 12` (`0..4095`),
    //    `BitsPerComponent = 8` (`34` bits/vertex -> padded to 5 bytes/vertex!) and a PostScript
    //    step `/Function { 0.5 lt { 1 0 0 } { 0 1 0 } ifelse }`:
    //    Triangle `(0,0, t=0)` - `(40,0, t=1)` - `(0,40, t=0)` + edge-flag=1 `(40,40, t=1)`.
    //    At `(10, 30)` (`x=10, y=10` in PDF coords -> `t = 0.25 < 0.5`): MUST be pure RED `[255, 0, 0]`
    //    (interpolating sRGB at vertices would have blended red & green into `[191, 64, 0]`!).
    //    At `(35, 10)` (in second triangle via `flag = 1`, `x=35, y=30` -> `t = 0.875 > 0.5`):
    //    MUST be pure GREEN `[0, 255, 0]`!
    let t4_bytes = pack_vertex_records(&[
        &[(0, 2), (0, 12), (0, 12), (0, 8)],
        &[(0, 2), (4095, 12), (0, 12), (255, 8)],
        &[(0, 2), (0, 12), (4095, 12), (0, 8)],
        &[(1, 2), (4095, 12), (4095, 12), (255, 8)],
    ]);
    let ps_step = b"{ 0.5 lt { 1 0 0 } { 0 1 0 } ifelse }";

    // 2. Type 5 `2x2` lattice mesh with `BitsPerCoordinate = 12`, `BitsPerComponent = 12`
    //    (`60` bits/vertex -> padded to 8 bytes/vertex!) in `[40..80] × [0..40]` pure BLUE `[0, 0, 1]`.
    let t5_bytes = pack_vertex_records(&[
        &[(0, 12), (0, 12), (0, 12), (0, 12), (4095, 12)],
        &[(4095, 12), (0, 12), (0, 12), (0, 12), (4095, 12)],
        &[(0, 12), (4095, 12), (0, 12), (0, 12), (4095, 12)],
        &[(4095, 12), (4095, 12), (0, 12), (0, 12), (4095, 12)],
    ]);

    let mesh_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(80), Object::from(40)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Shading" => dict! {
                        "Sh4" => Object::reference(5),
                        "Sh5" => Object::reference(7),
                    },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(dict! {}, b"/Sh4 sh /Sh5 sh\n".to_vec())),
        ),
        (
            5,
            Object::from(Stream::new(
                dict! {
                    "ShadingType" => 4,
                    "ColorSpace" => Object::name("DeviceRGB"),
                    "BitsPerFlag" => 2,
                    "BitsPerCoordinate" => 12,
                    "BitsPerComponent" => 8,
                    "Decode" => vec![
                        Object::from(0), Object::from(40),
                        Object::from(0), Object::from(40),
                        Object::from(0), Object::from(1),
                    ],
                    "Function" => Object::reference(6),
                },
                t4_bytes,
            )),
        ),
        (
            6,
            Object::from(Stream::new(
                dict! {
                    "FunctionType" => 4,
                    "Domain" => vec![Object::from(0), Object::from(1)],
                    "Range" => vec![
                        Object::from(0), Object::from(1),
                        Object::from(0), Object::from(1),
                        Object::from(0), Object::from(1),
                    ],
                },
                ps_step.to_vec(),
            )),
        ),
        (
            7,
            Object::from(Stream::new(
                dict! {
                    "ShadingType" => 5,
                    "ColorSpace" => Object::name("DeviceRGB"),
                    "VerticesPerRow" => 2,
                    "BitsPerCoordinate" => 12,
                    "BitsPerComponent" => 12,
                    "Decode" => vec![
                        Object::from(40), Object::from(80),
                        Object::from(0), Object::from(40),
                        Object::from(0), Object::from(1),
                        Object::from(0), Object::from(1),
                        Object::from(0), Object::from(1),
                    ],
                },
                t5_bytes,
            )),
        ),
    ]);

    let mesh_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 80,
        rotation: Rotation::R0,
    });
    let (mpix, msum, mfaults) = render_pdf_bytes(&mesh_pdf, &mesh_opts);
    assert!(mfaults.is_empty(), "{mfaults:?}");
    assert!(!msum.approximated);
    assert_eq!(mpix.pixel_rgba8(10, 30), Some([255, 0, 0, 255]));
    assert_eq!(mpix.pixel_rgba8(35, 10), Some([0, 255, 0, 255]));
    assert_eq!(mpix.pixel_rgba8(60, 20), Some([0, 0, 255, 255]));

    // A lattice reads at most 65,536 triangles (`VerticesPerRow 2`, two a row
    // after the first): 32,769 rows are drawn whole, and a row more is cut,
    // setting `approximated` and reporting `Fault::InvalidShading`. Every
    // vertex is at the origin (8-bit coordinates, three 8-bit components: 5
    // bytes), so nothing is stepped over.
    let lattice = |rows: usize| {
        build_pdf_bytes(vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(80), Object::from(40)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Resources" => dict! { "Shading" => dict! { "Sh" => Object::reference(5) } },
                    "Contents" => Object::reference(4),
                }),
            ),
            (4, Object::from(Stream::new(dict! {}, b"/Sh sh\n".to_vec()))),
            (
                5,
                Object::from(Stream::new(
                    dict! {
                        "ShadingType" => 5,
                        "ColorSpace" => Object::name("DeviceRGB"),
                        "VerticesPerRow" => 2,
                        "BitsPerCoordinate" => 8,
                        "BitsPerComponent" => 8,
                        "Decode" => vec![
                            Object::from(0), Object::from(80),
                            Object::from(0), Object::from(40),
                            Object::from(0), Object::from(1),
                            Object::from(0), Object::from(1),
                            Object::from(0), Object::from(1),
                        ],
                    },
                    vec![0; rows * 2 * 5],
                )),
            ),
        ])
    };
    let (_, whole, whole_faults) = render_pdf_bytes(&lattice(32_769), &mesh_opts);
    assert!(!whole.approximated, "{whole_faults:?}");
    assert!(whole_faults.is_empty(), "{whole_faults:?}");
    let (_, cut, cut_faults) = render_pdf_bytes(&lattice(32_770), &mesh_opts);
    assert!(cut.approximated);
    assert_eq!(cut_faults, [pdf_raster::Fault::InvalidShading]);
}

#[test]
fn hidden_oc_applies_clips_and_unwinds_unbalanced_form_save_and_pattern_stencil_draws() {
    // 1. Inside hidden `/OC /LOff BDC ... EMC`, `10 10 20 20 re W n` MUST still clip the
    //    subsequent visible `1 0 0 rg 0 0 60 60 re f` fill (`ISO 32000-2`, §8.11.3.1),
    //    and an unbalanced `q` inside a hidden `/OC` Form XObject (`FmHidden`) MUST be
    //    unwound cleanly at `FormEnd`!
    let hidden_form = b"q 0 0 5 5 re W n 0 1 0 rg 0 0 60 60 re f\n"; // unbalanced `q` inside hidden form!
    let page_content = b"\
        q \
        /FmHidden Do \
        /OC /LOff BDC 0 0 1 rg 0 0 60 60 re f 10 10 20 20 re W n EMC \
        1 0 0 rg 0 0 60 60 re f \
        Q \
        /Pattern cs /PatRB scn \
        q 40 0 0 20 10 35 cm /ImMask Do Q\n";
    let pat_rb = b"1 0 0 rg 0 0 20 20 re f 0 0 1 rg 20 0 20 20 re f\n";

    // And a square annotation with no `/AP`, whose appearance is made and drawn.
    let sq = BuiltAnnot::shape(
        ShapeKind::Square,
        Rect::from_xywh(42.0, 5.0, 14.0, 14.0),
        &pdf_raster::pdf_annots::PaintStyle::new(
            Some(AnnotColor::Rgb([0.0, 0.8, 0.0])),
            Some(AnnotColor::Rgb([0.0, 0.8, 0.0])),
        ),
    );
    let mut sq_dict = sq.dict;
    sq_dict.remove(b"AP");
    sq_dict.set("F", AnnotFlags::PRINT.bits() as i64);

    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(dict! {
                "Type" => Object::name("Catalog"),
                "Pages" => Object::reference(2),
                "OCProperties" => dict! {
                    "OCGs" => vec![Object::reference(5)],
                    "D" => dict! {
                        "BaseState" => Object::name("ON"),
                        "OFF" => vec![Object::reference(5)],
                    },
                },
            }),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(60), Object::from(60)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Properties" => dict! { "LOff" => Object::reference(5) },
                    "XObject" => dict! {
                        "FmHidden" => Object::reference(6),
                        "ImMask" => Object::reference(7),
                    },
                    "Pattern" => dict! { "PatRB" => Object::reference(8) },
                },
                "Contents" => Object::reference(4),
                "Annots" => vec![Object::reference(9)],
            }),
        ),
        (
            4,
            Object::from(Stream::new(dict! {}, page_content.to_vec())),
        ),
        (
            5,
            Object::from(dict! { "Type" => Object::name("OCG"), "Name" => Object::text("Hidden") }),
        ),
        (
            6,
            Object::from(Stream::new(
                dict! {
                    "Subtype" => Object::name("Form"),
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(60), Object::from(60)],
                    "OC" => Object::reference(5),
                },
                hidden_form.to_vec(),
            )),
        ),
        (
            7,
            Object::from(Stream::new(
                dict! {
                    "Subtype" => Object::name("Image"),
                    "Width" => 2,
                    "Height" => 1,
                    "ImageMask" => true,
                },
                // Bit 0 = `0` (painted), Bit 1 = `0` (painted): full 2x1 bar painted with `PatRB`!
                vec![0b0000_0000],
            )),
        ),
        (
            8,
            Object::from(Stream::new(
                dict! {
                    "Type" => Object::name("Pattern"),
                    "PatternType" => 1,
                    "PaintType" => 1,
                    "TilingType" => 1,
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(40), Object::from(20)],
                    "XStep" => 40,
                    "YStep" => 20,
                },
                pat_rb.to_vec(),
            )),
        ),
        (9, Object::from(sq_dict)),
    ]);

    let mut opts = RenderOpts::with_viewport(Viewport::Page {
        width: 60,
        rotation: Rotation::R0,
    });
    opts.anti_alias = AntiAlias::NONE;
    let (pix, sum, _) = render_pdf_bytes(&pdf, &opts);

    // Clip `[10..30] × [10..30]` (`y_px = 30..50`) from hidden `/OC` restricted the red fill:
    // `(20, 40)` is RED, while `(5, 55)` outside `[10..30]` stayed WHITE!
    assert_eq!(pix.pixel_rgba8(20, 40), Some([255, 0, 0, 255]));
    assert_eq!(pix.pixel_rgba8(5, 55), Some([255, 255, 255, 255]));

    // Pattern-filled `/ImageMask true` at `x = 10..50, y = 35..55` (`y_px = 5..25`):
    // `PatRB` has red in `x = 0..20` (`x = 40..50` wraps to `0..10` red) and blue in `x = 20..40`!
    assert_eq!(pix.pixel_rgba8(15, 15), Some([255, 0, 0, 255]));
    assert_eq!(pix.pixel_rgba8(25, 15), Some([0, 0, 255, 255]));
    assert_eq!(sum.images_drawn, 1);
    assert_eq!(sum.annots_drawn, 1);
    assert_eq!(pix.pixel_rgba8(49, 48), Some([0, 204, 0, 255]));
}

#[test]
fn user_unit_dpi_and_embedded_missing_glyph_follow_iso_and_pdfium_rules() {
    // 1. `/UserUnit 2.0` on `100 × 80` page: `Viewport::Dpi(72)` resolves to `100 × 80` under
    //    `Rules::Pdfium` (matching PDFium) and `200 × 160` under `Rules::Iso` (ISO 32000-2 §7.7.3.3).
    let content = b"0.8 0.1 0.1 rg 0 0 100 80 re f\n";
    let uu_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(80)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "UserUnit" => 2.0,
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
    ]);

    let mut dpi_pdfium = RenderOpts::with_viewport(Viewport::Dpi {
        dpi: 72.0,
        rotation: Rotation::R0,
    });
    dpi_pdfium.rules = Rules::Pdfium;
    let (pix_p, _, _) = render_pdf_bytes(&uu_pdf, &dpi_pdfium);
    assert_eq!((pix_p.width(), pix_p.height()), (100, 80));

    let mut dpi_iso = dpi_pdfium.clone();
    dpi_iso.rules = Rules::Iso;
    let (pix_i, _, _) = render_pdf_bytes(&uu_pdf, &dpi_iso);
    assert_eq!((pix_i.width(), pix_i.height()), (200, 160));

    // 2. Embedded TrueType font missing `'Z'`:
    //    - With a non-empty `.notdef` box (`TrueType::new`), `'Z'` draws `.notdef` (`substituted_glyphs == 0`).
    //    - With a blank `.notdef` (`Empty`) or out-of-range CID (`OutlineOutcome::NoGlyph`), nothing
    //      is drawn (`substituted_glyphs == 0` and canvas stays pure white — never a built-in `?` stick glyph!).
    let mut blank_notdef_tt = TrueType::new(1000);
    blank_notdef_tt.glyphs[0] = (FixtureGlyph::Empty, 500);
    let g_a = blank_notdef_tt.glyph(FixtureGlyph::Box(100, 0, 700, 750), 800);
    blank_notdef_tt.map('A', g_a);
    let ttf_bytes = blank_notdef_tt.build();
    let z_stream = b"0 0 0 rg BT /F1 48 Tf 10 20 Td (Z) Tj /F2 48 Tf <0099> Tj ET\n";
    let z_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(80)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Font" => dict! {
                        "F1" => Object::reference(5),
                        "F2" => Object::reference(8),
                    },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, z_stream.to_vec()))),
        (
            5,
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("TrueType"),
                "BaseFont" => Object::name("SubsetTest"),
                "Encoding" => Object::name("WinAnsiEncoding"),
                "FirstChar" => 65,
                "LastChar" => 90,
                "Widths" => vec![Object::from(700); 26],
                "FontDescriptor" => Object::reference(6),
            }),
        ),
        (
            6,
            Object::from(dict! {
                "Type" => Object::name("FontDescriptor"),
                "FontName" => Object::name("SubsetTest"),
                "Flags" => 32,
                "FontBBox" => vec![Object::from(0), Object::from(0), Object::from(1000), Object::from(1000)],
                "Ascent" => 800,
                "Descent" => -200,
                "CapHeight" => 700,
                "StemV" => 80,
                "FontFile2" => Object::reference(7),
            }),
        ),
        (
            7,
            Object::from(Stream::new(
                dict! { "Length1" => ttf_bytes.len() as i64 },
                ttf_bytes,
            )),
        ),
        (
            8,
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("Type0"),
                "BaseFont" => Object::name("SubsetCid"),
                "Encoding" => Object::name("Identity-H"),
                "DescendantFonts" => vec![Object::reference(9)],
            }),
        ),
        (
            9,
            Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("CIDFontType2"),
                "BaseFont" => Object::name("SubsetCid"),
                "CIDSystemInfo" => dict! {
                    "Registry" => Object::bytes(&b"Adobe"[..]),
                    "Ordering" => Object::bytes(&b"Identity"[..]),
                    "Supplement" => 0,
                },
                "DW" => 700,
                "FontDescriptor" => Object::reference(6),
                "CIDToGIDMap" => Object::name("Identity"),
            }),
        ),
    ]);
    let z_opts = RenderOpts::with_viewport(Viewport::Page {
        width: 100,
        rotation: Rotation::R0,
    });
    let (z_pix, z_sum, _) = render_pdf_bytes(&z_pdf, &z_opts);
    #[cfg(feature = "programs")]
    {
        assert_eq!(z_sum.substituted_glyphs, 0);
        assert!(
            z_pix.as_bytes().iter().all(|&b| b == 255),
            "embedded font with blank .notdef must not draw built-in stick glyph"
        );
    }
    #[cfg(not(feature = "programs"))]
    {
        assert_eq!(z_sum.substituted_glyphs, 2);
        let _ = z_pix;
    }
}

#[test]
fn renderer_builder_cancellation_png_and_buffer_length_behave_deterministically() {
    use pdf_raster::Renderer;
    use std::sync::atomic::{AtomicBool, Ordering};

    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(48)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(
                dict! {},
                b"0.2 0.6 0.9 rg 0 0 64 48 re f\n".to_vec(),
            )),
        ),
    ]);
    let reading = Reading::open(&pdf[..], &OpenOptions::DEFAULT).unwrap();
    let catalog = (&reading)
        .resolve(
            reading
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, catalog, Rules::Pdfium, &mut ()).unwrap();
    let page = tbl.get(0).unwrap();
    let cache = RenderCache::new();

    let dpi_opts = RenderOpts::dpi(72.0);
    let (pix_dpi, sum_dpi) = Renderer::new(&dpi_opts)
        .with_cache(&cache)
        .render_page(&reading, Some(catalog), page, &mut Budget::default())
        .unwrap();
    assert_eq!((pix_dpi.width(), pix_dpi.height()), (64, 48));
    assert!(sum_dpi.reported && !sum_dpi.approximated);

    let width_opts = RenderOpts::page_width(32);
    let (pix_w, _) = Renderer::new(&width_opts)
        .with_cache(&cache)
        .render_page(&reading, None, page, &mut Budget::default())
        .unwrap();
    assert_eq!((pix_w.width(), pix_w.height()), (32, 24));

    // Cooperative cancellation via `RenderOpts::with_stop`:
    let stop = Arc::new(AtomicBool::new(true));
    let stopped_opts = RenderOpts::dpi(72.0).with_stop(stop.clone());
    assert!(matches!(
        Renderer::new(&stopped_opts).render_page(&reading, None, page, &mut Budget::default()),
        Err(Error::Cancelled)
    ));
    stop.store(false, Ordering::Relaxed);
    assert!(
        Renderer::new(&stopped_opts)
            .render_page(&reading, None, page, &mut Budget::default())
            .is_ok()
    );

    // `Pixmap::from_bytes` reports `Error::BufferLength`:
    assert!(matches!(
        Pixmap::from_bytes(4, 4, PixelFormat::Rgba8, vec![0; 12]),
        Err(Error::BufferLength {
            actual: 12,
            expected: 64,
        })
    ));

    // `Pixmap::to_png` + `Pixmap::to_rgba_image` across pixel formats:
    for fmt in [
        PixelFormat::Rgba8,
        PixelFormat::Bgra8,
        PixelFormat::Rgba8Premul,
    ] {
        let mut fopts = RenderOpts::page_width(16);
        fopts.format = fmt;
        let (p, _) = Renderer::new(&fopts)
            .render_page(&reading, None, page, &mut Budget::default())
            .unwrap();
        let png = p.to_png().unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png.windows(4).any(|w| w == b"IHDR"));
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.ends_with(b"\x00\x00\x00\x00IEND\xaeB`\x82"));
        let rgba = p.to_rgba_image().unwrap();
        assert_eq!((rgba.width(), rgba.height()), (16, 12));
        assert_eq!(rgba.pixel(8, 6), p.pixel_rgba8(8, 6));
    }
}

#[test]
fn mipmap_box_downsampling_preserves_thin_strokes_under_antialias() {
    // 128x128 white RGB image with a 2-px vertical black stripe at `x = 63..65`,
    // downscaled 8x onto a 16x16 viewport. Iterative 2x box mipmapping preserves
    // dark ink (~25% coverage -> gray ~191) at `x = 7` or `x = 8`.
    let mut raw = vec![255_u8; 128 * 128 * 3];
    for y in 0..128 {
        for x in 63..65 {
            let idx = (y * 128 + x) * 3;
            raw[idx..idx + 3].fill(0);
        }
    }
    let pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(128), Object::from(128)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! { "XObject" => dict! { "Im0" => Object::reference(5) } },
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(
                dict! {},
                b"q 128 0 0 128 0 0 cm /Im0 Do Q\n".to_vec(),
            )),
        ),
        (
            5,
            Object::from(Stream::new(
                dict! {
                    "Type" => Object::name("XObject"),
                    "Subtype" => Object::name("Image"),
                    "Width" => 128,
                    "Height" => 128,
                    "ColorSpace" => Object::name("DeviceRGB"),
                    "BitsPerComponent" => 8,
                },
                raw,
            )),
        ),
    ]);
    let opts = RenderOpts::page_width(16);
    let (pix, sum, faults) = render_pdf_bytes(&pdf, &opts);
    assert!(faults.is_empty());
    assert_eq!(sum.images_drawn, 1);
    let min_center_r = (6..=9)
        .map(|x| pix.pixel_rgba8(x, 8).unwrap()[0])
        .min()
        .unwrap();
    assert!(
        min_center_r < 225,
        "2x mipmap downsampling must preserve thin vertical stripe ink on 8x downscale, got min R={min_center_r}"
    );
}

#[test]
fn approximated_summary_faults_font_query_dedup_and_scene_limits() {
    use pdf_raster::{Fault, FontFallback, FontQuery, Renderer};
    use std::sync::Mutex;

    // 1. ShadingType 6 (Coons patch mesh) emits `UnsupportedShading { shading_type: 6 }`,
    //    sets `approximated = true`, skips `/Background` on direct `sh` per ISO 32000-2
    //    §8.7.4.3 Table 76, and paints `/Background` when used via `PatternType 2`!
    let sh6_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(32), Object::from(32)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! {
                    "Shading" => dict! { "S6" => Object::reference(5) },
                    "Pattern" => dict! {
                        "P6" => dict! {
                            "PatternType" => 2,
                            "Shading" => Object::reference(5),
                        },
                    },
                },
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(
                dict! {},
                b"q 16 0 16 32 re W n /S6 sh Q /Pattern cs /P6 scn 0 0 16 32 re f\n".to_vec(),
            )),
        ),
        (
            5,
            Object::from(Stream::new(
                dict! {
                    "ShadingType" => 6,
                    "ColorSpace" => Object::name("DeviceRGB"),
                    "BitsPerCoordinate" => 8,
                    "BitsPerComponent" => 8,
                    "BitsPerFlag" => 8,
                    "Decode" => vec![
                        Object::from(0), Object::from(32),
                        Object::from(0), Object::from(32),
                        Object::from(0), Object::from(1),
                        Object::from(0), Object::from(1),
                        Object::from(0), Object::from(1),
                    ],
                    "Background" => vec![Object::from(0.8), Object::from(0.1), Object::from(0.2)],
                },
                vec![0; 32],
            )),
        ),
    ]);
    let (sh_pix, sh_sum, sh_faults) = render_pdf_bytes(&sh6_pdf, &RenderOpts::page_width(32));
    assert!(sh_sum.approximated);
    assert!(sh_faults.contains(&Fault::UnsupportedShading { shading_type: 6 }));
    let sh_direct_px = sh_pix.pixel_rgba8(24, 16).unwrap();
    assert_eq!(sh_direct_px, [255, 255, 255, 255]);
    let bg_px = sh_pix.pixel_rgba8(8, 16).unwrap();
    assert!(bg_px[0] > 180 && bg_px[1] < 50, "bg_px={bg_px:?}");

    // 2. Dense dash + non-isolated transparency group + damaged `/Contents` stream + unembedded Std14:
    let approx_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Group" => dict! { "S" => Object::name("Transparency"), "I" => false },
                "Resources" => dict! {
                    "Font" => dict! {
                        "F1" => dict! {
                            "Type" => Object::name("Font"),
                            "Subtype" => Object::name("Type1"),
                            "BaseFont" => Object::name("ABCDEF+CustomSans"),
                        },
                    },
                },
                "Contents" => vec![Object::reference(4), Object::reference(5)],
            }),
        ),
        (
            4,
            Object::from(Stream::new(
                dict! { "Filter" => Object::name("FlateDecode") },
                b"not-valid-zlib-stream".to_vec(),
            )),
        ),
        (
            5,
            Object::from(Stream::new(
                dict! {},
                b"[0.001 0.001] 0 d 2 w 4 4 m 60 60 l S BT /F1 14 Tf 8 20 Td (A) Tj (B) Tj ET\n"
                    .to_vec(),
            )),
        ),
    ]);
    let (_, ap_sum, ap_faults) = render_pdf_bytes(&approx_pdf, &RenderOpts::page_width(64));
    assert!(ap_sum.approximated);
    assert!(ap_faults.contains(&Fault::SkippedStream), "{ap_faults:?}");
    assert!(
        ap_faults.contains(&Fault::ApproximatedGroup),
        "{ap_faults:?}"
    );
    assert!(ap_faults.contains(&Fault::DenseDash), "{ap_faults:?}");
    assert_eq!(
        ap_faults
            .iter()
            .filter(|f| matches!(f, Fault::SubstitutedFont))
            .count(),
        1,
        "SubstitutedFont should emit once per font: {ap_faults:?}"
    );

    // 3. `FontFallback` receives `base_font`, stripped `family_name`, and `sample_char`:
    type SeenQuery = (Option<String>, Option<String>, Option<char>);
    struct SpyFallback {
        seen: Mutex<Vec<SeenQuery>>,
        ttf: Arc<[u8]>,
    }
    impl FontFallback for SpyFallback {
        fn fallback_font(&self, query: &FontQuery) -> Option<Arc<[u8]>> {
            self.seen.lock().unwrap().push((
                query
                    .base_font()
                    .map(|b| String::from_utf8_lossy(b).into_owned()),
                query
                    .family_name()
                    .map(|b| String::from_utf8_lossy(b).into_owned()),
                query.sample_char(),
            ));
            Some(self.ttf.clone())
        }
    }
    let mut tt = TrueType::new(1000);
    let gid_a = tt.glyph(FixtureGlyph::Box(100, 0, 700, 700), 800);
    tt.map('A', gid_a);
    tt.map('B', gid_a);
    let spy = SpyFallback {
        seen: Mutex::new(Vec::new()),
        ttf: Arc::from(tt.build()),
    };
    let reading = Reading::open(&approx_pdf[..], &OpenOptions::DEFAULT).unwrap();
    let catalog = (&reading)
        .resolve(
            reading
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, catalog, Rules::Pdfium, &mut ()).unwrap();
    let cache = RenderCache::new();
    let _ = Renderer::new(&RenderOpts::page_width(64))
        .with_cache(&cache)
        .with_fallback(&spy)
        .render_page(
            &reading,
            Some(catalog),
            tbl.get(0).unwrap(),
            &mut Budget::default(),
        )
        .unwrap();
    // Re-rendering with the same `&cache` and `&spy` hits the memo without re-querying:
    let _ = Renderer::new(&RenderOpts::page_width(64))
        .with_cache(&cache)
        .with_fallback(&spy)
        .render_page(
            &reading,
            Some(catalog),
            tbl.get(0).unwrap(),
            &mut Budget::default(),
        )
        .unwrap();
    let seen = spy.seen.lock().unwrap();
    assert_eq!(
        seen.len(),
        2,
        "RenderCache memoizes (provider, FontQuery) across renders: {seen:?}"
    );
    assert_eq!(seen[0].0.as_deref(), Some("ABCDEF+CustomSans"));
    assert_eq!(seen[0].1.as_deref(), Some("CustomSans"));
    assert_eq!(seen[0].2, Some('A'));
    assert_eq!(seen[1].2, Some('B'));
    let cache_dbg = format!("{cache:?}");
    assert!(
        cache_dbg.contains("programs: 1"),
        "shared Arc<[u8]> font buffer is parsed once: {cache_dbg}"
    );

    // 4. A pattern's cell, charged to the budget's memory:
    let tile_and_img_pdf = build_pdf_bytes(vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => dict! { "Pattern" => dict! { "P1" => Object::reference(5) } },
                "Contents" => Object::reference(4),
            }),
        ),
        (
            4,
            Object::from(Stream::new(
                dict! {},
                b"/Pattern cs /P1 scn 0 0 64 64 re f\n".to_vec(),
            )),
        ),
        (
            5,
            Object::from(Stream::new(
                dict! {
                    "Type" => Object::name("Pattern"),
                    "PatternType" => 1,
                    "PaintType" => 1,
                    "TilingType" => 1,
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(16), Object::from(16)],
                    "XStep" => 16,
                    "YStep" => 16,
                    "Resources" => dict! {},
                },
                b"0.1 0.5 0.2 rg 0 0 8 8 re f\n".to_vec(),
            )),
        ),
    ]);
    let tile_reading = Reading::open(&tile_and_img_pdf[..], &OpenOptions::DEFAULT).unwrap();
    let tile_cat = (&tile_reading)
        .resolve(
            tile_reading
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tile_tbl = pages(&tile_reading, tile_cat, Rules::Pdfium, &mut ()).unwrap();
    let tile_page = tile_tbl.get(0).unwrap();

    // The cell, 16 × 16 pixels, is charged to the budget's memory as it's
    // drawn (1,024 bytes, for good) and again as the scene caches keep it
    // (given back as they let it go); what the canvases record is given back
    // as each is drawn. Where what's left can't hold the page's fill, the
    // caches let the cell go to make room, the picture the same.
    let opts = RenderOpts::page_width(64);
    let render = |memory: usize| {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        Renderer::new(&opts)
            .render_page(&tile_reading, Some(tile_cat), tile_page, &mut budget)
            .map(|drawn| (drawn, budget.memory_used()))
    };
    let ((kept_pix, kept_sum), used) = render(Bounds::DEFAULT.memory).unwrap();
    assert_eq!(kept_sum.patterns_drawn, 1);
    // The least memory each holds from, found by halves: both hold from
    // there up.
    let least = |holds: &dyn Fn(usize) -> bool| {
        let (mut no, mut yes) = (0, used + (1 << 20));
        while yes - no > 1 {
            let mid = no + (yes - no) / 2;
            if holds(mid) { yes = mid } else { no = mid }
        }
        yes
    };
    let keeps = least(&|m| matches!(render(m), Ok((_, left)) if left == used));
    let (unkept, left) = render(keeps - 1).unwrap();
    assert_eq!(unkept, (kept_pix, kept_sum));
    assert_eq!(left, used - 16 * 16 * 4, "the cell let go");
    // Without room for the page's drawing even so, the render stops on the
    // budget.
    let draws = least(&|m| render(m).is_ok());
    assert!(draws < keeps);
    assert!(matches!(
        render(draws - 1),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));
}

// ---------------------------------------------------------------------------
// The render's budget, and the constants it stops at
// ---------------------------------------------------------------------------

/// A one-page file of `page` (its content, resources and the objects they
/// name, from 4 up), its media box `size` points square.
fn one_page(size: i64, content: &[u8], resources: Object, more: Vec<(u32, Object)>) -> Vec<u8> {
    let mut objects = vec![
        (
            1,
            Object::from(
                dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
            ),
        ),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(size), Object::from(size)],
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "Resources" => resources,
                "Contents" => Object::reference(4),
            }),
        ),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
    ];
    objects.extend(more);
    build_pdf_bytes(objects)
}

/// Renders page 0 of `pdf` at `width` pixels wide, spending `budget`.
fn render_spending(
    pdf: &[u8],
    width: u32,
    budget: &mut Budget,
) -> Result<(Pixmap, pdf_raster::RenderSummary), Error> {
    let reading = Reading::open(pdf, &OpenOptions::DEFAULT).unwrap();
    let catalog = (&reading)
        .resolve(
            reading
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        .as_dict()
        .unwrap();
    let tbl = pages(&reading, catalog, Rules::Pdfium, &mut ()).unwrap();
    render_page(
        &reading,
        Some(catalog),
        tbl.get(0).unwrap(),
        &RenderCache::new(),
        None,
        &RenderOpts::page_width(width),
        budget,
    )
}

/// A pattern's cell is drawn at no more than `TILE_SIDE` pixels a side, and
/// its pixels are charged to the render's memory before it's drawn.
#[test]
fn a_patterns_cell_is_drawn_at_tile_side_and_charged_to_memory() {
    let pattern = |step: i64| {
        Object::from(Stream::new(
            dict! {
                "Type" => Object::name("Pattern"),
                "PatternType" => 1,
                "PaintType" => 1,
                "TilingType" => 1,
                "BBox" => vec![Object::from(0), Object::from(0), Object::from(step), Object::from(step)],
                "XStep" => step,
                "YStep" => step,
            },
            b"0 0 1 rg 0 0 1 1 re f\n".to_vec(),
        ))
    };
    let resources = || Object::from(dict! { "Pattern" => dict! { "P1" => Object::reference(5) } });
    let content = b"/Pattern cs /P1 scn 0 0 64 64 re f\n";
    // A cell 4,000 points a side on a page drawn at one pixel a point is drawn
    // at 2,048 and scaled: 16 MiB, past 8 MiB of memory.
    let big = one_page(64, content, resources(), vec![(5, pattern(4000))]);
    assert_eq!(pdf_raster::TILE_SIDE, 2_048);
    let mut budget = Bounds::DEFAULT.with_memory(8 << 20).budget();
    assert!(matches!(
        render_spending(&big, 64, &mut budget),
        Err(Error::Budget(BudgetExhausted::Memory {
            requested: 16_777_216,
            ..
        }))
    ));
    let (_, sum) = render_spending(&big, 64, &mut Budget::default()).unwrap();
    assert!(sum.approximated, "the cell was scaled to fit");
    assert_eq!(sum.patterns_drawn, 1);
    // At 2,048 itself, it's drawn as it is, and a pixel more is scaled.
    for (step, scaled) in [(2048, false), (2049, true)] {
        let pdf = one_page(64, content, resources(), vec![(5, pattern(step))]);
        let (_, sum) = render_spending(&pdf, 64, &mut Budget::default()).unwrap();
        assert_eq!(sum.approximated, scaled, "{step}");
    }
}

/// A soft mask's offscreen layer, the size of the viewport, is charged to the
/// render's memory, four bytes a pixel, before it's made.
#[test]
fn a_soft_masks_layer_is_charged_to_memory() {
    let resources = Object::from(dict! {
        "ExtGState" => dict! {
            "GS1" => dict! {
                "SMask" => dict! {
                    "S" => Object::name("Luminosity"),
                    "G" => Object::reference(5),
                },
            },
        },
    });
    let group = Object::from(Stream::new(
        dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
            "Group" => dict! { "S" => Object::name("Transparency"), "CS" => Object::name("DeviceGray") },
        },
        b"1 g 0 0 32 64 re f\n".to_vec(),
    ));
    let pdf = one_page(
        64,
        b"/GS1 gs 0 0 1 rg 0 0 64 64 re f\n",
        resources,
        vec![(5, group)],
    );
    let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
    assert!(matches!(
        render_spending(&pdf, 600, &mut budget),
        Err(Error::Budget(BudgetExhausted::Memory {
            requested: 1_440_000,
            ..
        }))
    ));
    let (pix, _) = render_spending(&pdf, 64, &mut Budget::default()).unwrap();
    assert_eq!(pix.pixel_rgba8(10, 32), Some([0, 0, 255, 255]));
    assert_eq!(pix.pixel_rgba8(50, 32), Some([255, 255, 255, 255]));
}

/// A soft mask's group is placed by its form's `/Matrix` and clipped by its
/// `/BBox` as a form a `Do` draws is (pdf-gfx's `FormHeader`), by the
/// render's rules. By PDFium's: a matrix of exactly six, another length the
/// identity; a box of exactly four, another length or a corner that's no
/// number an empty box, which clips the whole mask away; one reference
/// followed, a reference to a reference none (no box, so no clip). By ISO's: six numbers and
/// four, anything else no matrix and no box (no clip), a chain of references
/// followed. The group paints the mask white over what it's placed and
/// clipped to, so the blue the mask is set for shows there and nowhere else.
#[test]
fn a_soft_masks_group_is_placed_and_clipped_by_its_forms_header() {
    let numbers = |values: &[i64]| -> Object {
        Object::from(values.iter().map(|&n| Object::from(n)).collect::<Vec<_>>())
    };
    let resources = Object::from(dict! {
        "ExtGState" => dict! {
            "GS1" => dict! {
                "SMask" => dict! {
                    "S" => Object::name("Luminosity"),
                    "G" => Object::reference(5),
                },
            },
        },
    });
    // Which half of the page is blue, by PDFium's rules and by ISO's: the
    // left, the right, both or neither.
    let (left, right, both, neither) = ((true, false), (false, true), (true, true), (false, false));
    let half = || numbers(&[0, 0, 4, 8]);
    let moved = || numbers(&[1, 0, 0, 1, 4, 0]);
    let named = Object::from(vec![
        Object::from(0),
        Object::from(0),
        Object::name("X"),
        Object::from(8),
    ]);
    let cases = [
        (dict! { "BBox" => half() }, left, left),
        (
            dict! { "BBox" => half(), "Matrix" => moved() },
            right,
            right,
        ),
        // A box of five, and one with a name for a corner.
        (dict! { "BBox" => numbers(&[0, 0, 4, 8, 9]) }, neither, both),
        (dict! { "BBox" => named }, neither, both),
        // A matrix of seven.
        (
            dict! { "BBox" => half(), "Matrix" => numbers(&[1, 0, 0, 1, 4, 0, 9]) },
            left,
            left,
        ),
        // By a reference, and by a reference to one.
        (
            dict! { "BBox" => half(), "Matrix" => Object::reference(7) },
            right,
            right,
        ),
        (
            dict! { "BBox" => half(), "Matrix" => Object::reference(6) },
            left,
            right,
        ),
        (dict! { "BBox" => Object::reference(8) }, both, left),
    ];
    for (at, (header, by_pdfium, by_iso)) in cases.into_iter().enumerate() {
        let mut form = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "Group" => dict! { "S" => Object::name("Transparency"), "CS" => Object::name("DeviceGray") },
        };
        for (key, value) in header.iter() {
            form.set(key, value.clone());
        }
        let group = Object::from(Stream::new(form, b"1 g 0 0 8 8 re f\n".to_vec()));
        let pdf = one_page(
            8,
            b"/GS1 gs 0 0 1 rg 0 0 8 8 re f\n",
            resources.clone(),
            vec![
                (5, group),
                (6, Object::reference(7)),
                (7, moved()),
                (8, Object::reference(9)),
                (9, half()),
            ],
        );
        for (rules, (left, right)) in [(Rules::Pdfium, by_pdfium), (Rules::Iso, by_iso)] {
            let mut opts = RenderOpts::page_width(8);
            opts.rules = rules;
            let (pix, _, _) = render_pdf_bytes(&pdf, &opts);
            let blue = |x| pix.pixel_rgba8(x, 4) == Some([0, 0, 255, 255]);
            assert_eq!((blue(2), blue(6)), (left, right), "case {at} by {rules:?}");
        }
    }
}

/// A soft mask's group is placed by its form's frame alone, its `/Matrix`
/// and `/BBox`: a group whose matrix places it nowhere is dropped before its
/// `/Resources` are read, so they fail nothing, whatever stops them reading;
/// and an annotation's appearance whose box has no area isn't drawn, nothing
/// more of its form read. The page is drawn as without either.
#[test]
fn what_places_nothing_is_dropped_before_its_forms_resources_are_read() {
    let degenerate = Object::from(vec![Object::from(0); 6]);
    let mask = page_of(
        b"/GS1 gs 0 0 1 rg 0 0 8 8 re f",
        dict! {
            "Resources" => dict! {
                "ExtGState" => dict! {
                    "GS1" => dict! {
                        "SMask" => dict! {
                            "S" => Object::name("Luminosity"),
                            "G" => Object::reference(5),
                        },
                    },
                },
            },
        },
        dict! {},
        vec![
            (
                5,
                Object::from(Stream::new(
                    dict! {
                        "Subtype" => Object::name("Form"),
                        "BBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
                        "Matrix" => degenerate,
                        "Group" => dict! { "S" => Object::name("Transparency") },
                        "Resources" => Object::reference(6),
                    },
                    b"1 g 0 0 8 8 re f".to_vec(),
                )),
            ),
            (6, Object::from(dict! {})),
        ],
    );
    let appearance = page_of(
        b"",
        dict! { "Annots" => vec![Object::reference(5)] },
        dict! {},
        vec![
            (
                5,
                Object::from(dict! {
                    "Subtype" => Object::name("Square"),
                    "Rect" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
                    "F" => 4,
                    "AP" => dict! { "N" => Object::reference(7) },
                }),
            ),
            (6, Object::from(dict! {})),
            (
                7,
                Object::from(Stream::new(
                    dict! {
                        "Subtype" => Object::name("Form"),
                        "BBox" => vec![Object::from(0); 4],
                        "Resources" => Object::reference(6),
                    },
                    b"0 g 0 0 8 8 re f".to_vec(),
                )),
            ),
        ],
    );
    let resources = ObjectId::new(6, 0);
    for why in EVERY_WHY {
        let failing = Some((resources, why));
        assert_eq!(
            middle_of(&mask, failing, None),
            ([0, 0, 255, 255], false, Vec::new()),
            "{why:?}"
        );
        assert_eq!(
            middle_of(&appearance, failing, None),
            (WHITE, false, Vec::new()),
            "{why:?}"
        );
    }
}

/// A sampled function of 1 input and 3 outputs, `size` samples of `rgb`
/// each, 8 bits a sample: `size × 12` bytes of values kept once it's read.
fn sampled_rgb(size: i64, rgb: [u8; 3]) -> Object {
    let samples: Vec<u8> = (0..size).flat_map(|_| rgb).collect();
    Object::from(Stream::new(
        dict! {
            "FunctionType" => 0,
            "Domain" => vec![Object::from(0), Object::from(1)],
            "Range" => vec![
                Object::from(0), Object::from(1), Object::from(0),
                Object::from(1), Object::from(0), Object::from(1),
            ],
            "Size" => vec![Object::from(size)],
            "BitsPerSample" => 8,
        },
        samples,
    ))
}

/// A shading painted again holds no more of the render's memory each time:
/// what its function keeps is given back once its grid is drawn. So under
/// memory for its function a few times, not forty, the last of forty paints
/// draws as the first does.
#[test]
fn a_shading_painted_again_holds_no_more_of_the_memory_each_time() {
    let resources = Object::from(dict! { "Shading" => dict! { "Sh1" => Object::reference(5) } });
    let shading = Object::from(dict! {
        "ShadingType" => 2,
        "ColorSpace" => Object::name("DeviceRGB"),
        "Coords" => vec![Object::from(0), Object::from(0), Object::from(0), Object::from(80)],
        "Function" => Object::reference(6),
    });
    // 768 KiB of values kept each time it's read.
    let function = sampled_rgb(1 << 16, [30, 160, 200]);
    let content: String = (0..40)
        .map(|column| format!("q {} 0 2 80 re W n /Sh1 sh Q\n", 2 * column))
        .collect();
    let pdf = one_page(
        80,
        content.as_bytes(),
        resources,
        vec![(5, shading), (6, function)],
    );
    let mut budget = Bounds::DEFAULT.with_memory(4 << 20).budget();
    let (pix, sum) = render_spending(&pdf, 80, &mut budget).unwrap();
    assert_eq!(sum.shadings_drawn, 40);
    let first = pix.pixel_rgba8(1, 40);
    assert_eq!(first, Some([30, 160, 200, 255]));
    assert_eq!(pix.pixel_rgba8(79, 40), first);
}

/// A color space the solid colors' cache lets go of gives back what it
/// held: 65 spaces painted in turn, one more than the cache holds, three
/// times over, each prepared again each time, draw the last as the first
/// under memory for each held once, not for each time it's prepared.
#[test]
fn a_color_space_the_cache_lets_go_of_gives_back_what_it_held() {
    let names: Vec<(String, Object)> = (0..65)
        .map(|n| {
            let space = vec![
                Object::name("Separation"),
                Object::name("Spot"),
                Object::name("DeviceRGB"),
                Object::reference(5),
            ];
            (format!("CS{n}"), Object::from(space))
        })
        .collect();
    let mut spaces = pdf_raster::pdf_objects::Dict::new();
    for (name, space) in names {
        spaces.set(name.as_str(), space);
    }
    let resources = Object::from(dict! { "ColorSpace" => spaces });
    // 192 KiB of values kept each time a space is prepared.
    let function = sampled_rgb(1 << 14, [200, 50, 100]);
    let content: String = (0..195)
        .map(|column| format!("/CS{} cs 1 sc {column} 0 1 195 re f\n", column % 65))
        .collect();
    let pdf = one_page(195, content.as_bytes(), resources, vec![(5, function)]);
    let mut budget = Bounds::DEFAULT.with_memory(24 << 20).budget();
    let (pix, _) = render_spending(&pdf, 195, &mut budget).unwrap();
    let first = pix.pixel_rgba8(0, 90);
    assert_eq!(first, Some([200, 50, 100, 255]));
    assert_eq!(pix.pixel_rgba8(194, 90), first);
}

/// Each sample an axial shading evaluates is a unit of the render's work, up
/// to `SHADING_SAMPLES` a shading, past which its grid is scaled to fit.
#[test]
fn a_shadings_samples_are_charged_to_work_up_to_shading_samples() {
    let resources = Object::from(dict! { "Shading" => dict! { "Sh1" => Object::reference(5) } });
    let shading = Object::from(dict! {
        "ShadingType" => 2,
        "ColorSpace" => Object::name("DeviceRGB"),
        "Coords" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(0)],
        "Function" => dict! {
            "FunctionType" => 2,
            "Domain" => vec![Object::from(0), Object::from(1)],
            "C0" => vec![Object::from(1), Object::from(0), Object::from(0)],
            "C1" => vec![Object::from(0), Object::from(0), Object::from(1)],
            "N" => 1,
        },
    });
    let pdf = one_page(64, b"/Sh1 sh\n", resources, vec![(5, shading)]);
    let work = |width| {
        let mut budget = Budget::default();
        render_spending(&pdf, width, &mut budget).unwrap();
        budget.work_used()
    };
    assert_eq!(work(128) - work(64), 128 * 128 - 64 * 64);

    assert_eq!(pdf_raster::SHADING_SAMPLES, 1 << 20);
    for width in [1024, 2048] {
        let mut budget = Bounds::DEFAULT.with_work(1_000_000).budget();
        assert!(
            matches!(
                render_spending(&pdf, width, &mut budget),
                Err(Error::Budget(BudgetExhausted::Work {
                    requested: 1_048_576,
                    ..
                }))
            ),
            "{width}"
        );
    }
}

/// Each content stream drawn inside another is a unit of the render's work:
/// a pattern's cell with nothing in it costs that alone.
#[test]
fn a_content_stream_drawn_inside_another_is_a_unit_of_work() {
    let resources = Object::from(dict! { "Pattern" => dict! { "P1" => Object::reference(5) } });
    let empty_cell = Object::from(Stream::new(
        dict! {
            "Type" => Object::name("Pattern"),
            "PatternType" => 1,
            "PaintType" => 1,
            "TilingType" => 1,
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
            "XStep" => 8,
            "YStep" => 8,
        },
        Vec::new(),
    ));
    let pdf = one_page(
        64,
        b"/Pattern cs /P1 scn 0 0 64 64 re f\n",
        resources,
        vec![(5, empty_cell)],
    );
    let mut budget = Budget::default();
    let (_, sum) = render_spending(&pdf, 64, &mut budget).unwrap();
    assert_eq!(sum.patterns_drawn, 1);
    let used = budget.work_used();
    let mut short = Bounds::DEFAULT.with_work(used - 1).budget();
    assert!(matches!(
        render_spending(&pdf, 64, &mut short),
        Err(Error::Budget(BudgetExhausted::Work { requested: 1, .. }))
    ));
}

/// A page's `/Contents` array is drawn whole, however many elements it has:
/// a fill in its 4,097th is drawn, and so is one after 10,000 that name
/// nothing. Each element is a unit of the render's work, which is what
/// bounds an array of them.
#[test]
fn a_contents_array_is_drawn_past_its_4096th_element() {
    let rendered = |element: u32, before: usize, budget: &mut Budget| {
        let mut contents = vec![Object::reference(element); before];
        contents.push(Object::reference(5));
        let pdf = build_pdf_bytes(vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Contents" => contents,
                }),
            ),
            (4, Object::from(Stream::new(dict! {}, Vec::new()))),
            (
                5,
                Object::from(Stream::new(dict! {}, b"0 g 0 0 8 8 re f\n".to_vec())),
            ),
        ]);
        render_spending(&pdf, 8, budget).map(|(pix, _)| pix.pixel_rgba8(4, 4).unwrap())
    };
    let black_at = |element, before| rendered(element, before, &mut Budget::default()).unwrap();
    assert_eq!(black_at(4, 4_095), [0, 0, 0, 255]);
    assert_eq!(black_at(4, 4_096), [0, 0, 0, 255]);
    assert_eq!(black_at(4, 10_000), [0, 0, 0, 255]);
    // 9 0 R names nothing.
    assert_eq!(black_at(9, 10_000), [0, 0, 0, 255]);

    // An element more is a unit of work more, and the space before it a
    // byte of content more to scan, a unit each 64.
    let work = |before| {
        let mut budget = Budget::default();
        rendered(9, before, &mut budget).unwrap();
        budget.work_used()
    };
    assert_eq!(work(6_400) - work(0), 6_400 + 100);
    let mut short = Bounds::DEFAULT.with_work(6_000).budget();
    assert!(matches!(
        rendered(9, 6_400, &mut short),
        Err(Error::Budget(BudgetExhausted::Work { requested: 1, .. }))
    ));
}

/// Under ISO's rules a render looks for an output intent's profile among the
/// catalog's first [`OUTPUT_INTENTS`](pdf_raster::pdf_color::OUTPUT_INTENTS)
/// output intents and no further: the last of them has its profile decoded
/// and charged to the render's memory, the one after isn't read.
#[test]
fn output_intents_are_looked_through_as_far_as_output_intents() {
    const PROFILE: usize = 1_000;
    let used = |before: Option<usize>| {
        let mut catalog =
            dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) };
        if let Some(before) = before {
            let mut intents =
                vec![Object::from(dict! { "S" => Object::name("GTS_PDFA1") }); before];
            intents.push(Object::from(dict! {
                "S" => Object::name("GTS_PDFA1"),
                "DestOutputProfile" => Object::reference(5),
            }));
            catalog.set("OutputIntents", intents);
        }
        let pdf = build_pdf_bytes(vec![
            (1, Object::from(catalog)),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                    "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "Contents" => Object::reference(4),
                }),
            ),
            (4, Object::from(Stream::new(dict! {}, Vec::new()))),
            (
                5,
                Object::from(Stream::new(dict! { "N" => 4 }, vec![0; PROFILE])),
            ),
        ]);
        let reading = Reading::open(&pdf, &OpenOptions::DEFAULT).unwrap();
        let catalog = (&reading)
            .resolve(ObjectId::new(1, 0))
            .ok()
            .flatten()
            .and_then(Object::as_dict)
            .unwrap();
        let tbl = pages(&reading, catalog, Rules::Iso, &mut ()).unwrap();
        let mut opts = RenderOpts::page_width(8);
        opts.rules = Rules::Iso;
        let mut budget = Budget::default();
        render_page(
            &reading,
            Some(catalog),
            tbl.get(0).unwrap(),
            &RenderCache::new(),
            None,
            &opts,
            &mut budget,
        )
        .unwrap();
        budget.memory_used()
    };
    let last = pdf_raster::pdf_color::OUTPUT_INTENTS;
    let none = used(None);
    assert!(used(Some(last - 1)) >= none + PROFILE);
    assert_eq!(used(Some(last)), none);
}

// ---------------------------------------------------------------------------
// What doesn't read: gone without where the file broke it, else the render's
// ---------------------------------------------------------------------------

/// Every reason a resolver or a stream's data gives that it doesn't read.
const EVERY_WHY: [Why; 8] = [
    Why::Damaged,
    Why::Limit,
    Why::Bounds,
    Why::Capped,
    Why::Locked,
    Why::Source,
    Why::Filter,
    Why::Detached,
];

/// Objects held in memory, all but one read as they are: `object`, which
/// doesn't read for `why` ([`Resolve::resolve`]), or `data`, whose
/// stream's data doesn't ([`Streams::decoded`]).
#[derive(Clone, Copy)]
struct Failing<'s> {
    objects: &'s BTreeMap<ObjectId, Object>,
    object: Option<(ObjectId, Why)>,
    data: Option<(ObjectId, Why)>,
}

impl<'s> Resolve<'s> for Failing<'s> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'s Object>, Unreadable> {
        match self.object {
            Some((bad, why)) if bad == id => Err(Unreadable::new(id, why, "probe")),
            _ => Ok(self.objects.get(&id)),
        }
    }
}

impl Streams for Failing<'_> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        if let Some((bad, why)) = self.data
            && bad == id
        {
            return Err(Unreadable::new(id, why, "probe"));
        }
        let data = (self.objects.get(&id))
            .and_then(Object::as_stream)
            .and_then(|stream| stream.data.bytes())
            .ok_or_else(|| Unreadable::new(id, Why::Damaged, "no stream"))?;
        if data.len() > limit {
            return Err(Unreadable::new(id, Why::Limit, "past the limit"));
        }
        Ok(Cow::Borrowed(data))
    }
}

/// What a render told, each fault at its place.
type Told = Vec<(Place, pdf_raster::Fault)>;

/// Renders the one page of `objects`, its catalog 1 0 R, by ISO's rules,
/// over `failing`'s reasons: what's drawn, or why not, and what's told.
fn render_failing(
    objects: &BTreeMap<ObjectId, Object>,
    object: Option<(ObjectId, Why)>,
    data: Option<(ObjectId, Why)>,
) -> (Result<pdf_raster::RenderSummary, Error>, Told) {
    let (drawn, faults) = render_failing_within(objects, object, data, &mut Budget::default());
    (drawn.map(|(_, summary)| summary), faults)
}

/// [`render_failing`], spending `budget`: the pixels with what's drawn.
fn render_failing_within(
    objects: &BTreeMap<ObjectId, Object>,
    object: Option<(ObjectId, Why)>,
    data: Option<(ObjectId, Why)>,
    budget: &mut Budget,
) -> (Result<(Pixmap, pdf_raster::RenderSummary), Error>, Told) {
    let store = Failing {
        objects,
        object,
        data,
    };
    let catalog = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
    let tbl = pages(store, catalog, Rules::Iso, &mut ()).unwrap();
    let mut opts = RenderOpts::page_width(16);
    opts.rules = Rules::Iso;
    let mut faults = Vec::new();
    let drawn = render_page_with(
        store,
        Some(catalog),
        tbl.get(0).unwrap(),
        &RenderCache::new(),
        None,
        &opts,
        budget,
        &mut faults,
    );
    (drawn, faults)
}

/// A page, its catalog 1 0 R, its tree 2 0 R, itself 3 0 R and its content
/// 4 0 R, with `page` and `catalog`'s entries more, and `more` objects.
fn page_of(
    content: &[u8],
    page: Dict,
    catalog: Dict,
    more: Vec<(u32, Object)>,
) -> BTreeMap<ObjectId, Object> {
    let mut root = dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) };
    for (key, value) in catalog.iter() {
        root.set(key, value.clone());
    }
    let mut leaf = dict! {
        "Type" => Object::name("Page"),
        "Parent" => Object::reference(2),
        "Contents" => Object::reference(4),
    };
    for (key, value) in page.iter() {
        leaf.set(key, value.clone());
    }
    let mut objects = vec![
        (1, Object::from(root)),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
                "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
            }),
        ),
        (3, Object::from(leaf)),
        (4, Object::from(Stream::new(dict! {}, content.to_vec()))),
    ];
    objects.extend(more);
    (objects.into_iter())
        .map(|(number, object)| (ObjectId::new(number, 0), object))
        .collect()
}

/// A stream whose data doesn't read is gone without, told, where the file
/// broke it, damaged or through a filter the reader doesn't take, as PDFium
/// draws the page without it: a page's content stream, a pattern's cell, a
/// Type 3 glyph, a soft mask and an annotation's appearance. An image, a
/// mesh's data and an output intent's profile are gone without too, and
/// told, where they're past the budget's `stream_bytes`, refused alone. Any
/// other reason is the render's error, the resolver's words and why: but a
/// page's content stream past the limit, which the join of the page's
/// streams refuses, keeping no reader's words, so the words are the
/// render's, at the same stream for the same reason.
#[test]
fn stream_data_that_doesnt_read_is_gone_without_only_where_the_file_broke_it() {
    let bad = ObjectId::new(6, 0);
    let file = [Why::Damaged, Why::Filter];
    let alone = [Why::Damaged, Why::Filter, Why::Limit];
    // A form, a transparency group where it's a soft mask's.
    let form = |data: &[u8], group: bool| {
        let mut dict = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
        };
        if group {
            let group =
                dict! { "S" => Object::name("Transparency"), "CS" => Object::name("DeviceRGB") };
            dict.set("Group", group);
        }
        Object::from(Stream::new(dict, data.to_vec()))
    };
    let fill = b"0 0 8 8 re f".to_vec();
    // A triangle, each vertex a flag, x, y and three components, a byte each.
    let triangle = vec![0, 0, 0, 255, 0, 0, 0, 8, 0, 0, 255, 0, 0, 0, 8, 0, 0, 255];
    // Each site: what it is, its page, the fault it tells where it goes without its data,
    // and the reasons it goes without it for.
    type Site<'a> = (
        &'a str,
        BTreeMap<ObjectId, Object>,
        Option<pdf_raster::Fault>,
        &'a [Why],
    );
    let sites: Vec<Site> = vec![
        (
            "a page's second content stream",
            page_of(
                b"",
                dict! { "Contents" => vec![Object::reference(4), Object::reference(6)] },
                dict! {},
                vec![(6, Object::from(Stream::new(dict! {}, fill.clone())))],
            ),
            Some(pdf_raster::Fault::SkippedStream),
            &file,
        ),
        (
            "a tiling pattern's cell",
            page_of(
                b"/Pattern cs /P0 scn 0 0 8 8 re f",
                dict! { "Resources" => dict! { "Pattern" => dict! { "P0" => Object::reference(6) } } },
                dict! {},
                vec![(
                    6,
                    Object::from(Stream::new(
                        dict! {
                            "Type" => Object::name("Pattern"),
                            "PatternType" => 1,
                            "PaintType" => 1,
                            "TilingType" => 1,
                            "BBox" => vec![Object::from(0), Object::from(0), Object::from(4), Object::from(4)],
                            "XStep" => 4,
                            "YStep" => 4,
                            "Resources" => dict! {},
                        },
                        b"0 0 2 2 re f".to_vec(),
                    )),
                )],
            ),
            Some(pdf_raster::Fault::InvalidPattern),
            &file,
        ),
        (
            "a Type 3 glyph",
            page_of(
                b"BT /F0 8 Tf 0 0 Td (a) Tj ET",
                dict! { "Resources" => dict! { "Font" => dict! { "F0" => Object::reference(7) } } },
                dict! {},
                vec![
                    (
                        6,
                        Object::from(Stream::new(
                            dict! {},
                            b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f".to_vec(),
                        )),
                    ),
                    (
                        7,
                        Object::from(dict! {
                            "Type" => Object::name("Font"),
                            "Subtype" => Object::name("Type3"),
                            "FontBBox" => vec![Object::from(0), Object::from(0), Object::from(1000), Object::from(1000)],
                            "FontMatrix" => vec![
                                Object::from(0.001), Object::from(0), Object::from(0),
                                Object::from(0.001), Object::from(0), Object::from(0),
                            ],
                            "CharProcs" => dict! { "a" => Object::reference(6) },
                            "Encoding" => dict! {
                                "Type" => Object::name("Encoding"),
                                "Differences" => vec![Object::from(97), Object::name("a")],
                            },
                            "FirstChar" => 97,
                            "LastChar" => 97,
                            "Widths" => vec![Object::from(1000)],
                        }),
                    ),
                ],
            ),
            Some(pdf_raster::Fault::SkippedStream),
            &file,
        ),
        (
            "a soft mask",
            page_of(
                b"/GS0 gs 0 0 8 8 re f",
                dict! { "Resources" => dict! { "ExtGState" => dict! { "GS0" => dict! {
                    "SMask" => dict! {
                        "Type" => Object::name("Mask"),
                        "S" => Object::name("Luminosity"),
                        "G" => Object::reference(6),
                    },
                } } } },
                dict! {},
                vec![(6, form(b"1 g 0 0 8 8 re f", true))],
            ),
            Some(pdf_raster::Fault::InvalidSoftMask),
            &file,
        ),
        (
            "an annotation's appearance",
            page_of(
                b"",
                dict! { "Annots" => vec![Object::reference(7)] },
                dict! {},
                vec![
                    (6, form(&fill, false)),
                    (
                        7,
                        Object::from(dict! {
                            "Type" => Object::name("Annot"),
                            "Subtype" => Object::name("Square"),
                            "Rect" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
                            "AP" => dict! { "N" => Object::reference(6) },
                        }),
                    ),
                ],
            ),
            Some(pdf_raster::Fault::SkippedStream),
            &file,
        ),
        (
            "an image",
            page_of(
                b"q 8 0 0 8 0 0 cm /Im0 Do Q",
                dict! { "Resources" => dict! { "XObject" => dict! { "Im0" => Object::reference(6) } } },
                dict! {},
                vec![(
                    6,
                    Object::from(Stream::new(
                        dict! {
                            "Type" => Object::name("XObject"),
                            "Subtype" => Object::name("Image"),
                            "Width" => 1,
                            "Height" => 1,
                            "ColorSpace" => Object::name("DeviceGray"),
                            "BitsPerComponent" => 8,
                        },
                        vec![0],
                    )),
                )],
            ),
            Some(pdf_raster::Fault::SkippedImage),
            &alone,
        ),
        (
            "a mesh's data",
            page_of(
                b"/Sh0 sh",
                dict! { "Resources" => dict! { "Shading" => dict! { "Sh0" => Object::reference(6) } } },
                dict! {},
                vec![(
                    6,
                    Object::from(Stream::new(
                        dict! {
                            "ShadingType" => 4,
                            "ColorSpace" => Object::name("DeviceRGB"),
                            "BitsPerCoordinate" => 8,
                            "BitsPerComponent" => 8,
                            "BitsPerFlag" => 8,
                            "Decode" => [0, 8, 0, 8, 0, 1, 0, 1, 0, 1].map(Object::from).to_vec(),
                        },
                        triangle,
                    )),
                )],
            ),
            Some(pdf_raster::Fault::InvalidShading),
            &alone,
        ),
        (
            "an output intent's profile",
            page_of(
                &fill,
                dict! {},
                dict! { "OutputIntents" => vec![Object::from(dict! {
                    "S" => Object::name("GTS_PDFA1"),
                    "DestOutputProfile" => Object::reference(6),
                })] },
                vec![(
                    6,
                    Object::from(Stream::new(dict! { "N" => 3 }, vec![0; 16])),
                )],
            ),
            Some(pdf_raster::Fault::SkippedStream),
            &alone,
        ),
    ];
    for (site, objects, fault, gone) in &sites {
        let (drawn, told) = render_failing(objects, None, None);
        assert!(drawn.is_ok(), "{site}: {drawn:?}");
        assert!(
            told.iter().all(|(at, _)| at.object != Some(bad)),
            "{site}: {told:?}"
        );
        for why in EVERY_WHY {
            let (drawn, told) = render_failing(objects, None, Some((bad, why)));
            if gone.contains(&why) {
                assert!(drawn.is_ok(), "{site}, {why:?}: {drawn:?}");
                let at = Place::new(Some(bad), None);
                let said = told.iter().filter(|(place, _)| place.object == Some(bad));
                let said: Vec<_> = said.collect();
                match fault {
                    Some(fault) => assert_eq!(said, [&(at, fault.clone())], "{site}, {why:?}"),
                    None => assert!(said.is_empty(), "{site}, {why:?}: {said:?}"),
                }
                assert!(drawn.is_ok_and(|summary| summary.approximated), "{site}");
            } else {
                // The render's, or the interpretation's where it reads the data first (a
                // Type 3 glyph's).
                let (Err(Error::Unreadable(error))
                | Err(Error::Gfx(pdf_raster::pdf_gfx::Error::Unreadable(error)))) = &drawn
                else {
                    panic!("{site}, {why:?}: {drawn:?}");
                };
                assert_eq!((error.id, error.why), (bad, why), "{site}");
                let error = drawn.unwrap_err();
                let joined = *site == "a page's second content stream" && why == Why::Limit;
                let words = match joined {
                    true => format!(
                        "6 0 R takes the page's content past {} bytes",
                        Bounds::DEFAULT.stream_bytes
                    ),
                    false => String::from("probe"),
                };
                assert_eq!(error.to_string(), words, "{site}, {why:?}");
            }
        }
    }
    // An inline image has no stream of its own: what doesn't read of it is in its color
    // space, here an `/Indexed` one's lookup, which pdf-color goes without where the file
    // broke it or it's past the limit, and the image with it, skipped where it's drawn.
    let inline = page_of(
        b"q 8 0 0 8 0 0 cm BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \x00 EI Q",
        dict! { "Resources" => dict! { "ColorSpace" => dict! { "CS0" => Object::reference(7) } } },
        dict! {},
        vec![
            (6, Object::from(Stream::new(dict! {}, vec![0]))),
            (
                7,
                Object::from(vec![
                    Object::name("Indexed"),
                    Object::name("DeviceGray"),
                    Object::from(0),
                    Object::reference(6),
                ]),
            ),
        ],
    );
    for why in EVERY_WHY {
        let (drawn, told) = render_failing(&inline, None, Some((bad, why)));
        if alone.contains(&why) {
            assert!(drawn.is_ok(), "{why:?}: {drawn:?}");
            let skipped = (Place::new(None, None), pdf_raster::Fault::SkippedImage);
            assert!(told.contains(&skipped), "{why:?}: {told:?}");
        } else {
            let Err(Error::Unreadable(error)) = &drawn else {
                panic!("{why:?}: {drawn:?}");
            };
            assert_eq!((error.id, error.why), (bad, why));
        }
    }
}

/// A form a `Do` draws whose stream the file broke, damaged or through a
/// filter the reader doesn't take, is gone without: the page is drawn around
/// it, the interpreter's fault told, and the render marked approximated
/// whatever the sink; but not where the form is drawn in hidden optional
/// content, where nothing would have shown. Past the budget's `stream_bytes`,
/// or for any other reason, it fails the render.
#[test]
fn a_page_is_drawn_past_a_form_the_file_broke() {
    use pdf_raster::pdf_gfx;

    let bad = ObjectId::new(6, 0);
    let page = |content: &[u8]| {
        let form = Stream::new(
            dict! { "Subtype" => Object::name("Form") },
            b"0 1 0 rg 0 0 8 8 re f".to_vec(),
        );
        page_of(
            content,
            dict! { "Resources" => dict! {
                "XObject" => dict! { "Fm0" => Object::reference(6) },
                "Properties" => dict! { "OC0" => Object::reference(7) },
            } },
            dict! { "OCProperties" => dict! {
                "OCGs" => vec![Object::reference(7)],
                "D" => dict! { "OFF" => vec![Object::reference(7)] },
            } },
            vec![
                (6, Object::from(form)),
                (
                    7,
                    Object::from(
                        dict! { "Type" => Object::name("OCG"), "Name" => Object::bytes(&b"o"[..]) },
                    ),
                ),
            ],
        )
    };
    let shown = page(b"1 0 0 rg 0 0 8 8 re f /Fm0 Do");
    let hidden = page(b"1 0 0 rg 0 0 8 8 re f /OC /OC0 BDC /Fm0 Do EMC");
    for why in EVERY_WHY {
        let told = |drawn: &Told| match &drawn[..] {
            [(_, pdf_raster::Fault::Gfx(pdf_gfx::Fault::FormUnread { form, why }))] => {
                (*form, why.why)
            }
            other => panic!("{why:?}: {other:?}"),
        };
        if matches!(why, Why::Damaged | Why::Filter) {
            let (middle, approximated, faults) = middle_of(&shown, None, Some((bad, why)));
            assert_eq!((middle, approximated), (RED, true));
            assert_eq!(told(&faults), (bad, why));
            let (middle, approximated, faults) = middle_of(&hidden, None, Some((bad, why)));
            assert_eq!((middle, approximated), (RED, false));
            assert_eq!(told(&faults), (bad, why));

            // With no sink.
            let store = Failing {
                objects: &shown,
                object: None,
                data: Some((bad, why)),
            };
            let catalog = shown[&ObjectId::new(1, 0)].as_dict().unwrap();
            let tbl = pages(store, catalog, Rules::Iso, &mut ()).unwrap();
            let (pix, summary) = render_page(
                store,
                Some(catalog),
                tbl.get(0).unwrap(),
                &RenderCache::new(),
                None,
                &RenderOpts::page_width(16),
                &mut Budget::default(),
            )
            .unwrap();
            assert_eq!(pix.pixel_rgba8(8, 8), Some(RED));
            assert!(summary.approximated);
            assert_eq!(summary.gfx.refused, 1);
            continue;
        }
        let error = render_failing(&shown, None, Some((bad, why)))
            .0
            .unwrap_err();
        let unread = match &error {
            Error::Gfx(pdf_gfx::Error::FormStream { source, .. }) if why == Why::Limit => source,
            Error::Gfx(pdf_gfx::Error::Unreadable(unread)) => unread,
            other => panic!("{why:?}: {other:?}"),
        };
        assert_eq!((unread.id, unread.why), (bad, why));
    }
    assert_eq!(middle_of(&shown, None, None).0, [0, 255, 0, 255]);
}

/// Objects held in memory, all read as they are but `object`, read as it is the first `after`
/// times it's asked for and damaged from then on: so a site the render reaches after another
/// reader has read the same object is the first to find it damaged, whichever it is.
#[derive(Clone, Copy)]
struct DamagedFrom<'s> {
    objects: &'s BTreeMap<ObjectId, Object>,
    object: ObjectId,
    after: usize,
    reads: &'s Cell<usize>,
}

impl<'s> Resolve<'s> for DamagedFrom<'s> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'s Object>, Unreadable> {
        if id == self.object {
            let read = self.reads.get();
            self.reads.set(read + 1);
            if read >= self.after {
                return Err(Unreadable::new(id, Why::Damaged, "probe"));
            }
        }
        Ok(self.objects.get(&id))
    }
}

impl Streams for DamagedFrom<'_> {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        let failing = Failing {
            objects: self.objects,
            object: None,
            data: None,
        };
        failing
            .decoded(id, limit)
            .map(|data| Cow::Owned(data.into_owned()))
    }
}

/// Renders the one page of `objects` by ISO's rules, `object` damaged from its read past
/// `after` on: what's drawn, or why not, what's told, and how many times `object` was read.
fn render_damaged_from(
    objects: &BTreeMap<ObjectId, Object>,
    object: ObjectId,
    after: usize,
) -> (Result<pdf_raster::RenderSummary, Error>, Told, usize) {
    let reads = Cell::new(0);
    let store = DamagedFrom {
        objects,
        object,
        after,
        reads: &reads,
    };
    let catalog = objects[&ObjectId::new(1, 0)].as_dict().unwrap();
    let tbl = pages(store, catalog, Rules::Iso, &mut ()).unwrap();
    let mut opts = RenderOpts::page_width(16);
    opts.rules = Rules::Iso;
    let mut faults = Vec::new();
    let drawn = render_page_with(
        store,
        Some(catalog),
        tbl.get(0).unwrap(),
        &RenderCache::new(),
        None,
        &opts,
        &mut Budget::default(),
        &mut faults,
    );
    (drawn.map(|(_, summary)| summary), faults, reads.get())
}

/// An object the render draws by that doesn't read is none where the file damaged it, as PDFium
/// reads it, whichever read is the first to find it damaged: the render goes on, telling it,
/// and where the render's own read finds it, it tells the fault that says what wasn't drawn and
/// marks the render approximated: a pattern's, a shading's, a soft mask's group and an
/// annotation's appearance. Any other reason is the render's error, the resolver's words and
/// why, kept under the arm of the crate that read it first.
#[test]
fn an_object_drawn_by_that_doesnt_read_is_gone_without_only_where_the_file_damaged_it() {
    let bad = ObjectId::new(6, 0);
    let box8 = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(8),
            Object::from(8),
        ]
    };
    let form = |group: bool| {
        let mut dict = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "BBox" => box8(),
        };
        if group {
            let group =
                dict! { "S" => Object::name("Transparency"), "CS" => Object::name("DeviceRGB") };
            dict.set("Group", group);
        }
        Object::from(Stream::new(dict, b"0 0 8 8 re f".to_vec()))
    };
    let patterned = |pattern: u32, more: Vec<(u32, Object)>| {
        page_of(
            b"/Pattern cs /P0 scn 0 0 8 8 re f",
            dict! { "Resources" => dict! { "Pattern" => dict! { "P0" => Object::reference(pattern) } } },
            dict! {},
            more,
        )
    };
    let sites = [
        (
            "a pattern",
            patterned(
                6,
                vec![(
                    6,
                    Object::from(Stream::new(
                        dict! {
                            "Type" => Object::name("Pattern"),
                            "PatternType" => 1,
                            "PaintType" => 1,
                            "TilingType" => 1,
                            "BBox" => vec![Object::from(0), Object::from(0), Object::from(4), Object::from(4)],
                            "XStep" => 4,
                            "YStep" => 4,
                            "Resources" => dict! {},
                        },
                        b"0 0 2 2 re f".to_vec(),
                    )),
                )],
            ),
            pdf_raster::Fault::InvalidPattern,
        ),
        (
            "a shading pattern's shading",
            patterned(
                7,
                vec![
                    (
                        6,
                        Object::from(dict! {
                            "ShadingType" => 2,
                            "ColorSpace" => Object::name("DeviceGray"),
                            "Coords" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(0)],
                            "Function" => dict! {
                                "FunctionType" => 2,
                                "Domain" => vec![Object::from(0), Object::from(1)],
                                "C0" => vec![Object::from(0)],
                                "C1" => vec![Object::from(1)],
                                "N" => 1,
                            },
                        }),
                    ),
                    (
                        7,
                        Object::from(dict! {
                            "Type" => Object::name("Pattern"),
                            "PatternType" => 2,
                            "Shading" => Object::reference(6),
                        }),
                    ),
                ],
            ),
            pdf_raster::Fault::InvalidShading,
        ),
        (
            "a soft mask's group",
            page_of(
                b"/GS0 gs 0 0 8 8 re f",
                dict! { "Resources" => dict! { "ExtGState" => dict! { "GS0" => dict! {
                    "SMask" => dict! {
                        "Type" => Object::name("Mask"),
                        "S" => Object::name("Luminosity"),
                        "G" => Object::reference(6),
                    },
                } } } },
                dict! {},
                vec![(6, form(true))],
            ),
            pdf_raster::Fault::InvalidSoftMask,
        ),
        (
            "an annotation's appearance",
            page_of(
                b"",
                dict! { "Annots" => vec![Object::reference(7)] },
                dict! {},
                vec![
                    (6, form(false)),
                    (
                        7,
                        Object::from(dict! {
                            "Type" => Object::name("Annot"),
                            "Subtype" => Object::name("Square"),
                            "Rect" => box8(),
                            "AP" => dict! { "N" => Object::reference(6) },
                        }),
                    ),
                ],
            ),
            pdf_raster::Fault::SkippedStream,
        ),
    ];
    let site_fault = |fault: &pdf_raster::Fault| (Place::new(Some(bad), None), fault.clone());
    for (site, objects, fault) in &sites {
        let (drawn, good, reads) = render_damaged_from(objects, bad, usize::MAX);
        assert!(
            drawn.as_ref().is_ok_and(|s| !s.approximated),
            "{site}: {drawn:?}"
        );
        assert!(
            good.iter().all(|(at, _)| at.object != Some(bad)),
            "{site}: {good:?}"
        );
        assert!(reads > 0, "{site}");
        let mut told_by_the_site = false;
        for after in 0..reads {
            let (drawn, told, _) = render_damaged_from(objects, bad, after);
            let summary = match drawn {
                Ok(summary) => summary,
                Err(error) => panic!("{site}, damaged from read {after}: {error:?}"),
            };
            // Told by whichever reader found it, at its own place.
            assert!(
                told.len() > good.len(),
                "{site}, damaged from read {after}: {told:?}"
            );
            let said: Vec<_> = (told.iter())
                .filter(|(place, _)| place.object == Some(bad))
                .collect();
            if said.contains(&&site_fault(fault)) {
                told_by_the_site = true;
                assert_eq!(said, [&site_fault(fault)], "{site}, from read {after}");
                assert!(summary.approximated, "{site}, from read {after}");
            }
        }
        assert!(told_by_the_site, "{site}: never the site's own read");
        for why in EVERY_WHY.into_iter().filter(|&why| why != Why::Damaged) {
            let (drawn, _) = render_failing(objects, Some((bad, why)), None);
            let (Err(Error::Unreadable(error))
            | Err(Error::Gfx(pdf_raster::pdf_gfx::Error::Unreadable(error)))
            | Err(Error::Annot(pdf_raster::pdf_annots::Error::Unreadable(error)))) = &drawn
            else {
                panic!("{site}, {why:?}: {drawn:?}");
            };
            assert_eq!((error.id, error.why), (bad, why), "{site}");
        }
    }
}

/// A page whose `/Contents` is `elements`, and `more` objects; its content
/// stream 4 0 R sets the fill to red, so what a later stream fills is red.
fn page_with_contents(
    elements: Vec<Object>,
    more: Vec<(u32, Object)>,
) -> BTreeMap<ObjectId, Object> {
    page_of(
        b"1 0 0 rg",
        dict! { "Contents" => elements },
        dict! {},
        more,
    )
}

/// A stream of `data`.
fn content_stream(data: &[u8]) -> Object {
    Object::from(Stream::new(dict! {}, data.to_vec()))
}

/// The middle pixel of what `objects`' page draws, and what's told.
fn middle_of(
    objects: &BTreeMap<ObjectId, Object>,
    object: Option<(ObjectId, Why)>,
    data: Option<(ObjectId, Why)>,
) -> ([u8; 4], bool, Vec<(Place, pdf_raster::Fault)>) {
    let (drawn, told) = render_failing_within(objects, object, data, &mut Budget::default());
    let (pix, summary) = drawn.unwrap();
    (pix.pixel_rgba8(8, 8).unwrap(), summary.approximated, told)
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

/// A page's streams are joined by one space, as PDFium joins them: a stream
/// that ends inside a comment takes the next stream's first line with it, and
/// a word isn't joined across two streams.
#[test]
fn a_pages_streams_are_joined_by_a_space() {
    // The comment that ends the first stream takes the second's `1 0 0 rg`,
    // so the fill is the black it began with.
    let commented = page_of(
        b"0 g %",
        dict! { "Contents" => vec![Object::reference(4), Object::reference(6)] },
        dict! {},
        vec![(6, content_stream(b"1 0 0 rg\n0 0 8 8 re f"))],
    );
    assert_eq!(
        middle_of(&commented, None, None),
        (BLACK, false, Vec::new())
    );
    // With a line's end before the comment's it's red.
    let ended = page_of(
        b"0 g %\n",
        dict! { "Contents" => vec![Object::reference(4), Object::reference(6)] },
        dict! {},
        vec![(6, content_stream(b"1 0 0 rg\n0 0 8 8 re f"))],
    );
    assert_eq!(middle_of(&ended, None, None).0, RED);
    // `r` and `e` in two streams are two words, and no rectangle.
    let split = page_with_contents(
        vec![
            Object::reference(4),
            Object::reference(6),
            Object::reference(7),
        ],
        vec![
            (6, content_stream(b"0 0 8 8 r")),
            (7, content_stream(b"e f")),
        ],
    );
    assert_eq!(middle_of(&split, None, None).0, WHITE);
}

/// An element of a page's `/Contents` that's no stream is an empty stream in
/// its place, as PDFium reads it, and untold, the render not marked
/// approximated: one that names nothing, a dictionary, an object the file
/// damaged, a reference to a reference, or a value written in place. The
/// streams around it are drawn. One whose object is in an object stream
/// through a filter the reader doesn't take is an empty stream too, told and
/// the render approximated, as a stream whose data is through one is. One
/// that doesn't read for any other reason fails the render, the resolver's
/// words and why.
#[test]
fn an_element_of_contents_that_is_no_stream_is_an_empty_one_and_untold() {
    let fill = content_stream(b"0 0 8 8 re f");
    let around = |element: Object| {
        page_with_contents(
            vec![Object::reference(4), element, Object::reference(6)],
            vec![
                (6, fill.clone()),
                (7, Object::from(dict! { "A" => 1 })),
                (8, fill.clone()),
                (9, Object::reference(6)),
            ],
        )
    };
    let drawn = (RED, false, Vec::new());
    for element in [
        Object::reference(99),
        Object::reference(7),
        Object::reference(9),
        Object::null(),
        Object::from(7),
        Object::from(dict! { "A" => 1 }),
        Object::from(vec![Object::reference(6)]),
    ] {
        let page = around(element.clone());
        assert_eq!(middle_of(&page, None, None), drawn, "{element:?}");
    }
    let bad = ObjectId::new(8, 0);
    let page = around(Object::reference(8));
    let skipped = (
        Place::new(Some(bad), None),
        pdf_raster::Fault::SkippedStream,
    );
    for why in EVERY_WHY {
        let (rendered, told) = render_failing(&page, Some((bad, why)), None);
        if why == Why::Damaged {
            assert_eq!(middle_of(&page, Some((bad, why)), None), drawn);
        } else if why == Why::Filter {
            let gone = (RED, true, vec![skipped.clone()]);
            assert_eq!(middle_of(&page, Some((bad, why)), None), gone);
        } else {
            let Err(Error::Unreadable(error)) = &rendered else {
                panic!("{why:?}: {rendered:?}");
            };
            assert_eq!((error.id, error.why), (bad, why));
            assert_eq!(error.to_string(), "probe");
            assert!(told.is_empty(), "{why:?}: {told:?}");
        }
    }
}

/// A page whose `/Contents` object the file damaged has no content, as
/// PDFium reads it: the page is drawn blank, untold. One whose object is in
/// an object stream through a filter the reader doesn't take is drawn blank
/// too, told and the render approximated, as a stream whose data is through
/// one is; one that doesn't read for any other reason fails the render. So
/// has one whose `/Contents` names nothing, or what's neither a stream nor
/// an array.
#[test]
fn a_damaged_contents_object_is_no_content() {
    let bad = ObjectId::new(4, 0);
    let blank = (WHITE, false, Vec::new());
    // A stream, and an array of one.
    let alone = page_of(b"0 0 8 8 re f", dict! {}, dict! {}, Vec::new());
    let array = page_of(
        b"",
        dict! { "Contents" => Object::reference(4) },
        dict! {},
        vec![(6, content_stream(b"0 0 8 8 re f"))],
    );
    let mut array = array;
    array.insert(bad, Object::from(vec![Object::reference(6)]));
    for page in [&alone, &array] {
        assert_eq!(middle_of(page, None, None).0, BLACK);
        for why in EVERY_WHY {
            if why == Why::Damaged {
                assert_eq!(middle_of(page, Some((bad, why)), None), blank);
                continue;
            }
            if why == Why::Filter {
                let told = vec![(
                    Place::new(Some(bad), None),
                    pdf_raster::Fault::SkippedStream,
                )];
                assert_eq!(middle_of(page, Some((bad, why)), None), (WHITE, true, told));
                continue;
            }
            let (rendered, _) = render_failing(page, Some((bad, why)), None);
            let Err(Error::Unreadable(error)) = &rendered else {
                panic!("{why:?}: {rendered:?}");
            };
            assert_eq!((error.id, error.why), (bad, why));
            assert_eq!(error.to_string(), "probe");
        }
    }
    for contents in [
        Object::reference(99),
        Object::from(dict! { "A" => 1 }),
        Object::null(),
        Object::from(Vec::new()),
    ] {
        let page = page_of(
            b"0 0 8 8 re f",
            dict! { "Contents" => contents },
            dict! {},
            Vec::new(),
        );
        assert_eq!(middle_of(&page, None, None), blank);
    }
}

/// Each stream of a page whose data is gone without is an empty stream in
/// its place and told once, at its object, when the streams are joined: in
/// their order, before anything drawing the page tells, and once for each
/// time `/Contents` names it. The streams between are drawn.
#[test]
fn streams_gone_without_are_told_once_the_page_is_joined() {
    let page = page_with_contents(
        vec![
            Object::reference(4),
            Object::reference(6),
            Object::reference(7),
            Object::reference(8),
            Object::reference(6),
        ],
        vec![
            (6, content_stream(b"0 0 1 rg")),
            // A fill, and an image that isn't there, which the drawing tells.
            (7, content_stream(b"0 0 8 8 re f /Im0 Do")),
            (8, content_stream(b"0 g 0 0 8 8 re f")),
        ],
    );
    let skipped = |number| {
        let at = Place::new(Some(ObjectId::new(number, 0)), None);
        (at, pdf_raster::Fault::SkippedStream)
    };
    let (pixel, approximated, told) = middle_of(&page, None, None);
    assert_eq!((pixel, approximated), (BLACK, false));
    let drawing = told;
    assert!(!drawing.is_empty(), "the image that isn't there is told");
    for why in [Why::Damaged, Why::Filter] {
        // 6 0 R, named twice, is told twice, and the fill is the red before it.
        let six = Some((ObjectId::new(6, 0), why));
        let (pixel, approximated, told) = middle_of(&page, None, six);
        assert_eq!((pixel, approximated), (BLACK, true));
        assert_eq!(told[..2], [skipped(6), skipped(6)]);
        assert_eq!(told[2..], drawing[..]);
        // 8 0 R: the fill before it stays, in the blue 6 0 R sets.
        let eight = Some((ObjectId::new(8, 0), why));
        let (pixel, approximated, told) = middle_of(&page, None, eight);
        assert_eq!((pixel, approximated), ([0, 0, 255, 255], true));
        assert_eq!(told[..1], [skipped(8)]);
        assert_eq!(told[1..], drawing[..]);
    }
}

/// A page's content is held to the budget as it's joined: streams that
/// together come to more than `stream_bytes` are refused at the stream that
/// takes them past it, as one stream past it is, and past what's left of the
/// budget's memory the budget has run out.
#[test]
fn a_pages_joined_content_is_held_to_the_budget() {
    let ten = b"0 0 8 8 re";
    let page = page_with_contents(
        vec![
            Object::reference(6),
            Object::reference(7),
            Object::reference(8),
        ],
        vec![
            (6, content_stream(ten)),
            (7, content_stream(ten)),
            (8, content_stream(b"f")),
        ],
    );
    let render = |bounds: Bounds| {
        let (drawn, told) = render_failing_within(&page, None, None, &mut bounds.budget());
        assert!(told.is_empty(), "{told:?}");
        drawn.map(|(pix, _)| pix.pixel_rgba8(8, 8).unwrap())
    };
    // 10 + 1 + 10 + 1 + 1 bytes.
    assert_eq!(
        render(Bounds::DEFAULT.with_stream_bytes(23)).unwrap(),
        BLACK
    );
    let past = |refused: Result<[u8; 4], Error>, number: u32, cap: usize| {
        let Err(Error::Unreadable(error)) = &refused else {
            panic!("{number} {cap}: {refused:?}");
        };
        assert_eq!(
            (error.id, error.why),
            (ObjectId::new(number, 0), Why::Limit)
        );
        let words = format!("{number} 0 R takes the page's content past {cap} bytes");
        assert_eq!(error.to_string(), words);
    };
    past(render(Bounds::DEFAULT.with_stream_bytes(22)), 8, 22);
    past(render(Bounds::DEFAULT.with_stream_bytes(20)), 7, 20);
    past(render(Bounds::DEFAULT.with_stream_bytes(11)), 7, 11);
    // The first alone is past it.
    past(render(Bounds::DEFAULT.with_stream_bytes(9)), 6, 9);

    // Past what's left of the memory, which is less than `stream_bytes` here,
    // it's the budget that has run out, by a byte more than what was left,
    // and not a stream refused alone. A stream of what was left is joined:
    // it's the interpreter's to charge.
    let memory = 1 << 20;
    let bounds = Bounds::DEFAULT.with_memory(memory);
    let spaces = |len: usize| {
        let spaces = content_stream(&vec![b' '; len]);
        let page = page_with_contents(vec![Object::reference(6)], vec![(6, spaces)]);
        let (drawn, _) = render_failing_within(&page, None, None, &mut bounds.budget());
        drawn.map(|_| ())
    };
    let ran_out = |refused: Result<(), Error>| {
        let Err(Error::Budget(BudgetExhausted::Memory {
            used,
            requested,
            limit,
        })) = refused
        else {
            panic!("{refused:?}");
        };
        assert_eq!((used + requested, limit), (memory + 1, memory));
        requested - 1
    };
    let left = ran_out(spaces(memory));
    assert!(left > 0 && left < memory, "{left}");
    assert_eq!(ran_out(spaces(left + 1)), left);
    let joined = spaces(left);
    assert!(matches!(joined, Ok(()) | Err(Error::Gfx(_))), "{joined:?}");
}

/// An element that's no stream, where the space before it is past the cap,
/// is passed over: with no stream after it the page's content fit, and is
/// drawn; a stream after it is refused there, by its own number.
#[test]
fn an_empty_element_past_the_cap_is_passed_over() {
    let fill = b"0 0 8 8 re f";
    let page = |elements: Vec<Object>| {
        page_with_contents(
            elements,
            vec![(6, content_stream(fill)), (7, content_stream(b""))],
        )
    };
    let render = |page: &BTreeMap<ObjectId, Object>| {
        let mut budget = Bounds::DEFAULT.with_stream_bytes(fill.len()).budget();
        let (drawn, told) = render_failing_within(page, None, None, &mut budget);
        assert!(told.is_empty(), "{told:?}");
        drawn.map(|(pix, summary)| (pix.pixel_rgba8(8, 8).unwrap(), summary.approximated))
    };
    let nothing = || Object::reference(99);
    let fits = page(vec![
        Object::reference(6),
        nothing(),
        nothing(),
        Object::null(),
    ]);
    assert_eq!(render(&fits).unwrap(), (BLACK, false));
    for after in [7, 6] {
        let refused = render(&page(vec![
            Object::reference(6),
            nothing(),
            Object::reference(after),
        ]));
        let Err(Error::Unreadable(error)) = &refused else {
            panic!("{after}: {refused:?}");
        };
        assert_eq!((error.id, error.why), (ObjectId::new(after, 0), Why::Limit));
    }
}

/// A transparency group's `/CS` that doesn't read for a reason that isn't the
/// file's damage fails the render, as the group's own entries do: whether the
/// render approximated the group never rests on a read that couldn't happen.
/// A damaged one is none, the group blending in the page's space, unsaid; so
/// is one the group's other entries make it needless to read.
#[test]
fn a_groups_color_space_that_doesnt_read_for_the_callers_reason_fails_the_render() {
    let bad = ObjectId::new(6, 0);
    let group = |isolated: bool| {
        page_of(
            b"0 0 8 8 re f",
            dict! { "Group" => dict! {
                "S" => Object::name("Transparency"),
                "I" => isolated,
                "CS" => Object::reference(6),
            } },
            dict! {},
            vec![(6, Object::name("DeviceRGB"))],
        )
    };
    let approximated = |told: &[(Place, pdf_raster::Fault)]| {
        let at = (
            Place::new(Some(ObjectId::new(3, 0)), None),
            pdf_raster::Fault::ApproximatedGroup,
        );
        told.contains(&at)
    };
    let (drawn, told) = render_failing(&group(true), None, None);
    assert!(drawn.is_ok() && !approximated(&told), "{drawn:?} {told:?}");
    for why in EVERY_WHY {
        let (drawn, told) = render_failing(&group(true), Some((bad, why)), None);
        if why == Why::Damaged {
            assert!(drawn.is_ok() && !approximated(&told), "{drawn:?} {told:?}");
        } else {
            let Err(Error::Unreadable(error)) = &drawn else {
                panic!("{why:?}: {drawn:?}");
            };
            assert_eq!((error.id, error.why), (bad, why));
        }
        // A group that isn't isolated is approximated whatever its space.
        let (drawn, told) = render_failing(&group(false), Some((bad, why)), None);
        assert!(
            drawn.is_ok() && approximated(&told),
            "{why:?}: {drawn:?} {told:?}"
        );
    }
}

/// A Form XObject's `/Group` that doesn't read for a reason that isn't the
/// file's damage fails the render where the form is drawn, as a page's group
/// does: the interpretation reads it quietly and goes on, as only drawing
/// reads a group, and says why to the render, which draws by it. So does a
/// group whose `/I` doesn't. A damaged one is none, the form drawn as no
/// group; and a form that optional content hides is drawn by no group, so
/// its group fails nothing.
#[test]
fn a_forms_group_that_doesnt_read_for_the_callers_reason_fails_the_render() {
    let page = |group: Object, hidden: bool| {
        let mut form = dict! {
            "Type" => Object::name("XObject"),
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
            "Group" => group,
        };
        let mut catalog = dict! {};
        if hidden {
            form.set("OC", Object::reference(8));
            catalog.set(
                "OCProperties",
                dict! {
                    "OCGs" => vec![Object::reference(8)],
                    "D" => dict! { "OFF" => vec![Object::reference(8)] },
                },
            );
        }
        page_of(
            b"/Fm0 Do",
            dict! { "Resources" => dict! { "XObject" => dict! { "Fm0" => Object::reference(5) } } },
            catalog,
            vec![
                (
                    5,
                    Object::from(Stream::new(form, b"0 0 1 rg 0 0 8 8 re f".to_vec())),
                ),
                (
                    6,
                    Object::from(dict! {
                        "S" => Object::name("Transparency"),
                        "I" => Object::reference(7),
                    }),
                ),
                (7, Object::from(true)),
                (
                    8,
                    Object::from(dict! {
                        "Type" => Object::name("OCG"),
                        "Name" => Object::text("hidden"),
                    }),
                ),
            ],
        )
    };
    let by_reference = (Object::reference(6), ObjectId::new(6, 0));
    let its_flag = (
        Object::from(dict! {
            "S" => Object::name("Transparency"),
            "I" => Object::reference(7),
        }),
        ObjectId::new(7, 0),
    );
    for (group, bad) in [by_reference, its_flag] {
        for hidden in [false, true] {
            let objects = page(group.clone(), hidden);
            // Whether the form's blue is drawn at the page's middle.
            let drawn = |failing| {
                let drawn = render_failing_within(&objects, failing, None, &mut Budget::default());
                drawn
                    .0
                    .map(|(pix, _)| pix.pixel_rgba8(8, 8) == Some([0, 0, 255, 255]))
            };
            assert_eq!(drawn(None).expect("drawn"), !hidden);
            for why in EVERY_WHY {
                let drawn = drawn(Some((bad, why)));
                if why == Why::Damaged || hidden {
                    let drawn = drawn.unwrap_or_else(|error| panic!("{why:?}: {error:?}"));
                    assert_eq!(drawn, !hidden, "{why:?}");
                } else {
                    let Err(Error::Unreadable(error)) = &drawn else {
                        panic!("{why:?}: {drawn:?}");
                    };
                    assert_eq!((error.id, error.why), (bad, why));
                }
            }
        }
    }
}

/// A check box made where it has no appearance draws its mark in the
/// ZapfDingbats font its `/DA` names in the form's `/DR`: where that font's
/// `/BaseFont` doesn't read for a reason that isn't the file's damage, the
/// render fails, the field's maker saying why; a damaged one draws the mark
/// still, as PDFium reads it, by name.
#[cfg(feature = "text-layout")]
#[test]
fn a_check_boxs_font_that_doesnt_read_for_the_callers_reason_fails_the_render() {
    let bad = ObjectId::new(9, 0);
    let objects = page_of(
        b"",
        dict! { "Annots" => vec![Object::reference(5)] },
        dict! { "AcroForm" => dict! {
            "Fields" => vec![Object::reference(5)],
            "DR" => dict! { "Font" => dict! { "ZaDb" => Object::reference(8) } },
        } },
        vec![
            (
                5,
                Object::from(dict! {
                    "Type" => Object::name("Annot"),
                    "Subtype" => Object::name("Widget"),
                    "FT" => Object::name("Btn"),
                    "T" => Object::text("cb"),
                    "Rect" => vec![Object::from(0), Object::from(0), Object::from(8), Object::from(8)],
                    "V" => Object::name("Yes"),
                    "AS" => Object::name("Yes"),
                    "DA" => Object::text("/ZaDb 0 Tf 0 g"),
                    "P" => Object::reference(3),
                    "MK" => dict! { "CA" => Object::text("4") },
                }),
            ),
            (
                8,
                Object::from(dict! {
                    "Type" => Object::name("Font"),
                    "Subtype" => Object::name("Type1"),
                    "BaseFont" => Object::reference(9),
                }),
            ),
            (9, Object::name("ZapfDingbats")),
        ],
    );
    let (drawn, _) = render_failing(&objects, None, None);
    assert_eq!(drawn.expect("drawn").forms_drawn, 1);
    for why in EVERY_WHY {
        let (drawn, _) = render_failing(&objects, Some((bad, why)), None);
        if why == Why::Damaged {
            assert_eq!(drawn.expect("drawn").forms_drawn, 1);
        } else {
            let Err(Error::Unreadable(error)) = &drawn else {
                panic!("{why:?}: {drawn:?}");
            };
            assert_eq!((error.id, error.why), (bad, why));
        }
    }
}

/// Forms that each draw the next twice, 30 deep, would draw 2^30 rectangles:
/// the render stops on its budget's work.
#[test]
fn forms_that_each_draw_the_next_twice_stop_on_the_renders_budget() {
    let mut more = Vec::new();
    for i in 0..30_u32 {
        let id = 5 + i;
        let body = if i == 29 {
            b"0 0 1 1 re f\n".to_vec()
        } else {
            b"/Fn Do /Fn Do\n".to_vec()
        };
        more.push((
            id,
            Object::from(Stream::new(
                dict! {
                    "Type" => Object::name("XObject"),
                    "Subtype" => Object::name("Form"),
                    "BBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                    "Resources" => dict! { "XObject" => dict! { "Fn" => Object::reference(id + 1) } },
                },
                body,
            )),
        ));
    }
    let resources = Object::from(dict! { "XObject" => dict! { "Fn" => Object::reference(5) } });
    let pdf = one_page(64, b"/Fn Do\n", resources, more);
    let mut budget = Bounds::DEFAULT.with_work(1 << 16).budget();
    let err = render_spending(&pdf, 64, &mut budget).unwrap_err();
    assert!(
        matches!(
            err,
            Error::Gfx(pdf_raster::pdf_gfx::Error::Budget(BudgetExhausted::Work {
                limit: 65_536,
                ..
            }))
        ),
        "{err:?}"
    );
}

/// What the canvas records of each fill and stroke is charged to the
/// render's memory until the page is drawn: a fan-out of one-pixel fills
/// stops on it, the fills one after another or forms that each draw the next
/// twice down to one, and so do as many short strokes, where fewer of them
/// draw.
#[test]
fn a_fan_out_of_one_pixel_fills_and_strokes_stops_on_the_renders_memory() {
    const MEMORY: usize = 1 << 20;
    let render = |pdf: &[u8]| {
        let mut budget = Bounds::DEFAULT.with_memory(MEMORY).budget();
        render_spending(pdf, 64, &mut budget)
    };
    let out_of_memory = |drawn: Result<_, Error>| {
        let err = drawn.unwrap_err();
        assert!(
            matches!(
                err,
                Error::Budget(BudgetExhausted::Memory { limit: MEMORY, .. })
            ),
            "{err:?}"
        );
    };
    let dots = |n: usize| {
        let content = b"0 0 1 1 re f\n".repeat(n);
        one_page(64, &content, Object::from(dict! {}), Vec::new())
    };
    render(&dots(100)).unwrap();
    out_of_memory(render(&dots(10_000)));
    let strokes = |n: usize| {
        let content = b"0 0 m 1 1 l S\n".repeat(n);
        one_page(64, &content, Object::from(dict! {}), Vec::new())
    };
    render(&strokes(100)).unwrap();
    out_of_memory(render(&strokes(10_000)));

    let forms = |depth: u32| {
        let mut more = Vec::new();
        for i in 0..depth {
            let id = 5 + i;
            let body = if i + 1 == depth {
                b"0 0 1 1 re f\n".to_vec()
            } else {
                b"/Fn Do /Fn Do\n".to_vec()
            };
            more.push((
                id,
                Object::from(Stream::new(
                    dict! {
                        "Type" => Object::name("XObject"),
                        "Subtype" => Object::name("Form"),
                        "BBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                        "Resources" => dict! { "XObject" => dict! { "Fn" => Object::reference(id + 1) } },
                    },
                    body,
                )),
            ));
        }
        let resources = Object::from(dict! { "XObject" => dict! { "Fn" => Object::reference(5) } });
        one_page(64, b"/Fn Do\n", resources, more)
    };
    render(&forms(7)).unwrap();
    out_of_memory(render(&forms(20)));
}

/// A Type 3 glyph's content is held while it's drawn, charged to the render's
/// memory as the interpreter takes it and given back as it returns, so a glyph
/// shown many times holds its content once at a time: what a string of it needs of
/// memory is what one glyph's does, however long the string.
#[test]
fn a_type3_glyph_shown_many_times_holds_its_content_once_at_a_time() {
    // A glyph that draws no path, so that nothing of its own is kept between draws.
    let mut glyph = b"1 0 d0".to_vec();
    glyph.extend_from_slice(&b" q Q".repeat(256));
    let font = Object::from(dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("Type3"),
        "FontBBox" => vec![Object::from(0), Object::from(0), Object::from(1), Object::from(1)],
        "FontMatrix" => vec![
            Object::from(1), Object::from(0), Object::from(0),
            Object::from(1), Object::from(0), Object::from(0),
        ],
        "CharProcs" => dict! { "a" => Object::reference(5) },
        "Encoding" => dict! {
            "Type" => Object::name("Encoding"),
            "Differences" => vec![Object::from(65), Object::name("a")],
        },
        "FirstChar" => 65,
        "LastChar" => 65,
        "Widths" => vec![Object::from(1)],
    });
    let shown = |times: usize| {
        let content = format!("BT /F3 1 Tf 0 0 Td ({}) Tj ET", "A".repeat(times));
        let resources = Object::from(dict! { "Font" => dict! { "F3" => font.clone() } });
        let glyph = Object::from(Stream::new(dict! {}, glyph.clone()));
        one_page(64, content.as_bytes(), resources, vec![(5, glyph)])
    };
    // The least memory `pdf` renders within, found by halves.
    let least = |pdf: &[u8]| {
        let draws = |memory| {
            render_spending(pdf, 64, &mut Bounds::DEFAULT.with_memory(memory).budget()).is_ok()
        };
        let (mut no, mut yes) = (0, 1 << 24);
        assert!(draws(yes));
        while yes - no > 1 {
            let mid = no + (yes - no) / 2;
            if draws(mid) { yes = mid } else { no = mid }
        }
        yes
    };
    let once = least(&shown(1));
    let many = shown(200);
    // The page's content is 199 bytes longer, held while it's interpreted.
    assert_eq!(least(&many), once + 199);
    assert!(
        render_spending(
            &many,
            64,
            &mut Bounds::DEFAULT.with_memory(once + 198).budget()
        )
        .is_err()
    );
}

/// The glyph outlines text holds at once, in the paths a string is drawn
/// into until it's painted and a clip's until its text object ends, are
/// charged to the render's memory as far as they pass the most held before: a
/// clip of many glyphs stops on it, and as many glyphs drawn a string at a
/// time don't.
#[test]
fn the_outlines_text_holds_at_once_are_charged_to_memory() {
    let resources = || Object::from(dict! { "Font" => dict! { "F1" => Std14::Helvetica.dict() } });
    let mut clip = b"BT /F1 12 Tf 7 Tr 0 10 Td (".to_vec();
    clip.extend(std::iter::repeat_n(b'W', 4_000));
    clip.extend_from_slice(b") Tj ET 0 0 1 rg 0 0 64 64 re f\n");
    let clip = one_page(64, &clip, resources(), Vec::new());
    let mut roomy = Budget::default();
    render_spending(&clip, 64, &mut roomy).unwrap();
    assert!(roomy.memory_used() > 1 << 20, "{}", roomy.memory_used());
    let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
    let err = render_spending(&clip, 64, &mut budget).unwrap_err();
    assert!(
        matches!(err, Error::Budget(BudgetExhausted::Memory { .. })),
        "{err:?}"
    );

    let mut strings = b"BT /F1 12 Tf 0 10 Td".to_vec();
    for _ in 0..4_000 {
        strings.extend_from_slice(b" (W) Tj");
    }
    strings.extend_from_slice(b" ET\n");
    let strings = one_page(64, &strings, resources(), Vec::new());
    let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
    render_spending(&strings, 64, &mut budget).unwrap();
    assert!(budget.memory_used() < 1 << 18, "{}", budget.memory_used());

    // A clip's outlines are let go as its text object ends.
    let mut clips = Vec::new();
    for _ in 0..400 {
        clips.extend_from_slice(b"q BT /F1 12 Tf 7 Tr 0 10 Td (WWWWWWWWWW) Tj ET Q\n");
    }
    let clips = one_page(64, &clips, resources(), Vec::new());
    let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
    render_spending(&clips, 64, &mut budget).unwrap();
    assert!(budget.memory_used() < 1 << 18, "{}", budget.memory_used());
}

/// Transparency groups nest `LAYER_DEPTH` deep, and one more stops the
/// render.
#[test]
fn groups_nest_layer_depth_deep_and_no_deeper() {
    let chain = |depth: u32| {
        let mut more = Vec::new();
        for i in 0..depth {
            let id = 5 + i;
            let last = i + 1 == depth;
            let body = if last {
                b"0 0 1 rg 0 0 64 64 re f\n".to_vec()
            } else {
                b"/Gn Do\n".to_vec()
            };
            let mut form = dict! {
                "Type" => Object::name("XObject"),
                "Subtype" => Object::name("Form"),
                "BBox" => vec![Object::from(0), Object::from(0), Object::from(64), Object::from(64)],
                "Group" => dict! { "S" => Object::name("Transparency"), "I" => true },
            };
            if !last {
                form.set(
                    "Resources",
                    dict! { "XObject" => dict! { "Gn" => Object::reference(id + 1) } },
                );
            }
            more.push((id, Object::from(Stream::new(form, body))));
        }
        let resources = Object::from(dict! { "XObject" => dict! { "Gn" => Object::reference(5) } });
        one_page(64, b"/Gn Do\n", resources, more)
    };
    assert_eq!(pdf_raster::LAYER_DEPTH, 32);
    let (pix, _) = render_spending(&chain(32), 16, &mut Budget::default()).unwrap();
    assert_eq!(pix.pixel_rgba8(8, 8), Some([0, 0, 255, 255]));
    assert!(matches!(
        render_spending(&chain(33), 16, &mut Budget::default()),
        Err(Error::Limit(LimitKind::LayerDepth))
    ));
}

/// A pixmap the allocator can't give, its size the caller's, is refused as
/// past the dimensions, not an abort: 2^30 on a side is 4 EiB of pixels.
#[test]
fn a_pixmap_past_what_can_be_allocated_is_refused() {
    let side = 1 << 30;
    assert!(matches!(
        Pixmap::new(side, side, PixelFormat::Rgba8),
        Err(Error::Limit(LimitKind::Dimensions))
    ));
    assert_eq!(
        Pixmap::new(3, 2, PixelFormat::Rgba8).unwrap().as_bytes(),
        [0; 24]
    );
}

// ---------------------------------------------------------------------------
// A pattern's and a shading's entries, read by the render's rules
// ---------------------------------------------------------------------------

/// Renders page 0 of `pdf` 64 pixels wide by `rules`: the pixmap and the
/// faults told.
fn render_by(pdf: &[u8], rules: Rules) -> (Pixmap, Vec<pdf_raster::Fault>) {
    let mut opts = RenderOpts::page_width(64);
    opts.rules = rules;
    let (pix, _, faults) = render_pdf_bytes(pdf, &opts);
    (pix, faults)
}

/// A 20-point cell, red in its lower left quarter and blue in its upper
/// right, with `more` among its entries, filling the page through `/P0`.
fn tiled(more: Dict, objects: Vec<(u32, Object)>) -> Vec<u8> {
    let mut entries = dict! {
        "PatternType" => 1,
        "PaintType" => 1,
        "TilingType" => 1,
        "BBox" => vec![Object::from(0), Object::from(0), Object::from(20), Object::from(20)],
        "XStep" => 20,
        "YStep" => 20,
        "Resources" => dict! {},
    };
    for (key, value) in more.iter() {
        entries.set(key, value.clone());
    }
    let cell = Stream::new(
        entries,
        b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f\n".to_vec(),
    );
    let resources = Object::from(dict! { "Pattern" => dict! { "P0" => Object::reference(5) } });
    let mut more = vec![(5, Object::from(cell))];
    more.extend(objects);
    one_page(64, b"/Pattern cs /P0 scn 0 0 64 64 re f\n", resources, more)
}

/// A pattern's `/Matrix` is six numbers and its `/BBox` four, by either
/// rules: a matrix of seven is the identity, as PDFium's `GetMatrixFor`
/// reads one, and a box of five no box, so the pattern isn't drawn.
#[test]
fn a_patterns_matrix_and_box_are_exactly_six_and_four_numbers() {
    let numbers =
        |ns: &[i64]| Object::from(ns.iter().map(|&n| Object::from(n)).collect::<Vec<_>>());
    let plain = tiled(dict! {}, Vec::new());
    let six = tiled(
        dict! { "Matrix" => numbers(&[2, 0, 0, 2, 0, 0]) },
        Vec::new(),
    );
    let seven = tiled(
        dict! { "Matrix" => numbers(&[2, 0, 0, 2, 0, 0, 5]) },
        Vec::new(),
    );
    let five = tiled(dict! { "BBox" => numbers(&[0, 0, 20, 20, 1]) }, Vec::new());
    for rules in [Rules::Pdfium, Rules::Iso] {
        let (plain, _) = render_by(&plain, rules);
        let (six, _) = render_by(&six, rules);
        let (seven, _) = render_by(&seven, rules);
        assert_ne!(plain.as_bytes(), six.as_bytes(), "{rules:?}");
        assert_eq!(plain.as_bytes(), seven.as_bytes(), "{rules:?}");
        // The cell's red quarter at the page's lower left, 5 points in.
        assert_eq!(
            plain.pixel_rgba8(5, 58),
            Some([255, 0, 0, 255]),
            "{rules:?}"
        );
        let (five, faults) = render_by(&five, rules);
        assert_eq!(
            five.pixel_rgba8(5, 58),
            Some([255, 255, 255, 255]),
            "{rules:?}"
        );
        assert!(
            faults.contains(&pdf_raster::Fault::InvalidPattern),
            "{rules:?}"
        );
    }
}

/// A tiling pattern is uncolored by PDFium's rules unless its `/PaintType` is
/// 1, as PDFium holds it, and by ISO's only where it's 2: one with none is
/// drawn in the color `scn` gives by PDFium's, and in its own by ISO's.
#[test]
fn a_patterns_paint_type_is_used_as_each_rules_use_it() {
    let cell = Stream::new(
        dict! {
            "PatternType" => 1,
            "TilingType" => 1,
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(20), Object::from(20)],
            "XStep" => 20,
            "YStep" => 20,
            "Resources" => dict! {},
        },
        b"1 0 0 rg 0 0 10 10 re f 0 0 1 rg 10 10 10 10 re f\n".to_vec(),
    );
    let resources = Object::from(dict! {
        "Pattern" => dict! { "P0" => Object::reference(5) },
        "ColorSpace" => dict! {
            "Cs0" => vec![Object::name("Pattern"), Object::name("DeviceRGB")],
        },
    });
    let content = b"/Cs0 cs 0 1 0 /P0 scn 0 0 64 64 re f\n";
    let pdf = one_page(64, content, resources, vec![(5, Object::from(cell))]);
    let (pix, _) = render_by(&pdf, Rules::Pdfium);
    assert_eq!(pix.pixel_rgba8(5, 58), Some([0, 255, 0, 255]));
    let (pix, _) = render_by(&pdf, Rules::Iso);
    assert_eq!(pix.pixel_rgba8(5, 58), Some([255, 0, 0, 255]));
}

/// An axial shading from red to blue, its `/Coords` and `more` among its
/// entries.
fn axial_shading(coords: &[i64], more: Dict) -> Dict {
    let mut shading = dict! {
        "ShadingType" => 2,
        "ColorSpace" => Object::name("DeviceRGB"),
        "Coords" => coords.iter().map(|&n| Object::from(n)).collect::<Vec<_>>(),
        "Function" => dict! {
            "FunctionType" => 2,
            "Domain" => vec![Object::from(0), Object::from(1)],
            "C0" => vec![Object::from(1), Object::from(0), Object::from(0)],
            "C1" => vec![Object::from(0), Object::from(0), Object::from(1)],
            "N" => 1,
        },
    };
    for (key, value) in more.iter() {
        shading.set(key, value.clone());
    }
    shading
}

/// [`axial_shading`] painted over the page by `sh`.
fn axial(coords: &[i64], more: Dict, objects: Vec<(u32, Object)>) -> Vec<u8> {
    let resources = Object::from(dict! { "Shading" => dict! { "Sh0" => Object::reference(5) } });
    let mut more = vec![(5, Object::from(axial_shading(coords, more)))];
    more.extend(objects);
    one_page(64, b"/Sh0 sh\n", resources, more)
}

/// Whether the pixel at `x` on the page's middle row is white.
fn white_at(pix: &Pixmap, x: u32) -> bool {
    pix.pixel_rgba8(x, 32) == Some([255, 255, 255, 255])
}

/// By PDFium's rules an axial shading's `/Coords` is read element by element,
/// `0` past the array's end, and `/Extend`'s booleans in place, a reference
/// `false`; by ISO's `/Coords` is exactly four numbers and `/Extend` two
/// booleans, each through its references.
#[test]
fn an_axial_shadings_coords_and_extend_are_read_as_each_rules_read_them() {
    // Three numbers: PDFium's fourth is 0, an axis from (0, 0) to (64, 0).
    let three = axial(&[0, 0, 64], dict! {}, Vec::new());
    let (pix, _) = render_by(&three, Rules::Pdfium);
    assert!(!white_at(&pix, 32));
    let (pix, _) = render_by(&three, Rules::Iso);
    assert!(white_at(&pix, 32));

    // An axis from 16 to 48, its start extended through a reference.
    let extend = vec![Object::reference(6), Object::from(true)];
    let extended = axial(
        &[16, 0, 48, 0],
        dict! { "Extend" => extend },
        vec![(6, Object::from(true))],
    );
    let (pix, _) = render_by(&extended, Rules::Pdfium);
    assert!(white_at(&pix, 4) && !white_at(&pix, 32) && !white_at(&pix, 60));
    let (pix, _) = render_by(&extended, Rules::Iso);
    assert!(!white_at(&pix, 4) && !white_at(&pix, 32) && !white_at(&pix, 60));
}

/// By PDFium's rules a shading's `/BBox` there that isn't four numbers is an
/// empty box it's clipped to, and nothing is drawn; by ISO's it's no box, and
/// the shading is drawn unclipped. (Painted by `sh`, the shading is drawn in
/// the bounds the interpreter gives, which read its `/BBox` as PDFium does
/// by either rules; so it's painted as a pattern's here.)
#[test]
fn a_shadings_box_of_five_numbers_draws_nothing_by_pdfiums_rules() {
    let five = (0..5).map(Object::from).collect::<Vec<_>>();
    let shading = axial_shading(&[0, 0, 64, 0], dict! { "BBox" => five });
    let pattern = dict! { "PatternType" => 2, "Shading" => shading };
    let resources = Object::from(dict! { "Pattern" => dict! { "P0" => Object::reference(5) } });
    let content = b"/Pattern cs /P0 scn 0 0 64 64 re f\n";
    let boxed = one_page(64, content, resources, vec![(5, Object::from(pattern))]);
    let (pix, _) = render_by(&boxed, Rules::Pdfium);
    assert!(white_at(&pix, 32));
    let (pix, _) = render_by(&boxed, Rules::Iso);
    assert!(!white_at(&pix, 32));
}

/// A free-form mesh's `/Decode` is exactly the numbers its coordinates and
/// components take, by either rules: one longer draws nothing, as PDFium's
/// mesh stream reads none.
#[test]
fn a_meshs_decode_of_another_length_draws_nothing() {
    // One triangle over the page's lower left half, 8-bit flags,
    // coordinates and components: red, green and blue at its corners.
    let data = vec![
        0, 0, 0, 255, 0, 0, //
        0, 255, 0, 0, 255, 0, //
        0, 0, 255, 0, 0, 255,
    ];
    let mesh = |decode: &[i64]| {
        let shading = Stream::new(
            dict! {
                "ShadingType" => 4,
                "ColorSpace" => Object::name("DeviceRGB"),
                "BitsPerCoordinate" => 8,
                "BitsPerComponent" => 8,
                "BitsPerFlag" => 8,
                "Decode" => decode.iter().map(|&n| Object::from(n)).collect::<Vec<_>>(),
            },
            data.clone(),
        );
        let resources =
            Object::from(dict! { "Shading" => dict! { "Sh0" => Object::reference(5) } });
        let content = b"q 64 0 0 64 0 0 cm /Sh0 sh Q\n";
        one_page(64, content, resources, vec![(5, Object::from(shading))])
    };
    let exact = mesh(&[0, 1, 0, 1, 0, 1, 0, 1, 0, 1]);
    let longer = mesh(&[0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1]);
    for rules in [Rules::Pdfium, Rules::Iso] {
        let (pix, _) = render_by(&exact, rules);
        assert!(!white_at(&pix, 8), "{rules:?}");
        assert!(white_at(&pix, 56), "{rules:?}");
        let (pix, _) = render_by(&longer, rules);
        assert!(white_at(&pix, 8), "{rules:?}");
    }
}

/// The appearance drawn of an annotation whose `/AP /N` is a state
/// dictionary and that has no `/AS`: by PDFium's rules the state `/V` names,
/// or `Off`, whether or not appearances are made, and none, with none made
/// in its place, where that's no stream, or `/AS` names none; by ISO's one
/// made, or the only state there is.
#[test]
fn states_with_no_as_are_drawn_by_the_rules() {
    let ints = |v: &[i64]| v.iter().map(|&n| Object::from(n)).collect::<Vec<_>>();
    let render = |more: Dict, states: Dict, rules: Rules, appearances: Appearances| {
        let form = |content: &[u8]| {
            let dict = dict! { "Subtype" => Object::name("Form"), "BBox" => ints(&[0, 0, 10, 10]) };
            Object::from(Stream::new(dict, content.to_vec()))
        };
        let mut annot = dict! {
            "Subtype" => Object::name("Square"),
            "Rect" => ints(&[0, 0, 100, 100]),
            "C" => ints(&[0, 1, 0]),
            "BS" => dict! { "W" => 80 },
            "AP" => dict! { "N" => states },
        };
        for (key, value) in more.iter() {
            annot.set(key, value.clone());
        }
        let pdf = build_pdf_bytes(vec![
            (
                1,
                Object::from(
                    dict! { "Type" => Object::name("Catalog"), "Pages" => Object::reference(2) },
                ),
            ),
            (
                2,
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                }),
            ),
            (
                3,
                Object::from(dict! {
                    "Type" => Object::name("Page"),
                    "Parent" => Object::reference(2),
                    "MediaBox" => ints(&[0, 0, 100, 100]),
                    "Annots" => vec![Object::from(annot)],
                }),
            ),
            (4, form(b"1 0 0 rg 0 0 10 10 re f")),
            (5, form(b"0 0 1 rg 0 0 10 10 re f")),
        ]);
        let mut opts = RenderOpts::page_width(50);
        opts.rules = rules;
        opts.appearances = appearances;
        let (pix, summary, _) = render_pdf_bytes(&pdf, &opts);
        assert!(!summary.approximated);
        pix.pixel_rgba8(10, 10).unwrap()
    };
    const YES: [u8; 4] = [255, 0, 0, 255];
    const OFF: [u8; 4] = [0, 0, 255, 255];
    const MADE: [u8; 4] = [0, 255, 0, 255];
    const NOTHING: [u8; 4] = [255; 4];
    let v = || dict! { "V" => Object::name("Yes") };
    let (yes, off) = (|| Object::reference(4), || Object::reference(5));
    // Each shape, and what's drawn of it by PDFium's rules and by ISO's,
    // these with appearances made and without.
    for (more, states, pdfium, iso, iso_written) in [
        (
            v(),
            dict! { "Yes" => yes(), "Off" => off() },
            YES,
            MADE,
            NOTHING,
        ),
        (
            dict! {},
            dict! { "Yes" => yes(), "Off" => off() },
            OFF,
            MADE,
            NOTHING,
        ),
        (
            dict! { "AS" => Object::text("") },
            dict! { "Yes" => yes(), "Off" => off() },
            OFF,
            MADE,
            NOTHING,
        ),
        (
            v(),
            dict! { "Yes" => Object::null(), "Off" => off() },
            NOTHING,
            OFF,
            OFF,
        ),
        (dict! {}, dict! { "Yes" => yes() }, NOTHING, YES, YES),
        (dict! {}, dict! {}, NOTHING, MADE, NOTHING),
        // An `/AS` that names no state: PDFium makes none there either.
        (
            dict! { "AS" => Object::name("Nope") },
            dict! { "Yes" => yes(), "Off" => off() },
            NOTHING,
            MADE,
            NOTHING,
        ),
    ] {
        let drawn = |rules, appearances| render(more.clone(), states.clone(), rules, appearances);
        let at = format!("{more:?} {states:?}");
        assert_eq!(
            drawn(Rules::Pdfium, Appearances::Synthesize),
            pdfium,
            "{at}"
        );
        assert_eq!(
            drawn(Rules::Pdfium, Appearances::WrittenOnly),
            pdfium,
            "{at}"
        );
        assert_eq!(drawn(Rules::Iso, Appearances::Synthesize), iso, "{at}");
        assert_eq!(
            drawn(Rules::Iso, Appearances::WrittenOnly),
            iso_written,
            "{at}"
        );
    }
}

/// A page whose `/Annots` are `annots`, `form` its document's `/AcroForm`,
/// drawn by `rules`, appearances made: how many pixels aren't white, the summary, and
/// what was told.
fn draw_annots(
    annots: Vec<Object>,
    form: Dict,
    more: Vec<(u32, Object)>,
    rules: Rules,
) -> (usize, pdf_raster::RenderSummary, Vec<pdf_raster::Fault>) {
    let ints = |v: &[i64]| v.iter().map(|&n| Object::from(n)).collect::<Vec<_>>();
    let catalog = dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => Object::reference(2),
        "AcroForm" => form,
    };
    let mut objects = vec![
        (1, Object::from(catalog)),
        (
            2,
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
            }),
        ),
        (
            3,
            Object::from(dict! {
                "Type" => Object::name("Page"),
                "Parent" => Object::reference(2),
                "MediaBox" => ints(&[0, 0, 100, 100]),
                "Annots" => annots,
            }),
        ),
    ];
    objects.extend(more);
    let pdf = build_pdf_bytes(objects);
    let mut opts = RenderOpts::page_width(100);
    opts.rules = rules;
    let (pix, summary, told) = render_pdf_bytes(&pdf, &opts);
    let pixels = pix.as_bytes().as_chunks::<4>().0;
    let drawn = pixels.iter().filter(|pixel| **pixel != [255; 4]).count();
    (drawn, summary, told)
}

/// Where a widget has an `/AP` that gives nothing to draw, PDFium makes no
/// appearance in its place, whatever the `/AP` holds; where another
/// annotation's `/N` is no dictionary or stream, it makes one. By ISO's rules
/// one is made of either.
#[cfg(feature = "text-layout")]
#[test]
fn none_is_made_where_pdfium_makes_none() {
    let rect = || [10, 10, 90, 40].map(Object::from).to_vec();
    let square = dict! {
        "Subtype" => Object::name("Square"), "Rect" => rect(),
        "C" => [0, 1, 0].map(Object::from).to_vec(),
    };
    let text = dict! {
        "Subtype" => Object::name("Widget"), "Rect" => rect(), "FT" => Object::name("Tx"),
        "T" => Object::text("a"), "V" => Object::text("Hello"),
        "DA" => Object::text("/Helv 12 Tf 0 g"),
    };
    let form = || dict! { "Fields" => vec![Object::reference(10)] };
    let n = |held: Object| Some(Object::from(dict! { "N" => held }));
    // Each `/AP`, and whether PDFium makes a square's appearance and a text
    // field's.
    let cases = [
        (None, true, true),
        (Some(Object::null()), true, true),
        (Some(Object::from(4)), true, true),
        (Some(Object::from(dict! {})), true, false),
        (n(Object::from(4)), true, false),
        (n(Object::reference(99)), true, false),
        (n(Object::from(dict! {})), false, false),
        (n(Object::from(dict! { "B" => 4 })), false, false),
    ];
    for (ap, of_square, of_text) in cases {
        for (annot, made) in [(&square, of_square), (&text, of_text)] {
            let mut annot = annot.clone();
            annot.set("AS", Object::name("B"));
            if let Some(ap) = &ap {
                annot.set("AP", ap.clone());
            }
            for (rules, made) in [(Rules::Pdfium, made), (Rules::Iso, true)] {
                let held = vec![(10, Object::from(annot.clone()))];
                let page = vec![Object::reference(10)];
                let (drawn, ..) = draw_annots(page, form(), held, rules);
                assert_eq!(drawn > 0, made, "{annot:?} {rules:?}");
            }
        }
    }
}

/// An annotation that doesn't read for a constant, its actions past the cap, is
/// told and the render marked approximated; the page and its others are
/// drawn.
#[test]
fn a_page_is_drawn_without_an_annotation_that_doesnt_read() {
    let rect = || [10, 10, 90, 40].map(Object::from).to_vec();
    let act = |next: Option<u32>| {
        let mut act = dict! { "S" => Object::name("Named"), "N" => Object::name("NextPage") };
        if let Some(next) = next {
            act.set("Next", Object::reference(next));
        }
        Object::from(act)
    };
    let last = 100 + pdf_semantics::ACTION_CHAIN as u32;
    let mut more: Vec<_> = (100..last).map(|n| (n, act(Some(n + 1)))).collect();
    more.push((last, act(None)));
    let link = dict! { "Subtype" => Object::name("Link"), "Rect" => rect(), "A" => Object::reference(100) };
    let square = dict! {
        "Subtype" => Object::name("Square"), "Rect" => rect(),
        "C" => [0, 1, 0].map(Object::from).to_vec(),
    };
    more.push((10, Object::from(link)));
    more.push((11, Object::from(square)));
    for rules in [Rules::Iso, Rules::Pdfium] {
        let page = [10, 11].map(Object::reference).to_vec();
        let (drawn, summary, told) = draw_annots(page, dict! {}, more.clone(), rules);
        assert!(drawn > 0);
        assert_eq!((summary.annots_drawn, summary.approximated), (1, true));
        let unread = told.iter().filter_map(|fault| match fault {
            pdf_raster::Fault::UnreadAnnot(unread) => Some((unread.index, unread.id)),
            _ => None,
        });
        assert_eq!(
            unread.collect::<Vec<_>>(),
            [(0, Some(ObjectId::new(10, 0)))]
        );
        let page = vec![Object::reference(11)];
        let (alone, summary, _) = draw_annots(page, dict! {}, more.clone(), rules);
        assert_eq!((alone, summary.approximated), (drawn, false));
    }
}
