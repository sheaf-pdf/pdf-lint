//! Unit, cap, and hygiene tests for the field's font and the appearances
//! made in it.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;

use pdf_content_streams::{Color, Res};
use pdf_fonts::{Font, Fonts, GlyphBox, Std14};
use pdf_gfx::{BoxBorder, BoxBorderStyle, DefaultAppearance, LayoutFont, Matrix, UnencodableChar};
use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{
    Data, Dict, Object, ObjectId, Resolve, Stream, Streams, Unreadable, Value, Why, WithStreams,
    dict,
};

use super::{
    Appearance, FieldFont, FieldLayoutFont, TextField, Unmade, WidgetLook, text, text::text_under,
    text_for_widget, widget_text,
};
use crate::limits::Caps;
use crate::{Cap, Error, Fault, FieldFlags, Form};

type Objects = BTreeMap<ObjectId, Object>;

/// `objects` with each stream's data, held as bytes, decoded as it is.
fn reading(objects: &Objects) -> impl Resolve<'_> + Streams + Copy + '_ {
    WithStreams::new(objects, move |id: ObjectId, _: usize| {
        match objects.get(&id).map(Object::value) {
            Some(Value::Stream(stream)) => match &stream.data {
                Data::Bytes(bytes) => Ok(bytes.clone()),
                _ => Err(Unreadable::new(id, Why::Detached, "not held")),
            },
            _ => Err(Unreadable::new(
                id,
                Why::Damaged,
                format!("{id} R isn't a stream"),
            )),
        }
    })
}

fn id(n: u32) -> ObjectId {
    ObjectId::new(n, 0)
}

fn std_font(base: &str, encoding: Object) -> Dict {
    dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name(base),
        "Encoding" => encoding,
    }
}

/// Acrobat's `/Helv`: Helvetica's built-in encoding with PDFDocEncoding's
/// punctuation laid over it.
fn differences() -> Object {
    let names = |list: &[&str]| list.iter().map(|&n| Object::name(n)).collect::<Vec<_>>();
    let mut entries = vec![Object::from(128)];
    entries.extend(names(&[
        "bullet",
        "dagger",
        "daggerdbl",
        "ellipsis",
        "emdash",
        "endash",
    ]));
    entries.push(Object::from(141));
    entries.extend(names(&["quotedblleft", "quotedblright"]));
    entries.push(Object::from(160));
    entries.extend(names(&["Euro"]));
    Object::from(dict! { "Type" => Object::name("Encoding"), "Differences" => entries })
}

/// A font that isn't one of the standard 14 and isn't embedded: `/Widths` of
/// 500 for codes 32 to 126 and a descriptor's heights.
fn described(ascent: i64, descent: i64, descriptor: ObjectId) -> (Dict, Dict) {
    let widths: Vec<Object> = (32..=126).map(|_| Object::from(500)).collect();
    let font = dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Foo"),
        "FirstChar" => 32,
        "LastChar" => 126,
        "Widths" => widths,
        "Encoding" => Object::name("WinAnsiEncoding"),
        "FontDescriptor" => descriptor,
    };
    let descriptor = dict! {
        "Type" => Object::name("FontDescriptor"),
        "FontName" => Object::name("Foo"),
        "Flags" => 32,
        "FontBBox" => vec![Object::from(0), Object::from(-200), Object::from(1000), Object::from(800)],
        "ItalicAngle" => 0,
        "Ascent" => ascent,
        "Descent" => descent,
        "CapHeight" => 700,
        "StemV" => 80,
    };
    (font, descriptor)
}

fn find_told(
    fonts: Option<(&Dict, Option<ObjectId>)>,
    name: &[u8],
    objects: &Objects,
    bounds: &Bounds,
) -> (Result<FieldFont, Error>, Vec<(Place, Fault)>) {
    let mut told = Vec::new();
    let found = FieldFont::find(
        reading(objects),
        fonts,
        name,
        &Fonts::default(),
        Rules::Iso,
        &mut bounds.budget(),
        &mut told,
    );
    (found, told)
}

/// The codes `layout` encodes `text` to, character by character, `None` for a
/// character it has none for.
fn codes(layout: &FieldLayoutFont<'_>, text: &str) -> Vec<Option<Vec<u8>>> {
    text.chars()
        .map(|ch| {
            let mut out = Vec::new();
            layout.encode_char(ch, &mut out).then_some(out)
        })
        .collect()
}

/// Each `/Encoding` a `/DR` font of the standard 14 comes in encodes text to
/// its own codes, by glyph name, which pdf-fonts reads back as the same text,
/// each measured by Adobe's metrics for its glyph, but the Euro, whatever its
/// code, by the width it has in the face PDFium draws Helvetica in.
#[test]
fn dr_fonts_encode_by_their_encodings_and_measure_by_adobes_metrics() {
    let text = "é € — “ ”";
    let glyphs = [
        "eacute",
        "space",
        "Euro",
        "space",
        "emdash",
        "space",
        "quotedblleft",
        "space",
        "quotedblright",
    ];
    let fonts = dict! {
        "Helv" => id(1),
        "HeMac" => id(2),
        "HeDif" => id(3),
    };
    let mut objects = Objects::new();
    objects.insert(
        id(1),
        Object::from(std_font("Helvetica", Object::name("WinAnsiEncoding"))),
    );
    objects.insert(
        id(2),
        Object::from(std_font("Helvetica", Object::name("MacRomanEncoding"))),
    );
    objects.insert(id(3), Object::from(std_font("Helvetica", differences())));

    // ISO 32000-2, D.2: each character's code in each encoding, or none.
    let expected: [(&[u8], [Option<u8>; 9]); 3] = [
        (
            b"Helv",
            [
                Some(0xE9),
                Some(32),
                Some(0x80),
                Some(32),
                Some(0x97),
                Some(32),
                Some(0x93),
                Some(32),
                Some(0x94),
            ],
        ),
        (
            b"HeMac",
            [
                Some(0x8E),
                Some(32),
                None,
                Some(32),
                Some(0xD1),
                Some(32),
                Some(0xD2),
                Some(32),
                Some(0xD3),
            ],
        ),
        // The built-in encoding has no `é`; `/Differences` gives the rest
        // codes of their own, the lowest of which is taken.
        (
            b"HeDif",
            [
                None,
                Some(32),
                Some(0xA0),
                Some(32),
                Some(0x84),
                Some(32),
                Some(0x8D),
                Some(32),
                Some(0x8E),
            ],
        ),
    ];
    for (name, want) in expected {
        let (found, told) = find_told(Some((&fonts, None)), name, &objects, &Bounds::DEFAULT);
        let font = found.unwrap();
        assert!(told.is_empty(), "{told:?}");
        assert!(!font.is_fallback());
        let layout = font.layout();
        let got = codes(&layout, text);
        let want: Vec<Option<Vec<u8>>> = want.iter().map(|c| c.map(|c| vec![c])).collect();
        assert_eq!(got, want, "{}", String::from_utf8_lossy(name));
        for ((code, ch), glyph) in got.iter().zip(text.chars()).zip(glyphs) {
            let Some(code) = code else {
                assert_eq!(layout.char_advance(ch), None);
                continue;
            };
            assert_eq!(
                font.font().text(code).as_deref(),
                Some(ch.to_string().as_str())
            );
            let width = Std14::Helvetica.glyph_width(glyph).unwrap();
            let laid_out = if ch == '€' { 667.0 } else { width };
            assert_eq!(layout.char_advance(ch), Some(laid_out), "{glyph}");
            assert_eq!(font.font().width(u32::from(code[0])), width);
        }
    }
    // The bullet: WinAnsiEncoding's own code for it, not the first it has no
    // other use for; the others' only one.
    for (name, code) in [(b"Helv", 0x95), (b"HeMac", 0xA5), (b"HeDif", 0x80)] as [(&[u8], u8); 3] {
        let (found, _) = find_told(Some((&fonts, None)), name, &objects, &Bounds::DEFAULT);
        assert_eq!(codes(&found.unwrap().layout(), "•"), [Some(vec![code])]);
    }
    assert_eq!(Std14::Helvetica.glyph_width("emdash"), Some(1000.0));
    assert_eq!(Std14::Helvetica.glyph_width("quotedblleft"), Some(333.0));
}

/// A field's value with a space is drawn in a Type 0 font over an Adobe CMap
/// whose one-byte space is its collection's half-width one.
#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_space_is_drawn_over_the_predefined_cmaps() {
    for (cmap, ordering, codes) in [
        ("90ms-RKSJ-H", "Japan1", &b"\x88\xEA \x88\xEA"[..]),
        ("GBK-EUC-H", "GB1", b"\xD2\xBB \xD2\xBB"),
        ("ETen-B5-H", "CNS1", b"\xA4\x40 \xA4\x40"),
        ("UniJIS-UTF16-H", "Japan1", b"\x4E\0\0 \x4E\0"),
    ] {
        let type0 = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type0"),
            "BaseFont" => Object::name("Test"),
            "Encoding" => Object::name(cmap),
            "DescendantFonts" => vec![Object::from(dict! {
                "Type" => Object::name("Font"),
                "Subtype" => Object::name("CIDFontType0"),
                "BaseFont" => Object::name("Test"),
                "CIDSystemInfo" => dict! {
                    "Registry" => Object::text("Adobe"),
                    "Ordering" => Object::text(ordering),
                    "Supplement" => 2,
                },
            })],
        };
        let mut objects = Objects::new();
        objects.insert(id(1), Object::from(type0));
        let fonts = dict! { "Asia" => id(1) };
        let (found, _) = find_told(Some((&fonts, None)), b"Asia", &objects, &Bounds::DEFAULT);
        let font = found.unwrap();
        let ap = text(
            &TextField::new("\u{4E00} \u{4E00}"),
            &bare(100.0, 20.0),
            &DefaultAppearance::new("Asia", 10.0, None),
            font.res().unwrap(),
            &font.layout(),
            &mut Budget::default(),
        )
        .unwrap();
        let drawn: Vec<_> = shows(&ap.content).into_iter().map(|show| show.2).collect();
        assert_eq!(drawn, [codes], "{cmap}");
    }
}

/// A font that isn't standard and isn't embedded is measured by its
/// `/Widths` and its descriptor's heights.
#[test]
fn a_described_font_measures_by_its_widths_and_descriptor() {
    let (font, descriptor) = described(800, -200, id(2));
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(font));
    objects.insert(id(2), Object::from(descriptor));
    let fonts = dict! { "Desc" => id(1) };
    let (found, told) = find_told(Some((&fonts, None)), b"Desc", &objects, &Bounds::DEFAULT);
    let font = found.unwrap();
    assert!(told.is_empty(), "{told:?}");
    let layout = font.layout();
    let metrics = layout.font_metrics();
    assert_eq!((metrics.ascent, metrics.descent), (800.0, -200.0));
    for ch in ['A', 'g', ' ', '~'] {
        assert_eq!(layout.char_advance(ch), Some(500.0));
    }
    assert_eq!(codes(&layout, "Ag"), [Some(vec![b'A']), Some(vec![b'g'])]);
    // Past `/LastChar`, the code has no width given.
    assert_eq!(codes(&layout, "é"), [Some(vec![0xE9])]);
    assert_eq!(layout.char_advance('é'), Some(0.0));
}

/// A `/DA` font the default resources lack falls back by its name to a
/// standard 14 font, in the face its name says, and that is told.
#[test]
fn a_missing_font_falls_back_by_name_and_keeps_its_style() {
    let cases: &[(&str, Std14)] = &[
        // Names pdf-fonts knows.
        ("Helvetica", Std14::Helvetica),
        ("Arial", Std14::Helvetica),
        ("ArialMT", Std14::Helvetica),
        ("Arial,Bold", Std14::HelveticaBold),
        ("Times-Italic", Std14::TimesItalic),
        ("TimesNewRomanPSMT", Std14::TimesRoman),
        ("Courier", Std14::Courier),
        ("CourierNew,Bold", Std14::CourierBold),
        ("ZapfDingbats", Std14::ZapfDingbats),
        ("ABCDEF+Helvetica-Oblique", Std14::HelveticaOblique),
        // The abbreviations forms give, as written.
        ("Helv", Std14::Helvetica),
        ("HeBo", Std14::HelveticaBold),
        ("HeOb", Std14::HelveticaOblique),
        ("HeBO", Std14::HelveticaBoldOblique),
        ("Cour", Std14::Courier),
        ("CoBo", Std14::CourierBold),
        ("CoOb", Std14::CourierOblique),
        ("CoBO", Std14::CourierBoldOblique),
        ("TiRo", Std14::TimesRoman),
        ("TiBo", Std14::TimesBold),
        ("TiIt", Std14::TimesItalic),
        ("TiBI", Std14::TimesBoldItalic),
        ("Symb", Std14::Symbol),
        ("ZaDb", Std14::ZapfDingbats),
        // The family by the name's start, the face by its words.
        ("Times", Std14::TimesRoman),
        ("TimesLTStd-BoldItalic", Std14::TimesBoldItalic),
        ("Cour-Oblique", Std14::CourierOblique),
        ("courierstd-bold", Std14::CourierBold),
        ("HelveticaLTStd-Bold", Std14::HelveticaBold),
        ("HelveticaLTStd-Roman", Std14::Helvetica),
        ("helv", Std14::Helvetica),
        ("HEBO", Std14::Helvetica),
        ("ABCDEF+TimesLTStd-Roman", Std14::TimesRoman),
        ("Foo-BoldOblique", Std14::HelveticaBoldOblique),
        ("OCRAStd", Std14::Helvetica),
        ("", Std14::Helvetica),
    ];
    let objects = Objects::new();
    let dr_fonts = dict! { "Other" => id(9) };
    for &(name, face) in cases {
        for fonts in [None, Some((&dr_fonts, Some(id(4))))] {
            let (found, told) = find_told(fonts, name.as_bytes(), &objects, &Bounds::DEFAULT);
            let font = found.unwrap();
            assert!(font.is_fallback(), "{name}");
            // The dictionary it will be written as names the face.
            assert_eq!(font.res(), Res::dict(face.dict()).ok(), "{name}");
            let place = Place::new(fonts.and_then(|(_, id)| id), None);
            assert_eq!(told, [(place, Fault::FontNotInResources)], "{name}");
            assert_eq!(
                font.layout().font_metrics(),
                FieldFont::standard(face).layout().font_metrics()
            );
        }
    }
    // Each fallback reads as the dictionary it will be written as: the same
    // codes' text and widths as that dictionary read on its own.
    for face in Std14::ALL {
        let fallback = FieldFont::standard(face);
        let written = face.dict();
        let mut budget = pdf_objects::limits::Budget::default();
        let read = Font::read(
            reading(&objects),
            &written,
            Rules::Pdfium,
            &mut budget,
            &mut (),
        )
        .unwrap();
        for code in 0..=255 {
            let (ours, theirs) = (fallback.font(), &read);
            assert_eq!(
                ours.code_text(code),
                theirs.code_text(code),
                "{face:?} {code}"
            );
            assert_eq!(ours.width(code), theirs.width(code), "{face:?} {code}");
        }
    }
}

/// An entry that isn't a font dictionary, or a reference to nothing, is a
/// font the resources lack.
#[test]
fn an_entry_that_isnt_a_font_dictionary_falls_back() {
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(3));
    let fonts = dict! { "Num" => 3, "Ref" => id(1), "Gone" => id(2), "Null" => Object::null() };
    for name in [&b"Num"[..], b"Ref", b"Gone", b"Null"] {
        let (found, told) = find_told(
            Some((&fonts, Some(id(7)))),
            name,
            &objects,
            &Bounds::DEFAULT,
        );
        assert!(found.unwrap().is_fallback());
        assert_eq!(
            told,
            [(Place::new(Some(id(7)), None), Fault::FontNotInResources)]
        );
    }
}

