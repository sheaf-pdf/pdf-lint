//! End-to-end invisible text verification tests (and ignored live-oracle
//! cross-checks against PDFium, Poppler, Ghostscript, and qpdf).

use pdfs::prelude::*;

/// Builds a multi-page PDF exercising:
/// - Page 0: R0, ASCII + Latin accents + combining mark + CJK + supplementary
///   plane (`😀`, `𝄞`, `𠀀`) over a full-page image.
/// - Page 1: R90 + offset MediaBox `[20, 30, 632, 822]`.
/// - Page 2: R180 + CropBox inset.
/// - Page 3: R270.
/// - Page 4: Hebrew and Arabic RTL words.
/// - Page 5: Visible text + replaced invisible text via incremental update.
fn build_matrix_pdf() -> Vec<u8> {
    let mut doc = Document::new();

    // Page 0: full-page image + multi-script invisible text (including non-BMP).
    #[cfg(feature = "images")]
    {
        use pdfs::pdf_images::{JpegColorSpace, encode_jpeg};
        let jpg = encode_jpeg(&[255, 255, 255], 1, 1, JpegColorSpace::Rgb, 95).unwrap();
        let img_id = doc.structure_mut().add(Object::from(jpg));
        let mut canvas = Canvas::new();
        canvas.draw_xobject(
            Res::written(img_id),
            Matrix::new(612.0, 0.0, 0.0, 792.0, 0.0, 0.0),
        );
        *doc.add_page(Rect::LETTER) = canvas.into_writer();
    }
    #[cfg(not(feature = "images"))]
    {
        doc.add_page(Rect::LETTER);
    }

    // Page 1: R90 + offset MediaBox
    doc.add_page(Rect::new(20.0, 30.0, 632.0, 822.0));
    // Page 2: R180 + CropBox
    doc.add_page(Rect::LETTER);
    // Page 3: R270
    doc.add_page(Rect::LETTER);
    // Page 4: RTL (Hebrew + Arabic)
    doc.add_page(Rect::LETTER);
    // Page 5: Visible header + invisible text (will be replaced incrementally)
    {
        let p5 = doc.add_page(Rect::LETTER);
        p5.begin_text();
        p5.font(standard_font(Std14::Helvetica), 14.0);
        p5.text_move(72.0, 720.0);
        p5.show(&Std14::Helvetica.codes("Visible Title").unwrap());
        p5.end_text();
    }

    let ids = doc.page_ids().unwrap();
    let p: Vec<ObjectId> = ids.into_iter().map(Option::unwrap).collect();
    doc.structure_mut()
        .get_dict_mut(p[1])
        .unwrap()
        .set("Rotate", 90);
    {
        let d2 = doc.structure_mut().get_dict_mut(p[2]).unwrap();
        d2.set("Rotate", 180);
        d2.set(
            "CropBox",
            Rect::new(36.0, 36.0, 576.0, 756.0).to_pdf_array(),
        );
    }
    doc.structure_mut()
        .get_dict_mut(p[3])
        .unwrap()
        .set("Rotate", 270);

    let view_opts = InvisibleTextOpts::new()
        .with_space(CoordSpace::View)
        .with_marked_tag("TextLayer");

    // Page 0: multi-line, multi-script + supplementary plane.
    doc.add_invisible_text_lines(
        p[0],
        &[
            PlacedLine::new(vec![
                PlacedWord::new("Hello", Rect::new(72.0, 100.0, 132.0, 118.0)),
                PlacedWord::new("naïve", Rect::new(142.0, 100.0, 200.0, 118.0)),
                PlacedWord::new("Größe", Rect::new(210.0, 100.0, 275.0, 118.0)),
                PlacedWord::new("€5", Rect::new(285.0, 100.0, 315.0, 118.0)),
            ]),
            PlacedLine::new(vec![
                PlacedWord::new("中文", Rect::new(72.0, 140.0, 120.0, 158.0)),
                PlacedWord::new("日本語", Rect::new(130.0, 140.0, 200.0, 158.0)),
                PlacedWord::new("한국어", Rect::new(210.0, 140.0, 280.0, 158.0)),
                PlacedWord::new("e\u{0301}", Rect::new(290.0, 140.0, 310.0, 158.0)),
            ]),
            PlacedLine::new(vec![
                PlacedWord::new("Emoji😀", Rect::new(72.0, 180.0, 160.0, 198.0)),
                PlacedWord::new("Music𝄞", Rect::new(170.0, 180.0, 250.0, 198.0)),
                PlacedWord::new("ExtB𠀀", Rect::new(260.0, 180.0, 340.0, 198.0)),
            ]),
        ],
        &view_opts,
    )
    .unwrap();

    // Page 1 (R90), Page 2 (R180), Page 3 (R270)
    doc.add_invisible_text(
        p[1],
        &[
            PlacedWord::new("Rotated90", Rect::new(80.0, 100.0, 190.0, 118.0)),
            PlacedWord::new("Right", Rect::new(205.0, 100.0, 265.0, 118.0)),
        ],
        &view_opts,
    )
    .unwrap();
    doc.add_invisible_text(
        p[2],
        &[
            PlacedWord::new("Rotated180", Rect::new(60.0, 120.0, 180.0, 138.0)),
            PlacedWord::new("Cropped", Rect::new(195.0, 120.0, 285.0, 138.0)),
        ],
        &view_opts,
    )
    .unwrap();
    doc.add_invisible_text(
        p[3],
        &[
            PlacedWord::new("Rotated270", Rect::new(90.0, 110.0, 210.0, 128.0)),
            PlacedWord::new("Text", Rect::new(225.0, 110.0, 275.0, 128.0)),
        ],
        &view_opts,
    )
    .unwrap();

    // Page 4: RTL logical-order words.
    doc.add_invisible_text_lines(
        p[4],
        &[
            PlacedLine::new(vec![
                PlacedWord::new("שלום", Rect::new(200.0, 100.0, 260.0, 118.0)),
                PlacedWord::new("עולם", Rect::new(120.0, 100.0, 185.0, 118.0)),
            ]),
            PlacedLine::new(vec![
                PlacedWord::new("مرحبا", Rect::new(200.0, 140.0, 270.0, 158.0)),
                PlacedWord::new("بالعالم", Rect::new(110.0, 140.0, 190.0, 158.0)),
            ]),
        ],
        &view_opts,
    )
    .unwrap();

    // Page 5: Initial invisible layer, then replace via incremental update!
    doc.add_invisible_text(
        p[5],
        &[PlacedWord::new(
            "StaleText",
            Rect::new(72.0, 200.0, 160.0, 216.0),
        )],
        &view_opts,
    )
    .unwrap();

    let base = doc.to_bytes().unwrap();
    let opened = pdfs::from_bytes(&base[..]).unwrap();
    let mut edited = opened.edit().unwrap();
    let rep = edited
        .replace_invisible_text(
            p[5],
            &[PlacedLine::new(vec![
                PlacedWord::new("Fresh", Rect::new(72.0, 200.0, 130.0, 216.0)),
                PlacedWord::new("Replacement", Rect::new(140.0, 200.0, 260.0, 216.0)),
            ])],
            &StripOpts::marked_tag("TextLayer"),
            &view_opts,
        )
        .unwrap();
    assert!(rep.stripped.changed);
    assert_eq!(rep.stripped.removed_marks, 1);
    let mut update = Vec::new();
    edited.save_update_to(&mut update).unwrap();
    [base, update].concat()
}

