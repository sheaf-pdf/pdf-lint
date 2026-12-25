# pdf-gfx

PDF 2D geometry, bounded graphics and text state interpreter, content re-encoder, and vector/text canvas (ISO 32000-2, §8–§9, §11, §14.6), matching PDFium's content interpretation rules as of chromium/8152.

`pdf-gfx` operates over decoded content streams (`Concat`) and any [pdf-objects](https://crates.io/crates/pdf-objects) `Resolve` + `Streams` provider without performing file I/O, image pixel decoding, or rasterization. It re-exports [pdf-objects](https://crates.io/crates/pdf-objects), [pdf-color](https://crates.io/crates/pdf-color), [pdf-content-streams](https://crates.io/crates/pdf-content-streams), [pdf-semantics](https://crates.io/crates/pdf-semantics), and [pdf-fonts](https://crates.io/crates/pdf-fonts) at the crate root.

## Core Concepts

- **2D geometry & page coordinate spaces (`Point`, `Rect`, `Quad`, `Matrix`, `Rotation`, `PageGeom`):**
  - Exact quarter-turn rotations (`Rotation`), affine placement (`Matrix::onto`), and closed-form transforms between PDF PageSpace (`y` up, before `/Rotate`) and viewer ViewSpace (`(0, 0)` at top-left, `y` down, after `/Rotate`) via `PageGeom::to_view` and `PageGeom::from_view`.
  - `PageGeom::from_page` reads `/MediaBox`, `/CropBox`, `/BleedBox`, `/TrimBox`, `/ArtBox`, `/Rotate`, and `/UserUnit` from a `pdf-semantics` `Page`.
- **Bounded content & Form XObject interpreter (`interpret`, `interpret_with`, `Event`, `State`):**
  - Steps through content streams and nested Form XObjects (`Do` under `Forms::Descend` or shallow `Forms::Skip`), tracking the CTM stack (`q`/`Q`/`cm`), line style, active color spaces & patterns (`ActiveColorSpace`, `ColorValues`), `ExtGState` parameters (`gs`), paths & stroked bounds (`PathDrawn`, `Seg`), path/text/form clipping (`Clip`), placed images & effective DPI (`ImageDrawn`), shadings (`ShadingDrawn`), marked content (`Mark`, `MarkProps`, `Marks`), and placed text glyphs (`TextShow`, `Glyph`).
  - `Opts` (`Wants`) skips unselected event construction while keeping `Summary` counts and errors identical; `interpret_with` reports recoverable departures (`Fault`) to any `pdf-objects` `fault::Sink<Fault>` at zero cost when `()` is passed.
  - `FormHeader::read` and `read_with` read a Form XObject's header alone (`/Matrix`, `/BBox`, `/Resources`, `/OC`) by either rules: by PDFium's, what a `Do` draws the form by, so a caller that places or clips a form itself (an appearance, a soft mask's group) reads it as the interpreter does. `FormHeader::read_frame` reads the `/Matrix` and `/BBox` alone, for such a caller that doesn't draw with the form's resources. A form drawn says why its `/Group` didn't read where it didn't for the caller's reason (`FormUse::group_unread`), for a caller that draws by the group.
  - Each call spends the caller's `pdf-objects` `Budget` across the page and every form it draws: of its work, a unit each operator, glyph placed, and path segment painted or clipped, and a unit each 64 bytes of content interpreted, a form's again each time it's drawn; of its memory, what it holds while it runs, the page's content and each form's stream the first time it's drawn, given back as it returns, the fonts' streams and glyph outlines (as `pdf-fonts` charges them), and the path segments held at once, as they reach a new peak, and what the call keeps as it's kept (each glyph and line a `TextPage` lays out, what `encode` writes, the glyph boxes of a clip of text), a visitor charging what it keeps through `Event::budget`. Running out is `Error::Budget`, and a form's stream past the budget's `stream_bytes` is `Error::FormStream`. A form whose stream the file broke is gone without, the page drawn past it: each `Do` of it is `Kind::FormRefused` (`Refused::Unread`), and tells `Fault::FormUnread`. A form drawn 40 deep (`pdf-content-streams`' `FORM_DEPTH`, PDFium's) is refused, and saved states and open marked-content sequences stop at `STATES` and `MARKED`, 256 each (`Error::Limit`).
- **Position-independent content re-encoding (`encode`, `encode_with`, `EncodedPage`):**
  - Rewrites relative line-moving text operators (`Td`, `TD`, `T*`, `'`, `"`) across a page stream and every Form XObject it draws into standalone `Tm` + `Td` pairs so lines no longer depend on `TL` or earlier lines, while round-tripping every placed glyph, path, clip, and mark bit-for-bit.
- **Vector, XObject & text canvas (`Canvas`, `TextPiece`):**
  - Builds content streams with scoped `q`/`Q` state, inset borders in the five border styles of ISO 32000-2 §12.5.4 (`Canvas::box_border` with `BoxBorder` and `BoxBorderStyle`: solid, dashed, beveled, inset, underline), the bands of a beveled or inset border alone (`Canvas::box_bands`, or in shades of the caller's, `Canvas::box_bands_in`), rounded rectangles, circles/ellipses, placed images/Form XObjects, marked content, and `TJ`-kerned text over `pdf-content-streams`' `ContentWriter` and deferred resource naming (`Res`, `Reserved`, `ResourceNeeds`).
- **Default appearance strings (`DefaultAppearance`):**
  - Parses a `/DA` string (ISO 32000-2, §12.7.4.3), spending a `pdf-objects` `Budget` as content's lexer does, into its font resource name and size (`Tf`, with a size of exactly `0` kept as auto-size), device color (`g`/`G`, `rg`/`RG`, `k`/`K`), and text-state scalars (`Tc`, `Tw`, `Tz`, `TL`, `Tr`, `Ts`), and writes it back deterministically with `to_bytes`, so annotations and form fields share one reader and writer. `parse_with` reads the same and tells a `fault::Sink<Fault>` what departs from §12.7.4.3 at its offset in the string: one that fails to lex or passes a cap, an operator ignored for an operand missing or not finite, a `Tr` out of range, no `Tf` naming a font.
- **Positioned text page, search & multiline layout (`text-layout` feature):**
  - `TextPage` (`PageChar`, `TextLine`, `TextPageOpts`, `SearchOpts`, `TextMatch`) assembles placed glyphs into reading-order lines matching PDFium's `CPDF_TextPage` as of chromium/8152: synthetic spaces and line breaks, faux-bold duplicate suppression, `/ActualText` replacement, ligatures and other presentation forms as their letters, `unicode-bidi` visual-to-logical RTL reordering, soft-hyphen wrap detection, merged per-line selection quads (`selection_quads`), hit-testing (`char_index_at`), rectangular text extraction (`text_in_rect`), and Unicode search (`search`).
  - `layout_text` and `Canvas::text_box` (`LayoutFont`, `FontEncoder`, `TextBoxStyle`, `TextAlign`, `VerticalAlign`, `WrapMode`) perform word/character wrapping, horizontal/vertical alignment, `Tw` justification, automatic font sizing, and fixed-cell `comb` layout over `Std14`, `Font`, multi-byte `FontEncoder`, or, with `embed`, an embedded TrueType or CFF-outline OpenType program (`pdf_fonts::embed::Program`, or `ProgramFont`, which records the glyphs it encodes).
  - Text in more than one font: a `FontSet` is several faces in order of preference, every `LayoutFont` a set of one, and `WithFallback` two sets one after the other (nesting, for three or more), the second's first face under the resource given for it. Each character, or each grapheme cluster with `TextBoxStyle::clusters`, is drawn in the first face that has all of it (`face_for`, which the layout itself asks); a unit no face has is refused at the character the first face lacks. Each line tells its runs in each face (`LaidOutRun`: the face, its codes, its text, its place on the line) and its ascent and descent, the largest and smallest of the faces on it, as PDFium sets a line of two fonts as of chromium/8152; text the first face has every unit of (those past a comb's cells among them) is laid out as that face alone lays it out, and lines all in one face, outside comb cells, as that face alone lays them out. `Canvas::draw_layout_in` draws each run under its face's resource, with a `Tf` where the face changes, and returns `false` with nothing written where a face drawn in has no resource; `Canvas::text_box_in` is `Canvas::text_box` for a set, its later faces drawn under the resources the set gives them, and refuses a face drawn in that has none (`TextBoxError::NoResource`); text the first face draws whole names no other font, byte for byte as before.
  - `TextBoxStyle`'s options: the size or auto-size range, the line step or leading, the alignments, the wrapping, padding, comb cells, the clip and the rendering mode; `line_end_spaces`, which keeps the spaces a wrapped line breaks at (in its codes, its range and the width it's aligned by) and finds words, and sums a line's width, as PDFium's line breaking does; `font_heights_as_given`, which measures lines by the font's own ascent and descent, without the floors layout otherwise gives them; and `clusters`, which lays text out an extended grapheme cluster at a time, so a character and its marks are drawn in one face, fill one comb cell, and are never split across lines.

## Quickstart

Draw a clipped banner and positioned text with `Canvas`, then interpret the resulting content stream and map a glyph box into viewer coordinates:

```rust
use std::collections::BTreeMap;
use std::ops::ControlFlow;

use pdf_gfx::pdf_content_streams::{Color, Concat, Res, Reserved};
use pdf_gfx::pdf_fonts::{Fonts, Std14};
use pdf_gfx::pdf_objects::limits::Budget;
use pdf_gfx::pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams};
use pdf_gfx::{Canvas, Kind, Opts, PageGeom, Point, Rect, Rotation, interpret};

// Draw a filled rectangle and a line of Helvetica text onto a Letter page.
let mut canvas = Canvas::new();
let font = Res::dict(Std14::Helvetica.dict()).unwrap();
canvas.with_state(|c| {
    c.clip_rect(Rect::from_xywh(36.0, 700.0, 200.0, 60.0));
    c.fill_color(Color::rgb8([230, 240, 255]));
    c.fill_rect(Rect::from_xywh(36.0, 700.0, 200.0, 60.0));
});
canvas.text_at(font, 12.0, Point::new(48.0, 720.0), b"Hello");
let (bytes, needs) = canvas.finish(&Reserved::default());

// Bind the font resource generated by the canvas into `/Resources`.
let mut font_res = pdf_gfx::pdf_objects::Dict::new();
for need in &needs.0 {
    font_res.set(need.name.clone(), Std14::Helvetica.dict());
}
let mut res_dict = pdf_gfx::pdf_objects::Dict::new();
res_dict.set("Font", font_res);
let resources = Object::from(res_dict);

// Interpret the stream with zero I/O and inspect the placed glyphs.
let objects = BTreeMap::<ObjectId, Object>::new();
let streams = WithStreams::new(&objects, |id, _| {
    Err(Unreadable::new(id, Why::Damaged, "no streams"))
});
let content = Concat::new(&[&bytes]);
let mut glyph_boxes = Vec::new();
let mut budget = Budget::default();
let summary = interpret(
    streams,
    &content,
    Some(&resources),
    &Fonts::default(),
    Opts::default(),
    &mut budget,
    |event| {
        if let Kind::Text(show) = event.kind {
            glyph_boxes.extend(show.glyphs().map(|g| g.quad.bounds()));
        }
        ControlFlow::Continue(())
    },
)
.unwrap();
assert_eq!(summary.glyphs, 5);
assert!(budget.work_used() >= 5);

// Convert the first glyph's bounding box from PageSpace (`y` up) to ViewSpace (`y` down).
let geom = PageGeom::new(Rect::LETTER, None, Rotation::R0);
let in_view = geom.to_view().apply_rect(glyph_boxes[0]);
assert!(in_view.y0 < 80.0);
```

## Cargo Features

- **`programs`** *(default)*: Forwards `pdf-fonts/programs` so embedded TrueType, Type 1, CFF, and OpenType glyph outlines tighten `Glyph::quad` boxes.
- **`text-layout`** *(default)*: Enables `TextPage` reading-order assembly, `unicode-bidi` reordering, selection quads, search, and multiline `layout_text` / `Canvas::text_box` / `Canvas::text_box_in` layout, in one font or several, a character or a grapheme cluster at a time ([unicode-segmentation](https://crates.io/crates/unicode-segmentation)).
- **`predefined-cmaps`** *(optional)*: Forwards `pdf-fonts/predefined-cmaps` for bundled Adobe CJK CMaps and UCS-2 collections.
- **`embed`** *(optional)*: Forwards `pdf-fonts/embed`; with `text-layout`, a TrueType or CFF-outline OpenType program embedded in a document (`pdf_fonts::embed::Program`) is a `LayoutFont`, and `ProgramFont` lays text out in one, recording each glyph it encodes in shared `Glyphs` for the font written of them.
- **`tracing`** *(optional)*: Emits numeric [tracing](https://crates.io/crates/tracing) spans around content interpretation and re-encoding.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