/// The resource an appearance names its font by: the object, for a font held
/// by reference; the dictionary, for a direct one that holds no reference and
/// for a fallback; none for a direct one that holds a reference.
#[test]
fn res_names_what_can_be_written() {
    let (described, descriptor) = described(800, -200, id(2));
    let direct = std_font("Courier", Object::name("WinAnsiEncoding"));
    let mut objects = Objects::new();
    objects.insert(
        id(1),
        Object::from(std_font("Helvetica", Object::name("WinAnsiEncoding"))),
    );
    objects.insert(id(2), Object::from(descriptor));
    // A direct font's descriptor, by reference two levels in.
    let mut deep = direct.clone();
    deep.push(
        "Encoding",
        dict! { "Differences" => vec![Object::from(65), Object::from(id(1))] },
    );
    let fonts = dict! {
        "Ind" => id(1),
        "Direct" => direct.clone(),
        "DirectRef" => described,
        "Deep" => deep,
    };
    let find = |name: &[u8]| {
        FieldFont::find(
            reading(&objects),
            Some((&fonts, None)),
            name,
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap()
    };
    assert_eq!(find(b"Ind").res(), Some(Res::written(id(1))));
    assert_eq!(find(b"Direct").res(), Some(Res::dict(direct).unwrap()));
    assert_eq!(find(b"DirectRef").res(), None);
    assert_eq!(find(b"Deep").res(), None);
    // What no resource names is lent as the resources hold it, for the caller
    // to write; what a resource names isn't.
    assert_eq!(
        find(b"DirectRef").direct(),
        fonts.get("DirectRef").unwrap().as_dict()
    );
    assert_eq!(find(b"Deep").direct(), fonts.get("Deep").unwrap().as_dict());
    for named in [&b"Ind"[..], b"Direct", b"Missing"] {
        assert_eq!(find(named).direct(), None);
    }
    assert_eq!(FieldFont::standard(Std14::Symbol).direct(), None);
    assert!(!find(b"DirectRef").is_fallback());
    assert_eq!(
        find(b"Missing").res(),
        Some(Res::dict(Std14::Helvetica.dict()).unwrap())
    );
    assert_eq!(
        FieldFont::standard(Std14::Symbol).res(),
        Some(Res::dict(Std14::Symbol.dict()).unwrap())
    );
}

/// A font found from the catalog is the one the form, read whole, finds: the
/// same default resources' fonts, with the font dictionary's own number where
/// it is indirect, whether the form, its resources, and their fonts are held
/// directly or by reference; the fallback where the catalog has no form, or
/// the form no fonts, and a wrong type on the way told.
#[test]
fn find_in_catalog_is_the_forms_font_without_its_tree() {
    let (described, descriptor) = described(800, -200, id(2));
    let helv = std_font("Helvetica", differences());
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(helv));
    objects.insert(id(2), Object::from(descriptor));
    let fonts = dict! { "Ind" => id(1), "DirectRef" => described };
    objects.insert(id(3), Object::from(fonts.clone()));
    objects.insert(id(4), Object::from(dict! { "Font" => id(3) }));
    objects.insert(
        id(5),
        // A field tree that can't be read whole is never reached.
        Object::from(dict! { "DR" => id(4), "Fields" => id(5) }),
    );
    objects.insert(id(6), Object::from(id(3)));
    let catalogs = [
        dict! { "AcroForm" => dict! { "DR" => dict! { "Font" => fonts.clone() } } },
        dict! { "AcroForm" => id(5) },
        dict! { "AcroForm" => dict! { "DR" => dict! { "Font" => id(6) } } },
    ];
    for catalog in &catalogs {
        let form = Form::read(&objects, catalog, Rules::Pdfium, &mut Budget::default())
            .unwrap()
            .unwrap();
        for name in [&b"Ind"[..], b"DirectRef", b"Missing"] {
            let (mut told, mut form_told) = (Vec::new(), Vec::new());
            let found = FieldFont::find_in_catalog(
                reading(&objects),
                catalog,
                name,
                &Fonts::default(),
                Rules::Iso,
                &mut Budget::default(),
                &mut told,
            )
            .unwrap();
            let forms = form
                .field_font(
                    reading(&objects),
                    name,
                    &Fonts::default(),
                    Rules::Iso,
                    &mut Budget::default(),
                    &mut form_told,
                )
                .unwrap();
            assert_eq!(format!("{found:?}"), format!("{forms:?}"));
            assert_eq!((found.res(), found.direct()), (forms.res(), forms.direct()));
            assert_eq!(told, form_told);
            assert_eq!(found.is_fallback(), name == b"Missing");
        }
    }

    // No form, no resources, no fonts, or one of them of another type: the
    // fallback, and the wrong type told once.
    let none = [
        (dict! {}, None),
        (dict! { "AcroForm" => dict! {} }, None),
        (dict! { "AcroForm" => dict! { "DR" => dict! {} } }, None),
        (dict! { "AcroForm" => 1 }, Some("AcroForm")),
        (dict! { "AcroForm" => dict! { "DR" => 1 } }, Some("DR")),
        (
            dict! { "AcroForm" => dict! { "DR" => dict! { "Font" => 1 } } },
            Some("Font"),
        ),
        (dict! { "AcroForm" => id(9) }, None),
    ];
    for (catalog, wrong) in &none {
        let mut told: Vec<(Place, Fault)> = Vec::new();
        let found = FieldFont::find_in_catalog(
            reading(&objects),
            catalog,
            b"Helv",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut told,
        )
        .unwrap();
        assert!(found.is_fallback());
        let wrongs: Vec<&str> = (told.iter())
            .filter_map(|(_, fault)| match fault {
                Fault::WrongType { key } => Some(*key),
                _ => None,
            })
            .collect();
        assert_eq!(wrongs, wrong.iter().copied().collect::<Vec<_>>());
        assert!(matches!(told.last(), Some((_, Fault::FontNotInResources))));
        let quiet = FieldFont::find_in_catalog(
            reading(&objects),
            catalog,
            b"Helv",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        assert_eq!(format!("{quiet:?}"), format!("{found:?}"));
    }
}

/// What a font's streams decompress to is charged to the call's budget, and
/// past what's left of its memory the font isn't read; a stream that can't be
/// read for the caller's reason is that error.
#[test]
fn a_font_past_the_budget_is_refused() {
    let cmap =
        b"1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <0042> endbfchar"
            .to_vec();
    let mut font = std_font("Helvetica", Object::name("WinAnsiEncoding"));
    font.push("ToUnicode", id(2));
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(font));
    objects.insert(
        id(2),
        Object::from(pdf_objects::Stream::new(Dict::new(), cmap.clone())),
    );
    let fonts = dict! { "F" => id(1) };

    let bounds = Bounds::DEFAULT.with_memory(cmap.len() - 1);
    let (found, _) = find_told(Some((&fonts, None)), b"F", &objects, &bounds);
    assert!(matches!(
        found.unwrap_err(),
        Error::Budget(BudgetExhausted::Memory { .. })
    ));
    let bounds = Bounds::DEFAULT.with_memory(cmap.len());
    let (found, _) = find_told(Some((&fonts, None)), b"F", &objects, &bounds);
    let font = found.unwrap();
    assert_eq!(font.font().cost(), cmap.len());
    // The `/ToUnicode` gives `A` the text `B`.
    assert_eq!(codes(&font.layout(), "B"), [Some(vec![b'A'])]);

    let locked = WithStreams::new(&objects, |id: ObjectId, _: usize| {
        Err::<Vec<u8>, _>(Unreadable::new(id, Why::Locked, "locked"))
    });
    let err = FieldFont::find(
        locked,
        Some((&fonts, None)),
        b"F",
        &Fonts::default(),
        Rules::Iso,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Unreadable(u) if u.why == Why::Locked));
}

/// The heights of the face PDFium draws each standard 14 font in, where the
/// file embeds none and no descriptor gives them; a descriptor's where it
/// does.
#[test]
fn standard_fonts_take_the_heights_pdfium_draws_them_with() {
    let heights: [(Std14, f32, f32); 14] = [
        (Std14::Courier, 803.0, -248.0),
        (Std14::CourierBold, 811.0, -248.0),
        (Std14::CourierOblique, 803.0, -248.0),
        (Std14::CourierBoldOblique, 811.0, -248.0),
        (Std14::Helvetica, 945.0, -224.0),
        (Std14::HelveticaBold, 962.0, -227.0),
        (Std14::HelveticaOblique, 951.0, -224.0),
        (Std14::HelveticaBoldOblique, 962.0, -227.0),
        (Std14::TimesRoman, 878.0, -249.0),
        (Std14::TimesBold, 889.0, -249.0),
        (Std14::TimesItalic, 868.0, -249.0),
        (Std14::TimesBoldItalic, 869.0, -249.0),
        (Std14::Symbol, 1010.0, -293.0),
        (Std14::ZapfDingbats, 826.0, -163.0),
    ];
    for (face, ascent, descent) in heights {
        let standard = FieldFont::standard(face);
        let metrics = standard.layout().font_metrics();
        assert_eq!(
            (metrics.ascent, metrics.descent),
            (ascent, descent),
            "{face:?}"
        );
        // No box: the face is the viewer's.
        assert_eq!(metrics.bbox, None);
        // The font as read keeps Adobe's metrics; only the layout's differ.
        assert_eq!(standard.font().metrics(), face.metrics());

        // The same font in the default resources.
        let fonts = dict! { "F" => Object::from(face.dict()) };
        let found = FieldFont::find(
            reading(&Objects::new()),
            Some((&fonts, None)),
            b"F",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        assert_eq!(found.layout().font_metrics(), metrics, "{face:?}");
    }

    // A descriptor with a box and heights gives them; one without a box
    // leaves PDFium its face's, as does one whose heights are both 0.
    let descriptor = |bbox: bool, ascent: i64, descent: i64| {
        let mut d = dict! { "Type" => Object::name("FontDescriptor"), "Ascent" => ascent, "Descent" => descent };
        if bbox {
            d.push(
                "FontBBox",
                vec![
                    Object::from(-100),
                    Object::from(-300),
                    Object::from(1000),
                    Object::from(900),
                ],
            );
        }
        d
    };
    for (desc, want) in [
        (descriptor(true, 700, -300), (700.0, -300.0)),
        (descriptor(false, 700, -300), (878.0, -249.0)),
        (descriptor(true, 0, 0), (878.0, -249.0)),
    ] {
        let mut font = std_font("Times-Roman", Object::name("WinAnsiEncoding"));
        font.push("FontDescriptor", desc);
        let fonts = dict! { "F" => Object::from(font) };
        let found = FieldFont::find(
            reading(&Objects::new()),
            Some((&fonts, None)),
            b"F",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        let metrics = found.layout().font_metrics();
        assert_eq!((metrics.ascent, metrics.descent), want);
    }

    // A `/BaseFont` written by reference names the face all the same.
    let mut objects = Objects::new();
    objects.insert(id(1), Object::name("Courier-Bold"));
    let mut font = std_font("Courier-Bold", Object::name("WinAnsiEncoding"));
    font.set("BaseFont", id(1));
    let fonts = dict! { "F" => Object::from(font) };
    let found = FieldFont::find(
        reading(&objects),
        Some((&fonts, None)),
        b"F",
        &Fonts::default(),
        Rules::Iso,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    let metrics = found.layout().font_metrics();
    assert_eq!((metrics.ascent, metrics.descent), (811.0, -248.0));

    // A Type 3 font draws in no face, whatever its name.
    let type3 = dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("Type3"),
        "BaseFont" => Object::name("Helvetica"),
        "FontMatrix" => vec![
            Object::from(0.001),
            Object::from(0),
            Object::from(0),
            Object::from(0.001),
            Object::from(0),
            Object::from(0),
        ],
        "CharProcs" => Dict::new(),
        "Encoding" => dict! { "Differences" => vec![Object::from(32), Object::name("space")] },
        "FirstChar" => 32,
        "LastChar" => 32,
        "Widths" => vec![Object::from(250)],
    };
    let fonts = dict! { "F" => Object::from(type3) };
    let found = FieldFont::find(
        reading(&Objects::new()),
        Some((&fonts, None)),
        b"F",
        &Fonts::default(),
        Rules::Iso,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    assert!(found.font().approx().heights);
    assert_eq!(found.layout().font_metrics(), found.font().metrics());
    assert_ne!(found.layout().font_metrics().ascent, 945.0);

    // A font that isn't standard keeps what pdf-fonts reads.
    let fonts = dict! { "F" => Object::from(std_font("Foo", Object::name("WinAnsiEncoding"))) };
    let found = FieldFont::find(
        reading(&Objects::new()),
        Some((&fonts, None)),
        b"F",
        &Fonts::default(),
        Rules::Iso,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    assert_eq!(found.layout().font_metrics(), found.font().metrics());
}

/// The form's own default resources, through `Form::field_font`.
#[test]
fn a_forms_field_font_is_found_in_its_default_resources() {
    let mut objects = Objects::new();
    objects.insert(
        id(1),
        Object::from(std_font("Courier", Object::name("WinAnsiEncoding"))),
    );
    let catalog = dict! {
        "AcroForm" => dict! {
            "Fields" => Vec::<Object>::new(),
            "DR" => dict! { "Font" => dict! { "Cour" => id(1) } },
        },
    };
    let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default())
        .unwrap()
        .unwrap();
    let mut told: Vec<(Place, Fault)> = Vec::new();
    let found = form
        .field_font(
            reading(&objects),
            b"Cour",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut told,
        )
        .unwrap();
    assert_eq!(found.res(), Some(Res::written(id(1))));
    assert_eq!(found.layout().char_advance('i'), Some(600.0));
    assert!(told.is_empty());
    let missing = form
        .field_font(
            reading(&objects),
            b"TiRo",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut told,
        )
        .unwrap();
    assert_eq!(
        missing.res(),
        Some(Res::dict(Std14::TimesRoman.dict()).unwrap())
    );
    assert_eq!(told, [(Place::new(None, None), Fault::FontNotInResources)]);
}

/// A sink that wants no faults, and panics if told one.
struct Unwanted;

impl pdf_objects::fault::Sink<Fault> for Unwanted {
    fn fault(&mut self, _: Place, fault: Fault) {
        panic!("told {fault:?} though it wants none");
    }

    fn wants(&self) -> bool {
        false
    }
}

/// The font read is the same whatever the sink, and a sink that wants none
/// is told none; a `Vec` is told the font's departures, placed in the font's
/// object.
#[test]
fn the_same_font_whatever_the_sink() {
    let mut objects = Objects::new();
    // Not standard, and no `/Widths`.
    objects.insert(
        id(1),
        Object::from(std_font("Foo", Object::name("WinAnsiEncoding"))),
    );
    let (described, descriptor) = described(800, -200, id(3));
    objects.insert(id(2), Object::from(described));
    objects.insert(id(3), Object::from(descriptor));
    let fonts = dict! {
        "Bare" => id(1),
        "Desc" => id(2),
        "Std" => Object::from(Std14::TimesBold.dict()),
    };
    let text = "Hello é € — “ ” 中";
    for name in [&b"Bare"[..], b"Desc", b"Std", b"HeBo"] {
        let quiet = FieldFont::find(
            reading(&objects),
            Some((&fonts, Some(id(9)))),
            name,
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        let unwanted = FieldFont::find(
            reading(&objects),
            Some((&fonts, Some(id(9)))),
            name,
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut Unwanted,
        )
        .unwrap();
        assert_eq!(format!("{unwanted:?}"), format!("{quiet:?}"));
        let (told, faults) = find_told(
            Some((&fonts, Some(id(9)))),
            name,
            &objects,
            &Bounds::DEFAULT,
        );
        let told = told.unwrap();
        assert_eq!(format!("{quiet:?}"), format!("{told:?}"));
        assert_eq!(quiet.res(), told.res());
        assert_eq!(quiet.is_fallback(), told.is_fallback());
        let (quiet, told) = (quiet.layout(), told.layout());
        assert_eq!(quiet.font_metrics(), told.font_metrics());
        assert_eq!(codes(&quiet, text), codes(&told, text));
        for ch in text.chars() {
            assert_eq!(quiet.char_advance(ch), told.char_advance(ch));
        }
        match name {
            b"Bare" => assert_eq!(
                faults,
                [(
                    Place::new(Some(id(1)), None),
                    Fault::Font(pdf_fonts::Fault::NoWidths)
                )]
            ),
            b"HeBo" => assert_eq!(
                faults,
                [(Place::new(Some(id(9)), None), Fault::FontNotInResources)]
            ),
            _ => assert!(faults.is_empty(), "{faults:?}"),
        }
    }
}

/// `Debug` of a font, its layout, and what's told gives the font's name
/// and the name a `/DA` string gave, of 2,000 bytes, never whole (the
/// crate's bound, `hygiene`).
#[test]
fn debug_gives_a_name_bounded() {
    let long = crate::hygiene::long();
    let (base, name, bold) = (
        format!("B{long}"),
        format!("N{long}"),
        format!("{long}Bold"),
    );
    let mut objects = Objects::new();
    objects.insert(
        id(1),
        Object::from(std_font(&base, Object::name("WinAnsiEncoding"))),
    );
    let fonts = dict! { name.as_str() => id(1) };
    let (found, mut told) = find_told(
        Some((&fonts, None)),
        name.as_bytes(),
        &objects,
        &Bounds::DEFAULT,
    );
    let found = found.unwrap();
    let (fallback, more) = find_told(
        Some((&fonts, None)),
        bold.as_bytes(),
        &objects,
        &Bounds::DEFAULT,
    );
    let fallback = fallback.unwrap();
    told.extend(more);
    let fallback_shown = format!("{fallback:?}");
    for (what, shown) in [
        ("FieldFont", format!("{found:?}")),
        ("FieldLayoutFont", format!("{:?}", found.layout())),
        ("FieldFont, a fallback", fallback_shown.clone()),
        (
            "FieldLayoutFont, a fallback",
            format!("{:?}", fallback.layout()),
        ),
        ("Faults", format!("{told:?}")),
    ] {
        crate::hygiene::bounded(what, &shown);
    }
    for (_, fault) in &told {
        crate::hygiene::bounded("Fault's message", &fault.to_string());
    }
    assert!(
        fallback_shown.contains("fallback: true"),
        "{fallback_shown}"
    );

    // The variants this module and the makers tell, each as it reads.
    let said = |fault: Fault| (format!("{fault:?}"), fault.to_string());
    assert_eq!(
        said(Fault::DefaultAppearance(
            pdf_gfx::Fault::DefaultAppearanceNoFont
        )),
        (
            "DefaultAppearance(DefaultAppearanceNoFont)".into(),
            "a default appearance string names no font".into()
        )
    );
    // A `/DA` departure is a sentence, with no Rust syntax in it.
    let mut told = Vec::new();
    let budget = Budget::default();
    let _ = DefaultAppearance::parse_with(b"Tc 9 Tr 0 g", &mut budget.clone(), &mut told);
    let _ = DefaultAppearance::parse_with(b"(open", &mut budget.clone(), &mut told);
    let said: Vec<String> = told
        .into_iter()
        .map(|(_, fault)| Fault::DefaultAppearance(fault).to_string())
        .collect();
    assert_eq!(
        said[..3],
        [
            "a default appearance string's Tc at byte 0 lacks an operand it needs",
            "a default appearance string's Tr at byte 5 gives no text rendering mode",
            "a default appearance string names no font",
        ]
    );
    assert_eq!(said.len(), 4);
    assert!(
        said[3].starts_with("a default appearance string can't be read: "),
        "{}",
        said[3]
    );
    assert!(said.iter().all(|s| !s.contains(['{', '}'])), "{said:?}");
    let said = |fault: Fault| (format!("{fault:?}"), fault.to_string());
    assert_eq!(
        said(Fault::MissingDefaultAppearance),
        (
            "MissingDefaultAppearance".into(),
            "a text field has no default appearance with a font".into()
        )
    );
    assert_eq!(
        said(Fault::FontNotInResources),
        (
            "FontNotInResources".into(),
            "the default resources have no font by the name /DA gives".into()
        )
    );
    assert_eq!(
        said(Fault::from(pdf_fonts::Fault::NoWidths)),
        (
            "Font(NoWidths)".into(),
            "a simple font with no /Widths".into()
        )
    );
    assert_eq!(
        Error::Limit(Cap::CombCells).to_string(),
        "exceeded cap on cells of a comb field"
    );
}

/// The README's second example is this module's, which its doctest runs.
#[test]
fn the_readmes_appearance_example_is_the_modules() {
    let readme = include_str!("../../README.md");
    let block = |text: &'static str, fence: &str, nth: usize| {
        let mut blocks = text.split(fence).skip(1);
        let (code, _) = blocks.nth(nth).unwrap().split_once("\n```").unwrap();
        code.to_string()
    };
    let module: String = include_str!("mod.rs")
        .lines()
        .take_while(|l| l.starts_with("//!"))
        .map(|l| l.strip_prefix("//! ").unwrap_or(&l[3..]))
        .collect::<Vec<_>>()
        .join("\n");
    // Leaked to give the helper one lifetime for both texts.
    let module: &'static str = module.leak();
    assert_eq!(block(readme, "```rust\n", 1), block(module, "```\n", 0));
}

#[test]
fn field_fonts_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<FieldFont>();
    check::<FieldLayoutFont<'static>>();
    check::<Font>();
}

/// A box of `width` by `height` with no border.
fn bare(width: f32, height: f32) -> WidgetLook<'static> {
    let mut look = WidgetLook::new(width, height);
    look.border = BoxBorder::solid(0.0);
    look
}

fn helvetica() -> FieldFont {
    FieldFont::standard(Std14::Helvetica)
}

/// `field` made in Helvetica in a 100 by 20 box with no border, at 10
/// points in black.
fn made(field: &TextField<'_>) -> Result<Appearance, Unmade> {
    let font = helvetica();
    text(
        field,
        &bare(100.0, 20.0),
        &DefaultAppearance::new("Helv", 10.0, Some(Color::Gray(0.0))),
        font.res().unwrap(),
        &font.layout(),
        &mut Budget::default(),
    )
}

/// The strings an appearance's content shows, each `(...)` as written.
fn strings(content: &[u8]) -> Vec<&[u8]> {
    let mut found = Vec::new();
    let mut rest = content;
    while let Some(open) = rest.iter().position(|&b| b == b'(') {
        let close = open + rest[open..].iter().position(|&b| b == b')').unwrap();
        found.push(&rest[open + 1..close]);
        rest = &rest[close + 1..];
    }
    found
}

/// A character the font has no code for is refused at its byte offset in
/// the text the caller gave, whatever was dropped before the layout saw
/// it: a single line's line breaks, a comb field's characters past its
/// cells. A multiline field keeps its line breaks.
#[test]
fn unencodable_is_told_at_its_offset_in_the_callers_text() {
    let refused = |field: &TextField<'_>| match made(field) {
        Err(Unmade::Unencodable(c)) => Some((c.at, c.character)),
        Ok(_) => None,
        Err(other) => panic!("{other:?}"),
    };
    let line = "ab\r\ncd\n中";
    assert_eq!(
        refused(&TextField::new(line)),
        Some((line.find('中').unwrap(), '中'))
    );
    let mut multiline = TextField::new("\n\r中");
    multiline.flags = FieldFlags::MULTILINE;
    assert_eq!(refused(&multiline), Some((2, '中')));

    let mut comb = TextField::new("1\r\n中");
    comb.flags = FieldFlags::COMB;
    comb.max_len = Some(5);
    assert_eq!(refused(&comb), Some((3, '中')));
    // Past the cells: cut before it's drawn, so not refused.
    comb.text = "12\r\n34567中";
    let ap = made(&comb).unwrap();
    assert!(ap.overflowed);
    assert!(strings(&ap.content).iter().all(|s| s.len() == 1));
    assert_eq!(strings(&ap.content).len(), 5);
    comb.text = "12345";
    assert!(!made(&comb).unwrap().overflowed);

    // The error says the same in each form.
    let err = made(&TextField::new("a€中")).unwrap_err();
    assert_eq!(
        err,
        Unmade::Unencodable(UnencodableChar {
            at: 4,
            character: '中'
        })
    );
    assert_eq!(
        err.to_string(),
        "the font has no code for '中', at byte 4 of the text"
    );
}