#[test]
fn matrix_pdf_round_trips_in_pdfs() {
    let bytes = build_matrix_pdf();
    let pdf = pdfs::from_bytes(&bytes[..]).unwrap();
    let pages = pdf.pages().unwrap();
    assert_eq!(pages.len(), 6);

    // Page 0: image coverage ~1.0 (when images enabled) and all invisible text.
    let rep0 = pages.get(0).unwrap().detect_invisible_text().unwrap();
    #[cfg(feature = "images")]
    {
        assert_eq!(rep0.image_count, 1);
        assert!(
            rep0.image_coverage > 0.99,
            "expected ~1.0 coverage, got {}",
            rep0.image_coverage
        );
    }
    assert_eq!(rep0.visible_chars, 0);
    assert!(rep0.has_invisible_text());
    assert!(rep0.has_marked_tag(b"TextLayer"));

    let shown0 = pages.get(0).unwrap().text().unwrap().text();
    for needle in [
        "Hello",
        "naïve",
        "Größe",
        "€5",
        "中文",
        "日本語",
        "한국어",
        "e\u{0301}",
        "Emoji😀",
        "Music𝄞",
        "ExtB𠀀",
    ] {
        assert!(shown0.contains(needle), "missing {needle:?} in {shown0:?}");
    }

    // Pages 1..=3: rotated pages
    #[cfg(feature = "text-layout")]
    {
        assert_eq!(
            pages
                .get(1)
                .unwrap()
                .text_page(TextPageOpts::default())
                .unwrap()
                .text(),
            "Rotated90 Right"
        );
        assert_eq!(
            pages
                .get(2)
                .unwrap()
                .text_page(TextPageOpts::default())
                .unwrap()
                .text(),
            "Rotated180 Cropped"
        );
        assert_eq!(
            pages
                .get(3)
                .unwrap()
                .text_page(TextPageOpts::default())
                .unwrap()
                .text(),
            "Rotated270 Text"
        );
        // Page 4: RTL Hebrew + Arabic in logical reading order.
        assert_eq!(
            pages
                .get(4)
                .unwrap()
                .text_page(TextPageOpts::default())
                .unwrap()
                .text(),
            "שלום עולם\nمرحبا بالعالم"
        );
    }

    // Page 5: visible title + fresh replacement, NO stale text.
    let rep5 = pages.get(5).unwrap().detect_invisible_text().unwrap();
    assert_eq!(rep5.visible_chars, 12); // "VisibleTitle"
    assert_eq!(rep5.invisible_chars, 16); // "FreshReplacement"
    let shown5 = pages.get(5).unwrap().text().unwrap().text();
    assert!(shown5.contains("Visible Title"));
    assert!(shown5.contains("Fresh"));
    assert!(shown5.contains("Replacement"));
    assert!(!shown5.contains("StaleText"));

    // Invisible text must paint zero non-white pixels on the white image page.
    #[cfg(feature = "raster")]
    {
        let (pix, _summary) = pages
            .get(0)
            .unwrap()
            .render(&RenderOpts::default())
            .unwrap();
        let non_white = pix
            .as_bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px != [255, 255, 255, 255])
            .count();
        assert_eq!(non_white, 0, "invisible text painted {non_white} pixels!");
    }
}

