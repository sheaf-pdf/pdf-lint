//! Documents written through the facade and read back: new ones, of a page
//! and of a thousand, what they draw with written once, claims, encryption,
//! linearized; files edited and saved whole, linearized and as updates; and
//! what a save refuses, with nothing written.

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::Arc;

use pdf_fixtures::fixture::{self, Body, Xref};
use pdfs::pdf_content_streams::{Balance, ContentWriter, Paint, Reserved};
use pdfs::pdf_crypt::writer::{Kind, Settings};
use pdfs::pdf_crypt::{Password, Permissions, Protection};
use pdfs::pdf_fonts::Std14;
use pdfs::pdf_linearize::family::{self, Rc4};
use pdfs::pdf_objects::limits::Bounds;
use pdfs::pdf_objects::version::Version;
use pdfs::pdf_objects::{Dict, Object, ObjectId, dict};
use pdfs::pdf_semantics::pages::{Inheritable, Origin, PdfBox};
use pdfs::pdf_semantics::xmp::{self, Claims};
use pdfs::pdf_structure::write::{self, Deflate, Unencryptable};
use pdfs::pdf_structure::{Encryption, Source as _};
use pdfs::{Document, Error, Pdf};

fn r(n: u32) -> Object {
    Object::reference(n)
}

const LETTER: PdfBox = PdfBox([0.0, 0.0, 612.0, 792.0]);

/// Page `i`'s text.
fn line(i: usize) -> String {
    format!("Page {}, d\u{e9}j\u{e0} vu \u{2014} \u{20ac}{i}", i + 1)
}

/// What page `i` draws: a square filled, and its line in Helvetica, which
/// every page draws with.
fn draw(page: &mut ContentWriter, i: usize) {
    page.rect(72.0, 72.0, 144.0, 144.0);
    page.paint(Paint::Fill);
    page.begin_text();
    page.font(pdfs::standard_font(Std14::Helvetica), 12.0);
    page.text_move(72.0, 700.0);
    page.show(&Std14::Helvetica.codes(&line(i)).unwrap());
    page.end_text();
}

/// A new document of `n` pages, each a box of its own and its own line.
fn new_document(n: usize) -> (Document<'static>, Vec<Vec<u8>>) {
    let mut doc = Document::new();
    let mut contents = Vec::new();
    for i in 0..n {
        let page = doc.add_page(PdfBox([0.0, 0.0, 300.0 + i as f64, 400.5]));
        draw(page, i);
        contents.push(page.named(&Reserved::default()).0);
    }
    (doc, contents)
}

/// `pdf`'s pages each as its box, its content and its text.
fn read_back<S: pdfs::pdf_structure::read::ByteSource>(
    pdf: &Pdf<S>,
) -> Vec<(PdfBox, Vec<u8>, String)> {
    let pages = pdf.pages().unwrap();
    let read = |page: pdfs::Page<'_, S>| {
        let content = page.content().unwrap().bytes().to_vec();
        let text = page.text().unwrap();
        assert!(text.is_whole());
        (page.attributes().media_box().value, content, text.text())
    };
    pages.iter().map(read).collect()
}

/// A new document of one page and of a thousand reads back page by page as
/// written: its box, its content and its text; and the font every page
/// draws with is one object.
#[test]
fn a_new_document_reads_back_as_written() {
    for n in [1, 1000] {
        let (mut doc, contents) = new_document(n);
        let file = doc.to_bytes().unwrap();
        assert!(file.starts_with(b"%PDF-1.7\n"));
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let mut faults = Vec::new();
        assert_eq!(pdf.pages_with(&mut faults).unwrap().len(), n);
        assert!(faults.is_empty(), "{faults:?}");
        let read = read_back(&pdf);
        for (i, (media_box, content, text)) in read.into_iter().enumerate() {
            assert_eq!(media_box, PdfBox([0.0, 0.0, 300.0 + i as f64, 400.5]));
            assert_eq!(content, contents[i]);
            assert_eq!(text, line(i));
        }
        let pages = pdf.pages().unwrap();
        let fonts: Vec<_> = (pages.iter())
            .map(|page| page.fonts().unwrap()[0].font.as_ref().unwrap().clone())
            .map(|font| font.unwrap().id())
            .collect();
        assert!(fonts.iter().all(|&font| font == fonts[0]), "one object");
        // A file of a cross-reference stream, its objects in object streams,
        // and no fault said of its structure.
        let mut options = pdfs::Options::DEFAULT;
        options.faults = pdfs::pdf_structure::read::Faults::Kept;
        options.rules = pdfs::pdf_tokenizer::Rules::Iso;
        let checked = options.from_bytes(&file[..]).unwrap();
        assert_eq!(checked.pages().unwrap().len(), n);
        assert_eq!(checked.faults(), []);
        assert!(checked.reading().trailer().stream.is_some());
    }
}

/// What two pages draw with is written once: a resource equal to one
/// written before is that object, through the facade and through
/// [`pdfs::build::resource`].
#[test]
fn a_resource_two_pages_draw_with_is_written_once() {
    let mut doc = Document::new();
    let props = pdfs::pdf_content_streams::Res::dict(dict! { "Lang" => Object::text("fr") });
    let props = props.unwrap();
    for _ in 0..2 {
        let page = doc.add_page(LETTER);
        page.begin_marked("Span", props.clone());
        page.end_marked();
    }
    let file = doc.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(file).unwrap();
    let pages = pdf.pages().unwrap();
    let states: Vec<Object> = (pages.iter())
        .map(|page| {
            let resources = page.attributes().attribute(Inheritable::Resources).unwrap();
            let states = resources
                .value
                .as_dict()
                .unwrap()
                .get(b"Properties")
                .unwrap();
            let (_, state) = states.as_dict().unwrap().iter().next().unwrap();
            state.clone()
        })
        .collect();
    assert!(states[0].as_reference().is_some());
    assert_eq!(states[0].as_reference(), states[1].as_reference());

    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! {});
    let mut written = HashMap::new();
    let font = pdfs::standard_font(Std14::Courier);
    let one = pdfs::build::resource(&mut doc, &mut written, &font, Deflate::DEFAULT).unwrap();
    let two = pdfs::build::resource(&mut doc, &mut written, &font, Deflate::DEFAULT).unwrap();
    assert_eq!(one, two);
    assert_eq!(doc.objects().count(), 1);
}

/// A resource of objects is added with their references renumbered to the
/// numbers they're given, one past them `null`, and its streams deflated
/// where they name no filter.
#[test]
fn a_resources_objects_are_numbered_as_added() {
    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! {});
    doc.insert(1, dict! {});
    let form = pdfs::pdf_objects::object::Stream::new(
        dict! {
            "Subtype" => Object::name("Form"),
            "Resources" => dict! { "Font" => dict! { "F" => ObjectId::new(1, 0) } },
            "Gone" => ObjectId::new(7, 0),
        },
        b"BT /F 9 Tf (a) Tj ET".to_vec(),
    );
    let objects: Arc<[Object]> = Arc::new([Object::from(form), Object::from(Std14::Symbol.dict())]);
    let res = pdfs::pdf_content_streams::Res::of(objects).unwrap();
    let mut written = HashMap::new();
    let id = pdfs::build::resource(&mut doc, &mut written, &res, Deflate::DEFAULT).unwrap();
    assert_eq!(id, ObjectId::new(2, 0));
    let form = doc.get(id).unwrap().as_stream().unwrap();
    assert_eq!(
        form.dict.get(b"Filter").unwrap().as_name(),
        Some(&b"FlateDecode"[..])
    );
    let fonts = form.dict.get(b"Resources").unwrap().as_dict().unwrap();
    let font = fonts
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"F")
        .unwrap();
    assert_eq!(font.as_reference(), Some(ObjectId::new(3, 0)));
    assert!(form.dict.get(b"Gone").unwrap().is_null());
    use pdfs::pdf_objects::Streams as _;
    assert_eq!(
        &*doc.decoded(id, usize::MAX).unwrap(),
        b"BT /F 9 Tf (a) Tj ET"
    );
}

/// A page's content is added before what it draws with, each resource
/// after it in the order its content first draws with it.
#[test]
fn a_pages_content_is_numbered_before_its_resources() {
    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! {});
    doc.insert(1, dict! {});
    let mut page = ContentWriter::new();
    page.font(pdfs::standard_font(Std14::Courier), 10.0);
    page.font(pdfs::standard_font(Std14::Symbol), 10.0);
    let mut written = HashMap::new();
    let media_box = pdfs::Rect::new(0.0, 0.0, 612.0, 792.0);
    let dict =
        pdfs::build::page(&mut doc, &mut written, media_box, &page, Deflate::DEFAULT).unwrap();
    let contents = dict.get(b"Contents").unwrap().as_reference();
    assert_eq!(contents, Some(ObjectId::new(2, 0)));
    let resources = dict.get(b"Resources").unwrap().as_dict().unwrap();
    let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
    let numbers: Vec<u32> = (fonts.iter())
        .map(|(_, font)| font.as_reference().unwrap().number)
        .collect();
    assert_eq!(numbers, [3, 4]);
}

/// A page's `/Resources`, and a category of it, given by reference are
/// copied before a need is bound in them: the dictionaries other pages
/// share are never changed.
#[test]
fn a_shared_resources_dictionary_is_copied_never_changed() {
    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! {});
    let shared = dict! {
        "Font" => r(6),
        "ColorSpace" => dict! { "CS0" => Object::name("DeviceRGB") },
    };
    doc.insert(5, shared.clone());
    doc.insert(6, dict! { "F1" => r(7) });
    let mut page = ContentWriter::new();
    page.font(pdfs::standard_font(Std14::TimesRoman), 10.0);
    let (_, needs) = page.finish(&Reserved::default());
    let mut written = HashMap::new();
    let mut resources = r(5);
    pdfs::build::bind(
        &mut doc,
        &mut written,
        &needs,
        &mut resources,
        Deflate::DEFAULT,
    )
    .unwrap();
    let bound = resources.as_dict().unwrap();
    assert_eq!(bound.get(b"ColorSpace"), shared.get(b"ColorSpace"));
    let fonts = bound.get(b"Font").unwrap().as_dict().unwrap();
    assert_eq!(fonts.get(b"F1"), Some(&r(7)));
    assert_eq!(fonts.len(), 2);
    assert_eq!(doc.get_dict(ObjectId::new(5, 0)), Some(&shared));
    assert_eq!(doc.get_dict(ObjectId::new(6, 0)).unwrap().len(), 1);

    // With nothing to bind, a reference stays one.
    let mut resources = r(5);
    let none = Default::default();
    pdfs::build::bind(
        &mut doc,
        &mut written,
        &none,
        &mut resources,
        Deflate::DEFAULT,
    )
    .unwrap();
    assert_eq!(resources, r(5));
}

/// A page's `/Resources`, or a category a need goes in, that reaches an
/// object that doesn't read for the caller's reason fails the bind with
/// why, and changes nothing; one the file damaged is read as none, a new
/// dictionary bound into, as before.
#[test]
fn resources_that_dont_read_for_the_callers_reason_fail_the_bind() {
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_structure::Unread;

    let mut page = ContentWriter::new();
    page.font(pdfs::standard_font(Std14::TimesRoman), 10.0);
    let (_, needs) = page.finish(&Reserved::default());
    for (at, why) in [(5, Why::Locked), (6, Why::Locked), (6, Why::Bounds)] {
        let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! {});
        doc.insert(5, dict! { "Font" => r(6) });
        let unread = match why {
            Why::Bounds => Unread::ContainerCapped { stream: 9 },
            _ => Unread::Undecodable { stream: 9 },
        };
        doc.set_unread(ObjectId::new(at, 0), unread);
        let held = doc.clone();
        let mut written = HashMap::new();
        let mut resources = r(5);
        let error = pdfs::build::bind(
            &mut doc,
            &mut written,
            &needs,
            &mut resources,
            Deflate::DEFAULT,
        )
        .unwrap_err();
        let Error::Unreadable(unreadable) = &error else {
            panic!("{error:?}");
        };
        assert_eq!((unreadable.id, unreadable.why), (ObjectId::new(at, 0), why));
        assert_eq!(resources, r(5));
        assert!(written.is_empty());
        assert!(doc == held, "nothing changed");
    }

    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! {});
    doc.insert(5, dict! { "Font" => r(6) });
    doc.set_unread(ObjectId::new(6, 0), Unread::Other("damaged".into()));
    let mut written = HashMap::new();
    let mut resources = r(5);
    pdfs::build::bind(
        &mut doc,
        &mut written,
        &needs,
        &mut resources,
        Deflate::DEFAULT,
    )
    .unwrap();
    let fonts = resources.as_dict().unwrap().get(b"Font").unwrap();
    assert_eq!(fonts.as_dict().unwrap().len(), 1);
    assert_eq!(written.len(), 1);
}