/// A password field draws `*` for each character, so its value reaches
/// neither the font, the content, an error, nor any `Debug`.
#[test]
fn a_passwords_value_reaches_nothing() {
    let value = "hunter2中\u{1F600}";
    let mut field = TextField::new(value);
    field.flags = FieldFlags::PASSWORD;
    // The font has no code for two of its characters, and isn't asked.
    let ap = made(&field).unwrap();
    let shown = strings(&ap.content);
    assert_eq!(shown, [&b"*********"[..]]);
    assert!(!ap.content.windows(4).any(|w| w == b"hunt"));
    for hidden in [
        format!("{ap:?}"),
        format!("{field:?}"),
        format!("{:?}", made(&field)),
    ] {
        assert!(!hidden.contains("hunter"), "{hidden}");
    }

    // In a font with no `*`, `*` is refused, at the text's start, whatever
    // came before it.
    let dingbats = FieldFont::standard(Std14::ZapfDingbats);
    let mut after_a_break = field;
    after_a_break.text = "\r\nhunter2";
    let err = text(
        &after_a_break,
        &bare(100.0, 20.0),
        &DefaultAppearance::new("ZaDb", 10.0, None),
        dingbats.res().unwrap(),
        &dingbats.layout(),
        &mut Budget::default(),
    )
    .unwrap_err();
    assert_eq!(
        err,
        Unmade::Unencodable(UnencodableChar {
            at: 0,
            character: '*'
        })
    );
    assert!(!format!("{err:?} {err}").contains("hunter"));

    // A multiline password keeps its lines, each character starred.
    field.flags = FieldFlags::PASSWORD | FieldFlags::MULTILINE;
    field.text = "ab\ncd";
    let ap = made(&field).unwrap();
    assert_eq!(strings(&ap.content), [&b"**"[..], &b"**"[..]]);

    // Read through the convenience, a password field's value isn't in what's
    // read either.
    let mut objects = Objects::new();
    objects.insert(
        id(1),
        Object::from(dict! {
            "T" => Object::text("pin"),
            "FT" => Object::name("Tx"),
            "Ff" => 8192,
            "V" => Object::text(value),
            "DA" => Object::text("/Helv 0 Tf 0 g"),
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(20)],
        }),
    );
    let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![Object::from(id(1))] } };
    let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default())
        .unwrap()
        .unwrap();
    let field = &form.fields()[0];
    let read = widget_text(
        reading(&objects),
        field,
        &field.widgets()[0],
        Rules::Pdfium,
        None,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    let made = text_for_widget(
        reading(&objects),
        &form,
        field,
        &field.widgets()[0],
        &Fonts::default(),
        Rules::Pdfium,
        None,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    assert_eq!(strings(&made.appearance.content), [&b"*********"[..]]);
    let shown = format!("{read:?} {made:?}");
    assert!(!shown.contains("hunter"), "{shown}");
}

/// Colors are written with the digits they're given: the navy forms use,
/// `0 0 0.502 rg`, and gray and CMYK, for the text, the background, and the
/// border.
#[test]
fn colors_are_written_with_their_digits() {
    let font = helvetica();
    let mut look = WidgetLook::new(100.0, 20.0);
    look.background = Some(Color::Cmyk([0.1, 0.2, 0.3, 0.4]));
    look.border_color = Some(Color::Gray(0.25));
    let ap = text(
        &TextField::new("Hello"),
        &look,
        &DefaultAppearance::new("Helv", 10.0, Some(Color::Rgb([0.0, 0.0, 0.502]))),
        font.res().unwrap(),
        &font.layout(),
        &mut Budget::default(),
    )
    .unwrap();
    let content = String::from_utf8_lossy(&ap.content);
    for written in ["0 0 0.502 rg", "0.1 0.2 0.3 0.4 k", "0.25 G"] {
        assert!(content.contains(written), "{written} in {content}");
    }
    // No color in `/DA`: black.
    let ap = text(
        &TextField::new("Hello"),
        &bare(100.0, 20.0),
        &DefaultAppearance::new("Helv", 10.0, None),
        font.res().unwrap(),
        &font.layout(),
        &mut Budget::default(),
    )
    .unwrap();
    let content = String::from_utf8_lossy(&ap.content);
    assert!(content.contains("n\n0 g\nBT"), "{content}");

    // A component outside 0..=1 is written as the nearer end, in the
    // background, the border, the dividers, and the text.
    let mut look = WidgetLook::new(100.0, 20.0);
    look.background = Some(Color::Rgb([2.0, -1.0, 0.5]));
    look.border_color = Some(Color::Cmyk([-0.5, 0.25, 7.0, 1.0]));
    let mut comb = TextField::new("12");
    comb.flags = FieldFlags::COMB;
    comb.max_len = Some(2);
    let ap = text(
        &comb,
        &look,
        &DefaultAppearance::new("Helv", 10.0, Some(Color::Gray(-3.0))),
        font.res().unwrap(),
        &font.layout(),
        &mut Budget::default(),
    )
    .unwrap();
    let content = String::from_utf8_lossy(&ap.content);
    assert!(
        content.starts_with("q\n1 0 0.5 rg\n0 0 100 20 re\nf\nQ\n"),
        "{content}"
    );
    assert_eq!(content.matches("0 0.25 1 1 K").count(), 2, "{content}");
    assert!(content.contains("n\n0 g\nBT"), "{content}");
    for outside in ["2 -1", "-0.5", "7 1 K", "-3 g"] {
        assert!(!content.contains(outside), "{outside} in {content}");
    }
}

/// Text is filled, so it's drawn in `/DA`'s nonstroking color alone: a
/// stroking color beside it, after it, or alone never colors it.
#[test]
fn a_stroking_color_in_da_never_colors_the_text() {
    let font = helvetica();
    let color = |da: &[u8]| {
        let da = DefaultAppearance::parse(da, &mut Budget::default()).unwrap();
        let ap = text(
            &TextField::new("Hello"),
            &bare(100.0, 20.0),
            &da,
            font.res().unwrap(),
            &font.layout(),
            &mut Budget::default(),
        )
        .unwrap();
        let content = String::from_utf8(ap.content).unwrap();
        let (before, _) = content.split_once("\nBT\n").unwrap();
        before.rsplit('\n').next().unwrap().to_string()
    };
    assert_eq!(color(b"/Helv 8 Tf 1 0 0 rg 0 0 1 RG"), "1 0 0 rg");
    assert_eq!(color(b"0 0 1 RG /Helv 8 Tf"), "0 g");
    assert_eq!(color(b"/Helv 8 Tf 0 g 1 G"), "0 g");
    assert_eq!(color(b"/Helv 8 Tf 0 1 1 0 K 0 0 0 1 k"), "0 0 0 1 k");
}

/// A size below `0.0001`, which a content stream would write as `0`, is no
/// size, as PDFium takes it: the text is sized to its box, and the size
/// told is the size written.
#[test]
fn a_size_too_small_to_write_is_automatic() {
    let font = helvetica();
    let sized = |size: f32| {
        let ap = text(
            &TextField::new("Hello"),
            &bare(100.0, 20.0),
            &DefaultAppearance::new("Helv", size, None),
            font.res().unwrap(),
            &font.layout(),
            &mut Budget::default(),
        )
        .unwrap();
        let content = String::from_utf8(ap.content).unwrap();
        let tf = content.lines().find(|line| line.ends_with(" Tf")).unwrap();
        let written: f32 = tf.split(' ').nth(1).unwrap().parse().unwrap();
        assert_eq!(written, ap.font_size, "{size}: {tf}");
        ap.font_size
    };
    for none in [0.0, 1.0e-30, 0.000_01, 0.000_09, -4.0] {
        assert_eq!(sized(none), 14.0, "{none}");
    }
    assert_eq!(sized(0.0001), 0.0001);
    assert_eq!(sized(0.0004), 0.0004);
}

/// An empty text writes `/Tx BMC EMC` with nothing between, and needs no
/// font.
#[test]
fn an_empty_text_is_an_empty_tx() {
    let ap = made(&TextField::new("")).unwrap();
    let content = String::from_utf8_lossy(&ap.content);
    assert!(content.ends_with("/Tx BMC\nEMC\n"), "{content}");
    assert!(ap.needs.0.is_empty());
    assert_eq!(ap.font_size, 10.0);
    // A single line of line breaks alone shows nothing too.
    let ap = made(&TextField::new("\r\n")).unwrap();
    assert!(String::from_utf8_lossy(&ap.content).ends_with("/Tx BMC\nEMC\n"));
    // Several lines of line breaks alone are laid out, and draw no text: no
    // text object, and no font, in the clip.
    let mut field = TextField::new("\r\n\n\r");
    field.flags = FieldFlags::MULTILINE;
    let ap = made(&field).unwrap();
    let content = String::from_utf8_lossy(&ap.content);
    assert!(content.contains("/Tx BMC\nq\n") && content.ends_with("Q\nEMC\n"));
    assert!(
        !content.contains("BT") && !content.contains("Tf"),
        "{content}"
    );
    assert!(ap.needs.0.is_empty());
}

/// A box with no width or no height, or one that isn't finite, is no box;
/// a number of the look or of the default appearance that isn't finite,
/// or a size or box at which the text's place isn't, or reaches past
/// `1e35`, is refused; text past what's left of the budget's memory is
/// refused for it.
#[test]
fn unmade_for_no_box_numbers_not_finite_and_text_past_the_budget() {
    let font = helvetica();
    let aligned = |quadding, look: &WidgetLook<'_>, da: &DefaultAppearance, bounds: &Bounds| {
        let mut field = TextField::new("Hello");
        field.quadding = quadding;
        text(
            &field,
            look,
            da,
            font.res().unwrap(),
            &font.layout(),
            &mut bounds.budget(),
        )
    };
    let make = |look: &WidgetLook<'_>, da: &DefaultAppearance, bounds: &Bounds| {
        aligned(pdf_annots::Quadding::Right, look, da, bounds)
    };
    let da = DefaultAppearance::new("Helv", 10.0, None);
    for (w, h) in [
        (0.0, 20.0),
        (100.0, 0.0),
        (-100.0, 20.0),
        (f32::NAN, 20.0),
        (100.0, f32::INFINITY),
    ] {
        assert_eq!(
            make(&WidgetLook::new(w, h), &da, &Bounds::DEFAULT),
            Err(Unmade::NoBox),
            "{w} {h}"
        );
    }

    let mut looks = Vec::new();
    let mut look = WidgetLook::new(100.0, 20.0);
    look.border.width = f32::NAN;
    looks.push(look);
    let mut look = WidgetLook::new(100.0, 20.0);
    look.background = Some(Color::Gray(f32::NAN));
    looks.push(look);
    let mut look = WidgetLook::new(100.0, 20.0);
    look.border_color = Some(Color::Rgb([0.0, f32::INFINITY, 0.0]));
    looks.push(look);
    // Borders so much wider than the box that the box inside them is past
    // finite: twice the largest `f32`, and a beveled border's twice its width.
    let mut look = WidgetLook::new(100.0, 20.0);
    look.border = BoxBorder::solid(f32::MAX);
    looks.push(look);
    let mut look = WidgetLook::new(100.0, 20.0);
    look.border = BoxBorder::new(2.0e38, BoxBorderStyle::Beveled);
    looks.push(look);
    for look in &looks {
        assert_eq!(
            make(look, &da, &Bounds::DEFAULT),
            Err(Unmade::NotFinite),
            "{look:?}"
        );
    }
    // One whose box inside it is huge but finite is made, its text centered
    // near the box's origin; right-aligned, `1e38` out, the text reaches too
    // far to be placed.
    let mut look = WidgetLook::new(100.0, 20.0);
    look.border = BoxBorder::solid(1.0e38);
    let centered = aligned(pdf_annots::Quadding::Center, &look, &da, &Bounds::DEFAULT);
    assert!(centered.is_ok());
    assert_eq!(make(&look, &da, &Bounds::DEFAULT), Err(Unmade::NotFinite));
    let look = WidgetLook::new(100.0, 20.0);
    let mut nan_size = da.clone();
    nan_size.font_size = Some(f32::NAN);
    let mut nan_color = da.clone();
    nan_color.color = Some(Color::Cmyk([0.0, 0.0, f32::NAN, 1.0]));
    // So large the line's width and its place aren't finite; and so large
    // that, every number written finite, its five characters reach past
    // `1e35`, as a size of the default appearance may be.
    let huge = DefaultAppearance::new("Helv", 3.0e38, None);
    let far = DefaultAppearance::new("Helv", 1.0e36, None);
    for da in [nan_size, nan_color, huge, far] {
        assert_eq!(
            make(&look, &da, &Bounds::DEFAULT),
            Err(Unmade::NotFinite),
            "{da:?}"
        );
    }
    // One huge but within it is made.
    let near = DefaultAppearance::new("Helv", 1.0e33, None);
    assert!(make(&look, &near, &Bounds::DEFAULT).is_ok());

    // The text's bytes are charged to the budget's memory.
    assert_eq!(
        make(&look, &da, &Bounds::DEFAULT.with_memory(4)),
        Err(Unmade::Budget(BudgetExhausted::Memory {
            used: 0,
            requested: 5,
            limit: 4,
        }))
    );
    assert!(make(&look, &da, &Bounds::DEFAULT.with_memory(5)).is_ok());

    for (unmade, said) in [
        (Unmade::NoBox, "the widget's box has no width or no height"),
        (
            Unmade::NotFinite,
            "a number of the widget's look or of its default appearance isn't finite, \
             or sets the text too far out to be placed",
        ),
        (
            Unmade::Limit(Cap::CombCells),
            "exceeded cap on cells of a comb field",
        ),
        (Unmade::NotText, "the field isn't a text field"),
        (
            Unmade::FontNotBindable,
            "the field's font can't be named by the appearance's resources",
        ),
    ] {
        assert_eq!(unmade.to_string(), said);
        assert!(std::error::Error::source(&unmade).is_none());
    }
    // A read failure is held as it is, and a cap has the one spelling.
    let locked = Unreadable::new(id(3), Why::Locked, "locked");
    let unreadable = Unmade::from(Error::Unreadable(locked.clone()));
    assert_eq!(unreadable, Unmade::Unreadable(locked.clone()));
    assert_eq!(unreadable.to_string(), locked.to_string());
    assert!(std::error::Error::source(&unreadable).is_none());
    assert_eq!(
        Unmade::from(Error::Limit(Cap::CombCells)),
        Unmade::Limit(Cap::CombCells)
    );
    let spent = BudgetExhausted::Work {
        used: 1,
        requested: 2,
        limit: 2,
    };
    assert_eq!(Unmade::from(Error::Budget(spent)), Unmade::Budget(spent));
    assert_eq!(Unmade::Budget(spent).to_string(), spent.to_string());
}

