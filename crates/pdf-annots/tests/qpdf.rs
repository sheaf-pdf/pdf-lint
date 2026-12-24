//! Cross-checks `pdf-annots`'s annotation builders, synthesized Form XObject
//! appearances, and page flattening output, each applied into a document,
//! against `qpdf --check` when run via `just test-qpdf`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use pdf_annots::pdf_content_streams::Color;
use pdf_annots::pdf_gfx::{Point, Rect};
use pdf_annots::pdf_objects::{Object, Rules, Stream, Version, dict};
use pdf_annots::pdf_semantics::pages::{FANOUT, write};
use pdf_annots::{
    AnnotColor, Border, BuiltAnnot, DefaultAppearance, Dest, FlattenOpts, LineEnding, PaintStyle,
    QuadPoints, Quadding, RedactMark, ShapeKind, StampName, TextMarkupKind, plan_flatten,
};
use pdf_fixtures::qpdf::Qpdf;
use pdf_structure::Source;
use pdf_structure::source::Document;

fn check_clean_with_qpdf(bytes: &[u8], label: &str) {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join(format!("annots-qpdf-{label}.pdf"));
    std::fs::write(&path, bytes).unwrap();
    let qpdf = Qpdf::new(&path);
    if let Err(why) = qpdf.version() {
        panic!("this test needs qpdf ({why}): install it, or name it in PDF_LINT_QPDF");
    }
    let ran = qpdf
        .exec(&["--check".to_string(), path.display().to_string()])
        .expect("qpdf runs");
    let said =
        String::from_utf8_lossy(&ran.stdout).to_string() + &String::from_utf8_lossy(&ran.stderr);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(ran.code, Some(0), "{label}: {said}");
    assert!(!said.contains("WARNING"), "{label}: {said}");
}