/// Claims are written as the catalog's metadata stream and read back; a
/// catalog that names one already is refused, nothing changed.
#[test]
fn claims_are_written_and_never_replace_a_packet() {
    let mut claims = Claims::default();
    claims.pdfa_part = Some("2".into());
    claims.pdfa_conformance = Some("B".into());
    let (mut doc, _) = new_document(1);
    doc.claim(&claims).unwrap();
    let file = doc.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    assert_eq!(pdf.claims().unwrap(), Some(claims.clone()));
    let metadata = pdf
        .catalog()
        .unwrap()
        .get(b"Metadata")
        .unwrap()
        .as_reference()
        .unwrap();
    let stream = pdf.reading().get(metadata).unwrap();
    let stream = stream.as_stream().unwrap();
    assert!(!stream.dict.has(b"Filter"));
    assert_eq!(
        stream.dict.get(b"Subtype").unwrap().as_name(),
        Some(&b"XML"[..])
    );

    // Again, refused: the catalog names a packet already.
    let before = doc.structure().objects().count();
    assert!(matches!(doc.claim(&claims), Err(Error::HasMetadata)));
    assert_eq!(doc.structure().objects().count(), before);
    let mut edited = pdf.edit().unwrap();
    assert!(matches!(edited.claim(&claims), Err(Error::HasMetadata)));

    // A claim that wouldn't read back is refused too.
    let (mut doc, _) = new_document(1);
    claims.pdfua_part = Some(" 1".into());
    assert!(matches!(
        doc.claim(&claims),
        Err(Error::Semantics(pdfs::pdf_semantics::Error::XmpWrite(
            xmp::WriteError::Spaced { .. }
        )))
    ));
    assert!(!doc.structure().catalog().unwrap().has(b"Metadata"));
}

/// A metadata packet, written as claims or whole, into a new document or a
/// file's, is saved in the clear, unfiltered, as a PDF/A part wants it, so
/// that a tool that scans a file for its packet finds it.
#[test]
fn a_metadata_packet_is_saved_in_the_clear() {
    let mut claims = Claims::default();
    claims.pdfa_part = Some("2".into());
    claims.pdfa_conformance = Some("B".into());
    let mut meta = xmp::Metadata::default();
    meta.title = Some("A title in the clear".into());
    let file = new_document(1).0.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();

    let (mut claimed, _) = new_document(1);
    claimed.claim(&claims).unwrap();
    let (mut set, _) = new_document(1);
    set.set_metadata(&meta).unwrap();
    let mut edited = pdf.edit().unwrap();
    edited.claim(&claims).unwrap();
    let mut replaced = pdf.edit().unwrap();
    replaced.set_metadata(&meta).unwrap();
    let saved = [
        (claimed, "<pdfaid:part>2</pdfaid:part>"),
        (set, "A title in the clear"),
        (edited, "<pdfaid:conformance>B</pdfaid:conformance>"),
        (replaced, "A title in the clear"),
    ];
    for (mut doc, packet) in saved {
        let saved = doc.to_bytes().unwrap();
        let held = |text: &str| saved.windows(text.len()).any(|at| at == text.as_bytes());
        assert!(held("<?xpacket begin="), "the packet's start, in the clear");
        assert!(held(packet), "{packet}, in the clear");
        let pdf = pdfs::from_bytes(&saved[..]).unwrap();
        let catalog = pdf.catalog().unwrap();
        let metadata = catalog.get(b"Metadata").unwrap().as_reference().unwrap();
        let stream = pdf.reading().get(metadata).unwrap();
        assert!(!stream.as_stream().unwrap().dict.has(b"Filter"));
    }
}

/// Saved twice, nothing changed between, a document writes the same bytes in
/// the clear; with a page added, a page tree over every page, its nodes'
/// numbers taken again.
#[test]
fn saved_twice_it_writes_the_same_bytes() {
    let (mut doc, _) = new_document(40);
    let first = doc.to_bytes().unwrap();
    assert_eq!(doc.to_bytes().unwrap(), first);
    let (mut again, _) = new_document(40);
    assert_eq!(again.to_bytes().unwrap(), first);
    draw(doc.add_page(LETTER), 40);
    let more = doc.to_bytes().unwrap();
    assert_ne!(more, first);
    let pdf = pdfs::from_bytes(&more[..]).unwrap();
    assert_eq!(pdf.pages().unwrap().len(), 41);
    let last = pdf.pages().unwrap().get(40).unwrap().text().unwrap().text();
    assert_eq!(last, line(40));
}

/// A document of no page is refused, nothing written.
#[test]
fn a_document_of_no_page_is_refused() {
    let mut doc = Document::new();
    let mut out = b"before".to_vec();
    let refused = doc.save_to(&mut out);
    assert!(matches!(
        refused,
        Err(Error::Semantics(pdfs::pdf_semantics::Error::PagesWrite(
            pdfs::pdf_semantics::pages::WriteError::NoPages
        ))),
    ));
    assert_eq!(out, b"before");
    let refused = doc.save_linearized_to(&mut out, &doc.linearize_options());
    assert!(matches!(
        refused,
        Err(Error::Semantics(pdfs::pdf_semantics::Error::PagesWrite(_)))
    ));
    assert_eq!(out, b"before");
}

/// A catalog, a root over `pages` with `root`'s entries too, each a page of
/// the root's, and `more`, numbered from 1, the catalog 1, the root 2, the
/// pages from 3.
fn objects_of(pages: &[Dict], root: Dict, more: &[(u32, Body)]) -> Vec<(u32, Body)> {
    let kids: Vec<Object> = (0..pages.len() as u32).map(|i| r(3 + i)).collect();
    let mut node = dict! {
        "Type" => Object::name("Pages"),
        "Kids" => kids,
        "Count" => pages.len() as i64,
    };
    for (key, value) in root.iter() {
        node.set(key, value.clone());
    }
    let mut objects = vec![
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (2, Body::from(node)),
    ];
    for (i, page) in pages.iter().enumerate() {
        let mut page = page.clone();
        page.set("Type", Object::name("Page"));
        page.set("Parent", r(2));
        objects.push((3 + i as u32, Body::from(page)));
    }
    objects.extend(more.iter().cloned());
    objects
}

/// A file of two pages under a root that gives them a box, a rotation and
/// resources.
fn two_pages(version: &str) -> Vec<u8> {
    let root = dict! {
        "MediaBox" => vec![Object::from(0), 0.into(), 612.into(), 792.into()],
        "CropBox" => vec![Object::from(10), 10.into(), 600.into(), 780.into()],
        "Rotate" => 90,
        "Resources" => dict! { "Font" => dict! { "F1" => r(9) } },
    };
    let pages = [dict! { "Contents" => r(10) }, dict! { "Contents" => r(11) }];
    let more = [
        (9, Body::from(Std14::Courier.dict())),
        (10, Body::stream(dict! {}, b"BT /F1 9 Tf (one) Tj ET")),
        (11, Body::stream(dict! {}, b"BT /F1 9 Tf (two) Tj ET")),
        (
            12,
            Body::from(dict! { "Title" => Object::text("Two pages") }),
        ),
    ];
    let objects = objects_of(&pages, root, &more);
    let trailer = dict! { "Root" => r(1), "Info" => r(12) };
    fixture::file(version, &objects, trailer, Xref::Table)
}

/// An unchanged edit's save is the bytes pdf-structure's writer writes of
/// the reading's document under the same options; an edited 2.0 file is
/// written 2.0, and an older one at least 1.5, as its streams need.
#[test]
fn an_edited_file_is_saved_as_its_document_is_written() {
    let file = two_pages("1.7");
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    let saved = doc.to_bytes().unwrap();
    let reading = pdf.reading();
    let direct = reading.to_document().unwrap();
    let mut written = Vec::new();
    let options = doc.save_options();
    write::document(&mut written, &direct, None, Some(reading), &options).unwrap();
    assert_eq!(saved, written);
    assert_eq!(read_texts(&saved), ["one", "two"]);

    for (version, header) in [("2.0", "2.0"), ("1.4", "1.5"), ("1.7", "1.7")] {
        let file = two_pages(version);
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let saved = pdf.edit().unwrap().to_bytes().unwrap();
        let wanted = format!("%PDF-{header}\n");
        assert!(saved.starts_with(wanted.as_bytes()), "{version}");
        let linearized = pdf.edit().unwrap();
        let options = linearized.linearize_options();
        let mut out = Vec::new();
        let mut linearized = linearized;
        linearized.save_linearized_to(&mut out, &options).unwrap();
        assert!(out.starts_with(wanted.as_bytes()), "linearized {version}");
    }
    // A new document is 1.7.
    let (mut doc, _) = new_document(1);
    assert_eq!(doc.save_options().version, Version::new(1, 7));
    assert!(doc.to_bytes().unwrap().starts_with(b"%PDF-1.7\n"));
}

/// Each page's text in `file`.
fn read_texts(file: &[u8]) -> Vec<String> {
    let pdf = pdfs::from_bytes(file).unwrap();
    let pages = pdf.pages().unwrap();
    pages
        .iter()
        .map(|page| page.text().unwrap().text())
        .collect()
}

/// A page added to an edited file is a kid of its root with every
/// attribute a page inherits its own, so the root's give it nothing; the
/// root's `/Count` is one more.
#[test]
fn a_page_added_to_an_edited_file_inherits_nothing() {
    let file = two_pages("1.7");
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    draw(doc.add_page(PdfBox([0.0, 0.0, 200.0, 300.0])), 2);
    let saved = doc.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&saved[..]).unwrap();
    let mut faults = Vec::new();
    let pages = pdf.pages_with(&mut faults).unwrap();
    assert!(faults.is_empty(), "{faults:?}");
    assert_eq!(pages.len(), 3);
    assert_eq!(pages.counted(), 3);
    let added = pages.get(2).unwrap();
    let attributes = added.attributes();
    let small = PdfBox([0.0, 0.0, 200.0, 300.0]);
    assert_eq!(
        (attributes.media_box().value, attributes.media_box().origin),
        (small, Origin::Own)
    );
    assert_eq!(
        (attributes.crop_box().value, attributes.crop_box().origin),
        (small, Origin::Own)
    );
    assert_eq!(
        (attributes.rotate().value, attributes.rotate().origin),
        (0, Origin::Own)
    );
    let resources = attributes.attribute(Inheritable::Resources).unwrap();
    assert_eq!(resources.origin, Origin::Own);
    assert_eq!(added.text().unwrap().text(), line(2));
    // The pages read before are as they were.
    let first = pages.get(0).unwrap().attributes();
    assert_eq!(first.rotate().value, 90);
    assert_eq!(read_texts(&saved), ["one", "two", &line(2)]);
}

/// The path of a file a `Pdf` opened by its path reads by position is
/// refused, nothing written; one read into memory first is written over.
#[test]
fn a_save_never_writes_over_the_file_read_by_position() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("two.pdf");
    let file = two_pages("1.7");
    std::fs::write(&path, &file).unwrap();
    let pdf = pdfs::open(&path).unwrap();
    let mut doc = pdf.edit().unwrap();
    draw(doc.add_page(LETTER), 2);
    assert!(matches!(doc.save(&path), Err(Error::SameFile)));
    let options = doc.linearize_options();
    assert!(matches!(
        doc.save_linearized(&path, &options),
        Err(Error::SameFile)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), file);
    // Elsewhere it's written, and the file read is read as it was.
    let other = dir.path().join("three.pdf");
    doc.save(&other).unwrap();
    assert_eq!(read_texts(&std::fs::read(&other).unwrap()).len(), 3);
    assert_eq!(pdf.pages().unwrap().len(), 2);

    // Read into memory, the file is written over.
    let pdf = pdfs::from_bytes(std::fs::read(&path).unwrap()).unwrap();
    let mut doc = pdf.edit().unwrap();
    draw(doc.add_page(LETTER), 2);
    doc.save(&path).unwrap();
    assert_eq!(read_texts(&std::fs::read(&path).unwrap()).len(), 3);
}

