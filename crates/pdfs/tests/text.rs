//! Pages' fonts and text through the facade, over files written by pdf-fixtures:
//! the strings each page shows in its fonts, forms followed, each font read once a
//! file, a page written in place, what a call's budget leaves unread, and a
//! locked file.

use std::sync::Arc;

use pdf_fixtures::fixture::{self, Body, Xref};
use pdfs::pdf_content_streams::Pushed;
use pdfs::pdf_crypt::Password;
use pdfs::pdf_crypt::writer::{Kind, Settings};
use pdfs::pdf_fonts::{Error as FontError, Unread};
use pdfs::pdf_objects::limits::{Bounds, BudgetExhausted};
use pdfs::pdf_objects::{Dict, Object, ObjectId, Why, dict};
use pdfs::{Error, Options};

fn r(n: u32) -> Object {
    Object::reference(n)
}

fn content_stream(data: &str) -> Body {
    Body::stream(dict! {}, data.as_bytes())
}

/// A catalog, 1, a root, 2, over `pages`, each a page of the root's from 3, and
/// `more` beside them.
fn file_of(pages: &[Dict], more: &[(u32, Body)]) -> Vec<u8> {
    let kids: Vec<Object> = (0..pages.len() as u32).map(|i| r(3 + i)).collect();
    let mut objects = vec![
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => kids, "Count" => pages.len() as i64 },
            ),
        ),
    ];
    for (i, page) in pages.iter().enumerate() {
        let mut page = page.clone();
        page.set("Type", Object::name("Page"));
        page.set("Parent", r(2));
        objects.push((3 + i as u32, Body::from(page)));
    }
    objects.extend(more.iter().cloned());
    fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table)
}

/// Courier, as a font dictionary of its own: its `/ToUnicode`, where it's given,
/// object `to_unicode`.
fn courier(to_unicode: Option<u32>) -> Body {
    let mut font = dict! {
        "Type" => Object::name("Font"),
        "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Courier"),
        "Encoding" => Object::name("WinAnsiEncoding"),
    };
    if let Some(to_unicode) = to_unicode {
        font.set("ToUnicode", r(to_unicode));
    }
    Body::from(font)
}

/// A `/ToUnicode` reading `A` as `Z`.
const A_IS_Z: &str =
    "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <005A> endbfchar";

/// F1's `/ToUnicode` in [`two_pages`]: [`A_IS_Z`], with room after it, so that
/// it's longer than what a page's strings and forms are charged, kept and drawn.
fn a_is_z_spaced() -> String {
    format!("{A_IS_Z}{}", " ".repeat(256))
}

/// Two pages over the same fonts: F1, Courier with a `/ToUnicode` (20, 21), F2
/// Courier (22); the first page draws form 30, which draws form 31, each
/// showing a string.
fn two_pages() -> Vec<u8> {
    let resources = dict! {
        "Font" => dict! { "F1" => r(20), "F2" => r(22) },
        "XObject" => dict! { "X" => r(30) },
    };
    let pages = [
        dict! { "Contents" => r(10), "Resources" => resources.clone() },
        dict! { "Contents" => r(11), "Resources" => resources },
    ];
    let form = |content: &str, resources: Option<Dict>| {
        let mut dict =
            dict! { "Type" => Object::name("XObject"), "Subtype" => Object::name("Form") };
        if let Some(resources) = resources {
            dict.set("Resources", resources);
        }
        Body::stream(dict, content.as_bytes())
    };
    let more = [
        (
            10,
            content_stream("BT /F1 12 Tf (AB) Tj /F2 12 Tf [(C) -20 (D)] TJ ET /X Do"),
        ),
        (11, content_stream("BT /F1 12 Tf (A) Tj ET")),
        (20, courier(Some(21))),
        (21, content_stream(&a_is_z_spaced())),
        (22, courier(None)),
        (
            30,
            form(
                "(E) Tj /Y Do",
                Some(dict! { "XObject" => dict! { "Y" => r(31) } }),
            ),
        ),
        (31, form("/F1 9 Tf (A) Tj", None)),
    ];
    file_of(&pages, &more)
}

