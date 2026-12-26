//! Files read through the facade, written by pdf-fixtures and pdf-structure's
//! writer: what each call gives under the defaults and under options set,
//! encrypted files opened and unlocked, damaged and capped ones, and what a
//! call refuses.

use std::borrow::Cow;
use std::io;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pdf_fixtures::fixture::{self, Body, Xref};
use pdfs::pdf_content_streams::{Pushed, TooLarge};
use pdfs::pdf_crypt::writer::{Kind, Settings};
use pdfs::pdf_crypt::{Encoded, Password, Protection, Refused};
use pdfs::pdf_filters::Backend;
use pdfs::pdf_linearize::family;
use pdfs::pdf_objects::fault::Place;
use pdfs::pdf_objects::limits::Budget;
use pdfs::pdf_objects::object::Stream;
use pdfs::pdf_objects::version::Version;
use pdfs::pdf_objects::{Bounds, Dict, Object, ObjectId, Why, dict};
use pdfs::pdf_semantics::info::{Dated, Trapped};
use pdfs::pdf_semantics::pages::{Inheritable, Origin, PdfBox};
use pdfs::pdf_semantics::xmp::{self, Claims};
use pdfs::pdf_structure::read::{ByteSource, Faults, Identity};
use pdfs::pdf_structure::write::{self, Encryptor, Pack};
use pdfs::pdf_structure::{Document, Encryption, Source as _, XrefKind};
use pdfs::pdf_tokenizer::Rules;
use pdfs::{Error, Options};

fn r(n: u32) -> Object {
    Object::reference(n)
}

fn content_stream(data: &str) -> Body {
    Body::stream(dict! {}, data.as_bytes())
}

/// A catalog, a root over `pages`, each a page of the root's, the root's
/// `/MediaBox` 612 by 792, and `more` beside them; numbered from 1, the
/// catalog 1, the root 2, the pages from 3.
fn file_of(version: &str, pages: &[Dict], more: &[(u32, Body)], catalog: Dict) -> Vec<u8> {
    let kids: Vec<Object> = (0..pages.len() as u32).map(|i| r(3 + i)).collect();
    let mut objects = vec![
        (1, Body::from(catalog)),
        (
            2,
            Body::from(dict! {
                "Type" => Object::name("Pages"), "Kids" => kids, "Count" => pages.len() as i64,
                "MediaBox" => vec![Object::from(0), 0.into(), 612.into(), 792.into()],
            }),
        ),
    ];
    for (i, page) in pages.iter().enumerate() {
        let mut page = page.clone();
        page.set("Type", Object::name("Page"));
        page.set("Parent", r(2));
        objects.push((3 + i as u32, Body::from(page)));
    }
    objects.extend(more.iter().cloned());
    fixture::file(version, &objects, dict! { "Root" => r(1) }, Xref::Table)
}

fn catalog() -> Dict {
    dict! { "Type" => Object::name("Catalog"), "Pages" => r(2) }
}

/// One page drawing stream 10, and object 10.
fn one_page(content: &str) -> Vec<u8> {
    let page = dict! { "Contents" => r(10) };
    file_of("1.7", &[page], &[(10, content_stream(content))], catalog())
}

/// The defaults are a viewer's: PDFium's rules, zlib-rs, no
/// fault looked for, the default bounds, no password; and the bounds a file's
/// opened with are its reading's, and what its edited document reads itself
/// within.
#[test]
fn the_defaults_are_a_viewers() {
    let options = Options::DEFAULT;
    assert_eq!(options.rules, Rules::Pdfium);
    assert_eq!(options.flate, Backend::ZlibRs);
    assert_eq!(options.faults, Faults::Off);
    assert_eq!(options.bounds, Bounds::DEFAULT);
    assert!(options.passwords.is_empty());
    let pdf = pdfs::from_bytes(one_page("0 0 m")).unwrap();
    assert_eq!(pdf.rules(), Rules::Pdfium);
    assert_eq!(*pdf.reading().bounds(), Bounds::DEFAULT);
    assert_eq!(*pdf.bounds(), Bounds::DEFAULT);
    assert!(pdf.identity().is_none());
    assert_eq!(*pdf.edit().unwrap().bounds(), Bounds::DEFAULT);
    assert_eq!(*pdfs::Document::new().bounds(), Bounds::DEFAULT);

    let mut small = Options::DEFAULT;
    small.bounds = Bounds::DEFAULT
        .with_stream_bytes(1 << 20)
        .with_work(1 << 10);
    let pdf = small.from_bytes(one_page("0 0 m")).unwrap();
    assert_eq!(*pdf.reading().bounds(), small.bounds);
    assert_eq!(*pdf.bounds(), small.bounds);
    assert_eq!(*pdf.edit().unwrap().bounds(), small.bounds);
}

