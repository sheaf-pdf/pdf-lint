//! A Group 4 image put on a page through the facade, as a JPEG is: coded by
//! pdf-images (`pdfs::images::encode_ccitt_g4`), added to a document as an
//! object of its own (`Document::structure_mut`), drawn by a canvas
//! (`Canvas::draw_xobject`), and the document saved; the file opened again,
//! each image found among those its page draws (`Page::images`) and decoded
//! (`Page::decode_image`) to the pixels it was given, a gray image and a
//! stencil in each polarity, and with `raster` each page rendered to them.
//! `qpdf --check` finds the saved file clean, and gives each image's bytes
//! back as they were coded, when run via `just test-qpdf`.

#![cfg(feature = "images")]

use std::path::{Path, PathBuf};

use pdf_fixtures::qpdf::Qpdf;
use pdfs::ccitt::Polarity;
use pdfs::images::{Bilevel, encode_ccitt_g4};
use pdfs::pdf_objects::Stream;
use pdfs::prelude::*;

/// The image's width, in pixels and in the points of the page it covers: not
/// a multiple of 8, so a row's last byte has bits that aren't pixels.
const WIDTH: u32 = 37;

/// The image's height, in pixels and in points.
const HEIGHT: u32 = 21;

/// Each kind and polarity, the image of each page in turn.
const IMAGES: [(Bilevel, Polarity); 4] = [
    (Bilevel::Gray, Polarity::WhiteIs1),
    (Bilevel::Gray, Polarity::BlackIs1),
    (Bilevel::Stencil, Polarity::WhiteIs1),
    (Bilevel::Stencil, Polarity::BlackIs1),
];

/// Whether the pixel `x` across and `y` down is black: a frame round the
/// image, and bars inside it that step to the right every four rows, so a
/// row codes against the one above it in more than one way.
fn black(x: u32, y: u32) -> bool {
    let frame = x == 0 || y == 0 || x == WIDTH - 1 || y == HEIGHT - 1;
    let bar = (3..HEIGHT - 3).contains(&y) && (x + 5 - y / 4 % 5) % 5 < 2;
    frame || bar
}

/// The image's rows, packed, each `WIDTH.div_ceil(8)` bytes: a black pixel a
/// 1 bit under `Polarity::BlackIs1` and a 0 bit under `WhiteIs1`.
fn samples(polarity: Polarity) -> Vec<u8> {
    let stride = WIDTH.div_ceil(8) as usize;
    let mut rows = vec![0_u8; stride * HEIGHT as usize];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if black(x, y) == polarity.black_is_1() {
                rows[y as usize * stride + x as usize / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    rows
}

/// A document of a page an image, each page `WIDTH` by `HEIGHT` points and
/// its image drawn over the whole of it, a point a pixel; and each image's
/// number with the stream as it was coded, in the pages' order.
fn document() -> (Document<'static>, Vec<(ObjectId, Stream)>) {
    let mut doc = Document::new();
    let mut images = Vec::new();
    for (kind, polarity) in IMAGES {
        let image = encode_ccitt_g4(&samples(polarity), WIDTH, HEIGHT, kind, polarity).unwrap();
        let id = doc.structure_mut().add(Object::from(image.clone()));
        let mut canvas = Canvas::new();
        canvas.draw_xobject(
            Res::written(id),
            Matrix::new(WIDTH as f32, 0.0, 0.0, HEIGHT as f32, 0.0, 0.0),
        );
        let page = Rect::new(0.0, 0.0, WIDTH as f32, HEIGHT as f32);
        *doc.add_page(page) = canvas.into_writer();
        images.push((id, image));
    }
    (doc, images)
}

/// The document saved in `folder`: the file's path, and each image's number
/// with the stream as it was coded.
fn saved(folder: &Path) -> (PathBuf, Vec<(ObjectId, Stream)>) {
    let (mut doc, images) = document();
    let path = folder.join("pdfs-images-group-4.pdf");
    doc.save(&path).unwrap();
    (path, images)
}

/// Each image, read from the saved file, is the one its page draws, and
/// decodes to the pixels it was given: black where they're black, and white
/// elsewhere in a gray image, nothing in a stencil, whose black is painted
/// in the stencil's color, black by default. With `raster`, each page
/// renders to them, black and white, a pixel a point.
#[test]
fn a_group_4_image_on_a_page_reads_back_from_the_saved_file() {
    let folder = tempfile::tempdir().unwrap();
    let (path, images) = saved(folder.path());
    let pdf = pdfs::open(&path).unwrap();
    let pages = pdf.pages().unwrap();
    assert_eq!(pages.len(), IMAGES.len());
    for (i, ((kind, polarity), (id, _))) in IMAGES.into_iter().zip(&images).enumerate() {
        let page = pages.get(i).unwrap();
        let drawn = page.images().unwrap();
        assert_eq!(drawn.len(), 1, "{kind:?}, {polarity:?}");
        assert_eq!(drawn[0].of, ImageOf::XObject(*id), "{kind:?}, {polarity:?}");

        let rgba = page.decode_image(*id).unwrap();
        assert_eq!((rgba.width(), rgba.height()), (WIDTH, HEIGHT));
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let shown = match (kind, black(x, y)) {
                    (_, true) => [0, 0, 0, 255],
                    (Bilevel::Gray, false) => [255, 255, 255, 255],
                    (_, false) => [0, 0, 0, 0],
                };
                assert_eq!(
                    rgba.pixel(x, y),
                    Some(shown),
                    "{kind:?}, {polarity:?}, at {x}, {y}"
                );
            }
        }

        #[cfg(feature = "raster")]
        {
            let pixmap = page.render_pixmap(&RenderOpts::dpi(72.0)).unwrap();
            assert_eq!((pixmap.width(), pixmap.height()), (WIDTH, HEIGHT));
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let shown = match black(x, y) {
                        true => [0, 0, 0, 255],
                        false => [255, 255, 255, 255],
                    };
                    assert_eq!(
                        pixmap.pixel_rgba8(x, y),
                        Some(shown),
                        "{kind:?}, {polarity:?}, rendered, at {x}, {y}"
                    );
                }
            }
        }
    }
}