#[test]
#[ignore = "needs qpdf: `just test-qpdf`"]
fn qpdf_accepts_synthesized_annotations_and_flattened_pages() {
    let mut doc = Document::new(Version::new(1, 7), dict! {});
    let p1 = doc.new_id();
    let p2 = doc.new_id();
    let tree = write(&[p1, p2], FANOUT, || doc.new_id()).unwrap();
    for (id, node) in tree.nodes {
        doc.set(id, node);
    }

    let base_content = doc.add(Stream::new(
        dict! {},
        b"0.2 g 50 700 100 20 re f\n".to_vec(),
    ));
    let page1 = dict! {
        "Type" => Object::name("Page"),
        "Parent" => tree.parents[0],
        "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)],
        "Contents" => base_content,
        "Resources" => dict! {},
    };
    let page2 = dict! {
        "Type" => Object::name("Page"),
        "Parent" => tree.parents[1],
        "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(612), Object::from(792)],
        "Resources" => dict! {},
    };
    doc.set(p1, page1);
    doc.set(p2, page2);

    let mut written = HashMap::new();
    let mut drawn_with = HashSet::new();
    let da = DefaultAppearance::new(b"Helv".to_vec(), 12.0, Some(Color::Rgb([0.0, 0.2, 0.6])));
    for built in [
        BuiltAnnot::link_dest(Rect::new(50.0, 700.0, 150.0, 720.0), &Dest::fit(p2)),
        BuiltAnnot::text_markup(
            TextMarkupKind::Highlight,
            &[QuadPoints([
                72.0, 660.0, 180.0, 660.0, 72.0, 646.0, 180.0, 646.0,
            ])],
            AnnotColor::Rgb([1.0, 0.95, 0.2]),
            0.5,
        ),
        BuiltAnnot::shape(
            ShapeKind::Square,
            Rect::new(72.0, 560.0, 160.0, 610.0),
            &PaintStyle::new(
                Some(AnnotColor::Rgb([0.8, 0.1, 0.1])),
                Some(AnnotColor::Rgb([1.0, 0.9, 0.9])),
            ),
        ),
        BuiltAnnot::line(
            Point::new(72.0, 500.0),
            Point::new(180.0, 530.0),
            (LineEnding::None, LineEnding::ClosedArrow),
            &PaintStyle::new(Some(AnnotColor::Gray(0.1)), Some(AnnotColor::Gray(0.1))),
        ),
        BuiltAnnot::stamp(
            Rect::new(72.0, 420.0, 220.0, 468.0),
            StampName::Final,
            None,
            AnnotColor::Rgb([0.1, 0.5, 0.2]),
            1.0,
        ),
        BuiltAnnot::free_text(
            Rect::new(72.0, 340.0, 240.0, 390.0),
            "Verified with qpdf",
            &da,
            Quadding::Left,
            &PaintStyle::new(
                Some(AnnotColor::Gray(0.4)),
                Some(AnnotColor::Rgb([1.0, 1.0, 0.95])),
            )
            .with_border(Border::default()),
        ),
        // A redaction mark over two regions, one of them turned: its /Rect
        // from the regions, its overlay written as /RO and /AP /R.
        BuiltAnnot::redact_quads(
            &RedactMark::new()
                .with_quads(&[
                    QuadPoints([72.0, 300.0, 200.0, 300.0, 72.0, 284.0, 200.0, 284.0]),
                    QuadPoints([210.0, 262.0, 290.0, 266.0, 285.0, 286.0, 205.0, 281.0]),
                ])
                .with_interior_color(AnnotColor::Gray(0.0))
                .with_overlay_text("REDACTED")
                .with_repeat(true),
        )
        .unwrap(),
    ] {
        let aps = [&built.normal_ap, &built.redact_overlay];
        let needs = aps.into_iter().flatten().flat_map(|ap| &ap.needs.0);
        drawn_with.extend(needs.map(|need| need.res.clone()));
        built.apply(&mut doc, p1, &mut written).unwrap();
    }
    // What the appearances draw with, each written once for them all.
    assert_eq!(written.len(), drawn_with.len());

    let cat = doc.add(dict! { "Type" => Object::name("Catalog"), "Pages" => tree.root });
    doc.trailer_mut().dict_mut().set("Root", cat);

    let mut unflattened_bytes = Vec::new();
    pdf_structure::write::document(
        &mut unflattened_bytes,
        &doc,
        None,
        None,
        &pdf_structure::write::Options::DEFAULT,
    )
    .unwrap();
    check_clean_with_qpdf(&unflattened_bytes, "unflattened");

    // The page of a tagged document flattened, what's drawn marked as artifacts.
    let mut tagged = doc.clone();
    let struct_root = tagged.add(dict! { "Type" => Object::name("StructTreeRoot") });
    let catalog = dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => tree.root,
        "MarkInfo" => dict! { "Marked" => true },
        "StructTreeRoot" => struct_root,
    };
    tagged.set(cat, catalog);
    let plan = {
        let page = tagged.get(p1).unwrap().as_dict().unwrap();
        let opts = FlattenOpts::DEFAULT.with_artifact(true);
        let budget = &mut pdf_annots::pdf_objects::limits::Budget::default();
        let resources = page.get(b"Resources");
        plan_flatten(&tagged, page, Some(p1), resources, Rules::Iso, opts, budget).unwrap()
    };
    let marks = |tag: &[u8]| {
        let content = &plan.overlay_content;
        content.windows(tag.len()).filter(|at| at == &tag).count()
    };
    assert_eq!((marks(b"/Artifact BMC\n"), marks(b"EMC\n")), (5, 5));
    let balanced = pdf_annots::pdf_content_streams::Balance::default();
    plan.apply(&mut tagged, p1, Rules::Iso, balanced).unwrap();
    let mut tagged_bytes = Vec::new();
    pdf_structure::write::document(
        &mut tagged_bytes,
        &tagged,
        None,
        None,
        &pdf_structure::write::Options::DEFAULT,
    )
    .unwrap();
    check_clean_with_qpdf(&tagged_bytes, "flattened_tagged");

    // Flatten page 1 and verify `qpdf --check` passes cleanly on the flattened PDF too!
    let plan = {
        let p1_dict = doc.get(p1).unwrap().as_dict().unwrap();
        plan_flatten(
            &doc,
            p1_dict,
            Some(p1),
            p1_dict.get(b"Resources"),
            Rules::Iso,
            FlattenOpts::DEFAULT,
            &mut pdf_annots::pdf_objects::limits::Budget::default(),
        )
        .unwrap()
    };
    // The redaction mark isn't flattened: it stays on the page.
    assert_eq!(plan.drawn_count, 5);
    assert_eq!(plan.kept_annots.len(), 1);
    let balanced = pdf_annots::pdf_content_streams::Balance::default();
    plan.apply(&mut doc, p1, Rules::Iso, balanced).unwrap();
    // The page's content kept as written, between the new streams.
    let p1_dict = doc.get(p1).unwrap().as_dict().unwrap();
    let contents = p1_dict.get(b"Contents").and_then(Object::as_array).unwrap();
    assert_eq!(contents.len(), 3);
    assert_eq!(contents[1], Object::from(base_content));
    assert_eq!(
        p1_dict
            .get(b"Annots")
            .and_then(Object::as_array)
            .map(<[Object]>::len),
        Some(1)
    );

    let mut flattened_bytes = Vec::new();
    pdf_structure::write::document(
        &mut flattened_bytes,
        &doc,
        None,
        None,
        &pdf_structure::write::Options::DEFAULT,
    )
    .unwrap();
    check_clean_with_qpdf(&flattened_bytes, "flattened");
}