/// A page's `/Contents` joined whole, a space between each stream, an
/// element that's no stream an empty one in its place; and its resources
/// inherited, which its content's inline images are read with.
#[test]
fn a_pages_streams_are_joined_whole() {
    let page = dict! { "Contents" => vec![r(10), r(12), r(11)] };
    let more = [
        (10, content_stream("q 1 0 0 rg")),
        (11, content_stream("0 0 9 9 re f Q")),
        (12, Body::from(dict! { "Not" => Object::name("a stream") })),
    ];
    let pdf = pdfs::from_bytes(file_of("1.7", &[page], &more, catalog())).unwrap();
    let pages = pdf.pages().unwrap();
    let content = pages.get(0).unwrap().content().unwrap();
    assert_eq!(content.bytes(), b"q 1 0 0 rg  0 0 9 9 re f Q");
    assert_eq!(content.concat().stream_count(), 3);
    let operators: Vec<Vec<u8>> = (content.operations())
        .map(|operation| operation.unwrap().name().to_vec())
        .collect();
    assert_eq!(operators, [&b"q"[..], b"rg", b"re", b"f", b"Q"]);

    // A single stream, its resources' color space inherited from the root.
    let resources = dict! { "ColorSpace" => dict! { "CS0" => Object::name("DeviceCMYK") } };
    let root = dict! {
        "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1, "Resources" => resources,
    };
    let objects = [
        (1, Body::from(catalog())),
        (2, Body::from(root)),
        (
            3,
            Body::from(
                dict! { "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(4) },
            ),
        ),
        (4, content_stream("BI /W 1 /H 1 /BPC 8 /CS /CS0 ID abcd EI")),
    ];
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    let pdf = pdfs::from_bytes(file).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap();
    let inherited = page.attributes().attribute(Inheritable::Resources).unwrap();
    assert_eq!(
        inherited.origin,
        Origin::Ancestor(Some(ObjectId::new(2, 0)))
    );
    let content = page.content().unwrap();
    assert_eq!(content.concat().stream_count(), 1);
    let image = content.operations().next().unwrap().unwrap();
    let image = image.inline_image().unwrap();
    assert_eq!(&content.bytes()[image.data()], b"abcd");

    // No /Contents: no stream.
    let pdf = pdfs::from_bytes(file_of("1.7", &[dict! {}], &[], catalog())).unwrap();
    let content = pdf.pages().unwrap().get(0).unwrap().content().unwrap();
    assert_eq!(
        (content.bytes(), content.concat().stream_count()),
        (&b""[..], 0)
    );
}

/// Pages walked by `next` and by `fold` alike, counted, from the back, and
/// by index; each with its attributes and where they came from.
#[test]
fn pages_are_walked_alike_every_way() {
    let pages: Vec<Dict> = (0..5)
        .map(|i| match i {
            2 => dict! { "Rotate" => 90 },
            _ => dict! {},
        })
        .collect();
    let pdf = pdfs::from_bytes(file_of("1.7", &pages, &[], catalog())).unwrap();
    let table = pdf.pages().unwrap();
    assert_eq!(
        (table.len(), table.counted(), table.is_empty()),
        (5, 5, false)
    );
    let ids = |page: pdfs::Page<'_, Vec<u8>>| page.attributes().id.unwrap().number;
    let mut iter = table.iter();
    assert_eq!(iter.len(), 5);
    // By `next` alone, as `from_fn` asks for each.
    let by_next: Vec<u32> = std::iter::from_fn(|| iter.next()).map(ids).collect();
    assert_eq!(iter.len(), 0);
    let by_fold = table.iter().fold(Vec::new(), |mut all, page| {
        all.push(ids(page));
        all
    });
    assert_eq!(by_next, [3, 4, 5, 6, 7]);
    assert_eq!(by_fold, by_next);
    assert_eq!(table.iter().count(), 5);
    assert_eq!(
        table.iter().rev().map(ids).collect::<Vec<_>>(),
        [7, 6, 5, 4, 3]
    );
    assert_eq!(table.iter().nth(3).map(ids), Some(6));
    assert_eq!((&table).into_iter().map(ids).collect::<Vec<_>>(), by_next);
    assert!(table.get(5).is_none());
    let third = table.get(2).unwrap().attributes();
    assert_eq!(
        (third.rotate().value, third.rotate().origin),
        (90, Origin::Own)
    );
    let media = third.media_box();
    assert_eq!(media.value, PdfBox([0.0, 0.0, 612.0, 792.0]));
    assert_eq!(media.origin, Origin::Ancestor(Some(ObjectId::new(2, 0))));
    assert_eq!(table.table().len(), 5);
}

/// What departs from the clause is told to the sink a `_with` form is given,
/// by ISO's rules everything; the plain form tells nothing.
#[test]
fn faults_are_told_to_the_sink_given() {
    // A root without /Count, and a page without /Type.
    let objects = [
        (1, Body::from(catalog())),
        (
            2,
            Body::from(dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)] }),
        ),
        (3, Body::from(dict! { "Parent" => r(2) })),
    ];
    let file = fixture::file("1.7", &objects, dict! { "Root" => r(1) }, Xref::Table);
    let mut options = Options::DEFAULT;
    options.rules = Rules::Iso;
    let pdf = options.from_bytes(&file[..]).unwrap();
    let mut faults = Vec::new();
    let told = pdf.pages_with(&mut faults).unwrap();
    assert_eq!(told.len(), 1);
    assert!(faults.len() >= 2, "{faults:?}");
    assert_eq!(pdf.pages().unwrap().len(), 1);

    // The reading's own, kept where they're looked for, none by default.
    let mut damaged = file.clone();
    damaged.truncate(damaged.len() - b"%%EOF\n".len());
    let quiet = pdfs::from_bytes(&damaged[..]).unwrap();
    assert!(quiet.pages().is_ok());
    assert!(quiet.faults().is_empty());
    let mut options = Options::DEFAULT;
    options.faults = Faults::Kept;
    let kept = options.from_bytes(&damaged[..]).unwrap();
    assert!(!kept.faults().is_empty());
}

/// A file whose `startxref` is a few bytes off is read as PDFium reads it by
/// default, scanned; and only where it proves it is, the section near the
/// offset, under `Rules::Iso`. Both read the page.
#[test]
fn a_damaged_file_reads_as_pdfium_reads_it_or_as_verified() {
    let file = one_page("0 0 m 9 9 l S");
    let at = file.windows(5).position(|w| w == b"xref\n").unwrap();
    let mut damaged = file[..at].to_vec();
    damaged.extend_from_slice(b"junk\n");
    damaged.extend_from_slice(&file[at..]);
    let pdf = pdfs::from_bytes(&damaged[..]).unwrap();
    assert!(pdf.reading().trailer().unwritten.is_some(), "scanned");
    let content = pdf.pages().unwrap().get(0).unwrap().content().unwrap();
    assert_eq!(content.bytes(), b"0 0 m 9 9 l S");

    let mut options = Options::DEFAULT;
    options.rules = Rules::Iso;
    options.faults = Faults::Kept;
    let pdf = options.from_bytes(&damaged[..]).unwrap();
    assert!(pdf.reading().trailer().unwritten.is_none(), "found near");
    let moved = (pdf.faults().iter())
        .any(|(_, fault)| matches!(fault, pdfs::pdf_structure::Fault::Moved { .. }));
    assert!(moved, "{:?}", pdf.faults());
    let content = pdf.pages().unwrap().get(0).unwrap().content().unwrap();
    assert_eq!(content.bytes(), b"0 0 m 9 9 l S");
}

/// A page's `/Contents` is read by the file's rules, as its render reads it,
/// so what it's drawn from and what its text and content are read from are
/// one: through a reference to a reference, a chain ISO 32000-2 follows
/// (7.3.10) and PDFium's getter doesn't, the stream by ISO's rules and none
/// by PDFium's.
#[test]
fn a_pages_content_is_read_by_the_files_rules_as_its_render_is() {
    let drawn = "0 g 0 0 612 792 re f BT /F1 12 Tf (Hi) Tj ET";
    let helvetica = dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Helvetica"),
    };
    let page = dict! {
        "Contents" => r(10),
        "Resources" => dict! { "Font" => dict! { "F1" => helvetica } },
    };
    let more = [(10, Body::from(r(11))), (11, content_stream(drawn))];
    let file = file_of("1.7", &[page], &more, catalog());
    for (rules, read) in [(Rules::Iso, true), (Rules::Pdfium, false)] {
        let mut options = Options::DEFAULT;
        options.rules = rules;
        let pdf = options.from_bytes(&file[..]).unwrap();
        let pages = pdf.pages().unwrap();
        let page = pages.get(0).unwrap();
        let content = page.content().unwrap();
        let bytes: &[u8] = if read { drawn.as_bytes() } else { b"" };
        assert_eq!(content.bytes(), bytes, "{rules:?}");
        let text = page.text().unwrap().text();
        assert_eq!(text, if read { "Hi" } else { "" }, "{rules:?}");
        let mut events = 0;
        page.interpret(Default::default(), |_| {
            events += 1;
            std::ops::ControlFlow::Continue(())
        })
        .unwrap();
        assert_eq!(events > 0, read, "{rules:?}");
        #[cfg(feature = "raster")]
        {
            let opts = pdfs::prelude::RenderOpts::dpi(9.0);
            let pixmap = page.render_pixmap(&opts).unwrap();
            let shown = if read { [0, 0, 0, 255] } else { [255; 4] };
            assert_eq!(pixmap.pixel_rgba8(1, 1), Some(shown), "{rules:?}");
        }
    }
}

