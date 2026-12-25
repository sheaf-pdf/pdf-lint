//! The outlines a font's glyphs are drawn in, kept to be drawn again.

use std::collections::BTreeMap;
use std::sync::Arc;

use pdf_objects::limits::Bounds;
use pdf_objects::object::Stream;
use pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams, dict};

use crate::program::OutlineCache;
use crate::{Font, Fonts, OutlineOutcome, OutlineVerb};

/// Each program the PDFium cases are written with, its descriptor's key and its font's
/// subtype.
const PROGRAMS: [(&[u8], &str, &str); 3] = [
    (
        include_bytes!("../../tests/pdfium/programs/truetype"),
        "FontFile2",
        "TrueType",
    ),
    (
        include_bytes!("../../tests/pdfium/programs/cff"),
        "FontFile3",
        "Type1",
    ),
    (
        include_bytes!("../../tests/pdfium/programs/type1"),
        "FontFile",
        "Type1",
    ),
];

/// A file of a font of each of [`PROGRAMS`], the first object 10, the next 20.
fn file() -> BTreeMap<ObjectId, Object> {
    let mut objects = BTreeMap::new();
    for (n, (program, key, subtype)) in (1..).zip(PROGRAMS) {
        let font = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name(subtype),
            "BaseFont" => Object::name("Probe"),
            "Encoding" => Object::name("WinAnsiEncoding"),
            "FontDescriptor" => Object::reference(n * 10 + 1),
        };
        let descriptor = dict! {
            "Type" => Object::name("FontDescriptor"),
            "Flags" => 32,
            key => Object::reference(n * 10 + 2),
        };
        let program = Stream::new(dict! {}, program.to_vec());
        objects.insert(ObjectId::new(n * 10, 0), Object::from(font));
        objects.insert(ObjectId::new(n * 10 + 1, 0), Object::from(descriptor));
        objects.insert(ObjectId::new(n * 10 + 2, 0), Object::from(program));
    }
    objects
}

fn font(fonts: &Fonts, objects: &BTreeMap<ObjectId, Object>, font: &Object) -> Arc<Font> {
    let streams = WithStreams::new(objects, |id, _| {
        let data = objects.get(&id).and_then(Object::as_stream);
        let data = data
            .and_then(|stream| stream.data.bytes())
            .map(<[u8]>::to_vec);
        data.ok_or_else(|| Unreadable::new(id, Why::Damaged, "no such stream"))
    });
    let read = fonts.get(streams, font, &mut Bounds::DEFAULT.budget());
    read.unwrap().unwrap()
}

fn drawn(font: &Font, code: u8, ppem: Option<f32>) -> Vec<OutlineVerb> {
    let mut verbs = Vec::new();
    let outcome = font.outline_status(code.into(), ppem, &mut verbs);
    assert_eq!(outcome, OutlineOutcome::Drawn);
    assert!(!verbs.is_empty());
    verbs
}

const SIZES: [f32; 4] = [9.0, 12.0, 12.25, 40.0];

/// A glyph that's never hinted is drawn and kept once, whatever sizes it's asked for at,
/// and a TrueType one once a size.
#[test]
fn an_unhinted_glyph_is_kept_once_for_every_size() {
    let objects = file();
    for (n, once) in [(10, false), (20, true), (30, true)] {
        let fonts = Fonts::for_rendering();
        let font = font(&fonts, &objects, &Object::reference(n));
        let plain = drawn(&font, b'A', None);
        assert_eq!(fonts.outlines.held().0, 1);
        for ppem in SIZES {
            let sized = drawn(&font, b'A', Some(ppem));
            assert_eq!(sized, drawn(&font, b'A', Some(ppem)), "drawn again");
            assert!(!once || sized == plain, "{n} at {ppem}");
        }
        let kept = if once { 1 } else { 1 + SIZES.len() };
        assert_eq!(fonts.outlines.held().0, kept, "{n}");
    }
}

/// The fonts a `Fonts` keeps keep their outlines within one bound between them, each its
/// own whatever its glyphs' numbers; a font it doesn't keep, as one written in the
/// resources is, keeps its outlines itself.
#[test]
fn the_fonts_kept_share_one_bound() {
    let objects = file();
    let fonts = Fonts::for_rendering();
    let read = [10, 20, 30].map(|n| font(&fonts, &objects, &Object::reference(n)));
    let each = read.each_ref().map(|font| drawn(font, b'A', None));
    assert_eq!(fonts.outlines.held().0, 3);
    for (font, outline) in read.iter().zip(&each) {
        assert_eq!(&drawn(font, b'A', None), outline, "its own, drawn again");
    }
    let direct = font(&fonts, &objects, &objects[&ObjectId::new(20, 0)]);
    assert_eq!(drawn(&direct, b'A', None), each[1]);
    assert_eq!(fonts.outlines.held().0, 3, "not the direct font's");

    // With room for an outline or two, what's drawn is the same.
    let most = 1 << 9;
    let mut tight = Fonts::for_rendering();
    tight.outlines = Arc::new(OutlineCache::within(most));
    let read = [10, 20, 30].map(|n| font(&tight, &objects, &Object::reference(n)));
    for _ in 0..3 {
        for (font, outline) in read.iter().zip(&each) {
            assert_eq!(&drawn(font, b'A', None), outline);
            assert!(tight.outlines.held().1 <= most);
        }
    }
    assert!(tight.outlines.held().0 < 3, "not all of them fit");
}