/// Each kind of protection reads back by each password, with what it
/// grants; the empty password opens one with an owner's alone.
#[test]
fn a_document_is_encrypted_as_its_protection_says() {
    let user = Password("user").prepared().unwrap();
    let owner = Password("owner").prepared().unwrap();
    let mut no_print = Protection::new(&user);
    no_print.owner = Some(&owner);
    no_print.permissions = Permissions::ALL.without(Permissions::PRINT);
    let mut owner_only = Protection::DEFAULT;
    owner_only.owner = Some(&owner);
    let mut metadata_clear = Protection::new(&user);
    metadata_clear.encrypt_metadata = false;
    // Each protection, the passwords that open it, each with whether it's the
    // owner's, and what it grants: one password alone is the owner's too.
    let all = Permissions::ALL;
    let cases = [
        (Protection::new(&user), [(Some("user"), true); 2], all),
        (
            no_print,
            [(Some("user"), false), (Some("owner"), true)],
            all.without(Permissions::PRINT),
        ),
        (owner_only, [(None, false), (Some("owner"), true)], all),
        (metadata_clear, [(Some("user"), true); 2], all),
    ];
    for (protection, passwords, granted) in cases {
        let (mut doc, contents) = new_document(2);
        let mut claims = Claims::default();
        claims.pdfua_part = Some("1".into());
        doc.claim(&claims).unwrap();
        doc.encrypt(&protection).unwrap();
        let file = doc.to_bytes().unwrap();
        let opened = |password: Option<&str>| {
            let given: Vec<Password> = password.map(Password).into_iter().collect();
            let mut options = pdfs::Options::DEFAULT;
            options.passwords = &given;
            options.from_bytes(file.clone()).unwrap()
        };
        if passwords[0].0.is_some() {
            let locked = opened(None);
            assert_eq!(*locked.encryption(), Encryption::Locked);
            let pages = locked.pages();
            assert!(pages.is_err() || pages.unwrap().get(0).unwrap().content().is_err());
        }
        for (password, is_owner) in passwords {
            let pdf = opened(password);
            let Encryption::Opened {
                owner,
                permissions,
                revision,
                ..
            } = *pdf.encryption()
            else {
                panic!("{:?}", pdf.encryption());
            };
            assert_eq!((owner, permissions), (is_owner, granted), "{password:?}");
            // Revision 6, PDF 2.0's, under the document's own version.
            assert_eq!(revision, 6);
            assert_eq!(pdf.reading().header_version(), Some(Version::new(1, 7)));
            let read = read_back(&pdf);
            assert_eq!(read.len(), 2);
            assert_eq!(read[1].1, contents[1]);
            assert_eq!(read[1].2, line(1));
            assert_eq!(pdf.claims().unwrap(), Some(claims.clone()));
        }
        // In the clear again, it has no /Encrypt.
        doc.decrypt();
        let clear = doc.to_bytes().unwrap();
        let pdf = pdfs::from_bytes(&clear[..]).unwrap();
        assert_eq!(*pdf.encryption(), Encryption::None);
        assert!(!pdf.reading().trailer().dict().has(b"Encrypt"));
    }
    // No password is refused, and nothing changes.
    let (mut doc, _) = new_document(1);
    assert!(matches!(
        doc.encrypt(&Protection::DEFAULT),
        Err(Error::Protection(_))
    ));
    let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
    assert_eq!(*pdf.encryption(), Encryption::None);
}

/// The settings of a file encrypted by `kind` with `user` and `owner`.
fn settings(kind: Kind) -> Settings<'static> {
    Settings {
        kind,
        user: b"user",
        owner: b"owner",
        p: -4,
        id: b"0123456789abcdef",
        encrypt_metadata: true,
    }
}

/// [`two_pages`]' objects, encrypted by `kind`.
fn two_pages_encrypted(kind: Kind) -> Vec<u8> {
    let root = dict! { "MediaBox" => vec![Object::from(0), 0.into(), 612.into(), 792.into()] };
    let pages = [dict! { "Contents" => r(10) }, dict! { "Contents" => r(11) }];
    let more = [
        (10, Body::stream(dict! {}, b"0 0 m 9 9 l S")),
        (11, Body::stream(dict! {}, b"1 1 m 8 8 l S")),
        (
            12,
            Body::from(dict! { "Title" => Object::text("Two pages") }),
        ),
    ];
    let objects = objects_of(&pages, root, &more);
    let trailer = dict! { "Root" => r(1), "Info" => r(12) };
    fixture::encrypted(&settings(kind), &objects, trailer)
}

/// The passwords' encodings, to open a file by.
fn opened_by(file: &[u8], password: &str) -> Pdf<Vec<u8>> {
    let given = [Password(password)];
    let mut options = pdfs::Options::DEFAULT;
    options.passwords = &given;
    options.from_bytes(file.to_vec()).unwrap()
}

/// An edited encrypted file is saved under its own encryption unless told
/// otherwise, whole, linearized and as an update, each read back by its
/// password; decrypted, in the clear.
#[test]
fn an_edited_encrypted_file_keeps_its_encryption() {
    let file = two_pages_encrypted(Kind::Aes256);
    let pdf = opened_by(&file, "user");
    let mut doc = pdf.edit().unwrap();
    draw(doc.add_page(LETTER), 2);
    let saved = doc.to_bytes().unwrap();
    let mut linearized = Vec::new();
    let options = doc.linearize_options();
    doc.save_linearized_to(&mut linearized, &options).unwrap();
    let mut update = Vec::new();
    doc.save_update_to(&mut update).unwrap().unwrap();
    let appended = [&file[..], &update].concat();
    for written in [&saved, &linearized, &appended] {
        let locked = pdfs::from_bytes(&written[..]).unwrap();
        assert_eq!(*locked.encryption(), Encryption::Locked);
        let pdf = opened_by(written, "user");
        assert!(matches!(pdf.encryption(), Encryption::Opened { .. }));
        let read = read_back(&pdf);
        assert_eq!(read.len(), 3);
        assert_eq!(read[2].2, line(2));
    }
    doc.decrypt();
    let clear = doc.to_bytes().unwrap();
    assert_eq!(
        *pdfs::from_bytes(&clear[..]).unwrap().encryption(),
        Encryption::None
    );
    assert_eq!(read_texts(&clear).len(), 3);
    // An update can't change a file's encryption.
    let mut out = Vec::new();
    let refused = doc.save_update_to(&mut out);
    assert!(
        matches!(refused, Err(Error::Write(write::Error::Unmatched))),
        "{refused:?}"
    );
    assert!(out.is_empty());

    // A locked file isn't edited: there's nothing to write it from.
    let locked = pdfs::from_bytes(&file[..]).unwrap();
    assert!(matches!(
        locked.edit(),
        Err(Error::Write(write::Error::Locked))
    ));
}

/// Under an RC4 file's own encryption, what would put new plaintext under
/// a keystream the file used is refused unless the caller says so, as a
/// linearized file and as an update, and what's so written is listed.
#[test]
fn rc4_keystreams_are_reused_only_when_asked() {
    let file = two_pages_encrypted(Kind::Rc4By128);
    let pdf = opened_by(&file, "user");

    // Linearized, objects move to numbers others had.
    let mut doc = pdf.edit().unwrap();
    let mut options = doc.linearize_options();
    let mut out = Vec::new();
    let refused = doc.save_linearized_to(&mut out, &options);
    let keystream = |error: &Error| match error {
        Error::Linearize(family::Error::Write(write::Error::Encrypt { why, .. })) => {
            matches!(why, Unencryptable::Keystream)
        }
        _ => false,
    };
    assert!(refused.as_ref().is_err_and(keystream), "{refused:?}");
    assert!(out.is_empty());
    // The options' `rc4` is pdf-linearize's for a file's bytes, and isn't
    // read here: the document's encryptor is told.
    options.rc4 = Rc4::ReusingKeystreams;
    let refused = doc.save_linearized_to(&mut out, &options);
    assert!(refused.as_ref().is_err_and(keystream), "{refused:?}");
    assert!(out.is_empty());
    doc.reuse_rc4_keystreams();
    let linearized = doc.save_linearized_to(&mut out, &options).unwrap();
    assert!(!linearized.keystreams_reused.is_empty());
    assert_eq!(read_back(&opened_by(&out, "user")).len(), 2);

    // As an update, a string changed at its number.
    let mut doc = pdf.edit().unwrap();
    let info = doc
        .structure_mut()
        .get_dict_mut(ObjectId::new(12, 0))
        .unwrap();
    info.set("Title", Object::text("Another title"));
    let mut out = Vec::new();
    let refused = doc.save_update_to(&mut out);
    let keystream = matches!(
        &refused,
        Err(Error::Write(write::Error::Encrypt {
            why: Unencryptable::Keystream,
            ..
        }))
    );
    assert!(keystream, "{refused:?}");
    assert!(out.is_empty());
    doc.reuse_rc4_keystreams();
    let written = doc.save_update_to(&mut out).unwrap().unwrap();
    assert_eq!(written.keystreams_reused, [ObjectId::new(12, 0)]);
    let updated = opened_by(&[&file[..], &out].concat(), "user");
    let info = updated.info().unwrap().unwrap();
    assert_eq!(info.title.unwrap().to_string(), "Another title");

    // Written whole, nothing goes under a keystream used: nothing to ask.
    let mut doc = pdf.edit().unwrap();
    let written = doc.save_to(&mut Vec::new()).unwrap();
    assert!(written.keystreams_reused.is_empty());
}

/// Linearized, a document's linearization holds and is judged whole.
#[test]
fn a_linearized_document_holds() {
    let (mut doc, _) = new_document(5);
    let options = doc.linearize_options();
    let mut out = Vec::new();
    let linearized = doc.save_linearized_to(&mut out, &options).unwrap();
    assert!(linearized.keystreams_reused.is_empty());
    let pdf = pdfs::from_bytes(&out[..]).unwrap();
    let mut findings = Vec::new();
    let verdict = pdf.linearized_with(&mut findings).unwrap();
    assert!(
        verdict.linearized && verdict.holds && verdict.judged_whole,
        "{findings:?}"
    );
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(read_texts(&out).len(), 5);
    // Through a path too.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("linearized.pdf");
    doc.save_linearized(&path, &options).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), out);
}

/// An edited file saved as an update: appended to the file read, and to a
/// copy of it, the same update; refused, nothing written, after a file
/// that changed and to one that never held it; and `save_update_to`'s
/// bytes the update alone.
#[test]
fn an_update_is_appended_only_to_the_file_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("two.pdf");
    let file = two_pages("1.7");
    std::fs::write(&path, &file).unwrap();
    let copy = dir.path().join("copy.pdf");
    std::fs::copy(&path, &copy).unwrap();
    let changed = dir.path().join("changed.pdf");
    std::fs::write(&changed, [&file[..], b"\n%"].concat()).unwrap();
    let other = dir.path().join("other.pdf");
    let (mut new, _) = new_document(1);
    let new_file = new.to_bytes().unwrap();
    std::fs::write(&other, &new_file).unwrap();

    let pdf = pdfs::open(&path).unwrap();
    let mut doc = pdf.edit().unwrap();
    // Nothing changed: nothing written.
    assert!(doc.save_update(&path).unwrap().is_none());
    let mut out = Vec::new();
    assert!(doc.save_update_to(&mut out).unwrap().is_none());
    assert!(out.is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), file);

    draw(doc.add_page(LETTER), 2);
    let alone = doc.save_update_to(&mut out).unwrap().unwrap();
    // A copy of the file takes it, and the file read.
    assert!(doc.save_update(&copy).unwrap().is_some());
    let updated = std::fs::read(&copy).unwrap();
    assert_eq!(updated, [&file[..], &out].concat());
    assert_eq!(read_texts(&updated), ["one", "two", &line(2)]);
    assert_eq!(alone.base.len, updated.len());
    assert!(doc.save_update(&path).unwrap().is_some());
    assert_eq!(std::fs::read(&path).unwrap(), updated);
    // The file read reads on as it was where it was; it holds the update
    // now, so a second is refused, and so is a write from its reading, which
    // changed under it.
    assert_eq!(pdf.pages().unwrap().len(), 2);
    assert!(matches!(doc.save_update(&path), Err(Error::NotTheBase)));
    assert_eq!(std::fs::read(&path).unwrap(), updated);
    let refused = doc.save_to(&mut Vec::new());
    assert!(
        matches!(refused, Err(Error::Write(write::Error::Changed(None)))),
        "{refused:?}"
    );
    // A file changed since, and another file, are left as they are.
    for (refused, held) in [(&changed, [&file[..], b"\n%"].concat()), (&other, new_file)] {
        assert!(matches!(doc.save_update(refused), Err(Error::NotTheBase)));
        assert_eq!(std::fs::read(refused).unwrap(), held);
    }
    // A path that holds nothing isn't made.
    let missing = dir.path().join("missing.pdf");
    assert!(matches!(doc.save_update(&missing), Err(Error::Io(_))));
    assert!(!missing.exists());

    // A new document has no file to go after.
    assert!(matches!(
        new.save_update_to(&mut Vec::new()),
        Err(Error::NotRead)
    ));
    assert!(matches!(new.save_update(&path), Err(Error::NotRead)));
}

/// A page can't be added to an edited file whose catalog names no page tree
/// node to add it under: refused, nothing written.
#[test]
fn a_page_needs_a_page_tree_to_go_under() {
    let file = fixture::file(
        "1.7",
        &[
            (
                1,
                Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
            ),
            (
                2,
                Body::from(dict! {
                    "Type" => Object::name("Pages"),
                    "Kids" => vec![r(3)],
                    "Count" => Object::name("one"),
                }),
            ),
            (
                3,
                Body::from(dict! { "Type" => Object::name("Page"), "Parent" => r(2) }),
            ),
        ],
        dict! { "Root" => r(1) },
        Xref::Table,
    );
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    doc.add_page(LETTER);
    let mut out = Vec::new();
    assert!(matches!(doc.save_to(&mut out), Err(Error::NoPageTree)));
    assert!(out.is_empty());
}