/// A stream past the reader's cap is capped, never damaged and never read
/// as none; streams joined past the bounds they're joined within are too
/// large; each `Why` kept. A page's content is joined within the file's
/// bounds, so a stream past their `stream_bytes` is past both, and the join
/// says so first.
#[test]
fn a_stream_past_a_cap_says_so() {
    let file = one_page("0 0 m 9 9 l S");
    // The content of `pdf`'s page, as its reading's page tree lists it,
    // joined within `bounds`.
    let content = |pdf: &pdfs::Pdf<_>, bounds: &Bounds| {
        let reading = pdf.reading();
        let catalog = pdfs::pdf_semantics::catalog(reading, reading.trailer().dict());
        let catalog = catalog.unwrap().unwrap();
        let table = pdfs::pdf_semantics::pages::pages(reading, catalog, Rules::Pdfium, &mut ());
        let table = table.unwrap();
        pdfs::page::content(reading, table.get(0).unwrap(), Rules::Pdfium, bounds)
    };
    let too_large = |refused: &Error| {
        assert!(
            matches!(
                refused,
                Error::Content(Pushed::TooLarge(TooLarge { cap: 4 }))
            ),
            "{refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            "its streams decode to more than 4 bytes"
        );
    };

    let mut options = Options::DEFAULT;
    options.bounds.stream_bytes = 4;
    let pdf = options.from_bytes(&file[..]).unwrap();
    too_large(&pdf.pages().unwrap().get(0).unwrap().content().unwrap_err());
    // Joined within more, the stream is past the reading's bounds alone.
    match content(&pdf, &Bounds::DEFAULT).unwrap_err() {
        Error::Content(Pushed::Decode(unreadable)) => {
            assert_eq!(unreadable.why, Why::Bounds);
            assert_eq!(unreadable.id, ObjectId::new(10, 0));
        }
        other => panic!("{other:?}"),
    }
    match pdf.stream(ObjectId::new(10, 0)).unwrap_err() {
        Error::Unreadable(unreadable) => assert_eq!(unreadable.why, Why::Bounds),
        other => panic!("{other:?}"),
    }
    let whole = pdfs::from_bytes(&file[..]).unwrap();
    assert_eq!(
        whole.stream(ObjectId::new(10, 0)).unwrap(),
        &b"0 0 m 9 9 l S"[..]
    );
    match whole.stream(ObjectId::new(3, 0)).unwrap_err() {
        Error::Unreadable(unreadable) => assert_eq!(unreadable.why, Why::Damaged),
        other => panic!("{other:?}"),
    }

    // Joined within bounds of 4 bytes, the page's content is too large, the
    // reading's own stream read whole.
    too_large(&content(&whole, &Bounds::DEFAULT.with_stream_bytes(4)).unwrap_err());
}

/// One page drawing form 20, of forms 20 to 59 each drawing the next twice, the
/// last drawing image 60, one pixel, and showing a letter in font 61: 2 to the
/// 39 of each from a few kilobytes.
fn twice_drawn_forms() -> Vec<u8> {
    let page = dict! {
        "Contents" => r(10),
        "Resources" => dict! { "XObject" => dict! { "X" => r(20) } },
    };
    let form = |resources: Dict, content: &str| {
        let dict = dict! {
            "Type" => Object::name("XObject"), "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), 0.into(), 1.into(), 1.into()],
            "Resources" => resources,
        };
        Body::stream(dict, content.as_bytes())
    };
    let mut more = vec![(10, content_stream("/X Do"))];
    for n in 20..59 {
        let resources = dict! { "XObject" => dict! { "X" => r(n + 1) } };
        more.push((n, form(resources, "/X Do /X Do")));
    }
    let helvetica = dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Helvetica"),
    };
    let last = dict! {
        "XObject" => dict! { "I" => r(60) }, "Font" => dict! { "F1" => r(61) },
    };
    more.push((59, form(last, "/I Do BT /F1 9 Tf (A) Tj ET")));
    let image = dict! {
        "Type" => Object::name("XObject"), "Subtype" => Object::name("Image"),
        "Width" => 1, "Height" => 1, "ColorSpace" => Object::name("DeviceGray"),
        "BitsPerComponent" => 8,
    };
    more.push((60, Body::stream(image, &[0x80][..])));
    more.push((61, Body::from(helvetica)));
    file_of("1.7", &[page], &more, catalog())
}

/// What a page call keeps is charged to its budget of the file's bounds: the
/// images a page draws, listed, and its text laid out, so forms that each draw
/// another twice, 40 deep, are refused past its memory, with work to spare,
/// where they'd keep one image and one letter for each of 2 to the 39 draws.
#[test]
fn what_a_page_call_keeps_is_within_the_files_bounds() {
    use pdfs::pdf_objects::limits::BudgetExhausted;

    let file = twice_drawn_forms();
    let mut options = Options::DEFAULT;
    options.bounds = Bounds::DEFAULT.with_memory(1 << 16).with_work(1 << 22);
    let pdf = options.from_bytes(&file[..]).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap();
    let past = |refused: Error| {
        assert!(
            matches!(
                refused.budget(),
                Some(BudgetExhausted::Memory { limit: 65_536, .. })
            ),
            "{refused:?}"
        );
    };
    let listed = page.images().unwrap_err();
    assert!(matches!(listed, Error::Budget(_)), "{listed:?}");
    past(listed);
    #[cfg(feature = "text-layout")]
    {
        // Each draw's letter at the same place: none passed over as a duplicate.
        let opts = pdfs::gfx::TextPageOpts::DEFAULT.with_dedup_overlaps(false);
        past(page.text_page(opts).unwrap_err());
    }
}

/// The settings of a file encrypted under AES-256 by `user` and `owner`.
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

/// One page, a title in `/Info`, encrypted.
fn encrypted() -> Vec<u8> {
    let objects = [
        (1, Body::from(catalog())),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            ),
        ),
        (
            3,
            Body::from(
                dict! { "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(4) },
            ),
        ),
        (4, content_stream("0 0 m 9 9 l S")),
        (5, Body::from(dict! { "Title" => Object::text("A title") })),
    ];
    fixture::encrypted(
        &aes256(),
        &objects,
        dict! { "Root" => r(1), "Info" => r(5) },
    )
}

/// A file of one page whose catalog's form lists a text field, 6, a check
/// box, 7, and object 8, whose body is `eighth`, as written.
fn form_file(eighth: &[u8]) -> Vec<u8> {
    let objects: [(u32, &[u8]); 7] = [
        (1, b"<< /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >>"),
        (
            2,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
        ),
        (3, b"<< /Type /Page /Parent 2 0 R >>"),
        (5, b"<< /Fields [6 0 R 7 0 R 8 0 R] >>"),
        (6, b"<< /FT /Tx /T (name) /V (Ada) >>"),
        (7, b"<< /FT /Btn /T (agreed) /V /Yes >>"),
        (8, eighth),
    ];
    fixture::assembled("1.7", &objects, "<< /Root 1 0 R /Size 9 >>")
}