/// Each page's strings in order, in their fonts, the forms followed two deep;
/// each font read once a file, so both pages show in the same; and the fonts
/// their resources name, in order.
#[test]
fn a_pages_text_is_the_strings_it_shows() {
    let pdf = pdfs::from_bytes(two_pages()).unwrap();
    let pages = pdf.pages().unwrap();
    let first = pages.get(0).unwrap().text().unwrap();
    assert!(first.is_whole(), "{first:?}");
    assert_eq!(first.text(), "ZBCDEZ");
    let forms: Vec<_> = first.strings.iter().map(|s| s.form).collect();
    let (outer, inner) = (Some(ObjectId::new(30, 0)), Some(ObjectId::new(31, 0)));
    assert_eq!(forms, [None, None, None, outer, inner]);
    let second = pages.get(1).unwrap().text().unwrap();
    assert_eq!(second.text(), "Z");
    assert!(Arc::ptr_eq(&first.strings[0].font, &second.strings[0].font));

    let fonts = pages.get(0).unwrap().fonts().unwrap();
    let named: Vec<_> = (fonts.iter())
        .map(|f| {
            (
                f.name.clone(),
                f.font.as_ref().unwrap().as_ref().unwrap().id(),
            )
        })
        .collect();
    let id = |n| Some(ObjectId::new(n, 0));
    assert_eq!(named, [(b"F1".to_vec(), id(20)), (b"F2".to_vec(), id(22))]);
    let kept = fonts[0].font.as_ref().unwrap().as_ref().unwrap();
    assert!(Arc::ptr_eq(kept, &first.strings[0].font));
}

/// A page written in place in its parent's `/Kids` has no object; its text is
/// read all the same.
#[test]
fn a_page_with_no_object_shows_its_text() {
    let page = dict! {
        "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(10),
        "Resources" => dict! { "Font" => dict! { "F1" => r(20) } },
    };
    let objects = [
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![Object::from(page)], "Count" => 1 },
            ),
        ),
        (10, content_stream("BT /F1 9 Tf (A) Tj ET")),
        (20, courier(Some(21))),
        (21, content_stream(A_IS_Z)),
    ];
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    let pdf = pdfs::from_bytes(file).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap();
    assert_eq!(page.attributes().id, None);
    assert_eq!(page.text().unwrap().text(), "Z");
    assert_eq!(page.fonts().unwrap().len(), 1);
}

/// The budget each call is given of the file's bounds: a font past its memory
/// is told, and what's shown in it isn't; each call has a budget of its own.
/// (How deep forms are followed is pdf-content-streams' `FORM_DEPTH`, which
/// pdf-fonts' own tests meet.)
#[test]
fn whats_past_the_budget_is_told() {
    let mut options = Options::DEFAULT;

    // Memory a byte short of the `/ToUnicode`: F1 is told, each page, and the
    // rest, what's shown and drawn, is within it. (The file keeps no object
    // stream, which the reading's own cache would hold of the same bounds.)
    let short = a_is_z_spaced().len() - 1;
    options.bounds = Bounds::DEFAULT.with_memory(short);
    let pdf = options.from_bytes(two_pages()).unwrap();
    let pages = pdf.pages().unwrap();
    for (page, text) in [(0, "CDE"), (1, "")] {
        let shown = pages.get(page).unwrap().text().unwrap();
        assert_eq!(shown.text(), text);
        assert!(shown.unread.iter().all(|u| matches!(
            u,
            Unread::Font { name, error: FontError::Budget(BudgetExhausted::Memory { limit, .. }) }
                if name == b"F1" && *limit == short
        )));
        assert!(!shown.is_whole());
    }
    let fonts = pages.get(0).unwrap().fonts().unwrap();
    assert!(matches!(fonts[0].font, Err(FontError::Budget(_))));
    assert!(fonts[1].font.as_ref().unwrap().is_some());
}

/// The settings of a file encrypted under AES-256 by `user`.
fn aes256() -> Settings<'static> {
    Settings {
        kind: Kind::Aes256,
        user: b"user",
        owner: b"owner",
        p: -4,
        id: b"0123456789abcdef",
        encrypt_metadata: true,
    }
}