/// A standard 14 Type 1 font that embeds no program has no box of its own,
/// so comb text in it takes its size from PDFium's table; any other font
/// keeps its box.
#[test]
fn a_standard_font_has_no_box_unless_it_embeds_a_program() {
    assert_eq!(helvetica().layout().font_metrics().bbox, None);
    let found = |fonts: &Dict, objects: &Objects| {
        FieldFont::find(
            reading(objects),
            Some((fonts, None)),
            b"F",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap()
        .layout()
        .font_metrics()
        .bbox
    };
    let mut objects = Objects::new();
    let fonts = dict! { "F" => Object::from(Std14::Courier.dict()) };
    assert_eq!(found(&fonts, &objects), None);

    // Named as a standard font but embedding a program (here one that can't
    // be read): its descriptor's box.
    objects.insert(
        id(2),
        Object::from(Stream::new(Dict::new(), b"not a program".to_vec())),
    );
    let descriptor = dict! {
        "Type" => Object::name("FontDescriptor"),
        "FontBBox" => vec![Object::from(0), Object::from(-100), Object::from(500), Object::from(900)],
        "Ascent" => 900,
        "Descent" => -100,
        "FontFile" => id(2),
    };
    let mut font = std_font("Helvetica", Object::name("WinAnsiEncoding"));
    font.push("FontDescriptor", descriptor);
    let fonts = dict! { "F" => Object::from(font) };
    assert_eq!(
        found(&fonts, &objects),
        Some(GlyphBox::new(0.0, -100.0, 500.0, 900.0))
    );

    // A TrueType font named Arial isn't a standard font to PDFium.
    let mut arial = std_font("Arial", Object::name("WinAnsiEncoding"));
    arial.set("Subtype", Object::name("TrueType"));
    let fonts = dict! { "F" => Object::from(arial) };
    assert!(found(&fonts, &objects).is_some());

    // A font that isn't standard: its descriptor's box.
    let (described, descriptor) = described(800, -200, id(4));
    objects.insert(id(4), Object::from(descriptor));
    let fonts = dict! { "F" => Object::from(described) };
    assert_eq!(
        found(&fonts, &objects),
        Some(GlyphBox::new(0.0, -200.0, 1000.0, 800.0))
    );
}

/// A form of text fields, each its own widget with `entries` and a box of
/// 100 by 20, whose default resources hold `/F1`, object 1.
fn text_fields(entries: Vec<Dict>, f1: Dict) -> (Objects, Dict) {
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(f1));
    let mut fields = Vec::new();
    for (i, mut field) in entries.into_iter().enumerate() {
        let n = 10 + u32::try_from(i).unwrap();
        field.set("T", Object::text(&format!("f{i}")));
        field.set("Subtype", Object::name("Widget"));
        field.set(
            "Rect",
            vec![
                Object::from(0),
                Object::from(0),
                Object::from(100),
                Object::from(20),
            ],
        );
        if field.get("FT").is_none() {
            field.set("FT", Object::name("Tx"));
        }
        objects.insert(id(n), Object::from(field));
        fields.push(Object::from(id(n)));
    }
    let catalog = dict! {
        "AcroForm" => dict! {
            "Fields" => fields,
            "DR" => dict! { "Font" => dict! { "F1" => id(1) } },
        },
    };
    (objects, catalog)
}

/// A default resources' font held by one reference is read once through the
/// caller's `Fonts`, kept by its object; one at the end of a reference to a
/// reference is read anew each time, and found all the same, named by the
/// object that holds it.
#[test]
fn a_field_font_is_kept_by_its_object_and_one_through_a_chain_is_read_anew() {
    let (mut objects, catalog) = text_fields(
        vec![dict! { "V" => Object::text("x"), "DA" => Object::text("/F1 12 Tf") }],
        std_font("Times-Roman", Object::name("WinAnsiEncoding")),
    );
    // `/F2` reaches the same font through 2 0 R.
    objects.insert(id(2), Object::from(id(1)));
    let mut catalog = catalog;
    let Value::Dict(form) = catalog.get_mut(b"AcroForm").unwrap().value_mut() else {
        panic!("a form")
    };
    let Value::Dict(dr) = form.get_mut(b"DR").unwrap().value_mut() else {
        panic!("resources")
    };
    let Value::Dict(fonts_dict) = dr.get_mut(b"Font").unwrap().value_mut() else {
        panic!("fonts")
    };
    fonts_dict.set("F2", id(2));
    let form = Form::read(
        reading(&objects),
        &catalog,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap()
    .unwrap();
    let fonts = Fonts::default();
    let find = |name: &[u8]| {
        let mut told = Vec::new();
        let found = form
            .field_font(
                reading(&objects),
                name,
                &fonts,
                Rules::Iso,
                &mut Budget::default(),
                &mut told,
            )
            .unwrap();
        assert!(told.is_empty(), "{told:?}");
        assert!(!found.is_fallback());
        found
    };
    let (once, twice) = (find(b"F1"), find(b"F1"));
    assert!(
        std::ptr::eq(once.font(), twice.font()),
        "kept by its object"
    );
    assert_eq!(once.res(), Some(Res::written(id(1))));
    let (once, twice) = (find(b"F2"), find(b"F2"));
    assert!(!std::ptr::eq(once.font(), twice.font()), "read anew");
    assert_eq!(once.res(), Some(Res::written(id(1))));
    // The same font, but that one read by reference knows its object.
    assert_eq!(once.font().id(), None);
    let kept = find(b"F1");
    assert_eq!(kept.font().id(), Some(id(1)));
    assert_eq!(
        format!("{once:?}"),
        format!("{kept:?}").replace("Some(ObjectId { number: 1, generation: 0 })", "None")
    );
}

/// A widget's own `/DA` that departs from its form is told once, with the
/// operator and its offset in the string: by `pdf-annots`, which parses it as
/// it reads the widget, where the widget is a widget annotation; else here,
/// where it's parsed, for a field that is its own widget by its `/Rect`
/// alone.
#[test]
fn a_widget_s_bad_default_appearance_is_told_once_with_its_operator_and_offset() {
    use pdf_content_streams::Operator;

    let da = || dict! { "V" => Object::text("x"), "DA" => Object::text("/F1 12 Tf 1 0 rg") };
    let (mut objects, catalog) = text_fields(
        vec![da(), da()],
        std_font("Helvetica", Object::name("WinAnsiEncoding")),
    );
    // The second is its own widget by its `/Rect`, not a widget annotation.
    let Value::Dict(second) = objects.get_mut(&id(11)).unwrap().value_mut() else {
        panic!("a field")
    };
    second.remove(b"Subtype");
    let form = Form::read(
        reading(&objects),
        &catalog,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap()
    .unwrap();
    let operand = pdf_gfx::Fault::DefaultAppearanceOperand {
        at: 14,
        operator: Operator::FillRgb,
    };
    let expected = [
        Fault::Annot(pdf_annots::Fault::DefaultAppearance(operand.clone())),
        Fault::DefaultAppearance(operand),
    ];
    for (field, expected) in form.fields().iter().zip(expected) {
        let widget = &field.widgets()[0];
        let mut read = Vec::new();
        let text = widget_text(
            reading(&objects),
            field,
            widget,
            Rules::Pdfium,
            None,
            &mut Budget::default(),
            &mut read,
        )
        .unwrap();
        assert_eq!(text.font_name(), Some(&b"F1"[..]));
        // What's told of the `/DA` (a dictionary with no `/Subtype` is told
        // as that too).
        let of_da: Vec<_> = read
            .iter()
            .filter(|(_, fault)| {
                matches!(
                    fault,
                    Fault::DefaultAppearance(_)
                        | Fault::Annot(pdf_annots::Fault::DefaultAppearance(_))
                )
            })
            .cloned()
            .collect();
        assert_eq!(of_da, [(Place::new(widget.id(), None), expected.clone())]);
        let mut made = Vec::new();
        let made_text = text_for_widget(
            reading(&objects),
            &form,
            field,
            widget,
            &Fonts::default(),
            Rules::Pdfium,
            None,
            &mut Budget::default(),
            &mut made,
        )
        .unwrap();
        assert!(!made_text.font.is_fallback());
        assert_eq!(made, read, "the font read tells nothing more");
    }
    assert_eq!(
        Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceOperand {
            at: 14,
            operator: Operator::FillRgb,
        })
        .to_string(),
        pdf_annots::Fault::DefaultAppearance(pdf_gfx::Fault::DefaultAppearanceOperand {
            at: 14,
            operator: Operator::FillRgb,
        })
        .to_string(),
    );
}

/// A text stream's value whose data doesn't decode is no text, told, where the file broke it
/// (damaged, or through a filter the reader doesn't take), as an object the file damaged is:
/// the widget's appearance is made with no value. Any other reason is the caller's
/// ([`Unmade::Unreadable`]), and so, alone, is one past the budget's `stream_bytes`.
#[test]
fn a_value_streams_data_that_doesnt_decode_is_no_text_only_where_the_file_broke_it() {
    let rect = vec![
        Object::from(0),
        Object::from(0),
        Object::from(100),
        Object::from(20),
    ];
    let mut objects = Objects::new();
    objects.insert(
        id(5),
        Object::from(dict! {
            "T" => Object::text("f"),
            "FT" => Object::name("Tx"),
            "V" => Object::from(id(6)),
            "DA" => Object::text("/Helv 10 Tf 0 g"),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect,
        }),
    );
    objects.insert(
        id(6),
        Object::from(Stream::new(
            dict! { "Filter" => Object::name("NoSuchDecode") },
            b"v".to_vec(),
        )),
    );
    objects.insert(
        id(1),
        Object::from(dict! { "AcroForm" => dict! { "Fields" => vec![Object::from(id(5))] } }),
    );
    let catalog = objects[&id(1)].as_dict().unwrap();
    let whys = [
        Why::Damaged,
        Why::Filter,
        Why::Limit,
        Why::Bounds,
        Why::Capped,
        Why::Locked,
        Why::Source,
        Why::Detached,
    ];
    for why in whys {
        let failing = WithStreams::new(&objects, move |id: ObjectId, _: usize| {
            Err::<Vec<u8>, _>(Unreadable::new(id, why, "probe"))
        });
        let form = Form::read(failing, catalog, Rules::Iso, &mut Budget::default())
            .unwrap()
            .unwrap();
        let field = &form.fields()[0];
        let mut told = Vec::new();
        let read = widget_text(
            failing,
            field,
            &field.widgets()[0],
            Rules::Iso,
            None,
            &mut Budget::default(),
            &mut told,
        );
        let at = Place::new(Some(id(5)), None);
        match why {
            Why::Damaged => {
                assert_eq!(read.unwrap().field().text, "");
                assert_eq!(told, [(at, Fault::DamagedObject(id(6)))]);
            }
            Why::Filter => {
                assert_eq!(read.unwrap().field().text, "");
                assert_eq!(told, [(at, Fault::Undecoded(id(6)))]);
            }
            _ => {
                let Err(Unmade::Unreadable(unreadable)) = read else {
                    panic!("{why:?}: {read:?}");
                };
                assert_eq!((unreadable.id, unreadable.why), (id(6), why));
            }
        }
    }
}

/// The convenience reads the widget's own `/DA` else the field's, parses it
/// once and tells its departures once, in the object it was read from; a
/// text stream's value is its text, any other value none, told; a field
/// that isn't a text field is refused.
#[test]
fn the_convenience_reads_its_widget_and_tells_once() {
    let f1 = std_font("Courier", Object::name("WinAnsiEncoding"));
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(f1));
    objects.insert(
        id(2),
        Object::from(Stream::new(Dict::new(), b"streamed".to_vec())),
    );
    objects.insert(
        id(3),
        Object::from(Stream::new(Dict::new(), vec![b'x'; 64])),
    );
    // A parent with two widgets, one with a `/DA` and `/Q` of its own that
    // passes over an operand; a field with no `/DA` anywhere; one whose
    // `/DA` has no `Tf`; values a stream, one past the cap, a name; a button.
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(100),
            Object::from(20),
        ]
    };
    objects.insert(
        id(10),
        Object::from(dict! {
            "T" => Object::text("parent"),
            "FT" => Object::name("Tx"),
            "V" => Object::text("Hello"),
            "DA" => Object::text("/F1 10 Tf 0 g"),
            "Kids" => vec![Object::from(id(11)), Object::from(id(12))],
        }),
    );
    objects.insert(
        id(11),
        Object::from(
            dict! { "Parent" => id(10), "Subtype" => Object::name("Widget"), "Rect" => rect() },
        ),
    );
    objects.insert(
        id(12),
        Object::from(dict! {
            "Parent" => id(10),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect(),
            "DA" => Object::text("/F1 12 Tf 9 Tr 1 0 0 rg"),
            "Q" => 2,
        }),
    );
    let widget = |n: u32, entries: Dict| {
        let mut field = entries;
        field.set("T", Object::text(&format!("f{n}")));
        field.set("Subtype", Object::name("Widget"));
        field.set("Rect", rect());
        field
    };
    objects.insert(
        id(13),
        Object::from(widget(
            13,
            dict! { "FT" => Object::name("Tx"), "V" => Object::text("x") },
        )),
    );
    objects.insert(
        id(14),
        Object::from(widget(14, dict! { "FT" => Object::name("Tx"), "V" => Object::text("x"), "DA" => Object::text("0 0 1 rg") })),
    );
    objects.insert(
        id(15),
        Object::from(widget(
            15,
            dict! { "FT" => Object::name("Tx"), "V" => id(2), "DA" => Object::text("/F1 0 Tf") },
        )),
    );
    objects.insert(
        id(16),
        Object::from(widget(
            16,
            dict! { "FT" => Object::name("Tx"), "V" => id(3), "DA" => Object::text("/F1 0 Tf") },
        )),
    );
    objects.insert(
        id(17),
        Object::from(widget(17, dict! { "FT" => Object::name("Tx"), "V" => Object::name("Off"), "DA" => Object::text("/F1 0 Tf") })),
    );
    objects.insert(
        id(18),
        Object::from(widget(18, dict! { "FT" => Object::name("Btn") })),
    );
    let fields: Vec<Object> = (10..=18)
        .filter(|n| ![11, 12].contains(n))
        .map(|n| Object::from(id(n)))
        .collect();
    let catalog = dict! {
        "AcroForm" => dict! {
            "Fields" => fields,
            "DR" => dict! { "Font" => dict! { "F1" => id(1) } },
        },
    };
    let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default())
        .unwrap()
        .unwrap();
    let bounds = Bounds::DEFAULT.with_stream_bytes(32);
    let read = |at: usize, widget: usize, told: &mut Vec<(Place, Fault)>| {
        let field = &form.fields()[at];
        widget_text(
            reading(&objects),
            field,
            &field.widgets()[widget],
            Rules::Pdfium,
            None,
            &mut bounds.budget(),
            told,
        )
    };

    // The parent's own widget takes the parent's `/DA` and `/Q`.
    let mut told = Vec::new();
    let plain = read(0, 0, &mut told).unwrap();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(plain.font_name(), Some(&b"F1"[..]));
    assert_eq!(plain.default_appearance().font_size, Some(10.0));
    assert_eq!(plain.field().quadding, pdf_annots::Quadding::Left);
    assert_eq!(plain.field().text, "Hello");
    // The other its own, its departure told once, by `pdf-annots`, in the
    // widget's object.
    let own = read(0, 1, &mut told).unwrap();
    assert_eq!(own.default_appearance().font_size, Some(12.0));
    assert_eq!(
        own.default_appearance().color,
        Some(Color::Rgb([1.0, 0.0, 0.0]))
    );
    assert_eq!(own.field().quadding, pdf_annots::Quadding::Right);
    assert_eq!(
        told,
        [(
            Place::new(Some(id(12)), None),
            Fault::Annot(pdf_annots::Fault::DefaultAppearance(
                pdf_gfx::Fault::DefaultAppearanceTextMode { at: 12 }
            ))
        )]
    );

    // No `/DA`, or one with no `Tf`: Helvetica, told once, at the field; a
    // widget's own with none told by `pdf-annots`, as it reads the widget.
    let no_font = Fault::Annot(pdf_annots::Fault::DefaultAppearance(
        pdf_gfx::Fault::DefaultAppearanceNoFont,
    ));
    for (at, color, fault) in [
        (1, None, Fault::MissingDefaultAppearance),
        (2, Some(Color::Rgb([0.0, 0.0, 1.0])), no_font),
    ] {
        let mut told = Vec::new();
        let read = read(at, 0, &mut told).unwrap();
        assert_eq!(read.font_name(), None);
        assert_eq!(read.default_appearance().color, color);
        let id = form.fields()[at].id();
        assert_eq!(told, [(Place::new(id, None), fault.clone())]);
        let mut told = Vec::new();
        let field = &form.fields()[at];
        let made = text_for_widget(
            reading(&objects),
            &form,
            field,
            &field.widgets()[0],
            &Fonts::default(),
            Rules::Pdfium,
            None,
            &mut Budget::default(),
            &mut told,
        )
        .unwrap();
        assert!(made.font.is_fallback());
        assert_eq!(made.font.res(), helvetica().res());
        // No name to add the fallback under: the caller writes a `/DA` too.
        assert_eq!(made.font_name, None);
        assert_eq!(made.appearance.font_size, 14.0);
        assert_eq!(told, [(Place::new(id, None), fault)]);
    }

    // A text stream's value; one past the budget's `stream_bytes`, refused
    // alone; a name.
    let mut told = Vec::new();
    assert_eq!(read(3, 0, &mut told).unwrap().field().text, "streamed");
    assert!(told.is_empty());
    assert!(matches!(
        read(4, 0, &mut told).unwrap_err(),
        Unmade::Unreadable(unreadable) if unreadable.why == Why::Limit
    ));
    let named = read(5, 0, &mut told).unwrap();
    assert_eq!(named.field().text, "");
    assert_eq!(
        told,
        [(
            Place::new(Some(id(17)), None),
            Fault::WrongType { key: "V" }
        )]
    );
    // A button.
    assert_eq!(read(6, 0, &mut Vec::new()).unwrap_err(), Unmade::NotText);

    // What's read is what `text` makes from it.
    let font = form
        .field_font(
            reading(&objects),
            b"F1",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
    let field = &form.fields()[0];
    let by_hand = text(
        &own.field(),
        &own.look(),
        own.default_appearance(),
        font.res().unwrap(),
        &font.layout(),
        &mut Budget::default(),
    )
    .unwrap();
    let made = text_for_widget(
        reading(&objects),
        &form,
        field,
        &field.widgets()[1],
        &Fonts::default(),
        Rules::Pdfium,
        None,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    assert_eq!(made.appearance, by_hand);
    assert_eq!(made.font_name.as_deref(), own.font_name());
    assert!(made.font_name.is_some());
    assert_eq!(
        own.make(font.res().unwrap(), &font.layout(), &mut Budget::default())
            .unwrap(),
        by_hand
    );
    // Shown otherwise than the value.
    let shown = widget_text(
        reading(&objects),
        field,
        &field.widgets()[0],
        Rules::Pdfium,
        Some("$1.00"),
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    assert!(matches!(shown.field().text, "$1.00"));

    // A direct font of the default resources that holds a reference can't
    // be named by the appearance: nothing is made.
    let mut objects = Objects::new();
    objects.insert(
        id(2),
        Object::from(dict! { "Type" => Object::name("FontDescriptor") }),
    );
    let mut direct = std_font("Courier", Object::name("WinAnsiEncoding"));
    direct.set("FontDescriptor", id(2));
    objects.insert(
        id(10),
        Object::from(dict! {
            "T" => Object::text("f"),
            "FT" => Object::name("Tx"),
            "V" => Object::text("x"),
            "DA" => Object::text("/Direct 0 Tf"),
            "Subtype" => Object::name("Widget"),
            "Rect" => rect(),
        }),
    );
    let catalog = dict! {
        "AcroForm" => dict! {
            "Fields" => vec![Object::from(id(10))],
            "DR" => dict! { "Font" => dict! { "Direct" => Object::from(direct) } },
        },
    };
    let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default())
        .unwrap()
        .unwrap();
    let field = &form.fields()[0];
    let unmade = text_for_widget(
        reading(&objects),
        &form,
        field,
        &field.widgets()[0],
        &Fonts::default(),
        Rules::Pdfium,
        None,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap_err();
    assert_eq!(unmade, Unmade::FontNotBindable);
}

/// `Debug` of what's made, what it's made from, and what's read gives a
/// text, a value and a font's name of 2,000 bytes never whole (the crate's
/// bound, `hygiene`), and the content by its length.
#[test]
fn debug_gives_the_text_bounded() {
    let long = crate::hygiene::long();
    let field = TextField::new(&long);
    let ap = made(&field).unwrap();
    let mut objects = Objects::new();
    objects.insert(
        id(1),
        Object::from(dict! {
            "T" => Object::text("f"),
            "FT" => Object::name("Tx"),
            "V" => Object::text(&long),
            "DA" => Object::text(&format!("/{long} 0 Tf")),
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(20)],
        }),
    );
    let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![Object::from(id(1))] } };
    let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default())
        .unwrap()
        .unwrap();
    let form_field = &form.fields()[0];
    let widget = &form_field.widgets()[0];
    let read = widget_text(
        reading(&objects),
        form_field,
        widget,
        Rules::Pdfium,
        None,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    let made = text_for_widget(
        reading(&objects),
        &form,
        form_field,
        widget,
        &Fonts::default(),
        Rules::Pdfium,
        None,
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    for (what, shown) in [
        ("TextField", format!("{field:?}")),
        ("Appearance", format!("{ap:?}")),
        ("WidgetText", format!("{read:?}")),
        ("MadeText", format!("{made:?}")),
        ("WidgetLook", format!("{:?}", read.look())),
    ] {
        crate::hygiene::bounded(what, &shown);
    }
    let shown = format!("{ap:?}");
    assert!(
        shown.contains(&format!("content_len: {}", ap.content.len())),
        "{shown}"
    );
}

/// Objects whose font, object 1, is counted each time it's resolved.
#[derive(Clone, Copy)]
struct Counting<'a> {
    objects: &'a Objects,
    reads: &'a Cell<usize>,
}