/// A file's form is read on its pages: where each widget is, by the page's
/// index, and by PDFium's rules, the facade's own, the widgets no field has;
/// a file with no `/AcroForm` has a form of those alone. A page tree that
/// gives no pages leaves the form its tree, with no places.
#[test]
fn a_files_form_is_read_on_its_pages() {
    let written = |catalog: &'static [u8], pages: &'static [u8]| {
        let objects: [(u32, &[u8]); 7] = [
            (1, catalog),
            (2, pages),
            (3, b"<< /Type /Page /Parent 2 0 R /Annots [7 0 R] >>"),
            (4, b"<< /Type /Page /Parent 2 0 R /Annots [6 0 R 7 0 R] >>"),
            (5, b"<< /Fields [6 0 R] >>"),
            (6, b"<< /FT /Tx /T (in) /Subtype /Widget >>"),
            (7, b"<< /FT /Tx /T (out) /Subtype /Widget >>"),
        ];
        fixture::assembled("1.7", &objects, "<< /Root 1 0 R /Size 8 >>")
    };
    let read = |file: &[u8], rules| {
        let mut options = Options::DEFAULT;
        options.rules = rules;
        let pdf = options.from_bytes(file).unwrap();
        let form = pdf.form().unwrap()?;
        let place = |at: &pdfs::forms::Placed| {
            let widget = &form.fields()[at.field].widgets()[at.widget];
            (
                at.page,
                at.slot,
                form.full_name(at.field).unwrap(),
                widget.is_adopted(),
            )
        };
        let places: Vec<_> = form.placed().iter().map(place).collect();
        Some((form.dict().is_some(), form.fields().len(), places))
    };
    let at = |page, slot, name: &str, adopted| (page, slot, name.to_owned(), adopted);

    const FORM: &[u8] = b"<< /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >>";
    const PAGES: &[u8] = b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 9 9] >>";
    let file = written(FORM, PAGES);
    assert_eq!(Options::DEFAULT.rules, Rules::Pdfium);
    let places = vec![
        at(0, 0, "out", true),
        at(1, 0, "in", false),
        at(1, 1, "out", true),
    ];
    assert_eq!(read(&file, Rules::Pdfium), Some((true, 2, places)));
    let places = vec![at(1, 0, "in", false)];
    assert_eq!(read(&file, Rules::Iso), Some((true, 1, places)));

    let file = written(b"<< /Type /Catalog /Pages 2 0 R >>", PAGES);
    let places = vec![
        at(0, 0, "out", true),
        at(1, 0, "in", true),
        at(1, 1, "out", true),
    ];
    assert_eq!(read(&file, Rules::Pdfium), Some((false, 2, places)));
    assert_eq!(read(&file, Rules::Iso), None);

    // No page tree, and one that loops or lists none.
    for (catalog, pages) in [
        (&b"<< /Type /Catalog /AcroForm 5 0 R >>"[..], PAGES),
        (FORM, b"<< /Type /Pages /Kids [2 0 R] /Count 1 >>"),
        (FORM, b"<< /Type /Pages /Kids [] /Count 0 >>"),
    ] {
        let file = written(catalog, pages);
        let pdf = pdfs::from_bytes(&file[..]).unwrap();
        assert!(matches!(pdf.pages(), Err(Error::Semantics(_))));
        assert_eq!(read(&file, Rules::Pdfium), Some((true, 1, vec![])));
    }
}

/// A file's interactive form, read by its rules within a budget of its
/// bounds: its fields as typed; none where its catalog names none; a field
/// that's damaged told and left out, the rest read; and a form past the
/// budget, or whose names are behind a password no one gave, refused
/// through `Error::Forms`, pdf-forms' error kept and said as it says it.
#[test]
fn a_files_form_is_read_within_its_bounds() {
    use pdfs::forms::Fault;
    use pdfs::pdf_objects::limits::BudgetExhausted;
    use pdfs::prelude::{Field, FieldKind, FieldValue, Form};

    /// What a field reads as: its name, its kind and its value.
    fn read<'o>(field: &Field<'o>) -> (Option<String>, Option<FieldKind>, Option<FieldValue<'o>>) {
        let value = field.value().cloned();
        (field.partial_name().map(str::to_owned), field.kind(), value)
    }
    let named = |name: &str| Some(name.to_owned());
    let ada = Some(FieldValue::Text("Ada".into()));
    let yes = Some(FieldValue::State(b"Yes"));

    let file = form_file(b"<< /FT /Tx /T (third) /V (C) >>");
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let form: Form<'_> = pdf.form().unwrap().unwrap();
    let fields: Vec<_> = form.fields().iter().map(read).collect();
    assert_eq!(
        fields,
        [
            (named("name"), Some(FieldKind::Text), ada.clone()),
            (named("agreed"), Some(FieldKind::CheckBox), yes.clone()),
            (
                named("third"),
                Some(FieldKind::Text),
                Some(FieldValue::Text("C".into()))
            ),
        ]
    );

    // No form.
    let pdf = pdfs::from_bytes(one_page("0 0 m")).unwrap();
    assert!(pdf.form().unwrap().is_none());
    let mut faults = Vec::new();
    assert!(pdf.form_with(&mut faults).unwrap().is_none());
    assert!(faults.is_empty(), "{faults:?}");

    // A field whose dictionary never closes: told, and the rest read, the
    // same with faults looked for and without.
    let file = form_file(b"<< /FT /Tx /T (third) /V (C)");
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let mut faults = Vec::new();
    let form = pdf.form_with(&mut faults).unwrap().unwrap();
    let fields: Vec<_> = form.fields().iter().map(read).collect();
    assert_eq!(
        fields,
        [
            (named("name"), Some(FieldKind::Text), ada),
            (named("agreed"), Some(FieldKind::CheckBox), yes),
        ]
    );
    let told: Vec<_> = faults.iter().map(|(_, fault)| fault).collect();
    assert_eq!(told, [&Fault::DamagedObject(ObjectId::new(8, 0))]);
    let quiet = pdf.form().unwrap().unwrap();
    assert_eq!(quiet.fields().iter().map(read).collect::<Vec<_>>(), fields);

    // Past the budget's work, a unit a field and a page: refused,
    // pdf-forms' error kept.
    let file = form_file(b"<< /FT /Tx /T (third) /V (C) >>");
    let mut options = Options::DEFAULT;
    options.bounds = Bounds::DEFAULT.with_work(2);
    let pdf = options.from_bytes(&file[..]).unwrap();
    let refused = pdf.form().unwrap_err();
    let Error::Forms(pdfs::forms::Error::Budget(BudgetExhausted::Work { limit: 2, .. })) = &refused
    else {
        panic!("{refused:?}");
    };
    let Error::Forms(forms) = &refused else {
        unreachable!();
    };
    assert_eq!(refused.to_string(), forms.to_string());
    assert!(matches!(
        pdf.form_with(&mut Vec::new()).unwrap_err(),
        Error::Forms(pdfs::forms::Error::Budget(_))
    ));
    let mut options = Options::DEFAULT;
    options.bounds = Bounds::DEFAULT.with_work(4);
    let pdf = options.from_bytes(&file[..]).unwrap();
    assert_eq!(pdf.form().unwrap().unwrap().fields().len(), 3);

    // Its field's name behind a password: refused as locked, never read as
    // ciphertext.
    let objects = [
        (
            1,
            Body::from(dict! {
                "Type" => Object::name("Catalog"), "Pages" => r(2), "AcroForm" => r(5),
            }),
        ),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            ),
        ),
        (
            3,
            Body::from(dict! { "Type" => Object::name("Page"), "Parent" => r(2) }),
        ),
        (5, Body::from(dict! { "Fields" => vec![r(6)] })),
        (
            6,
            Body::from(dict! { "FT" => Object::name("Tx"), "T" => Object::text("name") }),
        ),
    ];
    let file = fixture::encrypted(&aes256(), &objects, dict! { "Root" => r(1) });
    let locked = pdfs::from_bytes(&file[..]).unwrap();
    assert_eq!(*locked.encryption(), Encryption::Locked);
    match locked.form().unwrap_err() {
        Error::Forms(pdfs::forms::Error::Unreadable(unreadable)) => {
            assert_eq!(unreadable.why, Why::Locked);
        }
        other => panic!("{other:?}"),
    }
    let given = [Password("user")];
    let mut options = Options::DEFAULT;
    options.passwords = &given;
    let pdf = options.from_bytes(&file[..]).unwrap();
    let form = pdf.form().unwrap().unwrap();
    assert_eq!(form.fields()[0].partial_name(), Some("name"));

    // A form's error is the facade's by `?`.
    let error = pdfs::forms::Error::Budget(BudgetExhausted::Work {
        used: 2,
        requested: 1,
        limit: 2,
    });
    assert!(matches!(Error::from(error.clone()), Error::Forms(forms) if forms == error));
}