/// A file whose root's `/Count` can't count a page more within 64 bits:
/// refused before anything is written in, never wrapped; one less, and the
/// page is counted onto it. Read by ISO 32000-2's rules, which hold an
/// integer past 32 bits: PDFium's read one past `u32` as 0.
#[test]
fn a_count_that_cant_count_another_page_is_refused() {
    let file = |count: i64| {
        let objects = objects_of(&[dict! {}], dict! { "Count" => count }, &[]);
        fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table)
    };
    let mut iso = pdfs::Options::DEFAULT;
    iso.rules = pdfs::pdf_tokenizer::Rules::Iso;
    let full = file(i64::MAX);
    let pdf = iso.from_bytes(&full[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    doc.add_page(LETTER);
    let mut out = Vec::new();
    assert!(matches!(doc.save_to(&mut out), Err(Error::NoPageTree)));
    assert!(out.is_empty());
    let root = doc.structure().get_dict(ObjectId::new(2, 0)).unwrap();
    assert_eq!(
        root.get(b"Count").and_then(Object::as_integer),
        Some(i64::MAX)
    );
    assert_eq!(
        root.get(b"Kids").and_then(Object::as_array).map(<[_]>::len),
        Some(1)
    );

    let room = file(i64::MAX - 1);
    let pdf = iso.from_bytes(&room[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    doc.add_page(LETTER);
    doc.save_to(&mut out).unwrap();
    let root = doc.structure().get_dict(ObjectId::new(2, 0)).unwrap();
    assert_eq!(
        root.get(b"Count").and_then(Object::as_integer),
        Some(i64::MAX)
    );
}

/// An edited file's linearized save is laid out within the bounds the file
/// was read under: a plan past their work is refused, and under the defaults
/// it's written.
#[test]
fn a_linearized_save_plans_within_the_files_bounds() {
    // Two pages that share their resources, which the plan lists as shared.
    let mut objects = vec![
        (
            1,
            Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
        ),
        (
            2,
            Body::from(dict! {
                "Type" => Object::name("Pages"),
                "Kids" => vec![r(3), r(4)],
                "Count" => 2,
            }),
        ),
        (
            5,
            Body::from(dict! { "ProcSet" => vec![Object::name("PDF")] }),
        ),
    ];
    for n in [3, 4] {
        let page = dict! {
            "Type" => Object::name("Page"),
            "Parent" => r(2),
            "MediaBox" => vec![Object::from(0), 0.into(), 9.into(), 9.into()],
            "Resources" => r(5),
        };
        objects.push((n, Body::from(page)));
    }
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);

    let mut options = pdfs::Options::DEFAULT;
    options.bounds = Bounds::DEFAULT.with_memory(1 << 20);
    let few = options.from_bytes(&file[..]).unwrap();
    assert_eq!(few.pages().unwrap().len(), 2);
    let mut doc = few.edit().unwrap();
    let mut linearize = doc.linearize_options();
    assert_eq!(linearize.bounds, options.bounds);
    // A plan's shared lists spend a unit of work each object they look at.
    linearize.bounds = linearize.bounds.with_work(0);
    let mut out = Vec::new();
    let refused = doc.save_linearized_to(&mut out, &linearize);
    assert!(
        matches!(
            refused,
            Err(Error::Linearize(family::Error::Plan(
                pdfs::pdf_linearize::plan::Error::Budget(_)
            )))
        ),
        "{refused:?}"
    );
    assert!(out.is_empty());

    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    let linearize = doc.linearize_options();
    assert_eq!(linearize.bounds, Bounds::DEFAULT);
    doc.save_linearized_to(&mut out, &linearize).unwrap();
    assert_eq!(read_texts(&out).len(), 2);
}

/// A letter page's box, as a file writes it.
fn letter() -> Vec<Object> {
    vec![Object::from(0), 0.into(), 612.into(), 792.into()]
}

/// An annotation, 11, drawn by its appearance, 12, a square filled: what a
/// page's flattening draws into its content.
fn square_annotation() -> [(u32, Body); 2] {
    let annot = dict! {
        "Type" => Object::name("Annot"), "Subtype" => Object::name("Square"),
        "Rect" => vec![Object::from(10), 10.into(), 20.into(), 20.into()],
        "AP" => dict! { "N" => r(12) },
    };
    let form = dict! {
        "Type" => Object::name("XObject"), "Subtype" => Object::name("Form"),
        "BBox" => vec![Object::from(0), 0.into(), 10.into(), 10.into()],
    };
    [
        (11, Body::from(annot)),
        (12, Body::stream(form, b"0 0 10 10 re f")),
    ]
}

/// `doc`, edited from `file`, saved whole, linearized and as an update of
/// `file`: each save returned, and what it wrote, where it wrote, as the
/// file it makes.
fn saved_three_ways(file: &[u8], doc: &mut Document<'_>) -> [Result<Vec<u8>, Error>; 3] {
    let whole = doc.to_bytes();
    let options = doc.linearize_options();
    let mut out = Vec::new();
    let linearized = doc.save_linearized_to(&mut out, &options).map(|_| out);
    let mut out = Vec::new();
    let update = doc.save_update_to(&mut out);
    let update = update.map(|_| [file, &out[..]].concat());
    [whole, linearized, update]
}

/// What an edited document reads of itself is read within the bounds its
/// file was read under, a budget of them a call: a page whose annotations
/// are past their work is refused its flattening, nothing changed; within
/// them, flattened. A new document reads within the defaults.
#[test]
fn a_flattening_reads_within_the_files_bounds() {
    use pdfs::annots::FlattenOpts;
    use pdfs::pdf_objects::limits::BudgetExhausted;

    let page = dict! { "Annots" => vec![r(11)] };
    let objects = objects_of(&[page], dict! {}, &square_annotation());
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    let page = ObjectId::new(3, 0);

    // A page's annotations are a unit of work each.
    let mut options = pdfs::Options::DEFAULT;
    options.bounds = Bounds::DEFAULT.with_work(0);
    let pdf = options.from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    assert_eq!(*doc.bounds(), options.bounds);
    let refused = doc.flatten_page(page, FlattenOpts::DEFAULT).unwrap_err();
    assert!(
        matches!(
            refused,
            Error::Annots(pdfs::annots::Error::Budget(BudgetExhausted::Work {
                limit: 0,
                ..
            }))
        ),
        "{refused:?}"
    );
    assert!(doc.save_update_to(&mut Vec::new()).unwrap().is_none());
    let held = doc.structure().get_dict(page).unwrap();
    assert!(held.has(b"Annots"));

    options.bounds = Bounds::DEFAULT.with_work(1 << 10);
    let pdf = options.from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    let plan = doc.flatten_page(page, FlattenOpts::DEFAULT).unwrap();
    assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
    assert!(!doc.structure().get_dict(page).unwrap().has(b"Annots"));

    assert_eq!(*Document::new().bounds(), Bounds::DEFAULT);
}

/// A page flattened draws its annotations in their places whatever the
/// `q`s and `Q`s of its content leave set: `Q`s that restore what it didn't
/// save, `q`s left open, and both, across its streams, one the file broke
/// joined as none, and content that stops lexing counted as far as it's
/// read. The content's own streams are as they were.
#[test]
fn a_flattening_is_isolated_from_the_pages_content() {
    use pdfs::annots::FlattenOpts;
    use pdfs::gfx::{Kind, Matrix};

    let page = ObjectId::new(3, 0);
    let flate = || dict! { "Filter" => Object::name("FlateDecode") };
    let cases: [(&[&[u8]], usize); 6] = [
        (&[b"0 g"], 1),
        (&[b"Q 2 0 0 2 0 0 cm"], 2),
        (&[b"q 2 0 0 2 0 0 cm q"], 1),
        (&[b"q Q Q", b"Q 2 0 0 2 0 0 cm", b"q"], 3),
        (&[b"Q", b"broken", b"2 0 0 2 0 0 cm"], 2),
        (&[b"Q 2 0 0 2 0 0 cm (no end Q Q"], 2),
    ];
    for (streams, opened) in cases {
        let ids: Vec<Object> = (0..streams.len() as u32).map(|i| r(20 + i)).collect();
        let held = dict! { "Annots" => vec![r(11)], "Contents" => ids.clone() };
        let mut objects = objects_of(&[held], dict! {}, &square_annotation());
        for (i, &stream) in streams.iter().enumerate() {
            let data = match stream {
                b"broken" => b"not zlib's Q Q".to_vec(),
                _ => fixture::zlib(stream),
            };
            objects.push((20 + i as u32, Body::stream(flate(), &data)));
        }
        let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let mut doc = pdf.edit().unwrap();
        let plan = doc.flatten_page(page, FlattenOpts::DEFAULT).unwrap();
        assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));

        let contents = doc.structure().get_dict(page).unwrap().get(b"Contents");
        let contents = contents.and_then(Object::as_array).unwrap();
        let held = contents[1..].iter().zip(&ids);
        assert!((held.clone()).all(|(held, id)| held.as_reference() == id.as_reference()));
        assert_eq!(contents.len(), ids.len() + 2);

        let [whole, _, update] = saved_three_ways(&file, &mut doc);
        for saved in [whole.unwrap(), update.unwrap()] {
            let pdf = pdfs::from_bytes(&saved[..]).unwrap();
            let pages = pdf.pages().unwrap();
            let flattened = pages.get(0).unwrap();
            let content = flattened.content().unwrap();
            let opening = b"q\n".repeat(opened);
            assert!(content.bytes().starts_with(&opening), "{streams:?}");
            assert_ne!(content.bytes().get(opening.len()), Some(&b'q'));
            if content.operations().any(|op| op.is_err()) {
                continue;
            }
            let mut whole = Balance::default();
            for op in content.operations() {
                whole.take(&op.unwrap());
            }
            assert_eq!((whole.net, whole.min_prefix), (0, 0), "{streams:?}");
            let mut drawn = Vec::new();
            let interpreted = flattened.interpret(Default::default(), |event| {
                if let Kind::Path(_) = event.kind {
                    drawn.push(event.state.ctm);
                }
                ControlFlow::Continue(())
            });
            interpreted.unwrap();
            // The square's form is placed in its `/Rect`.
            assert_eq!(
                drawn,
                [Matrix::new(1.0, 0.0, 0.0, 1.0, 10.0, 10.0)],
                "{streams:?}"
            );
        }
    }
}

/// An invisible text layer is in the page's own space whatever the `q`s and
/// `Q`s of its content leave set, the content's own streams as they were:
/// added, and put in another's place.
#[test]
fn a_text_layer_is_isolated_from_the_pages_content() {
    use pdfs::gfx::{InvisibleTextOpts, Kind, PlacedLine, PlacedWord, Rect, StripOpts};

    let page = ObjectId::new(3, 0);
    let word = |text| PlacedWord::new(text, Rect::new(72.0, 100.0, 132.0, 118.0));
    let opts = InvisibleTextOpts::new();
    let shown = |file: &[u8]| {
        let pdf = pdfs::from_bytes(file).unwrap();
        let pages = pdf.pages().unwrap();
        let mut shown = Vec::new();
        let interpreted = pages
            .get(0)
            .unwrap()
            .interpret(Default::default(), |event| {
                if let Kind::Text(text) = &event.kind {
                    shown.extend(text.glyphs().map(|glyph| glyph.quad));
                }
                ControlFlow::Continue(())
            });
        interpreted.unwrap();
        shown
    };
    let mut plain = None;
    for streams in [
        &[][..],
        &[&b"0 g"[..]],
        &[b"Q 2 0 0 2 0 0 cm"],
        &[b"q 2 0 0 2 0 0 cm q"],
        &[b"q Q Q", b"Q 2 0 0 2 0 0 cm", b"q"],
    ] {
        let ids: Vec<Object> = (0..streams.len() as u32).map(|i| r(20 + i)).collect();
        let mut held = dict! {};
        if !ids.is_empty() {
            held.set("Contents", ids.clone());
        }
        let mut objects = objects_of(&[held], dict! {}, &[]);
        for (i, stream) in streams.iter().enumerate() {
            objects.push((20 + i as u32, Body::stream(dict! {}, stream)));
        }
        let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let mut doc = pdf.edit().unwrap();
        let added = doc.add_invisible_text(page, &[word("layer")], &opts);
        assert_eq!(added.unwrap().placed_words, 1);
        if !ids.is_empty() {
            let contents = doc.structure().get_dict(page).unwrap().get(b"Contents");
            let contents = contents.and_then(Object::as_array).unwrap();
            let kept = contents[1..=ids.len()].iter().zip(&ids);
            assert!((kept.clone()).all(|(kept, id)| kept.as_reference() == id.as_reference()));
        }
        let added = doc.to_bytes().unwrap();
        let layer = shown(&added);
        assert_eq!(layer.len(), 5, "{streams:?}");
        assert_eq!(&layer, plain.get_or_insert(layer.clone()), "{streams:?}");

        let pdf = pdfs::from_bytes(&added[..]).unwrap();
        let mut doc = pdf.edit().unwrap();
        let line = PlacedLine::new(vec![word("layer")]);
        let replaced = doc.replace_invisible_text(page, &[line], &StripOpts::default(), &opts);
        assert!(replaced.unwrap().stripped.changed);
        assert_eq!(Some(shown(&doc.to_bytes().unwrap())), plain, "{streams:?}");
    }
}