impl<'a> Resolve<'a> for Counting<'a> {
    fn resolve(&self, at: ObjectId) -> Result<Option<&'a Object>, pdf_objects::Unreadable> {
        if at == id(1) {
            self.reads.set(self.reads.get() + 1);
        }
        Ok(self.objects.get(&at))
    }
}

impl Streams for Counting<'_> {
    fn decoded(&self, at: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        reading(self.objects)
            .decoded(at, limit)
            .map(|d| Cow::Owned(d.into_owned()))
    }
}

/// A thousand widgets read with `widget_text` and made with `make` in one
/// `FieldFont`, read once; and made with `text_for_widget` through one
/// `Fonts`, which reads the font once for them all.
#[test]
fn a_thousand_widgets_read_their_font_once() {
    let fields = (0..1000)
        .map(|i| dict! { "V" => Object::text(&format!("{i}")), "DA" => Object::text("/F1 0 Tf 0 g") })
        .collect();
    let (objects, catalog) = text_fields(
        fields,
        std_font("Times-Roman", Object::name("WinAnsiEncoding")),
    );
    let reads = Cell::new(0);
    let counting = Counting {
        objects: &objects,
        reads: &reads,
    };
    let form = Form::read(counting, &catalog, Rules::Pdfium, &mut Budget::default())
        .unwrap()
        .unwrap();
    assert_eq!(reads.get(), 0);
    let font = form
        .field_font(
            counting,
            b"F1",
            &Fonts::default(),
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
    // Its entry followed, and the font read.
    let once = reads.get();
    assert_eq!(once, 2);
    let layout = font.layout();
    let res = font.res().unwrap();
    let mut made = 0;
    for field in form.terminals().map(|(_, field)| field) {
        let read = widget_text(
            counting,
            field,
            &field.widgets()[0],
            Rules::Pdfium,
            None,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        assert_eq!(read.font_name(), Some(&b"F1"[..]));
        let ap = read
            .make(res.clone(), &layout, &mut Budget::default())
            .unwrap();
        assert_eq!(ap.needs.0.len(), 1);
        made += 1;
    }
    assert_eq!((made, reads.get()), (1000, once));

    // Through one cache, the font is read for the first widget alone: each
    // after finds it by its object, which its entry is followed to.
    let fonts = Fonts::default();
    let mut kept = None;
    for field in form.terminals().map(|(_, field)| field) {
        let made = text_for_widget(
            counting,
            &form,
            field,
            &field.widgets()[0],
            &fonts,
            Rules::Pdfium,
            None,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        let kept = kept.get_or_insert_with(|| made.font.font() as *const _);
        assert!(std::ptr::eq(*kept, made.font.font()), "one font for all");
    }
    // Each widget followed the entry; the cache read the font's object for
    // the first alone, and found it kept by its number after.
    assert_eq!(reads.get(), once + 1000 + 1);
}

#[test]
fn appearances_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Appearance>();
    check::<Unmade>();
    check::<super::MadeText>();
    check::<super::WidgetText<'static>>();
    #[cfg(feature = "embed")]
    {
        check::<super::Fallback<'static>>();
        check::<super::MadeWithFallback>();
        check::<super::PushWithFallback>();
    }
}

/// `field` made in Helvetica at 10 points in black in `look`: its content.
fn drawn(field: &TextField<'_>, look: &WidgetLook<'_>) -> String {
    let font = helvetica();
    let ap = text(
        field,
        look,
        &DefaultAppearance::new("Helv", 10.0, None),
        font.res().unwrap(),
        &font.layout(),
        &mut Budget::default(),
    )
    .unwrap();
    String::from_utf8(ap.content).unwrap()
}

/// A 100 by 20 box with a border 2 wide in `style` under `dash`, blue where
/// `colored`.
fn bordered(style: BoxBorderStyle, dash: &[f32], colored: bool) -> WidgetLook<'_> {
    let mut look = WidgetLook::new(100.0, 20.0);
    look.border = BoxBorder::new(2.0, style).with_dash(dash);
    look.border_color = colored.then_some(Color::Rgb([0.0, 0.0, 1.0]));
    look
}

/// What's drawn before the text: the content up to `/Tx BMC`.
fn under_the_text(content: &str) -> &str {
    &content[..content.find("/Tx BMC").unwrap()]
}

/// Each border style is drawn where PDFium draws it, in its order: a beveled
/// or inset border's bands first, with a border color or without one, then
/// the frame in that color; a dashed border as one open path from its
/// bottom left corner up, under its own dash array or `[3]`; an underline's
/// line half its width up; nothing for a width of `0`.
#[test]
fn each_border_style_is_drawn_as_pdfium_draws_it() {
    use BoxBorderStyle::{Beveled, Dashed, Inset, Solid, Underline};
    let hello = TextField::new("Hello");
    let border = |style, dash: &[f32], colored| {
        under_the_text(&drawn(&hello, &bordered(style, dash, colored))).to_string()
    };

    // Dashed: one open path, half the width inside the box, from the bottom
    // left corner up and round, under the dash array as given.
    let dashed = border(Dashed, &[3.0, 2.0], true);
    assert_eq!(
        dashed,
        "q\n0 0 1 RG\n2 w\n[3 2] 0 d\n1 1 m\n1 19 l\n99 19 l\n99 1 l\n1 1 l\nS\nQ\n"
    );
    // An array that can't be used, `[3]`.
    for unusable in [&[][..], &[0.0, 0.0], &[-1.0, 2.0], &[3.0, f32::INFINITY]] {
        assert!(
            border(Dashed, unusable, true).contains("[3] 0 d\n1 1 m\n"),
            "{unusable:?}"
        );
    }

    // Beveled: the light band, the dark one (white halved with no
    // background), then the frame.
    let beveled = border(Beveled, &[], true);
    assert_eq!(
        beveled,
        "q\n1 g\n2 2 m\n2 18 l\n98 18 l\n96 16 l\n4 16 l\n4 4 l\nh\nf\n\
         0.5 0.5 0.5 rg\n2 2 m\n98 2 l\n98 18 l\n96 16 l\n96 4 l\n4 4 l\nh\nf\nQ\n\
         q\n0 0 1 RG\n2 w\n[] 0 d\n1 1 98 18 re\nS\nQ\n"
    );
    // Over a background, the dark band is it halved.
    let mut look = bordered(Beveled, &[], true);
    look.background = Some(Color::Gray(0.8));
    let over = under_the_text(&drawn(&hello, &look)).to_string();
    assert!(
        over.starts_with("q\n0.8 g\n0 0 100 20 re\nf\nQ\nq\n1 g\n"),
        "{over}"
    );
    assert!(over.contains("f\n0.4 g\n2 2 m\n"), "{over}");
    // Inset: a middle gray band and a light one, then the frame.
    let inset = border(Inset, &[], true);
    assert!(inset.starts_with("q\n0.5 g\n2 2 m\n"), "{inset}");
    assert!(inset.contains("f\n0.75 g\n2 2 m\n"), "{inset}");
    assert!(inset.ends_with("Q\nq\n0 0 1 RG\n2 w\n[] 0 d\n1 1 98 18 re\nS\nQ\n"));
    // With no border color, the bands alone.
    for (style, banded) in [(Beveled, &beveled), (Inset, &inset)] {
        let bands = border(style, &[], false);
        assert!(banded.starts_with(&bands), "{style:?}: {bands}");
        assert!(
            !bands.contains("RG") && bands.ends_with("f\nQ\n"),
            "{bands}"
        );
    }

    // Solid: the frame; underline: the line along the bottom.
    assert_eq!(
        border(Solid, &[], true),
        "q\n0 0 1 RG\n2 w\n[] 0 d\n1 1 98 18 re\nS\nQ\n"
    );
    assert_eq!(
        border(Underline, &[], true),
        "q\n0 0 1 RG\n2 w\n[] 0 d\n0 1 m\n100 1 l\nS\nQ\n"
    );

    // No color, or no width: nothing for the other styles, nothing at all.
    for style in [Solid, Dashed, Underline] {
        assert_eq!(border(style, &[3.0], false), "", "{style:?}");
    }
    for style in [Solid, Dashed, Beveled, Inset, Underline] {
        for colored in [false, true] {
            let mut look = bordered(style, &[3.0], colored);
            look.border.width = 0.0;
            assert_eq!(under_the_text(&drawn(&hello, &look)), "", "{style:?}");
        }
    }
}

/// A comb field whose border is solid or dashed and has a color has its
/// cells divided, at the cells' edges across the box less the border, with
/// or without text: solid lines with square caps, or dashed ones under the
/// border's dash array. No other border draws them, nor one with no color,
/// nor a field of one cell. A field with more cells than `COMB_CELLS` is
/// past that cap, whatever its text, so an empty field's dividers are
/// bounded.
#[test]
fn a_comb_fields_cells_are_divided_by_solid_and_dashed_borders() {
    use BoxBorderStyle::{Beveled, Dashed, Inset, Solid, Underline};
    let mut comb = TextField::new("123");
    comb.flags = FieldFlags::COMB;
    comb.max_len = Some(5);
    let lines = "21.2 2 m\n21.2 18 l\nS\n40.4 2 m\n40.4 18 l\nS\n\
                 59.6 2 m\n59.6 18 l\nS\n78.8 2 m\n78.8 18 l\nS\nQ\n";

    let solid = drawn(&comb, &bordered(Solid, &[], true));
    let frame = "q\n0 0 1 RG\n2 w\n[] 0 d\n1 1 98 18 re\nS\nQ\n";
    assert_eq!(
        under_the_text(&solid),
        format!("{frame}q\n2 w\n0 0 1 RG\n2 J\n{lines}")
    );
    let dashed = drawn(&comb, &bordered(Dashed, &[3.0, 2.0], true));
    assert!(
        under_the_text(&dashed).ends_with(&format!("q\n2 w\n0 0 1 RG\n[3 2] 0 d\n{lines}")),
        "{dashed}"
    );
    // With no text, the cells are divided all the same.
    let mut empty = comb;
    empty.text = "";
    let divided = drawn(&empty, &bordered(Solid, &[], true));
    assert!(
        divided.ends_with(&format!("2 J\n{lines}/Tx BMC\nEMC\n")),
        "{divided}"
    );

    // Not for the other styles, a border with no color, one cell, or no
    // comb.
    let count = |content: &str| under_the_text(content).matches(" m\n").count();
    for style in [Beveled, Inset, Underline] {
        let content = drawn(&comb, &bordered(style, &[], true));
        let alone = drawn(&TextField::new("123"), &bordered(style, &[], true));
        assert_eq!(
            under_the_text(&content),
            under_the_text(&alone),
            "{style:?}"
        );
    }
    for style in [Solid, Dashed] {
        assert_eq!(count(&drawn(&comb, &bordered(style, &[3.0], false))), 0);
    }
    let mut one = comb;
    one.max_len = Some(1);
    assert_eq!(count(&drawn(&one, &bordered(Solid, &[], true))), 0);
    let mut unset = comb;
    unset.max_len = None;
    assert_eq!(count(&drawn(&unset, &bordered(Solid, &[], true))), 0);

    // More cells than the constant, set small: the cap.
    let font = helvetica();
    let mut caps = Caps::DEFAULT;
    caps.comb_cells = 4;
    let make = |field: &TextField<'_>| {
        text_under(
            field,
            &bordered(Solid, &[], true),
            &DefaultAppearance::new("Helv", 10.0, None),
            font.res().unwrap(),
            &font.layout(),
            &caps,
            &mut Budget::default(),
        )
    };
    assert_eq!(make(&comb), Err(Unmade::Limit(Cap::CombCells)));
    comb.max_len = Some(4);
    assert!(make(&comb).is_ok());
    comb.max_len = Some(u32::MAX);
    assert_eq!(make(&comb), Err(Unmade::Limit(Cap::CombCells)));

    // At `COMB_CELLS` itself an empty comb field of very many cells is
    // refused, and one at the cap makes dividers of a bounded size.
    let make = |cells: u32| {
        let mut empty = TextField::new("");
        empty.flags = FieldFlags::COMB;
        empty.max_len = Some(cells);
        text(
            &empty,
            &bordered(Solid, &[], true),
            &DefaultAppearance::new("Helv", 10.0, None),
            font.res().unwrap(),
            &font.layout(),
            &mut Budget::default(),
        )
    };
    assert_eq!(make(262_144), Err(Unmade::Limit(Cap::CombCells)));
    assert_eq!(make(1_025), Err(Unmade::Limit(Cap::CombCells)));
    assert_eq!(crate::COMB_CELLS, 1_024);
    let most = make(1_024).unwrap();
    assert!(most.content.len() < 64 << 10, "{}", most.content.len());
}