/// An encrypted file opened by no password is locked: its page's content
/// and its title are refused as locked, never read as ciphertext. Opened by
/// its password, or unlocked by its bytes after, it reads; `by` is the
/// index among those given.
#[test]
fn an_encrypted_file_opens_by_its_password_or_unlocks_after() {
    let file = encrypted();
    let locked = pdfs::from_bytes(&file[..]).unwrap();
    assert_eq!(*locked.encryption(), Encryption::Locked);
    let pages = locked.pages().unwrap();
    match pages.get(0).unwrap().content().unwrap_err() {
        Error::Content(Pushed::Decode(unreadable)) => assert_eq!(unreadable.why, Why::Locked),
        other => panic!("{other:?}"),
    }
    match locked.info().unwrap_err() {
        Error::Unreadable(unreadable) => assert_eq!(unreadable.why, Why::Locked),
        other => panic!("{other:?}"),
    }

    let given = [Password("wrong"), Password("user")];
    let mut options = Options::DEFAULT;
    options.passwords = &given;
    let pdf = options.from_bytes(&file[..]).unwrap();
    let Encryption::Opened { owner, by, .. } = pdf.encryption() else {
        panic!("{:?}", pdf.encryption());
    };
    assert!(!owner);
    assert_eq!(by.map(|(index, _)| index), Some(1));
    let content = pdf.pages().unwrap().get(0).unwrap().content().unwrap();
    assert_eq!(content.bytes(), b"0 0 m 9 9 l S");
    assert_eq!(
        pdf.info().unwrap().unwrap().title.as_deref(),
        Some("A title")
    );

    // Refused by a wrong one, given back locked; unlocked by the owner's,
    // second of three given.
    let (locked, refused) = locked.unlock(&[Encoded::verbatim(b"wrong")]).unwrap_err();
    assert_eq!(refused, Refused::Password);
    assert_eq!(*locked.encryption(), Encryption::Locked);
    let tried = [
        Encoded::verbatim(b"wrong"),
        Encoded::verbatim(b"owner"),
        Encoded::verbatim(b"user"),
    ];
    let unlocked = locked.unlock(&tried).unwrap();
    let Encryption::Opened { owner, by, .. } = unlocked.encryption() else {
        panic!("{:?}", unlocked.encryption());
    };
    assert!(owner);
    assert_eq!(by.map(|(index, _)| index), Some(1));
    let pages = unlocked.pages().unwrap();
    let content = pages.get(0).unwrap().content().unwrap();
    assert_eq!(content.bytes(), b"0 0 m 9 9 l S");
    assert_eq!(
        unlocked.info().unwrap().unwrap().title.as_deref(),
        Some("A title")
    );
}

/// A page tree in an object stream of an encrypted file no password opened
/// is an error, its `Why` locked, never a file of no pages.
#[test]
fn a_locked_page_tree_is_an_error_never_no_pages() {
    let mut doc = Document::new(Version::new(1, 7), dict! { "Root" => r(1) });
    doc.insert(1, catalog());
    doc.insert(
        2,
        dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
    );
    doc.insert(
        3,
        dict! { "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(4) },
    );
    let stream = Stream::new(dict! {}, b"0 0 m".to_vec());
    doc.insert(
        4,
        Object::new(pdfs::pdf_objects::Value::Stream(Box::new(stream))),
    );
    let password = Password("user").prepared().unwrap();
    let encryptor = Encryptor::create(&Protection::new(&password)).unwrap();
    // The page tree's root alone in an object stream; the catalog on its own.
    let groups = |packed: &[u32]| vec![packed.iter().copied().filter(|&n| n == 2).collect()];
    let mut pack = Pack::DEFAULT;
    pack.groups = Some(&groups);
    let mut options = write::Options::DEFAULT;
    options.kind = XrefKind::Stream;
    options.pack = Some(pack);
    let mut file = Vec::new();
    write::document(&mut file, &doc, Some(&encryptor), None, &options).unwrap();

    let locked = pdfs::from_bytes(&file[..]).unwrap();
    assert!(locked.catalog().is_ok());
    match locked.pages().unwrap_err() {
        Error::Semantics(pdfs::pdf_semantics::Error::Pages(
            pdfs::pdf_semantics::pages::Error::Unreadable(unreadable),
        )) => {
            assert_eq!(unreadable.why, Why::Locked);
            assert_eq!(unreadable.id, ObjectId::new(2, 0));
        }
        other => panic!("{other:?}"),
    }
    let unlocked = locked.unlock(&Password("user").encodings()).unwrap();
    let pages = unlocked.pages().unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages.get(0).unwrap().content().unwrap().bytes(), b"0 0 m");
}

/// The version is the later of the header's and the catalog's, by number:
/// `/1.10` is later than `1.9`; an earlier `/Version` is passed over.
#[test]
fn the_version_is_the_later_by_number() {
    let version = |header: &str, named: Option<&str>| {
        let mut root = catalog();
        if let Some(named) = named {
            root.set("Version", Object::name(named));
        }
        let file = file_of(header, &[dict! {}], &[], root);
        pdfs::from_bytes(file).unwrap().version().unwrap()
    };
    assert_eq!(version("1.9", Some("1.10")), Some(Version::new(1, 10)));
    assert_eq!(version("1.7", Some("1.4")), Some(Version::new(1, 7)));
    assert_eq!(version("1.4", Some("2.0")), Some(Version::new(2, 0)));
    assert_eq!(version("1.7", None), Some(Version::new(1, 7)));
    assert_eq!(version("1.7", Some("2")), Some(Version::new(1, 7)));
}

/// A catalog's `/Version` is read by the file's rules: by PDFium's where it's
/// written, as `FPDF_GetFileVersion` reads it, so one by reference is none and
/// the header's version is the file's; by ISO 32000-2's through its chain of
/// references.
#[test]
fn the_catalogs_version_is_read_by_the_files_rules() {
    let mut root = catalog();
    root.set("Version", r(10));
    let more = [
        (10, Body::from(r(11))),
        (11, Body::from(Object::name("2.0"))),
    ];
    let file = file_of("1.4", &[dict! {}], &more, root);
    let read = [
        (Rules::Pdfium, Version::new(1, 4)),
        (Rules::Iso, Version::new(2, 0)),
    ];
    for (rules, version) in read {
        let mut options = Options::DEFAULT;
        options.rules = rules;
        let pdf = options.from_bytes(file.clone()).unwrap();
        assert_eq!(pdf.version().unwrap(), Some(version), "{rules:?}");
    }
}