/// The text layer's builders over a document alone read a content stream it
/// holds only by its place in its file through the streams they're given, as
/// an edited document does; with none given they're refused, nothing
/// changed.
#[test]
fn a_text_layers_builders_take_the_files_streams() {
    use pdfs::gfx::{InvisibleTextOpts, PlacedLine, PlacedWord, Rect, StripOpts};
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_objects::{Streams, Why};

    let page = ObjectId::new(3, 0);
    let held = dict! { "Contents" => r(20) };
    let mut objects = objects_of(&[held], dict! {}, &[]);
    let content = b"BT 3 Tr /F 9 Tf (old) Tj ET Q 0 g";
    objects.push((20, Body::stream(dict! {}, content)));
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let words = [PlacedWord::new("new", Rect::new(72.0, 100.0, 132.0, 118.0))];
    let lines = [PlacedLine::new(words.to_vec())];
    let (emit, strip) = (InvisibleTextOpts::new(), StripOpts::default());
    let deflate = Deflate::DEFAULT;
    type Built<'b> =
        &'b dyn Fn(&mut pdfs::pdf_structure::Document, Option<&dyn Streams>) -> Result<(), Error>;
    let builders: [Built<'_>; 4] = [
        &|doc, streams| {
            let budget = &mut Budget::default();
            pdfs::build::add_invisible_text(doc, streams, page, &words, &emit, deflate, budget)
                .map(|_| ())
        },
        &|doc, streams| {
            let budget = &mut Budget::default();
            pdfs::build::add_invisible_text_lines(
                doc, streams, page, &lines, &emit, deflate, budget,
            )
            .map(|_| ())
        },
        &|doc, streams| {
            let budget = &mut Budget::default();
            pdfs::build::strip_invisible_text(doc, streams, page, &strip, deflate, budget)
                .map(|_| ())
        },
        &|doc, streams| {
            let budget = &mut Budget::default();
            pdfs::build::replace_invisible_text(
                doc, streams, page, &lines, &strip, &emit, deflate, budget,
            )
            .map(|_| ())
        },
    ];
    for (which, build) in builders.iter().enumerate() {
        let mut doc = pdf.edit().unwrap().into_structure();
        let held = doc.clone();
        let refused = build(&mut doc, None).unwrap_err();
        assert_eq!(
            refused.unreadable().map(|u| (u.id, u.why)),
            Some((ObjectId::new(20, 0), Why::Detached)),
            "{which}: {refused:?}"
        );
        assert!(doc == held, "{which}: nothing changed");
        build(&mut doc, Some(pdf.reading() as &dyn Streams)).unwrap();
        assert!(doc != held, "{which}");
    }
}

/// A flattening that draws counts its page's content within the file's
/// bounds, and by what the document holds: past them, or of a stream whose
/// data a document alone doesn't hold, it's refused with nothing changed.
/// One that draws nothing doesn't read the content.
#[test]
fn a_flattening_counts_its_content_within_the_files_bounds() {
    use pdfs::annots::FlattenOpts;
    use pdfs::pdf_content_streams::ErrorKind;
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_objects::limits::Budget;

    let page = ObjectId::new(3, 0);
    let image = [
        &b"Q BI /W 4000 /H 1 /BPC 8 /CS /G /F /Fl ID "[..],
        &fixture::zlib(&[0; 4000]),
        b" EI",
    ]
    .concat();
    let file = |content: &[u8], drawn: bool| {
        let held = dict! { "Annots" => vec![r(11)], "Contents" => r(20) };
        let mut objects = objects_of(&[held], dict! {}, &square_annotation());
        if !drawn {
            objects.retain(|(n, _)| *n != 12);
        }
        objects.push((20, Body::stream(dict! {}, content)));
        fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table)
    };
    let flattened = |file: &[u8], bounds: Bounds| {
        let mut options = pdfs::Options::DEFAULT;
        options.bounds = bounds;
        let pdf = options.from_bytes(file).unwrap();
        let mut doc = pdf.edit().unwrap();
        let flattened = doc.flatten_page(page, FlattenOpts::DEFAULT);
        let changed = doc.save_update_to(&mut Vec::new()).unwrap().is_some();
        assert_eq!(changed, flattened.is_ok());
        flattened.map(|plan| (plan.drawn_count, plan.removed_count))
    };
    let small = Bounds::DEFAULT.with_stream_bytes(64);
    let long = b"0 g ".repeat(20);
    match flattened(&file(&long, true), small).unwrap_err() {
        Error::Content(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(flattened(&file(&long, false), small).unwrap(), (0, 1));
    // Finding where the image ends is past the work.
    match flattened(&file(&image, true), Bounds::DEFAULT.with_work(10)).unwrap_err() {
        Error::Gfx(pdfs::gfx::Error::Content { form: None, error }) => {
            assert_eq!(error.kind, ErrorKind::ImageEnds);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        flattened(&file(&image, true), Bounds::DEFAULT).unwrap(),
        (1, 1)
    );

    // The document alone, without the file it's edited from; and with it,
    // which writes what the document edited does.
    for drawn in [true, false] {
        let file = file(b"Q 0 g", drawn);
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let mut edited = pdf.edit().unwrap();
        edited.flatten_page(page, FlattenOpts::DEFAULT).unwrap();
        let mut doc = pdf.edit().unwrap().into_structure();
        let held = doc.clone();
        let mut whole = doc.clone();
        let read = Some(pdf.reading() as &dyn pdfs::pdf_objects::Streams);
        let budget = &mut Budget::default();
        let opts = FlattenOpts::DEFAULT;
        // As the document edited deflates.
        let mut deflate = Deflate::DEFAULT;
        deflate.backend = pdfs::pdf_filters::Backend::ZlibRs;
        pdfs::build::flatten_page(&mut whole, read, page, opts, deflate, budget).unwrap();
        assert!(whole == *edited.structure() && whole != held);
        let flattened =
            pdfs::build::flatten_page(&mut doc, None, page, opts, Deflate::DEFAULT, budget);
        if drawn {
            let refused = flattened.unwrap_err();
            assert_eq!(
                refused.unreadable().map(|u| (u.id, u.why)),
                Some((ObjectId::new(20, 0), Why::Detached))
            );
            assert!(doc == held);
        } else {
            assert_eq!(flattened.unwrap().removed_count, 1);
        }
    }
}

/// The content a flattening counts is held while it's counted: its budget's
/// memory is given back, whatever the content's length.
#[test]
fn a_flattening_gives_back_the_memory_its_content_took() {
    use pdfs::annots::{AnnotColor, BuiltAnnot, FlattenOpts, PaintStyle, ShapeKind};
    use pdfs::pdf_objects::limits::Budget;

    let used = |length: usize| {
        let (mut doc, page) = placed_page();
        let style = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
        let rect = pdfs::Rect::new(72.0, 500.0, 372.0, 560.0);
        let square = BuiltAnnot::shape(ShapeKind::Square, rect, &style);
        let budget = &mut Budget::default();
        pdfs::build::add_annot(&mut doc, page, square, Deflate::DEFAULT, budget).unwrap();
        let content = doc.add(pdfs::pdf_objects::Stream::new(
            Dict::new(),
            b"0 g ".repeat(length),
        ));
        doc.get_dict_mut(page).unwrap().set("Contents", content);
        let opts = FlattenOpts::DEFAULT;
        let budget = &mut Budget::default();
        pdfs::build::flatten_page(&mut doc, None, page, opts, Deflate::DEFAULT, budget).unwrap();
        budget.memory_used()
    };
    assert_eq!(used(1), used(1000));
}

/// A file whose outline's items loop through `/Next`, its catalog asking
/// for its outline shown: read as far as the loop, and edited, saved whole,
/// linearized and as an update, each returning and read back so; and its
/// outline written anew from what was read, read back as written.
#[test]
fn an_outline_that_loops_is_written_without_hanging() {
    use pdfs::pdf_semantics::outlines::OutlineNode;

    let item = |title: &str, other: u32| {
        dict! {
            "Title" => Object::text(title), "Parent" => r(20),
            "Next" => r(other), "Prev" => r(other),
            "Dest" => vec![r(3), Object::name("Fit")],
        }
    };
    let outlines = dict! {
        "Type" => Object::name("Outlines"), "First" => r(21), "Last" => r(22), "Count" => 2,
    };
    let more = [
        (20, Body::from(outlines)),
        (21, Body::from(item("one", 22))),
        (22, Body::from(item("two", 21))),
    ];
    let mut objects = objects_of(&[dict! {}], dict! { "MediaBox" => letter() }, &more);
    let catalog = dict! {
        "Type" => Object::name("Catalog"), "Pages" => r(2),
        "Outlines" => r(20), "PageMode" => Object::name("UseOutlines"),
    };
    objects[0] = (1, Body::from(catalog));
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    let titles = |file: &[u8]| -> Vec<String> {
        let pdf = pdfs::from_bytes(file).unwrap();
        let items = pdf.outlines().unwrap().unwrap();
        items.into_iter().map(|item| item.title).collect()
    };
    assert_eq!(titles(&file), ["one", "two"]);

    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    doc.add_page(LETTER);
    for saved in saved_three_ways(&file, &mut doc) {
        assert_eq!(titles(&saved.unwrap()), ["one", "two"]);
    }

    let read = pdf.outlines().unwrap().unwrap();
    let nodes: Vec<_> = read
        .iter()
        .map(|item| OutlineNode::new(&item.title))
        .collect();
    doc.set_outlines(&nodes).unwrap();
    for saved in saved_three_ways(&file, &mut doc) {
        assert_eq!(titles(&saved.unwrap()), ["one", "two"]);
    }
}

/// Files whose page trees loop, which the reader refuses as PDFium does,
/// edited: one whose root's kid has the root for its kid, and one whose
/// page's `/Parent`s go round. Its page is flattened by its number: under
/// the first, its `/Parent` the root, none of the resources it'd inherit
/// found; under the second, the walk's error, as the page tree's walk gives
/// a page what it inherits and fails on a `/Parent` chain that loops, the
/// page left as it was. A page is added under its root; and it's saved
/// whole, linearized and as an update, each returning: the whole and the
/// update written, the loop kept as it was and refused again, and the
/// linearized refused, as a page tree that loops can't be laid out.
#[test]
fn a_page_tree_that_loops_is_written_without_hanging() {
    use pdfs::annots::FlattenOpts;
    use pdfs::pdf_semantics::pages;

    let node = |parent: u32, kids: Vec<Object>| {
        Body::from(dict! {
            "Type" => Object::name("Pages"), "Parent" => r(parent), "Kids" => kids, "Count" => 1,
        })
    };
    // A file of page 3, under `parent`, root 2 over the page and `kids`, and
    // `more`.
    let file = |parent: u32, kids: &[u32], more: Vec<(u32, Body)>| {
        let page = dict! {
            "Type" => Object::name("Page"), "Parent" => r(parent), "MediaBox" => letter(),
            "Annots" => vec![r(11)],
        };
        let kids: Vec<Object> = [3].iter().chain(kids).map(|&kid| r(kid)).collect();
        let root = dict! {
            "Type" => Object::name("Pages"), "Count" => kids.len() as i64, "Kids" => kids,
        };
        let mut objects = vec![
            (
                1,
                Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
            ),
            (2, Body::from(root)),
            (3, Body::from(page)),
        ];
        objects.extend(more);
        objects.extend(square_annotation());
        fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table)
    };
    // Node 4, a kid of the root, has the root for its kid.
    let kid_loop = file(2, &[4], vec![(4, node(2, vec![r(2)]))]);
    // The page's `/Parent` is 5, whose `/Parent` is 6, whose is 5.
    let more = vec![(5, node(6, vec![r(3)])), (6, node(5, vec![r(5)]))];
    let parent_loop = file(5, &[], more);

    let page = ObjectId::new(3, 0);
    for (file, refusal) in [
        (kid_loop, pages::Error::Cycle),
        (parent_loop, pages::Error::ParentLoop),
    ] {
        let refused = |pdf: &Pdf<&[u8]>| match pdf.pages().unwrap_err() {
            Error::Semantics(pdfs::pdf_semantics::Error::Pages(error)) => {
                assert_eq!(error, refusal);
            }
            other => panic!("{other:?}"),
        };
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        refused(&pdf);
        let mut doc = pdf.edit().unwrap();
        assert!(matches!(
            doc.page_ids(),
            Err(Error::Semantics(pdfs::pdf_semantics::Error::Pages(_)))
        ));

        let flattened = doc.flatten_page(page, FlattenOpts::DEFAULT);
        let dict = doc.structure().get_dict(page).unwrap();
        if refusal == pages::Error::ParentLoop {
            match flattened.unwrap_err() {
                Error::Semantics(pdfs::pdf_semantics::Error::Pages(error)) => {
                    assert_eq!(error, refusal);
                }
                other => panic!("{other:?}"),
            }
            assert!(!dict.has(b"Resources") && dict.has(b"Annots"));
        } else {
            let plan = flattened.unwrap();
            assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
            let resources = dict.get(b"Resources").and_then(Object::as_dict).unwrap();
            let keys: Vec<_> = resources.iter().map(|(key, _)| key.to_vec()).collect();
            assert_eq!(keys, [b"XObject".to_vec()]);
        }

        doc.add_page(LETTER);
        let [whole, linearized, update] = saved_three_ways(&file, &mut doc);
        for saved in [whole, update] {
            let saved = saved.unwrap();
            refused(&pdfs::from_bytes(&saved[..]).unwrap());
        }
        assert!(linearized.is_err());
    }
}

/// The resources a page inherits are found as far up as a page tree goes,
/// 1,024 nodes, as PDFium reads them: a page flattened under 100 nodes keeps
/// the fonts its top node gives, with the appearance drawn beside them.
#[test]
fn a_flattened_page_keeps_what_it_inherits_from_far_up() {
    use pdfs::annots::FlattenOpts;

    const DEPTH: u32 = 100;
    // Node 2 the root, each node from 100 to 100 + DEPTH - 2 under the one
    // before, the page, 3, under the last.
    let node = |n: u32| 100 + n;
    let mut objects = vec![(
        1,
        Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
    )];
    for n in 0..DEPTH - 1 {
        let id = if n == 0 { 2 } else { node(n) };
        let kid = if n + 1 == DEPTH - 1 { 3 } else { node(n + 1) };
        let mut dict =
            dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(kid)], "Count" => 1 };
        if n == 0 {
            dict.set("MediaBox", letter());
            dict.set("Resources", dict! { "Font" => dict! { "F1" => r(9) } });
        } else {
            dict.set("Parent", r(if n == 1 { 2 } else { node(n - 1) }));
        }
        objects.push((id, Body::from(dict)));
    }
    let page = dict! {
        "Type" => Object::name("Page"), "Parent" => r(node(DEPTH - 2)),
        "Contents" => r(10), "Annots" => vec![r(11)],
    };
    objects.push((3, Body::from(page)));
    objects.push((9, Body::from(Std14::Courier.dict())));
    objects.push((10, Body::stream(dict! {}, b"BT /F1 9 Tf (deep) Tj ET")));
    objects.extend(square_annotation());
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    assert_eq!(read_texts(&file), ["deep"]);

    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    let page = ObjectId::new(3, 0);
    let plan = doc.flatten_page(page, FlattenOpts::DEFAULT).unwrap();
    assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
    let resources = doc.structure().get_dict(page).unwrap().get(b"Resources");
    let resources = resources.and_then(Object::as_dict).unwrap();
    let fonts = resources.get(b"Font").and_then(Object::as_dict).unwrap();
    assert_eq!(
        fonts.get(b"F1").and_then(Object::as_reference),
        Some(ObjectId::new(9, 0))
    );
    assert!(resources.has(b"XObject"));
    let saved = doc.to_bytes().unwrap();
    assert_eq!(read_texts(&saved), ["deep"]);
}