/// A locked file's text is an error, its content's, never its ciphertext as
/// text; a font whose `/ToUnicode` is locked says so. Opened by its password, it
/// reads.
#[test]
fn a_locked_files_text_is_an_error() {
    let objects = [
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            ),
        ),
        (
            3,
            Body::from(dict! {
                "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(10),
                "Resources" => dict! { "Font" => dict! { "F1" => r(20) } },
            }),
        ),
        (10, content_stream("BT /F1 9 Tf (A) Tj ET")),
        (20, courier(Some(21))),
        (21, content_stream(A_IS_Z)),
    ];
    let file = fixture::encrypted(&aes256(), &objects, dict! { "Root" => r(1) });
    let locked = pdfs::from_bytes(&file[..]).unwrap();
    let pages = locked.pages().unwrap();
    let page = pages.get(0).unwrap();
    match page.text().unwrap_err() {
        Error::Content(Pushed::Decode(unreadable)) => assert_eq!(unreadable.why, Why::Locked),
        other => panic!("{other:?}"),
    }
    match &page.fonts().unwrap()[0].font {
        Err(FontError::Unreadable(unreadable)) => assert_eq!(unreadable.why, Why::Locked),
        other => panic!("{other:?}"),
    }

    let given = [Password("user")];
    let mut options = Options::DEFAULT;
    options.passwords = &given;
    let pdf = options.from_bytes(&file[..]).unwrap();
    let text = pdf.pages().unwrap().get(0).unwrap().text().unwrap();
    assert_eq!(text.text(), "Z");
}

/// A `Debug` of a page's fonts or its text is bounded: a string of 2,000
/// bytes, and a font's name of 200, are never whole in it. Content's names
/// are read to 255 bytes, as PDFium reads them.
#[test]
fn a_debug_of_a_name_or_a_string_is_bounded() {
    let long = format!("{}STRING_END", "s".repeat(1990));
    let font = format!("F{}NAME_END", "f".repeat(191));
    let page = dict! {
        "Contents" => r(10), "Resources" => dict! { "Font" => dict! { font.as_str() => r(20) } },
    };
    let more = [
        (
            10,
            content_stream(&format!("BT /{font} 9 Tf ({long}) Tj ET")),
        ),
        (20, courier(None)),
    ];
    let pdf = pdfs::from_bytes(file_of(&[page], &more)).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap();
    let text = page.text().unwrap();
    assert_eq!(text.text(), long);
    let fonts = page.fonts().unwrap();
    for printed in [format!("{text:?}"), format!("{fonts:?}")] {
        assert!(printed.len() < 2048, "{} bytes: {printed}", printed.len());
        assert!(!printed.contains("STRING_END"), "{printed}");
        assert!(!printed.contains("NAME_END"), "{printed}");
    }
}

/// A page's stream, or a form's, whose data doesn't decode for the file's own
/// reason, damaged or through a filter the reader doesn't take, is read as none
/// and said, and the rest of the page is read: its content joined, its other
/// streams' strings shown. PDFium reads such a stream's data as written.
#[test]
fn a_stream_that_does_not_decode_is_read_as_none_and_said() {
    let fonts = dict! { "Font" => dict! { "F1" => r(20) } };
    for filter in ["Bogus", "FlateDecode", "DCTDecode"] {
        let undecoded = |data: &str| {
            let dict = dict! { "Filter" => Object::name(filter) };
            Body::stream(dict, data.as_bytes())
        };
        let page = dict! {
            "Contents" => vec![r(10), r(11), r(12)],
            "Resources" => dict! {
                "Font" => dict! { "F1" => r(20) },
                "XObject" => dict! { "X" => r(13) },
            },
        };
        let mut form =
            dict! { "Subtype" => Object::name("Form"), "Filter" => Object::name(filter) };
        form.set("Resources", fonts.clone());
        let more = [
            (10, content_stream("BT /F1 9 Tf (AB) Tj ET")),
            (11, undecoded("BT /F1 9 Tf (CD) Tj ET")),
            (12, content_stream("BT /F1 9 Tf (EF) Tj ET /X Do")),
            (13, Body::stream(form, b"BT /F1 9 Tf (GH) Tj ET")),
            (20, courier(None)),
        ];
        let pdf = pdfs::from_bytes(file_of(&[page], &more)).unwrap();
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap();

        let content = page.content().unwrap();
        assert_eq!(content.concat().stream_count(), 3, "{filter}");
        assert_eq!(content.concat().stream(1), b"", "{filter}");
        let undecoded: Vec<_> = (content.concat().undecoded().iter())
            .map(|e| e.id)
            .collect();
        assert_eq!(undecoded, [ObjectId::new(11, 0)], "{filter}");

        let text = page.text().unwrap();
        assert_eq!(text.text(), "ABEF", "{filter}");
        let said: Vec<_> = (text.unread.iter())
            .map(|unread| match unread {
                Unread::Undecoded { form, error } => (*form, error.id),
                other => panic!("{filter}: {other:?}"),
            })
            .collect();
        let (page_stream, form) = (ObjectId::new(11, 0), ObjectId::new(13, 0));
        assert_eq!(said, [(None, page_stream), (Some(form), form)], "{filter}");
        assert!(!text.is_whole());
    }
}