/// What a file says of itself and claims, read typed; a date that doesn't
/// read is told where it's written, and kept as its text.
#[test]
fn what_a_file_says_and_claims() {
    let mut claims = Claims::default();
    claims.pdfa_part = Some("2".into());
    claims.pdfa_conformance = Some("B".into());
    let packet = xmp::write(&claims).unwrap();
    let metadata = Body::stream(
        dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") },
        packet.as_bytes(),
    );
    let info = dict! {
        "Title" => Object::text("A title"),
        "CreationDate" => Object::text("D:20261112093000Z"),
        "ModDate" => Object::text("last Tuesday"),
        "Trapped" => Object::name("False"),
    };
    let mut root = catalog();
    root.set("Metadata", r(10));
    let objects = [
        (1, Body::from(root)),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            ),
        ),
        (
            3,
            Body::from(dict! { "Type" => Object::name("Page"), "Parent" => r(2) }),
        ),
        (10, metadata),
        (11, Body::from(info)),
    ];
    let trailer = dict! { "Root" => r(1), "Info" => r(11) };
    let file = fixture::file("1.7", &objects, trailer, Xref::Table);
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let read = pdf.info().unwrap().unwrap();
    assert_eq!(read.title.as_deref(), Some("A title"));
    assert_eq!(
        read.created
            .as_ref()
            .and_then(Dated::date)
            .map(|date| date.year()),
        Some(2026)
    );
    assert_eq!(read.modified, Some(Dated::Text("last Tuesday".into())));
    assert_eq!(read.trapped, Some(Trapped::False));
    let mut faults: Vec<(Place, pdfs::pdf_semantics::Fault)> = Vec::new();
    assert_eq!(pdf.info_with(&mut faults).unwrap(), Some(read));
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].0.object, Some(ObjectId::new(11, 0)));

    let claimed = pdf.claims().unwrap().unwrap();
    assert_eq!(claimed, claims);
    let mut faults: Vec<(Place, pdfs::pdf_semantics::Fault)> = Vec::new();
    assert_eq!(pdf.claims_with(&mut faults).unwrap(), Some(claims));
    assert!(faults.is_empty(), "{faults:?}");

    // None where there's none.
    let plain = pdfs::from_bytes(one_page("")).unwrap();
    assert_eq!(plain.info().unwrap(), None);
    assert_eq!(plain.claims().unwrap(), None);
}

/// A linearized file's linearization holds and is judged whole; one whose
/// hint stream no password opened holds as far as it's judged, and says it
/// wasn't judged whole.
#[test]
fn a_linearized_file_is_checked_and_what_is_locked_is_not_judged() {
    let pages: Vec<Dict> = (0..3)
        .map(|i| dict! { "Contents" => r(10 + i), "Resources" => dict! {} })
        .collect();
    let more: Vec<(u32, Body)> = (0..3).map(|i| (10 + i, content_stream("0 0 m"))).collect();
    let plain = file_of("1.7", &pages, &more, catalog());
    let not = pdfs::from_bytes(&plain[..]).unwrap().linearized().unwrap();
    assert!(!not.linearized && !not.holds);

    let file = family::linearize_bytes(&plain, &family::Options::DEFAULT).unwrap();
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let verdict = pdf.linearized().unwrap();
    assert!(
        verdict.linearized && verdict.holds && verdict.judged_whole,
        "{verdict:?}"
    );
    let mut findings = Vec::new();
    assert_eq!(pdf.linearized_with(&mut findings).unwrap(), verdict);
    assert!(findings.is_empty(), "{findings:?}");

    let objects: Vec<(u32, Body)> = {
        let reading = pdfs::from_bytes(&plain[..]).unwrap().into_reading();
        let doc = reading.to_document().unwrap();
        (doc.ids().into_iter())
            .map(|id| (id.number, Body::from(doc.get(id).unwrap().clone())))
            .collect()
    };
    let encrypted = fixture::encrypted(&aes256(), &objects, dict! { "Root" => r(1) });
    let user = [Password("user")];
    let mut options = family::Options::DEFAULT;
    options.read.passwords = &user;
    let file = family::linearize_bytes(&encrypted, &options).unwrap();
    let locked = pdfs::from_bytes(&file[..]).unwrap();
    let verdict = locked.linearized().unwrap();
    assert!(verdict.linearized && verdict.holds, "{verdict:?}");
    assert!(!verdict.hints_read && !verdict.judged_whole, "{verdict:?}");
    let opened = locked.unlock(&Password("user").encodings()).unwrap();
    let verdict = opened.linearized().unwrap();
    assert!(
        verdict.holds && verdict.hints_read && verdict.judged_whole,
        "{verdict:?}"
    );
}

/// A source that doesn't give its bytes, read by position.
struct Failing(usize);

impl ByteSource for Failing {
    fn len(&self) -> usize {
        self.0
    }

    fn read_at(&self, _: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
        Err(io::Error::other("the disk is gone"))
    }
}

/// A source that doesn't give its bytes is an error, never a panic, the
/// source's own error its `source()`, said with it.
#[test]
fn a_source_that_fails_is_an_error() {
    let refused = pdfs::from_bytes(Failing(4096)).unwrap_err();
    assert!(matches!(refused, Error::Read(_)), "{refused:?}");
    assert_eq!(refused.to_string(), "the file doesn't read");
    let said = pdfs::pdf_objects::chain(&refused).to_string();
    assert_eq!(said, "the file doesn't read: the disk is gone");
}

/// A source whose bytes stop coming, once it's told so.
struct Stopped(Vec<u8>, Arc<AtomicBool>);

impl ByteSource for Stopped {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn read_at(&self, at: Range<usize>) -> io::Result<Cow<'_, [u8]>> {
        if self.1.load(Ordering::Relaxed) {
            return Err(io::Error::other("the disk is gone"));
        }
        Ok(Cow::Borrowed(&self.0[at]))
    }
}

/// A page tree that doesn't read for the reader's own reason fails the
/// form's read, as it fails the pages', and isn't read as no pages.
#[test]
fn a_page_tree_that_doesnt_read_fails_the_form() {
    use pdfs::pdf_semantics::{Error as Semantics, pages::Error as Pages};

    let gone = Arc::new(AtomicBool::new(false));
    let file = form_file(b"<< /FT /Tx /T (third) /V (C) >>");
    let pdf = pdfs::from_bytes(Stopped(file, Arc::clone(&gone))).unwrap();
    pdf.catalog().unwrap();
    gone.store(true, Ordering::Relaxed);
    for refused in [pdf.pages().unwrap_err(), pdf.form().unwrap_err()] {
        let Error::Semantics(Semantics::Pages(Pages::Unreadable(unreadable))) = &refused else {
            panic!("{refused:?}");
        };
        assert_eq!(unreadable.why, Why::Source);
    }
}

/// A file opened by its path is read by position, held open, and known by
/// its identity; a path that isn't there is an I/O error.
#[test]
fn a_file_opened_by_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.pdf");
    std::fs::write(&path, one_page("0 0 m 9 9 l S")).unwrap();
    let pdf = pdfs::open(&path).unwrap();
    assert_eq!(pdf.identity(), Some(&Identity::of(&path).unwrap()));
    let content = pdf.pages().unwrap().get(0).unwrap().content().unwrap();
    assert_eq!(content.bytes(), b"0 0 m 9 9 l S");
    let refused = pdfs::open(dir.path().join("none.pdf")).unwrap_err();
    assert!(
        matches!(&refused, Error::Io(e) if e.kind() == io::ErrorKind::NotFound),
        "{refused:?}"
    );
}