/// `/MK /R` turns the box: at a quarter turn or three its width and height
/// swap, the text is laid out and the border drawn in the turned box, and
/// the matrix turns it back onto the widget's rectangle. A negative turn is
/// clockwise; a number that isn't a multiple of 90 is no turn.
#[test]
fn rotation_turns_the_box_and_its_matrix_places_it() {
    let quarter = [
        Matrix::IDENTITY,
        Matrix::new(0.0, 1.0, -1.0, 0.0, 100.0, 0.0),
        Matrix::new(-1.0, 0.0, 0.0, -1.0, 100.0, 20.0),
        Matrix::new(0.0, -1.0, 1.0, 0.0, 0.0, 20.0),
    ];
    let font = helvetica();
    for (rotation, turns) in [
        (0, 0),
        (90, 1),
        (180, 2),
        (270, 3),
        (360, 0),
        (450, 1),
        (-90, 3),
        (-180, 2),
        (-270, 1),
        (-360, 0),
        (45, 0),
        (-45, 0),
        (89, 0),
        (i32::MAX, 0),
        (i32::MIN, 0),
    ] {
        let mut look = WidgetLook::new(100.0, 20.0);
        look.rotation = rotation;
        look.border_color = Some(Color::Gray(0.0));
        let ap = text(
            &TextField::new("Hello"),
            &look,
            &DefaultAppearance::new("Helv", 10.0, None),
            font.res().unwrap(),
            &font.layout(),
            &mut Budget::default(),
        )
        .unwrap();
        let turned = turns % 2 == 1;
        let (w, h) = if turned { (20.0, 100.0) } else { (100.0, 20.0) };
        assert_eq!(ap.bbox, pdf_gfx::Rect::new(0.0, 0.0, w, h), "{rotation}");
        assert_eq!(ap.matrix, quarter[turns], "{rotation}");
        // The matrix places the box on the widget's rectangle.
        let corners = ap.bbox.corners().map(|p| ap.matrix.apply(p));
        let placed = corners.iter().fold(
            pdf_gfx::Rect::new(corners[0].x, corners[0].y, corners[0].x, corners[0].y),
            |r, p| r.union(pdf_gfx::Rect::new(p.x, p.y, p.x, p.y)),
        );
        assert_eq!(
            placed,
            pdf_gfx::Rect::new(0.0, 0.0, 100.0, 20.0),
            "{rotation}"
        );
        // The frame and the clip are the turned box's.
        let content = String::from_utf8(ap.content).unwrap();
        let (frame, clip) = match turned {
            true => ("0.5 0.5 19 99 re\nS", "1 1 18 98 re\nW"),
            false => ("0.5 0.5 99 19 re\nS", "1 1 98 18 re\nW"),
        };
        assert!(
            content.contains(frame) && content.contains(clip),
            "{rotation}: {content}"
        );
    }
}

/// Each string `content` shows: its font's resource name, where it's shown
/// (`Tm`'s `e` and `f`), and its codes.
fn shows(content: &[u8]) -> Vec<(Vec<u8>, [f32; 2], Vec<u8>)> {
    use pdf_content_streams::{ResCx, operations};

    let (mut font, mut at, mut out) = (Vec::new(), [0.0; 2], Vec::new());
    let number = |op: &pdf_content_streams::Operation<'_>, i: usize| {
        op.arg(i).map_or(f32::NAN, |n| n.number())
    };
    for op in operations(content, &ResCx::none(), Budget::default()) {
        let op = op.unwrap();
        match op.name() {
            b"Tf" => font = op.arg(1).and_then(|n| n.name()).unwrap().into_owned(),
            b"Tm" => at = [number(&op, 1), number(&op, 0)],
            b"Tj" => {
                let codes = op.arg(0).and_then(|s| s.object()).unwrap();
                out.push((font.clone(), at, codes.as_bytes().unwrap().to_vec()));
            }
            _ => {}
        }
    }
    out
}

/// A font of the characters given alone, each 500 wide, its code its place
/// among them, measured by Helvetica's heights.
struct Only(&'static [char]);

impl LayoutFont for Only {
    fn font_metrics(&self) -> pdf_fonts::FontMetrics {
        Std14::Helvetica.metrics()
    }

    fn char_advance(&self, ch: char) -> Option<f32> {
        self.0.contains(&ch).then_some(500.0)
    }

    fn encode_char(&self, ch: char, out: &mut Vec<u8>) -> bool {
        let Some(at) = self.0.iter().position(|&c| c == ch) else {
            return false;
        };
        out.push(at as u8);
        true
    }
}

/// The clusters a value is measured by are Unicode's (Unicode Standard Annex
/// #29), each at its byte offset, whether or not anything in it may join.
#[test]
fn a_values_clusters_are_its_grapheme_clusters() {
    use unicode_segmentation::UnicodeSegmentation;

    let low: String = ('\0'..'\u{300}').filter(|&ch| ch != '\r').collect();
    for text in [
        "",
        "a b\nc",
        "Ren\u{E9} \u{2AF}",
        "a\r\nb",
        "\u{E9}\r\n\r",
        "e\u{300}\u{E9}",
        "\u{AE}\u{200D}\u{AE}",
        "\u{D55C}\u{1112}\u{1161}",
        &low,
    ] {
        let ours: Vec<_> = super::text::clusters(text).collect();
        let theirs: Vec<_> = text.grapheme_indices(true).collect();
        assert_eq!(ours, theirs, "{text:?}");
    }
}

/// A cluster is drawn composed where a font has it so, else as given where
/// it has that: so `e` and a combining acute are Helvetica's `é`, text
/// already composed draws as it is, and a font that has a character's given
/// form and not its composed one (U+2126, whose composed form is U+03A9)
/// draws it as before. A comb cell is a cluster.
#[test]
fn clusters_are_drawn_composed_where_a_font_has_them_so() {
    let bytes = |text: &str| made(&TextField::new(text)).unwrap().content;
    assert_eq!(bytes("Cafe\u{301}"), bytes("Caf\u{e9}"));
    assert_eq!(shows(&bytes("Cafe\u{301}"))[0].2, b"Caf\xe9");

    let only = |font: &'static [char], value: &str| {
        let made = text(
            &TextField::new(value),
            &bare(100.0, 20.0),
            &DefaultAppearance::new("F", 10.0, None),
            Res::written(id(9)),
            &Only(font),
            &mut Budget::default(),
        );
        made.map(|made| shows(&made.content).concat_codes())
    };
    // The ohm sign's composed form is omega: where the font has the sign
    // alone, the sign; where it has both, omega.
    assert_eq!(only(&['\u{2126}'], "\u{2126}"), Ok(vec![0]));
    assert_eq!(only(&['\u{2126}', '\u{3a9}'], "\u{2126}"), Ok(vec![1]));
    assert_eq!(only(&['\u{3a9}'], "\u{2126}"), Ok(vec![0]));
    // A font with `e` and the accent, and no `é`, draws them as given.
    assert_eq!(only(&['e', '\u{301}'], "e\u{301}"), Ok(vec![0, 1]));
    assert_eq!(only(&['e', '\u{301}', '\u{e9}'], "e\u{301}"), Ok(vec![2]));
    // Neither form: refused at the character as given.
    assert_eq!(
        only(&['x'], "x\u{2126}"),
        Err(Unmade::Unencodable(UnencodableChar {
            at: 1,
            character: '\u{2126}'
        }))
    );

    // A comb field's cells hold a cluster each, counted as clusters.
    let mut comb = TextField::new("e\u{301}e\u{301}ab");
    comb.flags = FieldFlags::COMB;
    comb.max_len = Some(6);
    let ap = made(&comb).unwrap();
    let cells: Vec<Vec<u8>> = shows(&ap.content).into_iter().map(|s| s.2).collect();
    assert_eq!(
        cells,
        [
            b"\xe9".to_vec(),
            b"\xe9".to_vec(),
            b"a".to_vec(),
            b"b".to_vec()
        ]
    );
    assert!(!ap.overflowed);
    comb.text = "e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}";
    comb.max_len = Some(5);
    let ap = made(&comb).unwrap();
    assert_eq!(shows(&ap.content).len(), 5);
    assert!(ap.overflowed);
    // Past the cells, a cluster no font has is cut, not refused.
    comb.text = "e\u{301}bcde\u{1F600}";
    assert!(made(&comb).unwrap().overflowed);
    // Composed text's clusters are counted too: a letter and a joiner are
    // one cell.
    let mut joined = TextField::new("a\u{200d}bc");
    joined.flags = FieldFlags::COMB;
    joined.max_len = Some(2);
    let ap = text(
        &joined,
        &bare(100.0, 20.0),
        &DefaultAppearance::new("F", 10.0, None),
        Res::written(id(9)),
        &Only(&['a', '\u{200d}', 'b', 'c']),
        &mut Budget::default(),
    )
    .unwrap();
    let cells: Vec<Vec<u8>> = shows(&ap.content).into_iter().map(|s| s.2).collect();
    assert_eq!(cells, [vec![0, 1], vec![2]]);
    assert!(ap.overflowed);
    // A cluster drawn as given is refused at its own character the font
    // lacks.
    assert_eq!(
        made(&TextField::new("aq\u{301}")),
        Err(Unmade::Unencodable(UnencodableChar {
            at: 2,
            character: '\u{301}'
        }))
    );
}

/// The codes of each string, one after the other.
trait Codes {
    fn concat_codes(&self) -> Vec<u8>;
}

impl Codes for Vec<(Vec<u8>, [f32; 2], Vec<u8>)> {
    fn concat_codes(&self) -> Vec<u8> {
        self.iter().flat_map(|s| s.2.iter().copied()).collect()
    }
}

/// A font whose descriptor gives its ascent and descent with a `/FontBBox`
/// measures a field's lines by them as given, past the box, as PDFium does;
/// `pdf-fonts`' own metrics hold them within it.
#[test]
fn a_descriptors_heights_are_taken_as_given() {
    let (font, descriptor) = described(1079, -250, id(2));
    let mut objects = Objects::new();
    objects.insert(id(1), Object::from(font));
    objects.insert(id(2), Object::from(descriptor));
    let fonts = dict! { "Desc" => id(1) };
    let (found, _) = find_told(Some((&fonts, None)), b"Desc", &objects, &Bounds::DEFAULT);
    let font = found.unwrap();
    let metrics = font.layout().font_metrics();
    assert_eq!((metrics.ascent, metrics.descent), (1079.0, -250.0));
    let own = font.font().metrics();
    assert_eq!((own.ascent, own.descent), (800.0, -200.0));
    assert_eq!(metrics.bbox, own.bbox);
}

#[cfg(feature = "embed")]
mod fallback {
    use pdf_content_streams::Res;
    use pdf_fonts::Std14;
    use pdf_fonts::embed::{self, Glyphs, Program};
    use pdf_gfx::{DefaultAppearance, FontSet, LayoutFont, UnencodableChar};
    use unicode_normalization::UnicodeNormalization;

    use pdf_objects::limits::Budget;

    use super::super::{Fallback, FieldFont, TextField, Unmade, text, text_with_fallback};
    use super::{Only, bare, helvetica, id, shows};
    use crate::FieldFlags;

    const VALUE: &str = "\u{141}ukasz Nguy\u{1ec5}n \u{d6}l\u{e7}er";

    fn program() -> Program {
        Program::open(pdf_fixtures::font::latin(1000).build(), 0).unwrap()
    }

    fn da(size: f32) -> DefaultAppearance {
        DefaultAppearance::new("Helv", size, None)
    }

    /// `field` made in `font` and the program, named `20 0 R`, in a box 200
    /// by 40 with no border.
    fn drawn(
        field: &TextField<'_>,
        font: &FieldFont,
        program: &Program,
        size: f32,
    ) -> Result<super::super::MadeWithFallback, Unmade> {
        let fallback = Fallback::new(Res::written(id(20)), program);
        text_with_fallback(
            field,
            &bare(200.0, 40.0),
            &da(size),
            font.res().unwrap(),
            &font.layout(),
            &fallback,
            &mut Budget::default(),
        )
    }

    fn glyphs(glyphs: &Glyphs) -> Vec<(u16, String)> {
        glyphs.iter().map(|(g, t)| (g, t.to_owned())).collect()
    }

    /// A name WinAnsiEncoding has all but two characters of (`Ł` and `ễ`),
    /// which the program has, draws in Helvetica and the program, a run each
    /// where the font changes, each run where the advances before it end,
    /// and the program's glyphs it draws are returned, with their text: one
    /// font written of them draws it.
    #[test]
    fn a_value_is_drawn_in_its_font_and_the_fallback() {
        let program = program();
        let font = helvetica();
        let made = drawn(&TextField::new(VALUE), &font, &program, 12.0).unwrap();
        let needs = &made.appearance.needs.0;
        assert_eq!(needs.len(), 2);
        let fallback = needs
            .iter()
            .find(|n| n.res == Res::written(id(20)))
            .unwrap();
        let shown = shows(&made.appearance.content);
        let fonts: Vec<bool> = shown.iter().map(|s| s.0 == fallback.name).collect();
        assert_eq!(fonts, [true, false, true, false]);
        assert_eq!(shown[0].2, program.codes("\u{141}").unwrap());
        assert_eq!(shown[1].2, b"ukasz Nguy");
        assert_eq!(shown[2].2, program.codes("\u{1ec5}").unwrap());
        assert_eq!(shown[3].2, b"n \xd6l\xe7er");
        // Each run starts where the one before it ends, on one baseline.
        let layout = font.layout();
        let width = |s: &str| {
            s.chars()
                .map(|c| layout.char_advance(c).unwrap())
                .sum::<f32>()
        };
        let ends = [590.0, width("ukasz Nguy"), 560.0];
        let mut x = shown[0].1[0];
        for (i, end) in ends.iter().enumerate() {
            x += end * 12.0 / 1000.0;
            assert!((shown[i + 1].1[0] - x).abs() < 1e-3, "{shown:?}");
            assert_eq!(shown[i + 1].1[1], shown[0].1[1]);
        }
        let mut expected = vec![
            (program.glyph('\u{141}').unwrap(), "\u{141}".to_owned()),
            (program.glyph('\u{1ec5}').unwrap(), "\u{1ec5}".to_owned()),
        ];
        expected.sort();
        assert_eq!(glyphs(&made.glyphs), expected);
        let written = embed::write(&program, &made.glyphs, &embed::Options::default()).unwrap();
        assert!(!written.is_empty());

        // At an automatic size, the same glyphs.
        let at_auto = drawn(&TextField::new(VALUE), &font, &program, 0.0).unwrap();
        assert_eq!(glyphs(&at_auto.glyphs), expected);
    }

    /// Text given decomposed draws as composed: the same bytes and glyphs.
    #[test]
    fn nfd_input_is_drawn_as_nfc() {
        let program = program();
        let font = helvetica();
        let nfd: String = VALUE.nfd().collect();
        assert_ne!(nfd, VALUE);
        for flags in [
            FieldFlags::from_bits(0),
            FieldFlags::MULTILINE,
            FieldFlags::COMB,
        ] {
            let field = |text| {
                let mut field = TextField::new(text);
                field.flags = flags;
                field.max_len = Some(24);
                field
            };
            let composed = drawn(&field(VALUE), &font, &program, 10.0).unwrap();
            let given = drawn(&field(&nfd), &font, &program, 10.0).unwrap();
            assert_eq!(composed.appearance, given.appearance, "{flags:?}");
            assert_eq!(glyphs(&composed.glyphs), glyphs(&given.glyphs), "{flags:?}");
        }
    }

    /// A cluster no font has, as given or composed, is refused at the
    /// first of its characters as given that the field's font lacks, at its
    /// offset in the caller's text: a CJK ideograph, an emoji, an emoji
    /// sequence with a joiner, a control character, a sign whose composed
    /// form neither has. Nothing is drawn in its place.
    #[test]
    fn a_cluster_neither_font_has_is_refused_where_it_is() {
        let program = program();
        let font = helvetica();
        let nfd_cjk = format!("{}\u{4e2d}", "\u{d6}l\u{e7}er".nfd().collect::<String>());
        let cases: [(&str, usize, char); 7] = [
            ("\u{141}ukasz \u{4e2d}", 8, '\u{4e2d}'),
            ("\u{d6}l\u{e7}er \u{1f600}", 8, '\u{1f600}'),
            ("a\u{1f469}\u{200d}\u{1f4bb}", 1, '\u{1f469}'),
            ("ab\u{1}", 2, '\u{1}'),
            (&nfd_cjk, nfd_cjk.find('\u{4e2d}').unwrap(), '\u{4e2d}'),
            ("x\u{2126}", 1, '\u{2126}'),
            ("\u{141}\u{fe0f}", 0, '\u{141}'),
        ];
        for (value, at, character) in cases {
            let made = drawn(&TextField::new(value), &font, &program, 12.0);
            let told = Unmade::Unencodable(UnencodableChar { at, character });
            assert_eq!(made.map(|m| m.glyphs.len()), Err(told.clone()), "{value:?}");
            assert!(value[at..].starts_with(character));
            let mut multiline = TextField::new(value);
            multiline.flags = FieldFlags::MULTILINE;
            let made = drawn(&multiline, &font, &program, 0.0);
            assert_eq!(made.map(|m| m.glyphs.len()), Err(told), "{value:?}");
        }
        // Helvetica alone refuses `Ł`, as it always has.
        let alone = super::made(&TextField::new(VALUE));
        assert_eq!(
            alone,
            Err(Unmade::Unencodable(UnencodableChar {
                at: 0,
                character: '\u{141}'
            }))
        );
    }