/// `qpdf --check` finds the saved file clean, and qpdf, reading it alone,
/// gives each image's dictionary back as it was written and its bytes, not
/// decoded, as they were coded. qpdf has no fax decoder, so what it holds is
/// the file and the streams in it; the pixels are the reader's and the
/// renderer's, above.
#[test]
#[ignore = "needs qpdf: `just test-qpdf`"]
fn qpdf_checks_the_saved_file_clean_and_gives_each_image_back_as_coded() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pdfs-images");
    std::fs::create_dir_all(&folder).unwrap();
    let (path, images) = saved(&folder);
    let qpdf = Qpdf::new(&path);
    if let Err(why) = qpdf.version() {
        panic!("this test needs qpdf ({why}): install it, or name it in PDF_LINT_QPDF");
    }
    let ran = qpdf
        .exec(&["--check".to_string(), path.display().to_string()])
        .expect("qpdf runs");
    let said =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    println!("{}: {said}", path.display());
    assert_eq!(ran.code, Some(0), "{}: {said}", path.display());
    assert!(!said.contains("WARNING"), "{}: {said}", path.display());

    let listing = qpdf.listing().unwrap();
    assert!(listing.warnings.is_empty(), "{:?}", listing.warnings);
    let ids: Vec<ObjectId> = images.iter().map(|(id, _)| *id).collect();
    let mut bytes = Qpdf::new(&path).undecoding().decode(&ids);
    for (id, image) in &images {
        let read = listing.objects[id].as_ref().unwrap();
        let read = &read.as_stream().expect("a stream").dict;
        assert!(same_entries(read, &image.dict), "{id}: {read:?}");
        let coded = bytes.remove(id).unwrap().unwrap();
        assert_eq!(Some(&coded[..]), image.data.bytes(), "{id}");
    }
    std::fs::remove_file(&path).unwrap();
}

/// Whether `read` has `written`'s entries and no others, a dictionary among
/// their values compared so too: qpdf keeps no order of keys.
fn same_entries(read: &Dict, written: &Dict) -> bool {
    read.len() == written.len()
        && (written.iter()).all(|(key, value)| {
            read.get(key)
                .is_some_and(|got| match (got.as_dict(), value.as_dict()) {
                    (Some(got), Some(value)) => same_entries(got, value),
                    _ => got == value,
                })
        })
}

/// Under ISO's rules an image is decoded with the profile of an output intent
/// among the catalog's first [`OUTPUT_INTENTS`](pdfs::pdf_color::OUTPUT_INTENTS)
/// and none after them: a locked profile is an error where it's the last of
/// them, and never asked for where it's past them.
#[test]
fn output_intents_are_looked_through_as_far_as_output_intents() {
    use std::collections::BTreeMap;

    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_objects::{Unreadable, Why, WithStreams, dict};
    use pdfs::pdf_semantics::pages::pages;

    let image = ObjectId::new(4, 0);
    let decode = |before: usize| {
        let mut intents = vec![Object::from(dict! { "S" => Object::name("GTS_PDFA1") }); before];
        intents.push(Object::from(dict! {
            "S" => Object::name("GTS_PDFA1"),
            "DestOutputProfile" => Object::reference(5),
        }));
        let catalog = dict! {
            "Type" => Object::name("Catalog"),
            "Pages" => Object::reference(2),
            "OutputIntents" => intents,
        };
        let objects = BTreeMap::from([
            (
                ObjectId::new(2, 0),
                Object::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![Object::reference(3)],
                    "Count" => 1,
                }),
            ),
            (
                ObjectId::new(3, 0),
                Object::from(
                    dict! { "Type" => Object::name("Page"), "Parent" => Object::reference(2) },
                ),
            ),
            (
                image,
                Object::from(Stream::new(
                    dict! {
                        "Type" => Object::name("XObject"),
                        "Subtype" => Object::name("Image"),
                        "Width" => 1,
                        "Height" => 1,
                        "ColorSpace" => Object::name("DeviceGray"),
                        "BitsPerComponent" => 8,
                    },
                    vec![0x80],
                )),
            ),
            (
                ObjectId::new(5, 0),
                Object::from(Stream::new(dict! { "N" => 1 }, vec![0; 8])),
            ),
        ]);
        let provider = WithStreams::new(&objects, |id, _| {
            if id == image {
                Ok(vec![0x80])
            } else {
                Err(Unreadable::new(id, Why::Locked, "locked"))
            }
        });
        let table = pages(provider, &catalog, Rules::Iso, &mut ()).unwrap();
        let page = table.get(0).unwrap();
        let decoded = pdfs::page::decode_image(
            provider,
            Some(&catalog),
            page,
            image,
            Rules::Iso,
            &mut Budget::default(),
        );
        decoded.map(|rgba| rgba.pixel(0, 0))
    };
    let last = pdfs::pdf_color::OUTPUT_INTENTS;
    assert!(matches!(
        decode(last - 1),
        Err(Error::Unreadable(unreadable)) if unreadable.why == Why::Locked
    ));
    assert_eq!(decode(last).unwrap(), Some([128, 128, 128, 255]));
}