/// A page's `/Resources` that names nothing is passed over for its
/// `/Parent`'s, by PDFium's rules and by ISO's, as the page tree's walk
/// passes it over; a null one is by ISO's, where PDFium's walk takes it for
/// the page's own, which is nothing. The page flattened keeps the fonts its
/// root gives where the walk gives them, beside the appearance drawn.
#[test]
fn a_flattened_page_inherits_past_resources_that_name_nothing() {
    use pdfs::Options;
    use pdfs::annots::FlattenOpts;
    use pdfs::pdf_tokenizer::Rules;

    for (own, rules, inherits) in [
        (r(99), Rules::Pdfium, true),
        (r(99), Rules::Iso, true),
        (Object::null(), Rules::Pdfium, false),
        (Object::null(), Rules::Iso, true),
    ] {
        let root = dict! {
            "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1,
            "MediaBox" => letter(), "Resources" => dict! { "Font" => dict! { "F1" => r(9) } },
        };
        let page = dict! {
            "Type" => Object::name("Page"), "Parent" => r(2), "Resources" => own,
            "Contents" => r(10), "Annots" => vec![r(11)],
        };
        let mut objects = vec![
            (
                1,
                Body::from(dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }),
            ),
            (2, Body::from(root)),
            (3, Body::from(page)),
            (9, Body::from(Std14::Courier.dict())),
            (10, Body::stream(dict! {}, b"BT /F1 9 Tf (x) Tj ET")),
        ];
        objects.extend(square_annotation());
        let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);

        let mut options = Options::DEFAULT;
        options.rules = rules;
        let pdf = options.from_bytes(&file[..]).unwrap();
        let mut doc = pdf.edit().unwrap();
        let page = ObjectId::new(3, 0);
        let plan = doc.flatten_page(page, FlattenOpts::DEFAULT).unwrap();
        assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
        let resources = doc.structure().get_dict(page).unwrap().get(b"Resources");
        let resources = resources.and_then(Object::as_dict).unwrap();
        assert_eq!(resources.has(b"Font"), inherits, "{rules:?}");
        assert!(resources.has(b"XObject"));
    }
}

/// A page of a new document, its pages placed, as pdf-structure's document,
/// and the page's number.
fn placed_page() -> (pdfs::pdf_structure::Document, ObjectId) {
    let mut doc = Document::new();
    doc.add_page(LETTER);
    let page = doc.page_ids().unwrap()[0].unwrap();
    (doc.into_structure(), page)
}

/// A `/FreeText` whose font, a Courier, the form is to hold under the name
/// its `/DA` gives, `da`'s.
fn in_courier(da: &pdfs::annots::DefaultAppearance) -> pdfs::annots::BuiltAnnot {
    use pdfs::annots::{BuiltAnnot, PaintStyle, Quadding};

    let rect = pdfs::Rect::new(72.0, 72.0, 272.0, 112.0);
    let style = PaintStyle::default();
    let mut built = BuiltAnnot::free_text(rect, "text", da, Quadding::Left, &style);
    built.da_font = Some(pdfs::standard_font(Std14::Courier));
    built
}

/// An annotation added, or a page flattened, finds its page as it did, and
/// an annotation with a font to register the catalog: a number that holds
/// no dictionary, a reference to none, or nothing is `Error::NoPageTree`,
/// found before a font is registered in the form, and a `/Root` that names no dictionary, or none, `Error::NoCatalog`
/// where `/DA` names a font, each with nothing changed. Where `/DA` names
/// none there's nothing to register, and the annotation is added; and a
/// `/Root` that names the catalog through a chain of references has the
/// font registered in the catalog at its end.
#[test]
fn an_edit_finds_its_page_and_its_catalog_first() {
    use pdfs::annots::{AnnotColor, BuiltAnnot, DefaultAppearance, FlattenOpts, TextIcon};
    use pdfs::pdf_content_streams::Color;
    use pdfs::pdf_objects::limits::Budget;

    let budget = &mut Budget::default();
    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! { "Root" => r(1) });
    doc.insert(1, dict! { "Type" => Object::name("Catalog") });
    doc.insert(2, 2);
    doc.insert(3, r(2));
    doc.insert(4, r(9));
    let held = doc.clone();
    let helv = DefaultAppearance::new("Helv", 12.0, None);
    for page in [2, 3, 4, 5] {
        let page = ObjectId::new(page, 0);
        let rect = pdfs::Rect::new(72.0, 700.0, 96.0, 724.0);
        let note = BuiltAnnot::text_note(rect, "note", TextIcon::Note, AnnotColor::Gray(0.0));
        let added = pdfs::build::add_annot(&mut doc, page, note, Deflate::DEFAULT, budget);
        assert!(matches!(added, Err(Error::NoPageTree)), "{page}: {added:?}");
        // The page is found before a font is registered in the form.
        let added =
            pdfs::build::add_annot(&mut doc, page, in_courier(&helv), Deflate::DEFAULT, budget);
        assert!(matches!(added, Err(Error::NoPageTree)), "{page}: {added:?}");
        let opts = FlattenOpts::DEFAULT;
        let flattened =
            pdfs::build::flatten_page(&mut doc, None, page, opts, Deflate::DEFAULT, budget);
        assert!(matches!(flattened, Err(Error::NoPageTree)), "{page}");
        assert!(doc == held, "{page}");
    }

    let mut fontless = DefaultAppearance::default();
    fontless.color = Some(Color::Gray(0.0));
    for root in [Some(r(2)), Some(r(9)), None] {
        let trailer = root.clone().map(|root| dict! { "Root" => root });
        let trailer = trailer.unwrap_or_default();
        let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), trailer);
        doc.insert(2, 2);
        let page = doc.add(dict! { "Type" => Object::name("Page") });
        let held = doc.clone();
        let refused =
            pdfs::build::add_annot(&mut doc, page, in_courier(&helv), Deflate::DEFAULT, budget);
        assert!(matches!(refused, Err(Error::NoCatalog)), "{root:?}");
        assert!(doc == held, "{root:?}");
        let added = pdfs::build::add_annot(
            &mut doc,
            page,
            in_courier(&fontless),
            Deflate::DEFAULT,
            budget,
        );
        let annot = added.unwrap();
        let annots = doc.get_dict(page).unwrap().get(b"Annots");
        assert_eq!(annots, Some(&Object::from(vec![Object::from(annot)])));
    }

    // A `/Root` that names the catalog through a chain of references: the
    // font is registered in the catalog at its end.
    let mut doc = pdfs::pdf_structure::Document::new(Version::new(1, 7), dict! { "Root" => r(3) });
    doc.insert(1, dict! { "Type" => Object::name("Catalog") });
    doc.insert(2, r(1));
    doc.insert(3, r(2));
    let page = doc.add(dict! { "Type" => Object::name("Page") });
    pdfs::build::add_annot(&mut doc, page, in_courier(&helv), Deflate::DEFAULT, budget).unwrap();
    let catalog = doc.get_dict(ObjectId::new(1, 0)).unwrap();
    assert!(catalog.has(b"AcroForm"));
    assert_eq!(doc.get(ObjectId::new(3, 0)).unwrap(), &r(2));
}

/// What an edit reads that doesn't read for the caller's reason fails it
/// with why, where it was read as none and written over: the page's
/// `/Annots` behind a password fails an annotation added, the form behind
/// one fails its font's registering, and the page's `/Contents` behind one
/// fails a flattening that draws an overlay, each with nothing changed. The
/// font's registering and the annotation's writing are two calls: where the
/// annotation fails after the font is registered, the font stays. One the
/// file damaged is still written over.
#[test]
fn an_edit_fails_on_what_doesnt_read_for_the_callers_reason() {
    use pdfs::annots::{AnnotColor, BuiltAnnot, DefaultAppearance, PaintStyle, ShapeKind};
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_structure::Unread;

    let budget = &mut Budget::default();
    let helv = DefaultAppearance::new("Helv", 12.0, None);
    let locked = |doc: &mut pdfs::pdf_structure::Document| {
        let id = doc.new_id();
        doc.set_unread(id, Unread::Undecodable { stream: 9 });
        id
    };
    let unreadable = |error: &Error| error.unreadable().map(|u| (u.id, u.why));

    // The page's annotations behind a password: no annotation added, and
    // no font registered where it's the font's that's refused.
    for courier in [false, true] {
        let (mut doc, page) = placed_page();
        let annots = locked(&mut doc);
        doc.get_dict_mut(page).unwrap().set("Annots", annots);
        let held = doc.clone();
        let built = match courier {
            true => in_courier(&helv),
            false => in_courier(&DefaultAppearance::default()),
        };
        let refused =
            pdfs::build::add_annot(&mut doc, page, built, Deflate::DEFAULT, budget).unwrap_err();
        assert!(matches!(refused, Error::Annots(_)), "{refused:?}");
        assert_eq!(unreadable(&refused), Some((annots, Why::Locked)));
        let form = doc.catalog().unwrap().get(b"AcroForm");
        assert_eq!(form.is_some(), courier);
        assert_eq!(doc == held, !courier);
    }

    // The form behind a password: the font isn't registered, and the
    // annotation isn't added.
    let (mut doc, page) = placed_page();
    let form = locked(&mut doc);
    doc.catalog_mut().unwrap().set("AcroForm", form);
    let held = doc.clone();
    let built = in_courier(&helv);
    let refused =
        pdfs::build::add_annot(&mut doc, page, built, Deflate::DEFAULT, budget).unwrap_err();
    assert!(matches!(refused, Error::Forms(_)), "{refused:?}");
    assert_eq!(unreadable(&refused), Some((form, Why::Locked)));
    assert!(doc == held);

    // The page's content behind a password: no flattening.
    let (mut doc, page) = placed_page();
    let style = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
    let rect = pdfs::Rect::new(72.0, 500.0, 372.0, 560.0);
    let square = BuiltAnnot::shape(ShapeKind::Square, rect, &style);
    pdfs::build::add_annot(&mut doc, page, square, Deflate::DEFAULT, budget).unwrap();
    let contents = locked(&mut doc);
    doc.get_dict_mut(page).unwrap().set("Contents", contents);
    let held = doc.clone();
    let opts = pdfs::annots::FlattenOpts::DEFAULT;
    let refused = pdfs::build::flatten_page(&mut doc, None, page, opts, Deflate::DEFAULT, budget)
        .unwrap_err();
    assert!(matches!(refused, Error::Content(_)), "{refused:?}");
    assert_eq!(unreadable(&refused), Some((contents, Why::Locked)));
    assert!(doc == held);

    // Damaged, written over.
    let (mut doc, page) = placed_page();
    let damaged = doc.new_id();
    doc.set_unread(damaged, Unread::Other("damaged".into()));
    doc.get_dict_mut(page).unwrap().set("Annots", damaged);
    let built = in_courier(&helv);
    let annot = pdfs::build::add_annot(&mut doc, page, built, Deflate::DEFAULT, budget).unwrap();
    let annots = doc.get_dict(page).unwrap().get(b"Annots");
    assert_eq!(annots, Some(&Object::from(vec![Object::from(annot)])));
}