    /// A value Helvetica draws whole embeds nothing: its appearance is
    /// `text`'s byte for byte, its resources Helvetica's alone, its glyphs
    /// none, in any layout and decomposed too.
    #[test]
    fn a_winansi_value_embeds_nothing() {
        let program = program();
        let font = helvetica();
        let fallback = Res::written(id(20));
        for value in [
            "Zo\u{eb} Caf\u{e9}",
            "Zoe\u{308} Cafe\u{301}",
            "a b\nc d",
            "",
        ] {
            for (flags, size) in [
                (FieldFlags::from_bits(0), 12.0),
                (FieldFlags::from_bits(0), 0.0),
                (FieldFlags::MULTILINE, 0.0),
                (FieldFlags::COMB, 0.0),
                (FieldFlags::PASSWORD, 12.0),
            ] {
                let mut field = TextField::new(value);
                field.flags = flags;
                field.max_len = Some(10);
                let made = drawn(&field, &font, &program, size).unwrap();
                let alone = text(
                    &field,
                    &bare(200.0, 40.0),
                    &da(size),
                    font.res().unwrap(),
                    &font.layout(),
                    &mut Budget::default(),
                )
                .unwrap();
                assert_eq!(made.appearance, alone, "{value:?} {flags:?}");
                assert!(made.glyphs.is_empty());
                assert!(made.appearance.needs.0.iter().all(|n| n.res != fallback));
            }
        }
    }

    /// A password's characters are each `*`, one a character of the text as
    /// given, in the field's font, or in the fallback where it has no `*`:
    /// the glyphs returned are the star's alone, and no character of the
    /// value reaches the content, the glyphs, an error, or a `Debug`.
    #[test]
    fn a_passwords_glyphs_are_the_stars_alone() {
        let program = program();
        let dingbats = FieldFont::standard(Std14::ZapfDingbats);
        let mut field = TextField::new("\u{141}ukasz\u{4e2d}\u{1f600}");
        field.flags = FieldFlags::PASSWORD;
        let made = drawn(&field, &dingbats, &program, 12.0).unwrap();
        let star = program.codes("*").unwrap();
        let shown = shows(&made.appearance.content);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].2, star.repeat(8));
        let expected = vec![(program.glyph('*').unwrap(), "*".to_owned())];
        assert_eq!(glyphs(&made.glyphs), expected);
        let debug = format!("{made:?} {field:?}");
        assert!(!debug.contains("ukasz"), "{debug}");

        // Decomposed, a star a character as given.
        let nfd: String = "\u{e9}t\u{e9}".nfd().collect();
        field.text = &nfd;
        let made = drawn(&field, &dingbats, &program, 12.0).unwrap();
        assert_eq!(shows(&made.appearance.content)[0].2, star.repeat(5));
        let alone = super::made(&field).unwrap();
        assert_eq!(shows(&alone.content)[0].2, b"*****");
    }

    /// A comb cell holds a cluster, in the first font that has the whole of
    /// it; what's past the cells isn't drawn, nor its glyphs returned.
    #[test]
    fn a_comb_cell_is_a_cluster_in_one_font() {
        let program = program();
        let font = helvetica();
        let mut comb = TextField::new("q\u{301}ab");
        comb.flags = FieldFlags::COMB;
        comb.max_len = Some(3);
        let made = drawn(&comb, &font, &program, 12.0).unwrap();
        let cells: Vec<Vec<u8>> = shows(&made.appearance.content)
            .into_iter()
            .map(|s| s.2)
            .collect();
        assert_eq!(
            cells,
            [
                program.codes("q\u{301}").unwrap(),
                b"a".to_vec(),
                b"b".to_vec()
            ]
        );
        let mut expected = vec![
            (program.glyph('q').unwrap(), "q".to_owned()),
            (program.glyph('\u{301}').unwrap(), "\u{301}".to_owned()),
        ];
        expected.sort();
        assert_eq!(glyphs(&made.glyphs), expected);
        assert!(!made.appearance.overflowed);

        comb.text = "abcde\u{141}";
        comb.max_len = Some(5);
        let made = drawn(&comb, &font, &program, 12.0).unwrap();
        assert!(made.appearance.overflowed);
        assert!(made.glyphs.is_empty());
        assert_eq!(made.appearance.needs.0.len(), 1);
    }

    /// A line's ascent and descent are the largest and smallest of the fonts
    /// drawn on it: Helvetica's are PDFium's face's, 945 and -224, the
    /// program's 850 and -250. Lines of differing heights are a step apart
    /// from the one's descent to the next one's ascent.
    #[test]
    fn a_line_is_as_tall_as_the_fonts_drawn_on_it() {
        let program = program();
        let font = helvetica();
        let baseline = |value: &str, flags| {
            let mut field = TextField::new(value);
            field.flags = flags;
            let made = drawn(&field, &font, &program, 12.0).unwrap();
            shows(&made.appearance.content)
                .iter()
                .map(|s| s.1[1])
                .collect::<Vec<f32>>()
        };
        let single = FieldFlags::from_bits(0);
        let middle = |ascent: f32, descent: f32| 20.0 - 0.5 * (ascent * 12.0 + descent * 12.0);
        assert_eq!(baseline("ab", single), [middle(0.945, -0.224)]);
        assert_eq!(baseline("\u{141}", single), [middle(0.85, -0.25)]);
        let mixed = middle(0.945, -0.25);
        assert_eq!(baseline("a\u{141}", single), [mixed, mixed]);
        // Top-aligned lines: the program's alone, then Helvetica's.
        let lines = baseline("\u{141}\nab", FieldFlags::MULTILINE);
        let first = 40.0 - 0.85 * 12.0;
        assert_eq!(lines[0], first);
        assert!(
            (lines[1] - (first - (0.945 + 0.25) * 12.0)).abs() < 1e-4,
            "{lines:?}"
        );

        // At an automatic size, a single line is fitted by the heights of
        // the fonts drawn on it: the program's alone, 1.1 em, fit 18 points
        // in 20; Helvetica's, 1.169 em, 14. Lines are summed by their own
        // heights: the program's and Helvetica's, 2.269 em, fit 12 points in
        // 27.5, where two lines as tall as both fonts' would not.
        let fallback = Fallback::new(Res::written(id(20)), &program);
        let size = |value: &str, flags, height: f32| {
            let mut field = TextField::new(value);
            field.flags = flags;
            let made = text_with_fallback(
                &field,
                &bare(200.0, height),
                &da(0.0),
                font.res().unwrap(),
                &font.layout(),
                &fallback,
                &mut Budget::default(),
            );
            made.unwrap().appearance.font_size
        };
        assert_eq!(size("\u{141}", single, 20.0), 18.0);
        assert_eq!(size("ab", single, 20.0), 14.0);
        assert_eq!(size("\u{141}\nab", FieldFlags::MULTILINE, 27.5), 12.0);
    }

    /// A tab is drawn as a space, in the program where the field's font has
    /// none, and its glyph is returned for a space.
    #[test]
    fn a_tab_is_drawn_as_a_space() {
        let program = program();
        let fallback = Fallback::new(Res::written(id(20)), &program);
        let made = text_with_fallback(
            &TextField::new("a\tb"),
            &bare(200.0, 40.0),
            &da(12.0),
            Res::written(id(9)),
            &Only(&['a']),
            &fallback,
            &mut Budget::default(),
        )
        .unwrap();
        let mut expected = vec![
            (program.glyph(' ').unwrap(), " ".to_owned()),
            (program.glyph('b').unwrap(), "b".to_owned()),
        ];
        expected.sort();
        assert_eq!(glyphs(&made.glyphs), expected);
    }

    /// A font of a set past the first that draws some of the text, with no
    /// resource, can't be named: the appearance is refused.
    #[test]
    fn a_font_of_a_set_without_a_resource_is_refused_where_its_drawn() {
        struct Two<'a>(&'a dyn LayoutFont, Only);
        impl FontSet for Two<'_> {
            fn faces(&self) -> usize {
                2
            }
            fn face_metrics(&self, face: usize) -> pdf_fonts::FontMetrics {
                match face {
                    0 => self.0.font_metrics(),
                    _ => self.1.font_metrics(),
                }
            }
            fn face_advance(&self, face: usize, ch: char) -> Option<f32> {
                match face {
                    0 => self.0.char_advance(ch),
                    _ => self.1.char_advance(ch),
                }
            }
            fn face_encode(&self, face: usize, ch: char, out: &mut Vec<u8>) -> bool {
                match face {
                    0 => self.0.encode_char(ch, out),
                    _ => self.1.encode_char(ch, out),
                }
            }
        }
        let font = helvetica();
        let layout = font.layout();
        let set = Two(&layout, Only(&['\u{141}']));
        let made = |value| {
            text(
                &TextField::new(value),
                &bare(100.0, 20.0),
                &da(12.0),
                font.res().unwrap(),
                &set,
                &mut Budget::default(),
            )
        };
        assert_eq!(made("a\u{141}"), Err(Unmade::FontNotBindable));
        assert!(made("ab").is_ok());

        let push = |caption| {
            super::super::push_button(
                &super::super::PushButton::new(caption),
                &bare(100.0, 20.0),
                &da(12.0),
                font.res().unwrap(),
                &set,
                &mut Budget::default(),
            )
        };
        assert_eq!(push("a\u{141}"), Err(Unmade::FontNotBindable));
        assert!(push("ab").is_ok());

        let combo = |value| {
            super::super::combo_box(
                &super::super::ComboBox::new(value),
                &bare(100.0, 20.0),
                &da(12.0),
                font.res().unwrap(),
                &set,
                &mut Budget::default(),
            )
        };
        assert_eq!(combo("a\u{141}"), Err(Unmade::FontNotBindable));
        assert!(combo("ab").is_ok());

        let list = |labels: &[&str]| {
            super::super::list_box(
                &super::super::ListBox::new(labels),
                &bare(100.0, 40.0),
                &da(12.0),
                font.res().unwrap(),
                &set,
                &mut Budget::default(),
            )
        };
        assert_eq!(list(&["ab", "a\u{141}"]), Err(Unmade::FontNotBindable));
        assert!(list(&["ab", "cd"]).is_ok());
    }

    /// Push buttons, combo boxes, and list boxes take any `FontSet`, drawing
    /// runs across the field's font and a recording `ProgramFont`, composing
    /// NFD clusters as `text` does, recording only the glyphs drawn on visible
    /// lines, and embedding nothing when the field's font draws the whole text.
    #[test]
    fn buttons_and_choices_draw_in_a_font_set_and_record_fallback_glyphs() {
        use std::sync::Mutex;

        use pdf_content_streams::Concat;
        use pdf_fonts::Fonts;
        use pdf_fonts::embed::Glyphs;
        use pdf_gfx::{ProgramFont, TextPage, TextPageOpts, WithFallback};
        use pdf_objects::{Object, WithStreams, dict};

        use super::super::{ComboBox, ListBox, PushButton, combo_box, list_box, push_button};

        let program = program();
        let font = helvetica();
        let layout = font.layout();
        let helv_res = font.res().unwrap();
        let fb_res = Res::written(id(20));

        let expected = vec![
            (program.glyph('\u{141}').unwrap(), "\u{141}".to_owned()),
            (program.glyph('\u{1ec5}').unwrap(), "\u{1ec5}".to_owned()),
        ];
        let nfd: String = VALUE.nfd().collect();

        // 1. Push button: normal and down captions in two fonts, NFD == NFC.
        let rec = Mutex::new(Glyphs::new());
        let prog_font = ProgramFont::new(&program, &rec);
        let set = WithFallback::new(&layout, &prog_font, fb_res.clone());
        let mut btn = PushButton::new(VALUE);
        btn.pressed_states = true;
        btn.down_caption = Some("Zo\u{eb}");
        let made_nfc = push_button(
            &btn,
            &bare(260.0, 24.0),
            &da(0.0),
            helv_res.clone(),
            &set,
            &mut Budget::default(),
        )
        .unwrap();
        let mut got = glyphs(&rec.into_inner().unwrap());
        got.sort();
        assert_eq!(got, expected);
        assert_eq!(made_nfc.normal.needs.0.len(), 2);
        // The down caption ("Zoë") is WinAnsi alone, so it names Helvetica only.
        assert_eq!(made_nfc.down.as_ref().unwrap().needs.0.len(), 1);

        let rec_nfd = Mutex::new(Glyphs::new());
        let prog_nfd = ProgramFont::new(&program, &rec_nfd);
        let set_nfd = WithFallback::new(&layout, &prog_nfd, fb_res.clone());
        let mut btn_nfd = btn;
        btn_nfd.caption = &nfd;
        let made_nfd = push_button(
            &btn_nfd,
            &bare(260.0, 24.0),
            &da(0.0),
            helv_res.clone(),
            &set_nfd,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(made_nfc, made_nfd);

        // 2. Combo box: mixed runs, NFD == NFC, and read-back through TextPage.
        let rec = Mutex::new(Glyphs::new());
        let prog_font = ProgramFont::new(&program, &rec);
        let set = WithFallback::new(&layout, &prog_font, fb_res.clone());
        let combo_nfc = combo_box(
            &ComboBox::new(VALUE),
            &bare(280.0, 24.0),
            &da(12.0),
            helv_res.clone(),
            &set,
            &mut Budget::default(),
        )
        .unwrap();
        let combo_nfd = combo_box(
            &ComboBox::new(&nfd),
            &bare(280.0, 24.0),
            &da(12.0),
            helv_res.clone(),
            &set,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(combo_nfc, combo_nfd);

        // 3. List box: visible options record fallback glyphs; clipped options
        //    below the box neither draw nor fail on unencodable characters.
        let rec = Mutex::new(Glyphs::new());
        let prog_font = ProgramFont::new(&program, &rec);
        let set = WithFallback::new(&layout, &prog_font, fb_res.clone());
        let labels = ["Zo\u{eb}", VALUE, "\u{4e2d}"];
        let mut lb = ListBox::new(&labels);
        lb.selected = &[1];
        let list_ap = list_box(
            &lb,
            &bare(280.0, 28.0),
            &da(12.0),
            helv_res.clone(),
            &set,
            &mut Budget::default(),
        )
        .unwrap();
        let recorded = rec.into_inner().unwrap();
        let mut got = glyphs(&recorded);
        got.sort();
        assert_eq!(got, expected);

        // Write the embedded subset once and verify `combo_nfc` and `list_ap`
        // extract back cleanly with `TextPage`.
        let font_objs = embed::write(&program, &recorded, &embed::Options::default()).unwrap();
        let mut objects = super::Objects::new();
        let mut streams: std::collections::BTreeMap<pdf_objects::ObjectId, Vec<u8>> =
            std::collections::BTreeMap::new();
        let ids: Vec<_> = (0..font_objs.len()).map(|i| id(20 + i as u32)).collect();
        for (mut obj, &oid) in font_objs.into_iter().zip(&ids) {
            obj.renumber(|to| ids.get(to.number as usize).copied());
            if let Some(s) = obj.as_stream()
                && let Some(b) = s.data.bytes()
            {
                streams.insert(oid, b.to_vec());
            }
            objects.insert(oid, obj);
        }
        let source = WithStreams::new(&objects, |oid, cap| match streams.get(&oid) {
            Some(b) if b.len() <= cap => Ok(b.clone()),
            _ => Err(pdf_objects::Unreadable::new(
                oid,
                pdf_objects::Why::Damaged,
                "none",
            )),
        });
        for (ap, want) in [
            (&combo_nfc, VALUE),
            (
                &list_ap,
                "Zo\u{eb}\n\u{141}ukasz Nguy\u{1ec5}n \u{d6}l\u{e7}er",
            ),
        ] {
            let mut fonts = dict! {};
            for need in &ap.needs.0 {
                match need.res.body() {
                    pdf_content_streams::ResBody::Written(oid) => {
                        fonts.set(need.name.clone(), *oid)
                    }
                    _ => fonts.set(need.name.clone(), Std14::Helvetica.dict()),
                }
            }
            let res_obj = Object::from(dict! { "Font" => fonts });
            let page = TextPage::extract(
                source,
                &Concat::new(&[&ap.content]),
                Some(&res_obj),
                &Fonts::default(),
                TextPageOpts::default(),
                &mut pdf_objects::limits::Budget::default(),
            )
            .unwrap();
            assert_eq!(page.text(), want);
        }
    }

    /// A combo box, a list box and a push button whose text is outside their
    /// font's reach draw in the fallback, and give the glyphs of it that are
    /// drawn, with their text: of a list the lines written, one past the box
    /// not even refused, and of a push button all its appearances', the
    /// rollover's and the down one's only where they're made.
    #[test]
    fn a_choice_and_a_push_button_are_drawn_in_the_font_and_the_fallback() {
        use super::super::{
            ComboBox, ListBox, PushButton, combo_box, combo_box_with_fallback, list_box,
            list_box_with_fallback, push_button, push_button_with_fallback,
        };

        let program = program();
        let font = helvetica();
        let (layout, res) = (font.layout(), font.res().unwrap());
        let fallback = Fallback::new(Res::written(id(20)), &program);
        let (look, budget) = (bare(280.0, 28.0), &mut Budget::default());
        let of = |text: &str| -> Vec<(u16, String)> {
            let mut glyphs: Vec<_> = text
                .chars()
                .map(|c| (program.glyph(c).unwrap(), c.to_string()))
                .collect();
            glyphs.sort();
            glyphs
        };
        let names = |ap: &super::Appearance| -> Vec<bool> {
            (ap.needs.0.iter())
                .map(|need| need.res == fallback.res)
                .collect()
        };

        let mut combo = |text: &str| {
            let combo = ComboBox::new(text);
            combo_box_with_fallback(
                &combo,
                &look,
                &da(12.0),
                res.clone(),
                &layout,
                &fallback,
                budget,
            )
        };
        let made = combo(VALUE).unwrap();
        assert_eq!(glyphs(&made.glyphs), of("\u{141}\u{1ec5}"));
        assert_eq!(names(&made.appearance), [true, false]);
        let shown = shows(&made.appearance.content);
        assert_eq!(shown[0].2, program.codes("\u{141}").unwrap());
        assert_eq!(shown[1].2, b"ukasz Nguy");
        // Neither has an ideograph.
        assert_eq!(
            combo("a\u{4e2d}").unwrap_err(),
            Unmade::Unencodable(UnencodableChar {
                at: 1,
                character: '\u{4e2d}'
            })
        );
        // What the font draws alone, as it alone draws it.
        let plain = combo("Zo\u{eb}").unwrap();
        let alone = ComboBox::new("Zo\u{eb}");
        let budget = &mut Budget::default();
        let alone = combo_box(&alone, &look, &da(12.0), res.clone(), &layout, budget).unwrap();
        assert!(plain.glyphs.is_empty() && plain.appearance == alone);

        let mut list = |labels: &[&str]| {
            let mut list = ListBox::new(labels);
            list.selected = &[1];
            list_box_with_fallback(
                &list,
                &look,
                &da(12.0),
                res.clone(),
                &layout,
                &fallback,
                budget,
            )
        };
        let made = list(&["\u{141}", "x\u{1ec5}", "\u{4e2d}"]).unwrap();
        assert_eq!(glyphs(&made.glyphs), of("\u{141}\u{1ec5}"));
        assert_eq!(names(&made.appearance), [true, false]);
        assert_eq!(
            list(&["a", "\u{141}\u{4e2d}"]).unwrap_err(),
            Unmade::UnencodableOption {
                option: 1,
                character: UnencodableChar {
                    at: 2,
                    character: '\u{4e2d}'
                },
            }
        );
        let labels = ["Zo\u{eb}", "a"];
        let plain = list(&labels).unwrap();
        let mut alone = ListBox::new(&labels);
        alone.selected = &[1];
        let budget = &mut Budget::default();
        let alone = list_box(&alone, &look, &da(12.0), res.clone(), &layout, budget).unwrap();
        assert!(plain.glyphs.is_empty() && plain.appearance == alone);

        let mut push = |button: &PushButton<'_>| {
            let da = &da(12.0);
            push_button_with_fallback(button, &look, da, res.clone(), &layout, &fallback, budget)
        };
        let mut button = PushButton::new("a");
        button.rollover_caption = Some("\u{1ec5}");
        button.down_caption = Some("\u{141}");
        let made = push(&button).unwrap();
        assert!(made.appearances.rollover.is_none() && made.appearances.down.is_none());
        assert!(made.glyphs.is_empty());
        button.pressed_states = true;
        let made = push(&button).unwrap();
        assert_eq!(glyphs(&made.glyphs), of("\u{141}\u{1ec5}"));
        assert_eq!(names(&made.appearances.normal), [false]);
        assert_eq!(names(&made.appearances.rollover.unwrap()), [true]);
        assert_eq!(names(&made.appearances.down.unwrap()), [true]);
        let button = PushButton::new("Zo\u{eb}");
        let plain = push(&button).unwrap();
        let budget = &mut Budget::default();
        let alone = push_button(&button, &look, &da(12.0), res.clone(), &layout, budget).unwrap();
        assert!(plain.glyphs.is_empty() && plain.appearances == alone);
    }

    /// A choice's and a push button's widget are made with a fallback as the
    /// data read of them is.
    #[test]
    fn a_choices_and_a_push_buttons_widget_are_made_with_a_fallback() {
        use pdf_objects::pdf_tokenizer::Rules;
        use pdf_objects::{Object, dict};

        use super::super::{field_choice, push_button_with_fallback, widget_choice, widget_push};
        use super::{Objects, reading};
        use crate::Form;

        let program = program();
        let rect = |y: i32| -> Vec<Object> { [0, y, 200, y + 40].map(Object::from).to_vec() };
        let widget = |name: &str, of: &str, flags: i32, y: i32| {
            dict! {
                "T" => Object::text(name),
                "FT" => Object::name(of),
                "Ff" => flags,
                "DA" => Object::text("/Helv 12 Tf 0 g"),
                "Subtype" => Object::name("Widget"),
                "Rect" => rect(y),
            }
        };
        let opt = || vec![Object::text("\u{1ec5}"), Object::text(VALUE)];
        let mut combo = widget("combo", "Ch", 1 << 17, 0);
        combo.set("Opt", opt());
        combo.set("V", Object::text(VALUE));
        let mut list = widget("list", "Ch", 0, 50);
        list.set("Opt", opt());
        let mut push = widget("push", "Btn", 1 << 16, 100);
        push.set("MK", dict! { "CA" => Object::text(VALUE) });
        let mut objects = Objects::new();
        for (number, dict) in [(1, combo), (2, list), (3, push)] {
            objects.insert(id(number), Object::from(dict));
        }
        let fields: Vec<_> = (1..=3).map(|number| Object::from(id(number))).collect();
        let catalog = dict! { "AcroForm" => dict! { "Fields" => fields } };
        let (rules, budget) = (Rules::Pdfium, &mut Budget::default());
        let form = Form::read(&objects, &catalog, rules, budget)
            .unwrap()
            .unwrap();
        let source = reading(&objects);
        let font = helvetica();
        let (layout, res) = (font.layout(), font.res().unwrap());
        let fallback = Fallback::new(Res::written(id(20)), &program);

        for (field, count) in [(&form.fields()[0], 2), (&form.fields()[1], 2)] {
            let choice = field_choice(source, field, rules, budget, &mut ()).unwrap();
            let widget = &field.widgets()[0];
            let read = widget_choice(source, field, widget, rules, &choice, budget, &mut ());
            let read = read.unwrap();
            assert!(read.make(res.clone(), &layout, budget).is_err());
            let made = read
                .make_with_fallback(res.clone(), &layout, &fallback, budget)
                .unwrap();
            assert_eq!(made.glyphs.len(), count);
            assert_eq!(made.appearance.needs.0.len(), 2);
        }

        let field = &form.fields()[2];
        let read = widget_push(source, field, &field.widgets()[0], rules, budget, &mut ()).unwrap();
        assert!(read.make(res.clone(), &layout, budget).is_err());
        let made = read
            .make_with_fallback(res.clone(), &layout, &fallback, budget)
            .unwrap();
        let (button, look, da) = (read.button(), read.look(), read.default_appearance());
        let direct = push_button_with_fallback(&button, &look, da, res, &layout, &fallback, budget);
        assert_eq!(made, direct.unwrap());
        assert_eq!(made.glyphs.len(), 2);

        // `Debug` prints counts: no character of a caption, no glyph's text.
        let debug = format!("{made:?}");
        assert!(
            !debug.contains("ukasz") && !debug.contains('\u{141}'),
            "{debug}"
        );
        assert!(debug.contains("glyphs: 2"), "{debug}");
    }

    /// The read layer's maker draws what `text_with_fallback` draws of the
    /// plain data it read.
    #[test]
    fn a_widget_is_made_with_a_fallback_as_its_data_is() {
        use pdf_objects::pdf_tokenizer::Rules;
        use pdf_objects::{Object, dict};

        use super::super::widget_text;
        use super::{Objects, reading};
        use crate::Form;

        let program = program();
        let mut objects = Objects::new();
        objects.insert(
            id(1),
            Object::from(dict! {
                "T" => Object::text("name"),
                "FT" => Object::name("Tx"),
                "V" => Object::text(VALUE),
                "DA" => Object::text("/Helv 12 Tf 0 g"),
                "Subtype" => Object::name("Widget"),
                "Rect" => vec![Object::from(0), Object::from(0), Object::from(200), Object::from(20)],
            }),
        );
        let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![Object::from(id(1))] } };
        let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut Budget::default())
            .unwrap()
            .unwrap();
        let field = &form.fields()[0];
        let read = widget_text(
            reading(&objects),
            field,
            &field.widgets()[0],
            Rules::Pdfium,
            None,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        let font = helvetica();
        let fallback = Fallback::new(Res::written(id(20)), &program);
        let made = read
            .make_with_fallback(
                font.res().unwrap(),
                &font.layout(),
                &fallback,
                &mut Budget::default(),
            )
            .unwrap();
        let direct = text_with_fallback(
            &read.field(),
            &read.look(),
            read.default_appearance(),
            font.res().unwrap(),
            &font.layout(),
            &fallback,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(made.appearance, direct.appearance);
        assert_eq!(glyphs(&made.glyphs), glyphs(&direct.glyphs));
        assert_eq!(made.glyphs.len(), 2);

        // `Debug` prints counts: no character of the value, no glyph's text.
        let debug = format!("{made:?} {fallback:?}");
        assert!(
            !debug.contains("ukasz") && !debug.contains('\u{141}'),
            "{debug}"
        );
        assert!(debug.contains("glyphs: 2"), "{debug}");
    }
}

