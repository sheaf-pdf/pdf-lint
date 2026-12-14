//! Pages' fonts and text through the facade, over files written by pdf-fixtures:
//! the strings each page shows in its fonts, forms followed, each font read once a
//! file, a page written in place, what a call's budget leaves unread, and a
//! locked file.

use std::sync::Arc;

use pdf_fixtures::fixture::{self, Body, Xref};
use pdfs::pdf_content_streams::Pushed;
use pdfs::pdf_crypt::Password;
use pdfs::pdf_crypt::writer::{Kind, Settings};
use pdfs::pdf_fonts::Fonts;
use pdfs::pdf_fonts::{Error as FontError, Unread};
use pdfs::pdf_objects::limits::{Bounds, BudgetExhausted};
use pdfs::pdf_objects::{Dict, Object, ObjectId, Why, dict};
use pdfs::pdf_semantics::pages::{self, Inheritable};
use pdfs::pdf_tokenizer::Rules;
use pdfs::{Error, Options, pdf_fonts};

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
/// it's longer than what reading a page's text holds and keeps: its content, the
/// steps the walk reads of it, its forms and its strings.
fn a_is_z_spaced() -> String {
    format!("{A_IS_Z}{}", " ".repeat(1 << 10))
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

/// A file of one page, 3, whose `/Contents` is `[10 0 R 11 0 R 12 0 R]`: 10 and 12
/// streams of `before` and `after`, and 11 an object in object stream 13, whose
/// data is through a filter no reader takes, listed by cross-reference stream 14;
/// the page's `/Font` F1 is Courier.
fn hidden_by_a_filter(before: &str, after: &str) -> Vec<u8> {
    let mut file = b"%PDF-1.7\n".to_vec();
    let mut at = [0; 15];
    let mut object = |file: &mut Vec<u8>, n: usize, body: &[u8]| {
        at[n] = file.len();
        file.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        file.extend_from_slice(body);
        file.extend_from_slice(b"\nendobj\n");
    };
    let stream = |dict: &str, data: &[u8]| {
        let head = format!("<< {dict} /Length {} >>\nstream\n", data.len());
        [head.as_bytes(), data, b"\nendstream"].concat()
    };
    object(&mut file, 1, b"<< /Type /Catalog /Pages 2 0 R >>");
    object(&mut file, 2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
        /Contents [10 0 R 11 0 R 12 0 R] /Resources << /Font << /F1 << /Type /Font \
        /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >> >> >> >>";
    object(&mut file, 3, page.as_bytes());
    object(&mut file, 10, &stream("", before.as_bytes()));
    object(&mut file, 12, &stream("", after.as_bytes()));
    let packed = "/Type /ObjStm /N 1 /First 5 /Filter /JBIG2Decode";
    object(&mut file, 13, &stream(packed, b"11 0 [ ]"));
    let row = |kind: u8, field: usize, index: u16| {
        let [a, b, c, d] = (field as u32).to_be_bytes();
        let [e, f] = index.to_be_bytes();
        [kind, a, b, c, d, e, f]
    };
    at[14] = file.len();
    let rows: Vec<u8> = (0..15)
        .flat_map(|n| match n {
            1 | 2 | 3 | 10 | 12 | 13 | 14 => row(1, at[n], 0),
            11 => row(2, 13, 0),
            _ => row(0, 0, 65535),
        })
        .collect();
    let xref = format!(
        "14 0 obj\n<< /Type /XRef /Size 15 /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
        rows.len()
    );
    file.extend_from_slice(xref.as_bytes());
    file.extend_from_slice(&rows);
    let end = format!("\nendstream\nendobj\nstartxref\n{}\n%%EOF\n", at[14]);
    file.extend_from_slice(end.as_bytes());
    file
}

/// An element of a page's `/Contents` whose object is in an object stream through
/// a filter the reader doesn't take is gone without, as a stream of no data, and
/// said, by either rules: PDFium finds no object there and draws the rest. The
/// page's content is the rest joined, and its text the rest's strings.
#[test]
fn an_element_a_filter_hides_is_gone_without_and_said() {
    let file = hidden_by_a_filter("BT /F1 9 Tf (AB) Tj ET", "BT /F1 9 Tf (CD) Tj ET");
    for rules in [Rules::Pdfium, Rules::Iso] {
        let mut options = Options::DEFAULT;
        options.rules = rules;
        let pdf = options.from_bytes(&file[..]).unwrap();
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap();
        let content = page.content().unwrap();
        assert_eq!(content.concat().stream_count(), 3, "{rules:?}");
        assert_eq!(content.concat().stream(1), b"", "{rules:?}");
        let said: Vec<_> = (content.concat().undecoded().iter())
            .map(|e| (e.id, e.why))
            .collect();
        let hidden = ObjectId::new(11, 0);
        assert_eq!(said, [(hidden, Why::Filter)], "{rules:?}");
        let text = page.text().unwrap();
        assert_eq!(text.text(), "ABCD", "{rules:?}");
        match &text.unread[..] {
            [Unread::Undecoded { form: None, error }] => {
                assert_eq!((error.id, error.why), (hidden, Why::Filter), "{rules:?}");
            }
            other => panic!("{rules:?}: {other:?}"),
        }
    }
}

/// A page's content joined is held while its text is read, charged to the call's
/// budget beside what the walk spends, and given back as it returns: what reading
/// its text needs of memory is what the walk needs over the content and the
/// content's length.
#[test]
fn a_pages_content_is_held_while_its_text_is_read() {
    let pdf = pdfs::from_bytes(two_pages()).unwrap();
    let reading = pdf.reading();
    let catalog = pdf.catalog().unwrap();
    let table = pages::pages(reading, catalog, Rules::Pdfium, &mut ()).unwrap();
    let page = table.get(1).unwrap();
    let content = pdfs::page::content(reading, page, Rules::Pdfium, &Bounds::DEFAULT).unwrap();
    let len = content.bytes().len();
    let resources = page.attribute(Inheritable::Resources).map(|r| r.written);
    // The walk alone, over the content joined, within `memory`.
    let walked = |memory| {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        let fonts = Fonts::default();
        let concat = content.concat();
        let shown = pdf_fonts::shown(
            reading,
            &fonts,
            resources,
            concat,
            content.res(),
            &mut budget,
        );
        (shown.is_whole(), budget.memory_used())
    };
    let need = (0..1 << 12).find(|&memory| walked(memory).0).unwrap();
    let text = |memory| {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        let fonts = Fonts::default();
        let shown = pdfs::page::text(reading, &fonts, page, Rules::Pdfium, &mut budget).unwrap();
        (shown.is_whole(), budget.memory_used())
    };
    assert_eq!(text(need + len), walked(need));
    assert!(!text(need + len - 1).0);
}

/// A page's streams joined past what's left of the call's memory, where that's
/// no more than its `stream_bytes`, are the budget's error, which `Error::budget`
/// finds, for its content, its text and a strip of its invisible text alike.
#[test]
fn a_join_past_the_memory_left_is_the_budgets() {
    let pdf = pdfs::from_bytes(two_pages()).unwrap();
    let len = pdf
        .pages()
        .unwrap()
        .get(1)
        .unwrap()
        .content()
        .unwrap()
        .bytes()
        .len();
    let mut options = Options::DEFAULT;
    options.bounds = Bounds::DEFAULT.with_memory(len - 1);
    let pdf = options.from_bytes(two_pages()).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(1).unwrap();
    let past = BudgetExhausted::Memory {
        used: 0,
        requested: len,
        limit: len - 1,
    };
    let content = page.content().map(|_| ()).unwrap_err();
    assert_eq!(content.budget(), Some(&past), "{content:?}");
    let text = page.text().map(|_| ()).unwrap_err();
    assert_eq!(text.budget(), Some(&past), "{text:?}");
    // The strip's join too, before pdf-gfx is asked anything.
    let mut doc = pdf.edit().unwrap();
    let opts = pdfs::pdf_gfx::StripOpts::default();
    let strip = doc
        .strip_invisible_text(ObjectId::new(4, 0), &opts)
        .unwrap_err();
    assert!(
        matches!(strip, Error::Budget(spent) if spent == past),
        "{strip:?}"
    );
    // Within it, the content is joined.
    options.bounds = Bounds::DEFAULT.with_memory(len);
    let pdf = options.from_bytes(two_pages()).unwrap();
    let pages = pdf.pages().unwrap();
    assert_eq!(pages.get(1).unwrap().content().unwrap().bytes().len(), len);
}

/// Stripping invisible text from a page whose content has an element a filter
/// hides is refused, as for a stream whose data doesn't decode, since what's
/// written back would leave it out: nothing's written.
#[test]
fn a_strip_of_content_a_filter_hides_is_refused_and_writes_nothing() {
    let file = hidden_by_a_filter("BT /F1 9 Tf 3 Tr (AB) Tj ET", "BT /F1 9 Tf (CD) Tj ET");
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    let before = doc.to_bytes().unwrap();
    let opts = pdfs::pdf_gfx::StripOpts::default();
    let refused = doc
        .strip_invisible_text(ObjectId::new(3, 0), &opts)
        .unwrap_err();
    match refused {
        Error::Gfx(pdfs::pdf_gfx::Error::PageStream(unreadable)) => {
            assert_eq!(
                (unreadable.id, unreadable.why),
                (ObjectId::new(11, 0), Why::Filter)
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(doc.to_bytes().unwrap(), before);
}