/// An output intent's profile is decoded within what the call's budget
/// allows one stream as it stands, and charged to its memory while the image
/// is decoded with it, given back when the call returns: the image's data is
/// asked for within what the profile leaves. A profile past what the budget
/// has left is gone without, unsaid, and the image decoded without it.
#[test]
fn an_output_intents_profile_is_charged_while_the_image_is_decoded() {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use pdfs::pdf_objects::limits::Bounds;
    use pdfs::pdf_objects::{Unreadable, Why, WithStreams, dict};
    use pdfs::pdf_semantics::pages::pages;

    const PROFILE: usize = 1 << 12;
    let (image, profile) = (ObjectId::new(4, 0), ObjectId::new(5, 0));
    let catalog = dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => Object::reference(2),
        "OutputIntents" => vec![Object::from(dict! {
            "S" => Object::name("GTS_PDFA1"),
            "DestOutputProfile" => Object::reference(5),
        })],
    };
    let objects = BTreeMap::from([
        (
            ObjectId::new(2, 0),
            Object::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![Object::reference(3)],
                "Count" => 1,
            }),
        ),
        (
            ObjectId::new(3, 0),
            Object::from(
                dict! { "Type" => Object::name("Page"), "Parent" => Object::reference(2) },
            ),
        ),
        (
            image,
            Object::from(Stream::new(
                dict! {
                    "Type" => Object::name("XObject"),
                    "Subtype" => Object::name("Image"),
                    "Width" => 1,
                    "Height" => 1,
                    "ColorSpace" => Object::name("DeviceGray"),
                    "BitsPerComponent" => 8,
                },
                vec![0x80],
            )),
        ),
        (
            profile,
            Object::from(Stream::new(dict! { "N" => 1 }, vec![0; PROFILE])),
        ),
    ]);
    // Each stream asked for, and the limit it was asked within.
    let asked = RefCell::new(Vec::new());
    let provider = WithStreams::new(&objects, |id, limit| {
        asked.borrow_mut().push((id, limit));
        match id == image {
            true => Ok(vec![0x80]),
            false if limit < PROFILE => Err(Unreadable::new(id, Why::Limit, "past the limit")),
            false => Ok(vec![0; PROFILE]),
        }
    });
    let table = pages(provider, &catalog, Rules::Iso, &mut ()).unwrap();
    let page = table.get(0).unwrap();
    let decode = |memory: usize| {
        asked.borrow_mut().clear();
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        let decoded = pdfs::page::decode_image(
            provider,
            Some(&catalog),
            page,
            image,
            Rules::Iso,
            &mut budget,
        );
        let pixel = decoded.unwrap().pixel(0, 0);
        let first = asked.borrow().first().copied();
        let most = (asked.borrow().iter())
            .filter(|(id, _)| *id == image)
            .map(|(_, limit)| *limit)
            .max();
        (pixel, first, most, budget.memory_used())
    };
    let memory = 1 << 20;
    let (pixel, first, most, with) = decode(memory);
    assert_eq!(pixel, Some([128, 128, 128, 255]));
    // The profile first, within the memory, which is less than `stream_bytes`.
    assert_eq!(first, Some((profile, memory)));
    assert!(
        most.is_some_and(|most| most <= memory - PROFILE),
        "{most:?}"
    );
    // Past what the budget has left, the profile is gone without.
    let (pixel, first, most, without) = decode(PROFILE - 1);
    assert_eq!(pixel, Some([128, 128, 128, 255]));
    assert_eq!(first, Some((profile, PROFILE - 1)));
    assert!(most.is_some_and(|most| most < PROFILE), "{most:?}");
    // What's left charged is the image's alone, the profile's given back.
    assert_eq!(with, without);
}