/// A file read on many threads at once: `Pdf` is `Send` and `Sync`.
#[test]
fn a_file_is_read_on_many_threads() {
    fn shared<T: Send + Sync>(_: &T) {}
    let pages: Vec<Dict> = (0..8).map(|i| dict! { "Contents" => r(20 + i) }).collect();
    let more: Vec<(u32, Body)> = (0..8)
        .map(|i| (20 + i, content_stream(&format!("{i} {i} m"))))
        .collect();
    let pdf = pdfs::from_bytes(file_of("1.7", &pages, &more, catalog())).unwrap();
    shared(&pdf);
    let read: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let pdf = &pdf;
                scope.spawn(move || {
                    let pages = pdf.pages().unwrap();
                    pages.get(i).unwrap().content().unwrap().bytes().to_vec()
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (i, bytes) in read.iter().enumerate() {
        assert_eq!(bytes, format!("{i} {i} m").as_bytes());
    }
}

/// No `Debug` holds a password, and each is bounded: a file's text of
/// 2,000 bytes, in a page's content and its dictionary, its `/Info`, its
/// metadata and its trailer, is never whole in one.
#[test]
fn no_debug_holds_a_password_and_each_is_bounded() {
    const PASSWORD: &str = "Zebrafish";
    let long = format!("{}STRING_END", "s".repeat(1990));
    let page = dict! {
        "Type" => Object::name("Page"), "Parent" => r(2), "Contents" => r(10),
        "PieceInfo" => Object::text(&long),
    };
    let mut root = catalog();
    root.set("Metadata", r(12));
    let objects = [
        (1, Body::from(root)),
        (
            2,
            Body::from(
                dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(3)], "Count" => 1 },
            ),
        ),
        (3, Body::from(page)),
        (10, content_stream(&format!("({long}) Tj"))),
        (11, Body::from(dict! { "Title" => Object::text(&long) })),
        (
            12,
            Body::stream(
                dict! { "Type" => Object::name("Metadata"), "Subtype" => Object::name("XML") },
                format!(
                    "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
                     xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
                     <rdf:Description xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
                     pdfaid:part=\"{long}\"/><Zebratag></rdf:RDF></x:xmpmeta>"
                )
                .as_bytes(),
            ),
        ),
    ];
    let trailer = dict! { "Root" => r(1), "Info" => r(11), "Marker" => Object::text(&long) };
    let file = fixture::file("1.7", &objects, trailer, Xref::Table);
    let given = [Password(PASSWORD)];
    let mut options = Options::DEFAULT;
    options.passwords = &given;
    let pdf = options.from_bytes(&file[..]).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.get(0).unwrap();
    let content = page.content().unwrap();
    assert!(
        content
            .bytes()
            .windows(long.len())
            .any(|w| w == long.as_bytes())
    );
    let info = pdf.info().unwrap().unwrap();
    assert_eq!(info.title.as_deref(), Some(long.as_str()));
    // The packet claims the long text, then stops being XML at a tag.
    let xmp = pdf.claims().unwrap_err();
    let Error::Semantics(pdfs::pdf_semantics::Error::Xmp(stopped)) = &xmp else {
        panic!("{xmp}");
    };
    assert_eq!(stopped.read.pdfa_part.as_deref(), Some(long.as_str()));
    assert!(pdfs::objects::chain(&xmp).to_string().contains("Zebratag"));
    let error = Error::Content(Pushed::TooLarge(TooLarge { cap: 1 }));
    let debugs = [
        format!("{options:?}"),
        format!("{pdf:?}"),
        format!("{pages:?}"),
        format!("{page:?}"),
        format!("{:?}", pages.iter()),
        format!("{content:?}"),
        format!("{info:?}"),
        format!("{error:?}"),
        format!("{xmp:?}"),
        format!("{:?}", pdf.bounds()),
    ];
    for debug in debugs {
        assert!(!debug.contains(PASSWORD), "{debug}");
        assert!(debug.len() < 2048, "{} bytes: {debug}", debug.len());
        assert!(!debug.contains("STRING_END"), "{debug}");
    }
}

/// The document's own scripts are found with no text decoded, a stream's read
/// when it's asked for, a broken one gone without; past the call's budget the
/// error is found by `Error::budget`. The catalog's own trigger beside them.
#[test]
fn a_documents_scripts_are_found_and_their_text_read_when_asked_for() {
    use pdfs::pdf_semantics::Fault;
    use pdfs::pdf_semantics::script::{self, Trigger};

    let runs = |js: u32| dict! { "S" => Object::name("JavaScript"), "JS" => r(js) };
    let names = vec![
        Object::text("Init"),
        Object::from(runs(11)),
        Object::text("Lost"),
        Object::from(runs(12)),
    ];
    let more = [
        (10, Body::from(dict! { "Names" => names })),
        (11, Body::stream(dict! {}, b"\xEF\xBB\xBFvar \xC3\xA9 = 1;")),
        (
            12,
            Body::stream(
                dict! { "Filter" => Object::name("FlateDecode") },
                b"no zlib",
            ),
        ),
    ];
    let mut root = catalog();
    root.set("Names", dict! { "JavaScript" => r(10) });
    root.set("AA", dict! { "WS" => runs(11) });
    let file = file_of("1.7", &[dict! {}], &more, root);

    let mut options = Options::DEFAULT;
    options.rules = Rules::Iso;
    let pdf = options.from_bytes(&file[..]).unwrap();
    let scripts = pdf.document_scripts().unwrap();
    let found: Vec<_> = scripts.iter().map(|s| (s.name, s.script.id())).collect();
    let id = |number| Some(ObjectId::new(number, 0));
    assert_eq!(found, [(&b"Init"[..], id(11)), (b"Lost", id(12))]);

    let mut told = Vec::new();
    let mut text = |script: script::Script<'_>| {
        let mut budget = pdf.bounds().budget();
        script.text(pdf.reading(), pdf.rules(), &mut budget, &mut told)
    };
    assert_eq!(text(scripts[0].script), Ok(Some("var \u{E9} = 1;".into())));
    assert_eq!(text(scripts[1].script), Ok(None));
    let reading = pdf.reading();
    let root = pdfs::pdf_semantics::catalog(reading, reading.trailer().dict());
    let root = root.unwrap().unwrap();
    let saved = script::triggered(
        reading,
        root,
        None,
        Trigger::WillSave,
        pdf.rules(),
        &mut Budget::default(),
        &mut (),
    )
    .unwrap();
    assert_eq!(saved, [scripts[0].script]);
    assert!(matches!(told[..], [(_, Fault::Damaged { id })] if id == ObjectId::new(12, 0)));

    options.bounds = Bounds::DEFAULT.with_work(1);
    let pdf = options.from_bytes(&file[..]).unwrap();
    let refused = pdf.document_scripts().unwrap_err();
    assert!(refused.budget().is_some(), "{refused:?}");
}