/// A widget whose default appearance string reads empty (there's none, or
/// it's `null`, an empty string, or a value of another type) is drawn under
/// PDFium's rules in the font the form's `/DA` names, read through the two
/// references PDFium's font map reads it through, and in black at an
/// automatic size, the string's own; one that names no font keeps none.
/// Under ISO's rules one string gives all three: a `null` is none, so the
/// form's is taken whole, and an empty string names no font.
#[test]
fn a_widget_whose_default_appearance_reads_empty_takes_the_forms_font_by_pdfiums_rules() {
    type Read = (Option<Vec<u8>>, Option<f32>, Option<Color>, bool);
    // The widget's own `/DA` where `kid` is false, else its parent field's,
    // the widget a kid that holds none.
    let made_by = |own: Option<Object>, form_da: Object, kid: bool, rules: Rules| -> Read {
        let mut widget = dict! {
            "T" => Object::text("f"),
            "FT" => Object::name("Tx"),
            "V" => Object::text("text"),
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(20)],
        };
        let mut parent = dict! {
            "T" => Object::text("p"),
            "FT" => Object::name("Tx"),
            "V" => Object::text("text"),
            "Kids" => vec![Object::from(id(1))],
        };
        if kid {
            for key in ["T", "FT", "V"] {
                widget.remove(key);
            }
            widget.set("Parent", id(2));
        }
        if let Some(own) = own {
            if kid {
                parent.set("DA", own);
            } else {
                widget.set("DA", own);
            }
        }
        let helvetica = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("Helvetica"),
        };
        let objects = Objects::from([
            (id(1), Object::from(widget)),
            (id(2), Object::from(parent)),
            (id(7), Object::from(helvetica)),
            (id(10), Object::from(id(11))),
            (id(11), Object::text("/Helv 9 Tf 0 0 1 rg")),
        ]);
        let catalog = dict! { "AcroForm" => dict! {
            "Fields" => vec![Object::from(id(if kid { 2 } else { 1 }))],
            "DR" => dict! { "Font" => dict! { "Helv" => id(7) } },
            "DA" => form_da,
        } };
        let form = Form::read(&objects, &catalog, rules, &mut Budget::default())
            .unwrap()
            .unwrap();
        let field = form
            .fields()
            .iter()
            .find(|field| field.is_terminal())
            .unwrap();
        let widget = &field.widgets()[0];
        let read = widget_text(
            reading(&objects),
            field,
            widget,
            rules,
            None,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        let made = text_for_widget(
            reading(&objects),
            &form,
            field,
            widget,
            &Fonts::default(),
            rules,
            None,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap();
        let da = read.default_appearance();
        (
            da.font_name.clone(),
            da.font_size,
            da.color,
            made.font.is_fallback(),
        )
    };
    let made = |own, form_da, rules| made_by(own, form_da, false, rules);
    let blue = || Object::text("/Helv 9 Tf 0 0 1 rg");
    let chained = || Object::from(id(10));
    let helv = || Some(b"Helv".to_vec());
    let (pdfium, iso) = (Rules::Pdfium, Rules::Iso);
    let from_form = (helv(), None, None, false);
    let whole = (helv(), Some(9.0), Some(Color::Rgb([0.0, 0.0, 1.0])), false);
    let no_font = (None, None, None, true);

    assert_eq!(made(None, blue(), pdfium), whole);
    assert_eq!(made(Some(Object::null()), blue(), pdfium), from_form);
    assert_eq!(made(Some(Object::text("")), blue(), pdfium), from_form);
    let array = Object::from(vec![Object::from(1), Object::from(2)]);
    assert_eq!(made(Some(array), blue(), pdfium), from_form);
    assert_eq!(made(None, chained(), pdfium), from_form);
    let blue_alone = (None, None, Some(Color::Rgb([0.0, 0.0, 1.0])), true);
    assert_eq!(
        made(Some(Object::text("0 0 1 rg")), blue(), pdfium),
        blue_alone
    );
    // A parent's held, read where its kid widget holds none.
    for own in [Object::null(), Object::text("")] {
        assert_eq!(made_by(Some(own), blue(), true, pdfium), from_form);
    }
    assert_eq!(made_by(None, blue(), true, pdfium), whole);

    assert_eq!(made(Some(Object::null()), blue(), iso), whole);
    assert_eq!(made(Some(Object::text("")), blue(), iso), no_font);
    assert_eq!(made(None, chained(), iso), whole);
    assert_eq!(made_by(Some(Object::null()), blue(), true, iso), whole);
    assert_eq!(made_by(Some(Object::text("")), blue(), true, iso), no_font);
}

/// A widget's own `/DA` held in each shape, over its field's and the form's,
/// in a text field, a push button and a choice field: by PDFium's rules one
/// that's there stops the lookup for the color and the size, and the font is
/// the nearest's its font map reads; by ISO's a `null` is no entry, a chain
/// of references is followed, and one string gives all three.
#[test]
fn a_widgets_own_default_appearance_is_read_as_the_rules_hold_it() {
    use super::{field_choice, widget_choice, widget_push};
    use crate::FieldKind;

    type Read = (Option<Vec<u8>>, Option<f32>, Option<Color>);
    let read = |entries: Dict, own: Option<Object>, rules: Rules| -> Read {
        let mut widget = dict! {
            "Parent" => id(2),
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(20)],
        };
        if let Some(own) = own {
            widget.set("DA", own);
        }
        let mut parent = dict! {
            "T" => Object::text("p"),
            "DA" => Object::text("/Cour 9 Tf 1 0 0 rg"),
            "Kids" => vec![Object::from(id(1))],
        };
        for (key, value) in entries.iter() {
            parent.set(key.to_vec(), value.clone());
        }
        let objects = Objects::from([
            (id(1), Object::from(widget)),
            (id(2), Object::from(parent)),
            (id(10), Object::from(id(11))),
            (id(11), Object::text("/HeBo 8 Tf 0 0 1 rg")),
        ]);
        let catalog = dict! { "AcroForm" => dict! {
            "Fields" => vec![Object::from(id(2))],
            "DA" => Object::text("/TiRo 10 Tf 0 1 0 rg"),
        } };
        let budget = &mut Budget::default();
        let form = Form::read(&objects, &catalog, rules, budget)
            .unwrap()
            .unwrap();
        let field = &form.fields()[0];
        let widget = &field.widgets()[0];
        let objects = reading(&objects);
        let da = match field.kind().unwrap() {
            FieldKind::Text => widget_text(objects, field, widget, rules, None, budget, &mut ())
                .unwrap()
                .default_appearance()
                .clone(),
            FieldKind::PushButton => widget_push(objects, field, widget, rules, budget, &mut ())
                .unwrap()
                .default_appearance()
                .clone(),
            _ => {
                let choice = field_choice(objects, field, rules, budget, &mut ()).unwrap();
                widget_choice(objects, field, widget, rules, &choice, budget, &mut ())
                    .unwrap()
                    .default_appearance()
                    .clone()
            }
        };
        (da.font_name, da.font_size, da.color)
    };
    let whole = |font: &str, size: f32, rgb: [f32; 3]| {
        let font = Some(font.as_bytes().to_vec());
        (font, Some(size), Some(Color::Rgb(rgb)))
    };
    let fields = whole("Cour", 9.0, [1.0, 0.0, 0.0]);
    let chains = whole("HeBo", 8.0, [0.0, 0.0, 1.0]);
    let font_alone = |font: &str, size| (Some(font.as_bytes().to_vec()), size, None);
    for (entries, no_size) in [
        (dict! { "FT" => Object::name("Tx") }, None),
        // A push button's captions with no string to read are 12 points.
        (
            dict! { "FT" => Object::name("Btn"), "Ff" => 65536 },
            Some(12.0),
        ),
        (dict! { "FT" => Object::name("Ch") }, None),
    ] {
        let array = || Object::from(vec![Object::text("/HeBo 8 Tf")]);
        for (own, pdfium, iso) in [
            (None, fields.clone(), fields.clone()),
            (Some(Object::from(id(11))), chains.clone(), chains.clone()),
            (
                Some(Object::null()),
                font_alone("TiRo", no_size),
                fields.clone(),
            ),
            (Some(array()), font_alone("TiRo", no_size), fields.clone()),
            (
                Some(Object::from(id(99))),
                font_alone("Cour", no_size),
                fields.clone(),
            ),
            (
                Some(Object::from(id(10))),
                font_alone("HeBo", no_size),
                chains.clone(),
            ),
        ] {
            let said = format!("{entries:?} {own:?}");
            assert_eq!(
                read(entries.clone(), own.clone(), Rules::Pdfium),
                pdfium,
                "{said}"
            );
            assert_eq!(read(entries.clone(), own, Rules::Iso), iso, "{said}");
        }
    }
}