/// A page that doesn't read for the caller's reason, at the number given or
/// at the end of the chain of references it holds, fails each edit of it
/// with why, where it was read as no page; and so does a catalog an
/// annotation's font is to be registered in, each with nothing changed. A
/// catalog that doesn't read is never asked for where there's no font to
/// register, and a page the file damaged is still no page.
#[test]
fn an_edit_fails_on_a_page_or_a_catalog_that_doesnt_read_for_the_callers_reason() {
    use pdfs::annots::{AnnotColor, BuiltAnnot, FlattenOpts, PaintStyle, ShapeKind};
    use pdfs::gfx::{InvisibleTextOpts, StripOpts};
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_structure::Unread;

    let style = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
    let rect = pdfs::Rect::new(72.0, 500.0, 372.0, 560.0);
    let square = || BuiltAnnot::shape(ShapeKind::Square, rect, &style);
    let budget = &mut Budget::default();
    for (unread, why) in [
        (Unread::ContainerCapped { stream: 9 }, Why::Bounds),
        (Unread::Undecodable { stream: 9 }, Why::Locked),
    ] {
        for chained in [false, true] {
            let (mut doc, _) = placed_page();
            let unreadable = doc.new_id();
            doc.set_unread(unreadable, unread.clone());
            let page = match chained {
                true => doc.add(Object::from(unreadable)),
                false => unreadable,
            };
            let held = doc.clone();
            let refusals = [
                pdfs::build::add_annot(&mut doc, page, square(), Deflate::DEFAULT, budget),
                (pdfs::build::flatten_page(
                    &mut doc,
                    None,
                    page,
                    FlattenOpts::DEFAULT,
                    Deflate::DEFAULT,
                    budget,
                ))
                .map(|_| page),
                (pdfs::build::strip_invisible_text(
                    &mut doc,
                    None,
                    page,
                    &StripOpts::default(),
                    Deflate::DEFAULT,
                    budget,
                ))
                .map(|_| page),
                (pdfs::build::add_invisible_text_lines(
                    &mut doc,
                    None,
                    page,
                    &[],
                    &InvisibleTextOpts::new(),
                    Deflate::DEFAULT,
                    budget,
                ))
                .map(|_| page),
            ];
            for refused in refusals {
                let refused = refused.unwrap_err();
                assert!(matches!(refused, Error::Unreadable(_)), "{refused:?}");
                assert_eq!(
                    refused.unreadable().map(|u| (u.id, u.why)),
                    Some((unreadable, why))
                );
            }
            assert!(doc == held, "nothing changed");
        }

        // The catalog, where `/DA` names a font to register, and where it
        // names none.
        let (mut doc, page) = placed_page();
        let catalog = doc
            .trailer()
            .dict()
            .get(b"Root")
            .unwrap()
            .as_reference()
            .unwrap();
        doc.set_unread(catalog, unread);
        let held = doc.clone();
        let helv = pdfs::annots::DefaultAppearance::new("Helv", 12.0, None);
        let refused =
            pdfs::build::add_annot(&mut doc, page, in_courier(&helv), Deflate::DEFAULT, budget)
                .unwrap_err();
        assert_eq!(
            refused.unreadable().map(|u| (u.id, u.why)),
            Some((catalog, why))
        );
        assert!(doc == held, "nothing changed");
        let nameless = in_courier(&pdfs::annots::DefaultAppearance::default());
        pdfs::build::add_annot(&mut doc, page, nameless, Deflate::DEFAULT, budget).unwrap();
    }

    let (mut doc, _) = placed_page();
    let damaged = doc.new_id();
    doc.set_unread(damaged, Unread::Other("damaged".into()));
    let refused =
        pdfs::build::add_annot(&mut doc, damaged, square(), Deflate::DEFAULT, budget).unwrap_err();
    assert!(matches!(refused, Error::NoPageTree), "{refused:?}");
}

/// A document of a page whose catalog names, by reference, a `/Names` of a
/// `/Dests` tree and an `/EmbeddedFiles` tree of one file, and an `/AF` that
/// lists that file.
fn with_trees() -> pdfs::pdf_structure::Document {
    let (mut doc, page) = placed_page();
    let filespec = doc.add(dict! { "Type" => Object::name("Filespec") });
    let fit = Object::from(vec![Object::from(page), Object::name("Fit")]);
    let dests = dict! { "Names" => vec![Object::bytes(&b"there"[..]), fit] };
    let files = dict! { "Names" => vec![Object::bytes(&b"old.txt"[..]), Object::from(filespec)] };
    let names = doc.add(dict! { "Dests" => dests, "EmbeddedFiles" => files });
    let af = doc.add(vec![Object::from(filespec)]);
    let catalog = doc.catalog_mut().unwrap();
    catalog.set("Names", names);
    catalog.set("AF", af);
    doc
}

/// An embedded file added to a catalog whose `/Names` reaches an object
/// that doesn't read for the caller's reason, past the reading's bounds or
/// behind a password, is refused with why, and nothing changed: the
/// catalog's other trees are never written over with a tree of the new
/// file alone. One the file damaged is read as none, and written over, as
/// before.
#[test]
fn an_embedded_file_never_writes_over_names_that_dont_read_for_the_callers_reason() {
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_semantics::files::NewEmbeddedFile;
    use pdfs::pdf_structure::Unread;

    let spec = NewEmbeddedFile::new("new.txt", 0);
    for (unread, why) in [
        (Unread::ContainerCapped { stream: 9 }, Why::Bounds),
        (Unread::Undecodable { stream: 9 }, Why::Locked),
    ] {
        let mut doc = with_trees();
        let names = doc.new_id();
        doc.set_unread(names, unread);
        doc.catalog_mut().unwrap().set("Names", names);
        let held = doc.clone();
        let budget = &mut Budget::default();
        let data = b"new".to_vec();
        let refused =
            pdfs::build::add_embedded_file(&mut doc, &spec, data, Deflate::DEFAULT, budget)
                .unwrap_err();
        assert_eq!(
            refused.unreadable().map(|u| (u.id, u.why)),
            Some((names, why))
        );
        assert!(doc == held, "nothing changed");
    }

    let mut doc = with_trees();
    let damaged = doc.new_id();
    doc.set_unread(damaged, Unread::Other("damaged".into()));
    doc.catalog_mut().unwrap().set("Names", damaged);
    let budget = &mut Budget::default();
    let data = b"new".to_vec();
    pdfs::build::add_embedded_file(&mut doc, &spec, data, Deflate::DEFAULT, budget).unwrap();
    let names = doc
        .catalog()
        .unwrap()
        .get(b"Names")
        .and_then(Object::as_dict)
        .unwrap();
    assert!(names.has(b"EmbeddedFiles") && !names.has(b"Dests"));
}

/// An embedded file added with a relationship, to a catalog whose `/AF`
/// reaches an object that doesn't read for the caller's reason, is refused
/// with why, and nothing changed: the files the catalog lists are never
/// written over with the new one alone. One the file damaged is read as
/// none, and written over, as before; and one without a relationship
/// leaves `/AF` unread.
#[test]
fn an_embedded_file_never_writes_over_an_af_that_doesnt_read_for_the_callers_reason() {
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_semantics::files::{AfRelationship, NewEmbeddedFile};
    use pdfs::pdf_structure::Unread;

    let related = NewEmbeddedFile::new("new.txt", 0).with_relationship(AfRelationship::Data);
    for (unread, why) in [
        (Unread::ContainerCapped { stream: 9 }, Why::Bounds),
        (Unread::Undecodable { stream: 9 }, Why::Locked),
    ] {
        let mut doc = with_trees();
        let af = doc.new_id();
        doc.set_unread(af, unread);
        doc.catalog_mut().unwrap().set("AF", af);
        let held = doc.clone();
        let budget = &mut Budget::default();
        let data = b"new".to_vec();
        let refused =
            pdfs::build::add_embedded_file(&mut doc, &related, data, Deflate::DEFAULT, budget)
                .unwrap_err();
        assert_eq!(refused.unreadable().map(|u| (u.id, u.why)), Some((af, why)));
        assert!(doc == held, "nothing changed");

        let unrelated = NewEmbeddedFile::new("new.txt", 0);
        let data = b"new".to_vec();
        pdfs::build::add_embedded_file(&mut doc, &unrelated, data, Deflate::DEFAULT, budget)
            .unwrap();
        assert_eq!(doc.catalog().unwrap().get(b"AF"), Some(&Object::from(af)));
    }

    let mut doc = with_trees();
    let damaged = doc.new_id();
    doc.set_unread(damaged, Unread::Other("damaged".into()));
    doc.catalog_mut().unwrap().set("AF", damaged);
    let budget = &mut Budget::default();
    let data = b"new".to_vec();
    let filespec =
        pdfs::build::add_embedded_file(&mut doc, &related, data, Deflate::DEFAULT, budget).unwrap();
    let af = doc.catalog().unwrap().get(b"AF");
    assert_eq!(af, Some(&Object::from(vec![Object::from(filespec)])));
}

/// An embedded file added to a catalog whose tree of embedded files the
/// walk reads short, past the call's budget or deeper than a tree is read,
/// is refused with why, and nothing changed: the tree is never written
/// again without the files past where the walk stopped.
#[test]
fn an_embedded_file_never_writes_a_tree_read_short() {
    use pdfs::pdf_objects::limits::{Budget, BudgetExhausted};
    use pdfs::pdf_semantics::files::NewEmbeddedFile;

    let spec = NewEmbeddedFile::new("new.txt", 0);
    // A tree of a root and two leaves, under a budget of two nodes.
    let mut doc = with_trees();
    let leaf = |doc: &mut pdfs::pdf_structure::Document, key: &[u8]| {
        let names = vec![Object::bytes(key), Object::from(0)];
        Object::from(doc.add(dict! { "Names" => names }))
    };
    let kids = vec![leaf(&mut doc, b"a"), leaf(&mut doc, b"b")];
    let names = doc
        .catalog()
        .unwrap()
        .get(b"Names")
        .unwrap()
        .as_reference()
        .unwrap();
    let names = doc.get_dict_mut(names).unwrap();
    names.set("EmbeddedFiles", dict! { "Kids" => kids });
    let held = doc.clone();
    let mut budget = Bounds::DEFAULT.with_work(2).budget();
    let data = b"new".to_vec();
    let refused =
        pdfs::build::add_embedded_file(&mut doc, &spec, data, Deflate::DEFAULT, &mut budget)
            .unwrap_err();
    assert!(
        matches!(
            refused,
            Error::Semantics(pdfs::pdf_semantics::Error::Budget(_))
        ),
        "{refused:?}"
    );
    let work = |spent: &BudgetExhausted| match *spent {
        BudgetExhausted::Work { used, limit, .. } => Some((used, limit)),
        _ => None,
    };
    assert_eq!(refused.budget().and_then(work), Some((2, 2)));
    assert!(doc == held, "nothing changed");
    // Under three, it's read whole.
    let mut budget = Bounds::DEFAULT.with_work(3).budget();
    let data = b"new".to_vec();
    pdfs::build::add_embedded_file(&mut doc, &spec, data, Deflate::DEFAULT, &mut budget).unwrap();

    // A tree deeper than it's read: a chain of nodes, each the only kid of
    // the one before, down to a leaf.
    let mut doc = with_trees();
    let mut node = leaf(&mut doc, b"deep");
    for _ in 0..=pdfs::pdf_semantics::TREE_DEPTH {
        node = Object::from(doc.add(dict! { "Kids" => vec![node] }));
    }
    let names = doc
        .catalog()
        .unwrap()
        .get(b"Names")
        .unwrap()
        .as_reference()
        .unwrap();
    doc.get_dict_mut(names).unwrap().set("EmbeddedFiles", node);
    let held = doc.clone();
    let budget = &mut Budget::default();
    let data = b"new".to_vec();
    let refused = pdfs::build::add_embedded_file(&mut doc, &spec, data, Deflate::DEFAULT, budget)
        .unwrap_err();
    assert!(
        matches!(
            refused,
            Error::Semantics(pdfs::pdf_semantics::Error::TreeTooDeep { .. })
        ),
        "{refused:?}"
    );
    assert!(doc == held, "nothing changed");
}