/// Words that run sideways or upside down on the page as shown, on a page at
/// every `/Rotate`, come back in reading order as lines of the page.
#[test]
fn turned_words_round_trip_at_every_page_rotation() {
    const TURNS: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
    let crop = Rect::new(36.0, 36.0, 576.0, 756.0);
    let mut doc = Document::new();
    for _ in 0..16 {
        doc.add_page(Rect::LETTER);
    }
    let ids = doc.page_ids().unwrap();
    let cases = TURNS.iter().flat_map(|&r| TURNS.map(|t| (r, t)));
    for (id, (rotate, turn)) in ids.iter().zip(cases.clone()) {
        let id = id.unwrap();
        let page = doc.structure_mut().get_dict_mut(id).unwrap();
        page.set("Rotate", i64::from(rotate.degrees()));
        page.set("CropBox", crop.to_pdf_array());

        // Boxes as the text reads, taken to where they lie on the page.
        let reads = PageGeom::new(Rect::LETTER, Some(crop), rotate.plus(turn)).from_view();
        let shown = PageGeom::new(Rect::LETTER, Some(crop), rotate).to_view();
        let word = |text: &str, x0, y0, x1, y1| {
            let rect = shown.apply_rect(reads.apply_rect(Rect::new(x0, y0, x1, y1)));
            PlacedWord::new(text, rect)
        };
        let words = [
            word("row", 130.0, 140.0, 160.0, 156.0),
            word("First", 50.0, 100.0, 110.0, 118.0),
            word("Second", 50.0, 140.0, 115.0, 156.0),
            word("line", 122.0, 100.0, 160.0, 118.0),
        ];
        let opts = InvisibleTextOpts::new()
            .with_space(CoordSpace::View)
            .with_turn(turn);
        let added = doc.add_invisible_text(id, &words, &opts).unwrap();
        assert_eq!((added.placed_words, added.placed_lines), (4, 2));
    }

    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    let pdf = pdfs::from_bytes(&bytes[..]).unwrap();
    let pages = pdf.pages().unwrap();
    for (i, (rotate, turn)) in cases.enumerate() {
        let page = pages.get(i).unwrap();
        let report = page.detect_invisible_text().unwrap();
        assert_eq!(
            report.invisible_chars, 18,
            "rotate={rotate:?} turn={turn:?}"
        );
        #[cfg(feature = "text-layout")]
        {
            // PDFium takes a line's words left to right across the page as
            // shown, so it has an upside-down line's backwards, visible text's
            // too, and `TextPage` reads as it does.
            let expected = match turn {
                Rotation::R180 => ["line First", "row Second"],
                _ => ["First line", "Second row"],
            };
            let text_page = page.text_page(TextPageOpts::default()).unwrap();
            let lines: Vec<&str> = text_page.text().lines().map(str::trim_end).collect();
            assert_eq!(lines, expected, "rotate={rotate:?} turn={turn:?}");
        }
    }
}