/// The document's destinations and its open action that don't read are
/// pdf-semantics' errors, as that crate gives them: a name tree's walk past
/// the call's budget, which `Error::budget` finds, and an action chain past
/// its length. Their words are pdf-semantics'.
#[test]
fn destinations_and_actions_that_dont_read_are_pdf_semantics_errors() {
    use pdfs::pdf_semantics::{action, dest};

    let leaves = (0..8u32).map(|i| {
        let name = Object::text(&format!("d{i}"));
        let dest = vec![r(3), Object::name("Fit")];
        (
            20 + i,
            Body::from(dict! { "Names" => vec![name, Object::from(dest)] }),
        )
    });
    let mut more: Vec<(u32, Body)> = leaves.collect();
    more.push((
        10,
        Body::from(dict! { "Kids" => (20..28).map(r).collect::<Vec<_>>() }),
    ));
    // An open action, the first of a chain one past `ACTION_CHAIN` long.
    let chain = pdfs::pdf_semantics::ACTION_CHAIN as u32 + 1;
    for n in 0..chain {
        let mut action = dict! { "S" => Object::name("Named"), "N" => Object::name("NextPage") };
        if n + 1 < chain {
            action.set("Next", r(100 + n + 1));
        }
        more.push((100 + n, Body::from(action)));
    }
    let mut root = catalog();
    root.set("Names", dict! { "Dests" => r(10) });
    root.set("OpenAction", r(100));
    let file = file_of("1.7", &[dict! {}], &more, root);

    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    assert_eq!(pdf.pages().unwrap().dests().unwrap().named_len(), 8);
    let refused = pdf.open_action().unwrap_err();
    assert!(
        matches!(
            refused,
            Error::Semantics(pdfs::pdf_semantics::Error::Action(action::Error::TooLong))
        ),
        "{refused:?}"
    );
    assert_eq!(refused.to_string(), action::Error::TooLong.to_string());
    assert_eq!(refused.budget(), None);

    // The walk a unit of work a node: within too little, refused, the
    // budget's running out found.
    let mut refusals = 0;
    for work in 0.. {
        let mut options = Options::DEFAULT;
        options.bounds = Bounds::DEFAULT.with_work(work);
        let pdf = options.from_bytes(&file[..]).unwrap();
        let Ok(pages) = pdf.pages() else {
            continue;
        };
        match pages.dests() {
            Ok(table) => {
                assert_eq!(table.named_len(), 8);
                break;
            }
            Err(refused) => {
                let Error::Semantics(pdfs::pdf_semantics::Error::Dest(dest::Error::Budget(spent))) =
                    &refused
                else {
                    panic!("{refused:?}");
                };
                assert_eq!(refused.budget(), Some(spent));
                assert_eq!(refused.to_string(), spent.to_string());
                refusals += 1;
            }
        }
    }
    assert!(refusals > 0);
}

/// A page with an annotation whose action chain is past the cap fails its
/// annotations' read, and gives the others by `annots_each`, that one said in
/// its place.
#[test]
fn a_pages_annotations_are_each_read_past_one_that_isnt() {
    use pdfs::annots::{Cap, Error as Unread};

    let act = |next: Option<u32>| {
        let mut act = dict! { "S" => Object::name("Named"), "N" => Object::name("NextPage") };
        if let Some(next) = next {
            act.set("Next", r(next));
        }
        act
    };
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(9),
            Object::from(9),
        ]
    };
    let of = |subtype| dict! { "Subtype" => Object::name(subtype), "Rect" => rect() };
    let mut link = of("Link");
    link.set("A", r(20));
    let mut more = vec![
        (10, Body::from(of("Square"))),
        (11, Body::from(link)),
        (12, Body::from(of("Circle"))),
    ];
    let last = 20 + pdfs::pdf_semantics::ACTION_CHAIN as u32;
    more.extend((20..=last).map(|n| (n, Body::from(act((n < last).then_some(n + 1))))));
    let page = dict! { "Annots" => vec![r(10), r(11), r(12)] };
    let file = file_of("1.7", &[page], &more, catalog());
    let pdf = pdfs::from_bytes(&file[..]).unwrap();
    let pages = pdf.pages().unwrap();
    let page = pages.iter().next().unwrap();

    let past = Unread::Limit(Cap::ActionChain);
    assert!(matches!(page.annots(), Err(Error::Annots(error)) if error == past));
    let each = page.annots_each(&mut ()).unwrap();
    let said: Vec<_> = (each.iter())
        .map(|annot| match annot {
            Ok(annot) => Ok(annot.index()),
            Err(unread) => Err((unread.index, unread.id, unread.error.clone())),
        })
        .collect();
    let id = Some(ObjectId::new(11, 0));
    assert_eq!(said, [Ok(Some(0)), Err((1, id, past)), Ok(Some(2))]);
}

/// Each list a file gives of itself is read within the call's memory and
/// work: one long string that its files, bookmarks, page labels or layers
/// all name is charged for each, and past the bounds the call says so,
/// never giving a part of the list as the whole.
#[test]
fn lists_a_file_repeats_a_long_string_in_are_held_to_the_bounds() {
    let (many, long) = (200, 10_000);
    let numbered = |n: usize| [Object::text(&format!("{n:03}")), r(11)];
    let bookmarks = 20..20 + many as u32;
    let mut more = vec![
        (10, Body::from(Object::text(&"a".repeat(long)))),
        (
            11,
            Body::from(dict! { "Type" => Object::name("Filespec"), "F" => r(10) }),
        ),
        (12, Body::from(dict! { "P" => r(10) })),
        (13, Body::from(dict! { "Name" => r(10) })),
        (
            14,
            Body::from(dict! { "Type" => Object::name("OCG"), "Name" => Object::text("x") }),
        ),
        (15, Body::from(dict! { "First" => r(bookmarks.start) })),
    ];
    for n in bookmarks.clone() {
        let mut item = dict! { "Title" => r(10), "Parent" => r(15) };
        if n + 1 < bookmarks.end {
            item.set("Next", r(n + 1));
        }
        more.push((n, Body::from(item)));
    }
    let names: Vec<Object> = (0..many).flat_map(numbered).collect();
    let nums = (0..many as i32).flat_map(|n| [Object::from(n), r(12)]);
    let catalog = dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => r(2),
        "AF" => vec![r(11); many],
        "Names" => dict! { "EmbeddedFiles" => dict! { "Names" => names } },
        "PageLabels" => dict! { "Nums" => nums.collect::<Vec<_>>() },
        "Outlines" => r(15),
        "OCProperties" => dict! {
            "OCGs" => vec![r(14)], "D" => dict! {}, "Configs" => vec![r(13); many],
        },
    };
    let page = dict! { "Type" => Object::name("Page"), "Parent" => r(2) };
    let file = file_of("1.7", &[page], &more, catalog);

    type Read = fn(&pdfs::Pdf<&[u8]>) -> Result<usize, Error>;
    let lists: [(&str, Read); 5] = [
        ("associated files", |pdf| Ok(pdf.associated_files()?.len())),
        ("embedded files", |pdf| Ok(pdf.embedded_files()?.len())),
        ("bookmarks", |pdf| Ok(pdf.outlines()?.unwrap().len())),
        ("page labels", |pdf| {
            Ok(pdf.page_labels()?.unwrap().ranges().len())
        }),
        ("layers", |pdf| {
            Ok(pdf.optional_content()?.unwrap().configs.len())
        }),
    ];
    let within = |bounds, rules| {
        let mut options = Options::default();
        options.bounds = bounds;
        options.rules = rules;
        options.from_bytes(&file[..]).unwrap()
    };
    for rules in [Rules::Pdfium, Rules::Iso] {
        let whole = within(Bounds::DEFAULT, rules);
        let short = within(Bounds::DEFAULT.with_memory(many * long / 2), rules);
        for (name, read) in &lists {
            assert_eq!(read(&whole).unwrap(), many, "{name}");
            let error = read(&short).unwrap_err();
            assert!(error.budget().is_some(), "{name}: {error:?}");
        }
    }
}