/// A page added to a file's document whose page tree's root, its `/Count`
/// or its `/Kids` reaches an object that doesn't read for the caller's
/// reason is refused with why before any page is made, the tree as it
/// was and the page still to be placed; one the file damaged is no tree a
/// page can be added to. Placed again once the tree reads, the page is.
#[test]
fn a_page_added_to_a_tree_that_doesnt_read_for_the_callers_reason_is_refused() {
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_structure::Unread;

    let file = new_document(1).0.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    for key in ["Pages", "Count", "Kids"] {
        for (unread, why) in [
            (
                Some(Unread::ContainerCapped { stream: 9 }),
                Some(Why::Bounds),
            ),
            (Some(Unread::Undecodable { stream: 9 }), Some(Why::Locked)),
            (Some(Unread::Other("damaged".into())), None),
        ] {
            let mut doc = pdf.edit().unwrap();
            let structure = doc.structure_mut();
            let catalog = structure
                .trailer()
                .dict()
                .get(b"Root")
                .unwrap()
                .as_reference()
                .unwrap();
            let root = structure
                .catalog()
                .unwrap()
                .get(b"Pages")
                .unwrap()
                .as_reference()
                .unwrap();
            let (holder, value) = match key {
                "Pages" => (catalog, Object::from(root)),
                _ => (
                    root,
                    structure
                        .get_dict(root)
                        .unwrap()
                        .get(key.as_bytes())
                        .unwrap()
                        .clone(),
                ),
            };
            let unreadable = structure.new_id();
            structure.set_unread(unreadable, unread.clone().unwrap());
            structure.get_dict_mut(holder).unwrap().set(key, unreadable);
            let held = structure.clone();
            doc.add_page(PdfBox([0.0, 0.0, 200.0, 200.0]));
            let refused = doc.page_ids().unwrap_err();
            match why {
                Some(why) => {
                    assert_eq!(
                        refused.unreadable().map(|u| (u.id, u.why)),
                        Some((unreadable, why)),
                        "{key}"
                    );
                    assert!(
                        matches!(
                            refused,
                            Error::Semantics(pdfs::pdf_semantics::Error::Unreadable(_))
                        ),
                        "{key}: {refused:?}"
                    );
                }
                None => assert!(matches!(refused, Error::NoPageTree), "{key}: {refused:?}"),
            }
            assert!(*doc.structure() == held, "{key}: nothing changed");
            // Readable again, the page waiting is placed.
            doc.structure_mut()
                .get_dict_mut(holder)
                .unwrap()
                .set(key, value);
            assert_eq!(doc.page_ids().unwrap().len(), 2, "{key}");
        }
    }
}

/// A page added to a file's document is a kid of its tree's root, its
/// entries in the order they've always been written: what the page is,
/// its `/Parent`, then what it would inherit, its own; and an embedded
/// file's stream is deflated, its packet's are not.
#[test]
fn what_an_edit_adds_is_written_as_it_always_was() {
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_semantics::files::NewEmbeddedFile;

    let file = new_document(1).0.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    doc.add_page(PdfBox([0.0, 0.0, 200.0, 200.0]));
    let added = doc.page_ids().unwrap()[1].unwrap();
    let page = doc.structure().get_dict(added).unwrap();
    let keys: Vec<&[u8]> = page.iter().map(|(key, _)| key).collect();
    let order: [&[u8]; 7] = [
        b"Type",
        b"MediaBox",
        b"Resources",
        b"Contents",
        b"Parent",
        b"CropBox",
        b"Rotate",
    ];
    assert_eq!(keys, order);

    let structure = doc.structure_mut();
    let spec = NewEmbeddedFile::new("data.txt", 0);
    let data = b"data ".repeat(100);
    let budget = &mut Budget::default();
    let filespec =
        pdfs::build::add_embedded_file(structure, &spec, data, Deflate::DEFAULT, budget).unwrap();
    let stream = ObjectId::new(filespec.number - 1, 0);
    let stream = structure.get(stream).unwrap().as_stream().unwrap();
    let filter = stream.dict.get(b"Filter").and_then(Object::as_name);
    assert_eq!(filter, Some(&b"FlateDecode"[..]));
}

/// A document's pages are listed from its catalog read by the read triage,
/// as its edits read it: one that doesn't read for the caller's reason is
/// why, which a reading with larger bounds or the password reads, and one
/// the file damaged is no catalog.
#[test]
fn page_ids_read_the_catalog_by_the_triage() {
    use pdfs::pdf_objects::Why;
    use pdfs::pdf_structure::Unread;

    let file = new_document(1).0.to_bytes().unwrap();
    for (unread, why) in [
        (Unread::ContainerCapped { stream: 9 }, Some(Why::Bounds)),
        (Unread::Undecodable { stream: 9 }, Some(Why::Locked)),
        (Unread::Other("damaged".into()), None),
    ] {
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        let mut doc = pdf.edit().unwrap();
        let structure = doc.structure_mut();
        let root = structure.trailer().dict().get(b"Root").cloned();
        let catalog = root.and_then(|root| root.as_reference()).unwrap();
        structure.set_unread(catalog, unread);
        let listed = doc.page_ids().unwrap_err();
        match why {
            Some(why) => assert_eq!(
                listed.unreadable().map(|u| (u.id, u.why)),
                Some((catalog, why))
            ),
            None => assert!(matches!(listed, Error::NoCatalog), "{listed:?}"),
        }
    }
}

/// Pages added to a file's document together are each numbered after what
/// it's made of and before the next page's, as a new document's are: the
/// first page's content, the first page, the second's content, the second;
/// so a save writes them where it always has, and `page_ids` gives the
/// numbers it always gave.
#[test]
fn pages_added_together_are_each_numbered_after_their_content() {
    let numbers = |doc: &mut Document<'_>, from: usize| {
        let ids = doc.page_ids().unwrap();
        let pages: Vec<ObjectId> = ids[from..].iter().map(|id| id.unwrap()).collect();
        let content = |page: ObjectId| {
            let dict = doc.structure().get_dict(page).unwrap();
            dict.get(b"Contents")
                .and_then(Object::as_reference)
                .unwrap()
        };
        let mut order = Vec::new();
        for page in pages {
            order.extend([content(page).number, page.number]);
        }
        order
    };
    let (mut new, _) = new_document(2);
    let made = numbers(&mut new, 0);
    let file = new_document(1).0.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    for i in 0..2 {
        draw(doc.add_page(PdfBox([0.0, 0.0, 200.0 + i as f64, 300.0])), i);
    }
    let edited = numbers(&mut doc, 1);
    for order in [&made, &edited] {
        assert!(order.is_sorted(), "{order:?}");
        assert_eq!(order[1] - order[0], made[1] - made[0], "{order:?}");
        assert_eq!(order[3] - order[2], made[3] - made[2], "{order:?}");
    }
}

/// A page added to a file's document whose page tree's `/Count` can't
/// count it is refused once it's made, none placed, the tree as it was and
/// the page still to be placed, which it is once the count can take it.
#[test]
fn a_page_a_count_cant_count_is_refused_and_waits() {
    let file = new_document(1).0.to_bytes().unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut doc = pdf.edit().unwrap();
    let structure = doc.structure_mut();
    let root = structure
        .catalog()
        .unwrap()
        .get(b"Pages")
        .unwrap()
        .as_reference()
        .unwrap();
    let count =
        |doc: &pdfs::pdf_structure::Document| doc.get_dict(root).unwrap().get(b"Count").cloned();
    let one = count(structure);
    structure.get_dict_mut(root).unwrap().set("Count", i64::MAX);
    doc.add_page(PdfBox([0.0, 0.0, 200.0, 200.0]));
    doc.add_page(PdfBox([0.0, 0.0, 300.0, 300.0]));
    assert!(matches!(doc.page_ids(), Err(Error::NoPageTree)));
    let kids = doc
        .structure()
        .get_dict(root)
        .unwrap()
        .get(b"Kids")
        .cloned();
    assert_eq!(
        kids.and_then(|kids| kids.as_array().map(<[Object]>::len)),
        Some(1)
    );
    assert_eq!(count(doc.structure()), Some(Object::from(i64::MAX)));

    doc.structure_mut()
        .get_dict_mut(root)
        .unwrap()
        .set("Count", one.unwrap());
    assert_eq!(doc.page_ids().unwrap().len(), 3);
    assert_eq!(count(doc.structure()), Some(Object::from(3)));
}

/// A document is an object store of its structure's objects as they stand:
/// a page added is in it once it's placed; a number it reserves is one
/// nothing holds, past a font reserved for; a stream put is held as given;
/// and a flattening applied straight into it is saved, the page's content
/// wrapped and its annotation gone.
#[test]
fn a_document_is_an_object_store() {
    use pdfs::annots::{AnnotColor, BuiltAnnot, FlattenOpts, PaintStyle, ShapeKind};
    use pdfs::pdf_objects::limits::Budget;
    use pdfs::pdf_objects::store::ObjectStore;
    use pdfs::pdf_objects::{Stream, pdf_tokenizer::Rules};

    let mut doc = Document::new();
    doc.add_page(LETTER);
    let catalog = ObjectId::new(1, 0);
    assert_eq!(doc.lookup(catalog), doc.structure().lookup(catalog));
    assert_eq!(doc.structure().objects().count(), 1);
    let page = doc.page_ids().unwrap()[0].unwrap();
    let placed = doc.lookup(page).unwrap().unwrap().as_dict().unwrap();
    assert_eq!(placed.get(b"Type"), Some(&Object::name("Page")));

    #[cfg(feature = "embed")]
    let font = {
        let font = doc.embed_font(pdf_fixtures::font::sample(1000).build());
        let pdfs::pdf_content_streams::ResBody::Written(font) = *font.unwrap().res().body() else {
            panic!("an embedded font is a number reserved for it");
        };
        font
    };
    let new = doc.reserve();
    assert_eq!(doc.lookup(new), Ok(None));
    assert!(doc.reserve().number > new.number);
    #[cfg(feature = "embed")]
    assert!(new.number > font.number);
    let stream = Object::from(Stream::new(Dict::new(), b"0 g".to_vec()));
    doc.put(new, stream.clone());
    assert_eq!(doc.lookup(new), Ok(Some(&stream)));

    let style = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
    let rect = pdfs::Rect::new(72.0, 500.0, 372.0, 560.0);
    let square = BuiltAnnot::shape(ShapeKind::Square, rect, &style);
    doc.add_annot(page, square).unwrap();
    let plan = {
        let page_dict = doc.structure().get_dict(page).unwrap();
        let resources = page_dict.get(b"Resources");
        let budget = &mut Budget::default();
        let opts = FlattenOpts::DEFAULT;
        let structure = doc.structure();
        pdfs::annots::plan_flatten(
            structure,
            page_dict,
            Some(page),
            resources,
            Rules::Pdfium,
            opts,
            budget,
        )
        .unwrap()
    };
    assert_eq!(plan.drawn_count, 1);
    plan.apply(&mut doc, page, Rules::Pdfium, Balance::default())
        .unwrap();
    let contents = doc.structure().get_dict(page).unwrap().get(b"Contents");
    let contents = contents.and_then(Object::as_array).unwrap().to_vec();
    assert_eq!(contents.len(), 3);
    let wrap = doc.lookup(contents[0].as_reference().unwrap()).unwrap();
    assert_eq!(
        wrap,
        Some(&Object::from(Stream::new(Dict::new(), b"q\n".to_vec())))
    );

    let pdf = pdfs::from_bytes(doc.to_bytes().unwrap()).unwrap();
    let pages = pdf.pages().unwrap();
    assert!(pages.get(0).unwrap().annots().unwrap().is_empty());
}

/// A page's box that isn't finite is written as the content writer writes
/// such a number, 0, so every save writes; and a resource of no objects is
/// never made, as no object would be its own.
#[test]
fn a_box_that_isnt_finite_is_written_as_0() {
    let mut doc = Document::new();
    doc.add_page(PdfBox([0.0, f64::NAN, f64::INFINITY, 792.0]));
    let file = doc.to_bytes().unwrap();
    assert_eq!(doc.to_bytes().unwrap(), file);
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap().attributes().dict.unwrap();
    let written: Vec<_> = (page
        .get(b"MediaBox")
        .and_then(Object::as_array)
        .unwrap()
        .iter())
    .map(Object::as_integer)
    .collect();
    assert_eq!(written, [Some(0), Some(0), Some(0), Some(792)]);
    let none = pdfs::pdf_content_streams::Res::of(Vec::new());
    assert_eq!(none, Err(pdfs::pdf_content_streams::ResError::Empty));
}

/// A `Debug` of a document is bounded: a page's text of 2,000 bytes is
/// never whole in it; and a character a font can't draw is said alone, the
/// text around it not.
#[test]
fn a_debug_of_what_a_document_holds_is_bounded() {
    let long = format!("{}STRING_END", "s".repeat(1990));
    let mut doc = Document::new();
    let page = doc.add_page(LETTER);
    page.show(long.as_bytes());
    let shown = format!("{doc:?}");
    assert!(shown.len() < 2048, "{} bytes: {shown}", shown.len());
    assert!(!shown.contains("STRING_END"), "{shown}");
    let refused = Std14::Helvetica.codes("MARKER\u{4e2d}").unwrap_err();
    assert!(!refused.to_string().contains("MARKER"));
}

/// A document is `Send` and `Sync`.
#[test]
fn a_document_crosses_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<Document<'static>>();
    shared::<Document<'_>>();
    let (mut doc, _) = new_document(3);
    let file = std::thread::spawn(move || doc.to_bytes().unwrap())
        .join()
        .unwrap();
    assert_eq!(read_texts(&file).len(), 3);
}
