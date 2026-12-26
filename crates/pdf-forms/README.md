# pdf-forms

PDF interactive forms (ISO 32000-2, §12.7): the field tree with what each field inherits, its typed value, and its widgets, read under ISO 32000-2's rules or PDFium's as of chromium/8152; a check box or radio button field's rules for which widgets a press or a value turns on; and the appearance a text field's, a button's, or a choice field's widget without one shows, made as PDFium makes it.

`pdf-forms` operates over borrowed [pdf-objects](https://crates.io/crates/pdf-objects) `Dict` values and any `Resolve` provider without performing file I/O. It re-exports [pdf-objects](https://crates.io/crates/pdf-objects), [pdf-content-streams](https://crates.io/crates/pdf-content-streams), [pdf-semantics](https://crates.io/crates/pdf-semantics), [pdf-fonts](https://crates.io/crates/pdf-fonts), [pdf-gfx](https://crates.io/crates/pdf-gfx), and [pdf-annots](https://crates.io/crates/pdf-annots) at the crate root.

## Core Concepts

- **The form (`Form`):**
  - `Form::read` takes a catalog and gives its `/AcroForm` with the field tree read; `Form::from_dict` starts from the `/AcroForm` dictionary. The form's `/DA`, `/Q`, `/NeedAppearances`, `/SigFlags`, and whether it holds `/XFA` are read (`FormKind::read` says the kind of form a document holds as PDFium's `FPDF_GetFormType` does: none, an AcroForm, XFA beside one, or XFA that is the whole form), and its default resources' fonts (`/DR /Font`) are looked up by the name a `/DA` string gives (`Form::font`, `Form::font_names`).
  - `Form::read_on` takes the document's pages too (`FormPage`), and gives where each widget is on them (`Form::placed`): the page, the slot in its `/Annots`, the field and the widget, for each time a page lists one, a page given twice or two that share an array among them. `Widget::is_placed` tells a widget on none of them, and `Fault::WidgetInNoField` a page's widget in no field. Under `Rules::Pdfium` such a widget is adopted into one, or into a field of its own, as PDFium has it (`Widget::is_adopted`, and `Field::is_adopted` for a field a page made), and a document with no `/AcroForm` has a form of them, with no dictionary (`Form::dict`); under `Rules::Iso` it's in none, as `/Fields` is what makes a field (ISO 32000-2, §12.7.3). `Form::read` reads no page, and costs nothing for them.
  - Fields are one list, each before its kids (`Form::fields`), with the top of the tree in `Form::roots` and the fields that are terminal or have widgets in `Form::terminals`, which reaches every widget. `Form::full_name` joins partial names with periods, and `Form::find` looks a field up by that name.
  - `Form::calculation_order` gives the fields `/CO` lists in its order, those a script calculates (ISO 32000-2, §12.7.3), read when it's asked for: each an index in `Form::fields`, one listed twice given twice, a widget's field given for the widget, and what names no field of the form left out, with a `Fault`.
  - `Form::alternate_name` gives a field's `/TU`, the name a person is shown or read for it: its own, or under `Rules::Pdfium`, where it has none, its nearest ancestor's.
  - `Form::additional_actions` gives a field's `/AA`, what a keystroke, or its value being formatted, validated or calculated runs, inherited as `/TU` is, and `Form::scripts` the JavaScript actions of one of those events or of a merged widget's: each a `pdf_semantics::script::Script`, which says where the script is and gives its text, a string's or a stream's, when it's asked for. The text is the file's and untrusted; nothing here runs or parses it.
- **Fields (`Field`, `FieldType`, `FieldKind`, `FieldFlags`, `FieldValue`):**
  - A field's type (`/FT`), flags (`/Ff`), value (`/V`), default value (`/DV`), default appearance (`/DA`), quadding (`/Q`), and maximum length (`/MaxLen`) are the effective ones: its own, else its nearest ancestor's, and for `/DA` and `/Q` the form's after that; under `Rules::Pdfium`, a `/MaxLen` neither gives is the first of the field's widgets' to hold one, as PDFium reads it. `Field::dict` has what the field itself holds.
  - `Field::kind` tells a push button, check box, radio button set, text field, combo box, list box, and signature field apart by the type and flags.
  - A value is typed as it is written: a text string, a name (a button's state), an array of text strings (a list box's selection), a dictionary (a signature, with its object's number where a reference reached it, inherited or not), or a stream.
- **Widgets (`Widget`):**
  - A kid with no partial name and no kids of its own is a widget of its parent, beside a kid that is a field too under `Rules::Pdfium`, as PDFium has it, and a field of its own there under `Rules::Iso`; a terminal field with a `/Subtype /Widget` or a `/Rect` is its own widget (`Widget::is_merged`), and so is a field with a `/Kids` array and a `/Subtype /Widget`, after its kids' (`Widget::has_kids`). `Widget::annot` reads either as a `pdf_annots::Annot`: its rectangle, flags, border, `/MK`, and appearances.
- **Buttons and choices (`Field::options`, `Widget::states`, `group`; `appearance::check_box`, `radio_button`, `push_button`, `combo_box`, and `list_box`, with `text-layout`):**
  - A choice field's options and selection, and a button field's export values, are decoded when they're asked for, and a widget's on state and `/AS` with its appearances, nothing else of the widget read but, under `Rules::Pdfium`, the `/V` that stands in for an `/AS` that isn't there. A check box or radio button field's rules are pure functions of plain data: which widgets a press or a value turns on, and what each widget's `/AS` and the field's `/V` become.
  - The appearances a check box, a radio button, a push button, a combo box, or a list box with no `/AP` shows are made from plain data, or for a widget read, as PDFium as of chromium/8152 makes them, a check box's or radio button's mark drawn in ZapfDingbats. The section on buttons and choices below says how, and where each differs from PDFium.
- **A field's font (`appearance::FieldFont`, with `text-layout`):**
  - `FieldFont::find` (or `Form::field_font`, over the form's own `/DR /Font`, or `FieldFont::find_in_catalog`, over a catalog's, with no field read) reads the default resources' font a `/DA` string names with `pdf-fonts`: its codes by its encoding (WinAnsiEncoding, MacRomanEncoding, a built-in encoding with `/Differences`), its widths by `/Widths` or, for the standard 14, Adobe's metrics, but for the few characters PDFium's own faces have at another width (the Euro in Helvetica and Times, and `«`, `»`, `@`, `5` and `ø` in some of Helvetica's faces). A name the resources lack falls back to a standard 14 font by that name (`Arial` and `Helv` to Helvetica, `TiRo` to Times-Roman, `HelveticaLTStd-Bold` to Helvetica-Bold), read from the dictionary it will be written as, and is told as `Fault::FontNotInResources`.
  - `FieldFont::layout` gives `pdf-gfx`'s text layout its codes, widths, and heights, as PDFium as of chromium/8152 measures a field's lines: a descriptor's `/Ascent` and `/Descent` as given where it has a `/FontBBox`, past the box or not, and for a standard 14 font with no program and no heights of its own, those of the face PDFium draws it in. `FieldFont::res` is the resource an appearance names it by: the font's object, or its dictionary where that holds no reference; where it holds one, `FieldFont::direct` lends the dictionary for the caller to write as an object and name.
  - A font is read through the caller's `pdf_fonts::Fonts`, once for every field and page that draws in it, its faults told to each caller that wants them, and shared across widgets and threads.
- **A text field's appearance (`appearance::text`, with `text-layout`):**
  - `appearance::text` makes the appearance a text widget with no `/AP` shows, as PDFium as of chromium/8152 makes it, from plain data: a `TextField` (the text, flags, `/MaxLen`, `/Q`), a `WidgetLook` (the box, `/MK`'s background, border color and rotation, the border), a parsed `/DA`, and a font. It gives an `Appearance` (`/BBox`, `/Matrix`, the content uncompressed, and the font it needs, named by what it is), or why none could be made (`Unmade`: a character the font can't draw, at its offset in the text; no box; a number that isn't finite, or a size or box that sets the text too far out to be placed; a cap), never a `?` drawn. The font may be a `pdf_gfx::FontSet` of several, each part of the text drawn in the first that has it.
  - The text is cut into extended grapheme clusters (a character and the marks that go with it, by [unicode-segmentation](https://crates.io/crates/unicode-segmentation)), each drawn in one font and composed where the font has it so ([unicode-normalization](https://crates.io/crates/unicode-normalization)'s Normalization Form C), else as given: `e` and a combining acute accent draw as `é`, and text already composed draws as it is. A comb cell holds a cluster; a password's stars are one a character as given.
  - The background and border, then `/Tx BMC`, the clip, the color, and the text: a single line set at the box's middle by the font's heights; wrapped lines from the top, words found as PDFium finds them; comb cells from `/MaxLen` in each quadding, divided by a solid or dashed border's color; a password as `*`; an automatic size (`0 Tf`) from PDFium's sizes by its search. The five border styles as PDFium draws them (a beveled or inset border's bands with no border color too, a dashed one from its bottom left corner round); `/MK /R` at each quarter turn, through the box and the matrix.
  - `appearance::widget_text` reads a `Widget` of a text field into that data (the widget's own `/DA` and `/Q`, else the field's; a text stream's value), and `WidgetText::make` draws it in a font the caller keeps; `appearance::text_for_widget` reads the font too, for one widget, through the caller's `Fonts`. A widget's own `/DA` is parsed once, by `pdf-annots` as it reads the widget, which tells what departs in it. The functions that read a widget take the objects first, then the form, the field and the widget, the caller's fonts where a font is read, `Rules`, what to show, the budget, and the sink last.
- **The XFA copy (`xfa`, with the `xfa` feature):**
  - A form made in Adobe's designer may hold its fields twice, in `/AcroForm /Fields` and in XFA's XML. `xfa::Packets::read` finds the packets of `/XFA` (ISO 32000-2, §12.7.3), an array of names and streams or one stream, by the `Rules` given: by `Rules::Pdfium`, those `FPDF_GetXFAPacketCount` counts as of chromium/8152. None is decoded until `xfa::Packet::data` asks for it, and what's in the array that isn't a packet is a `Fault`.
  - `xfa::Xfa::read` reads the template and datasets packets. `Xfa::fields` are the template's fields and exclusion groups, and `Xfa::full_name` a field's name as an AcroForm made from the template has it (`form1[0].Row[1].cell[0]`), made when it's asked for: named objects placed among their name and unnamed ones among their kind (`#subform[1]`), counted through areas, sets of subforms and unnamed objects, a period in a name written `\.`. `Xfa::find` gives the field an AcroForm's name is of: the very one, or, where the layout repeated a row, the only one of its path (`xfa::Found`).
  - An `xfa::XfaField` says how it binds to the data (`xfa::Bind`), its tooltip and spoken text (`XfaField::alternate_text`, one or the other), and its presence, its own and in effect (`xfa::Presence`), as a field in a hidden subform is hidden. A prototype it's based on is told and not followed (`XfaField::has_prototype`). It says where its element is in the packet (`XfaField::offset`), as a node of the data does (`DataNode::offset`).
  - `xfa::Datasets` holds the data's groups and values in one list (`Datasets::nodes`), each found by its path (`Datasets::get("form1.row[1].n")`) and giving it when asked (`Datasets::path`). `xfa:dataNode`, `xfa:contentType` and `xsi:nil` are honored, repeated names keep their order, and rich text reads as its text. It's read one way whatever the rules, as PDFium without its XFA engine reads none of it.
  - `Xfa::value` gives what the data holds for a field: a text, a list's items (`xfa::XfaItems`), or why there's none that's known (`xfa::XfaValue`, `xfa::NoValue`). The template's fields are bound to the data as PDFium's XFA engine binds them: a subform to a group of its name and a field to a value of its, once each in turn, looked for in the groups around it too; a `global` name's one value; or a `dataRef` followed through names and places, and no other expression. A subform that may repeat takes as many groups as it may, its fields' values the first's; what a later field then has may be another's, and `Xfa::value_is_certain` says whether it's surely the field's own.
  - `Xfa::compare` says whether a field of the AcroForm has the value the data has for it (`xfa::Agreement`): `Same`, `Differs`, or `Untold` with why (`xfa::Untold`). Texts are compared as written, check boxes and radio buttons by which of the template's items is on. A field with a picture, or rich text, whose values differ, one the template may have past where its read stopped, one of a repeated row, one after it of a name the row may take more values of, a button whose state neither names and the like are untold, never said to differ. No script is run, so `Same` is no proof that a form shows, or was signed over, what its data says.
  - No packet, one that doesn't read, one with no data, and one read in part are told apart (`xfa::Part`, with `xfa::Unread` and `xfa::Stop` saying why). Only UTF-8 is read: UTF-16, UTF-32 and any other encoding a packet declares are told as unread. A DOCTYPE is passed over: no entity it declares is expanded and nothing is fetched, and a value that holds one is told as lost (`DataNode::is_lost`), never given in part.
  - It reads and changes nothing: no layout, no script run, no data written.
- **A fallback font (`appearance::text_with_fallback`, with `embed` and `text-layout`):**
  - `appearance::text_with_fallback` draws a value in the field's font and a TrueType program the caller opens once (`appearance::Fallback`, over `pdf_fonts::embed::Program`), each cluster in the first that has it: "Łukasz Nguyễn Ölçer" in a WinAnsi Helvetica draws `Ł` and `ễ` in the program. A cluster neither has, a CJK ideograph or an emoji against a Latin program, is refused as `appearance::text` refuses it; nothing is drawn as `.notdef`.
  - The program's codes are each two bytes, its glyph's number in the whole program, so what's drawn doesn't depend on what else the caller draws. The glyphs drawn in it are returned with their text (`appearance::MadeWithFallback::glyphs`), gathered from what's drawn alone: the caller joins every appearance's (`Glyphs::merge`) and writes one font of them (`pdf_fonts::embed::write`, or its own subset behind a `/CIDToGIDMap` stream). A value the field's font draws whole draws as `appearance::text` draws it, byte for byte, with no glyph and no second font named. `WidgetText::make_with_fallback` does the same for a widget read, and `appearance::combo_box_with_fallback`, `list_box_with_fallback`, and `push_button_with_fallback` for a choice field and a push button (whose appearances give one set of glyphs, `appearance::PushWithFallback`), with `WidgetChoice::make_with_fallback` and `WidgetPush::make_with_fallback` for theirs. The program records nothing itself, so the glyphs returned are the only record of what the font must have; a fallback that records what it draws (`pdf_gfx::ProgramFont`, or a font a `pdfs` document embeds) is drawn in by `appearance::text`, `push_button`, `combo_box`, or `list_box` (and `WidgetText::make`, `WidgetPush::make`, or `WidgetChoice::make`) directly, after the field's font in a `pdf_gfx::WithFallback`, the same content.
  - The program draws in the appearance alone: it isn't the field's `/DA` font, and a viewer that makes an appearance anew draws the value in that font whatever the default resources hold, so nothing asks for it there.
- **A font in the default resources (`default_resources::font_name`, `default_resources::register`):**
  - `default_resources::font_name` gives the name a writer puts a font object under in the form's `/DR /Font`, for a `/DA` string to name it by (ISO 32000-2, §12.7.4.3): the name wanted where it's free, `null`, or that font's already, else the first number after it that is (`Helv1` beside another font's `Helv`), never another font's. It reads the dictionary and changes nothing: the caller sets the entry, and names it in the `/DA` it writes.
  - `default_resources::register` does both for an annotation built in a font of its own ([pdf-annots](https://crates.io/crates/pdf-annots)' `BuiltAnnot::da_font`), into an object store ([pdf-objects](https://crates.io/crates/pdf-objects)' `ObjectStore`): the font written once through the cache the annotation is then written through (`BuiltAnnot::apply`), put where the form holds its fonts, and `/DA` renamed to it, every other byte as written. What it reads follows the read triage (pdf-objects' `store::dict_at` for the catalog, `store::copied` for what it copies out), all of it before anything's put, so one that fails changes nothing.
  - A made `appearance::Appearance` is written as an annotation's appearance is, made a `pdf_annots::SynthesizedAp` (`From`, with `text-layout`) and applied into a store (`SynthesizedAp::apply`).
- **Bounded, and quiet about content (`pdf_objects::limits::Budget`, `FIELD_DEPTH`, `COMB_CELLS`, `Fault`, `Error`):**
  - The walk ends within the caller's `Budget` and this crate's constants whatever the file says: a field reached twice (a cycle through `/Kids`) is left out, a tree deeper than `FIELD_DEPTH` (64) is cut there, and each field and widget costs a unit of work and what's kept of it memory, the text decoded for it with it (a string many fields or items reach by reference is kept, and charged, once for each), past what's left `Error::Budget`. A field's font is read within the same budget, what its streams decompress to charged to its memory; an appearance's text, a text stream's value and a list box's lines are charged to it too, each line a unit of work, a field's options and selection a unit of work each item, and a comb field's cells are within `COMB_CELLS` (1,024), so an empty field's dividers are bounded too.
  - Recoverable departures go to a `pdf_objects::fault::Sink` as `Fault`s; `&mut ()` collects none and reads the same form. `Debug` output is bounded: a field's value and an appearance's content print by their length, so a password field's value never prints, and a field's name, an option, a caption or a state's name never prints past its first 64 bytes. A fault's message is one line, what it quotes of the file escaped and cut at 40 bytes.

## Where it reads more, or less, than PDFium

Under `Rules::Pdfium` each entry is read as PDFium's getter for it reads it as of chromium/8152 (`pdf_objects::access`): text strings, names, and numbers as PDFium reads them, `/Fields` and `/Kids` through one reference and `/AcroForm`, `/DR` and `/MK` through two, and an inherited entry (`/FT`, `/Ff`, `/V`, `/DV`, `/DA`, `/Q`, `/TI`, `/MaxLen`) as PDFium's `GetFieldAttr` holds it, through one reference, so one that's there stops the inheritance whatever it holds, `null` and a reference to a reference among them, and only a reference to no object is inherited past. A terminal field's `/T` written as a reference is read through its chain to a string, as PDFium's form loader copies it in place. A widget's text is drawn in the color and at the size of the `/DA` it's drawn with, its own where its dictionary has one, whatever it holds, and in the font it names; where that reads empty (there's none, or it's `null`, an empty string, a value of another type, or a widget's own reference to no object or to another reference), it's black at an automatic size (a push button's captions at 12 points), in the font of the nearest `/DA` that names an object, or of the form's where that's empty too, each read through two references, as PDFium's font map names it. A button with both the push button and the radio flags is a radio button, and a field with no `/MaxLen` of its own or an ancestor's takes the first of its widgets' own (the first widget whose dictionary has the entry), where ISO 32000-2 gives the entry to fields alone. A field with no `/FT` entry of its own takes its first widget's that has one, and that widget's `/Ff`: over the type it inherits where its first kid is a field, and only where it inherits none where its first kid is a widget. Under `Rules::Iso` an entry is read through its chain of references, and an inherited entry that is null, or refers to a null object or to none, is an absent one, so the parent's is inherited (ISO 32000-2, §7.3.9). The tree itself is read as ISO 32000-2 gives it, which differs from PDFium in four ways, the first three each held by a recorded case, and the last PDFium's own way of loading a page at a time:

- **More fields.** A field's type is inherited from any ancestor (PDFium makes a terminal field only where `/FT` is its own or its parent's), a terminal field with no type or no name is still read, with a `Fault`, an element of `/Fields` or `/Kids` is followed through its chain of references up to `pdf-objects`' `HOPS` (32), and a field is found by walking down from `/Fields` (or climbing `/Parent` from a child `/Fields` lists without its root, each parent read with none of its other kids, as PDFium has it, where `Rules::Iso` reads them too) whether or not its widget's `/Parent` leads back up.
- **A widget that has kids.** A field's own dictionary with a `/Subtype /Widget` and a `/Kids` array is one of its widgets, whatever its kids are, and a field whose `/Kids` is empty is read; PDFium takes the field's kids alone for its widgets, and leaves out a field with no kid. The makers make such a widget's appearance for whoever asks, where PDFium makes none: `Widget::has_kids` tells it.
- **A type taken from a widget is the field's alone.** PDFium copies a widget's `/FT` and `/Ff` into its field's dictionary as it loads the form, so the field's named kids with no type of their own inherit them. Here each named kid is a field of its own, with what its ancestors' dictionaries hold; so it's drawn with its own value too, where PDFium draws one listed after a nameless widget as a widget of the parent.
- **Pages all at once.** PDFium adds a page's widgets to the form as it loads the page, so which it has depends on the pages a viewer has shown, and in what order; `Form::read_on` adds those of the pages it's given, in their order, and `Form::read` none.

A text field's appearance is laid out as PDFium lays it out as of chromium/8152: the sizes an automatic size is chosen from and how they're searched, the heights of the faces it draws the standard 14 in and their widths where they aren't Adobe's, each border style's inset and how it's drawn, where a line breaks, comb cells, and turns by `/MK /R`. Those rules were learnt from PDFium's sources (BSD-3-Clause), whose files are named where each rule is kept, and are held to the appearances PDFium makes for the same fields, recorded as cases; no PDFium code is copied or translated. Where an appearance differs from PDFium's, ISO 32000-2 or Acrobat's way is kept, each held by a recorded case:

- **The clip is always written,** the box less the border, as Acrobat writes it; PDFium writes it only where the text passes that box. **An empty value is an empty `/Tx BMC EMC`,** where PDFium writes none.
- **`/MaxLen` cuts only a comb field's text,** since what's drawn is the display text the caller gives, which may be longer than the value `/MaxLen` limits; PDFium cuts every text field's text. The Comb flag with no `/MaxLen`, or one that reads as 0, makes no cells and the line is one string, where PDFium writes each character as a string of its own at the same place.
- **A multiline password's lines break by its stars alone,** so they show the value's length and nothing else of it; PDFium breaks them at the value's own words, which shows where they end.
- **A font the default resources lack falls back by its name** to the standard 14 family and face it gives (`TiRo` to Times-Roman, `Cour` to Courier, `HelveticaLTStd-Bold` to Helvetica-Bold), whose widths and heights are nearer; PDFium draws every such font in a Helvetica of its own. A character the field's font has no code for is refused (`Unmade::Unencodable`), or drawn in the fallback the caller gives, where PDFium draws it in a font it adds from the machine's or writes it as another glyph's code, and a box with no height is refused (`Unmade::NoBox`), where PDFium writes a string in no font.
- **Text given decomposed is drawn composed** (`e` and a combining acute accent as `é`), where PDFium draws the letter and leaves out an accent its fonts don't know; and **a comb cell holds a grapheme cluster,** a letter and its accents together, where PDFium gives each character a cell of its own.
- **The border is read as ISO 32000-2 gives it:** from the border style dictionary over `/Border`, at the width `/W` gives, a fraction kept, and a dashed border and a comb field's dividers with the dash array given. PDFium reads `/Border` first, cuts the width to an integer, and dashes every dashed border `[3 3]`. A solid border wider than half its box covers it, where PDFium's ring leaves a hole.
- **A negative `/MK /R` turns clockwise,** as `/R` is counterclockwise (`-90` is three quarter turns); PDFium reads the rotation's size alone (`-90` as `90`).
- **A beveled border's dark band over a CMYK background is darker than it** (cyan, magenta and yellow halved, black moved halfway to full); PDFium halves every component, which draws the band lighter.
- **A text field's value is a text string or a text stream** (ISO 32000-2, §12.7.5.3); an array is no text, where PDFium draws its first element. A field whose type comes from its grandparent gets its appearance, as the tree above has it inherited.
- **Of two `Tf`, or two nonstroking colors, in a `/DA` the last is used,** as a content stream's graphics state has it; PDFium takes the first `Tf`, and the first `g`, else the first `rg`, else the first `k`. A stroking color (`G`, `RG`, `K`) never colors the text, here or in PDFium.

## Quickstart

Read a form whose text field inherits its type and default appearance from its parent:

```rust
use std::collections::BTreeMap;

use pdf_forms::pdf_objects::limits::Budget;
use pdf_forms::pdf_objects::pdf_tokenizer::Rules;
use pdf_forms::pdf_objects::{Object, ObjectId, dict};
use pdf_forms::{FieldFlags, FieldKind, FieldValue, Form, Quadding};

let (address, city, agree) = (ObjectId::new(2, 0), ObjectId::new(3, 0), ObjectId::new(4, 0));

let mut objects = BTreeMap::new();
// A field with no widget of its own: it hands its type and `/DA` down.
objects.insert(
    address,
    Object::from(dict! {
        "T" => Object::text("address"),
        "FT" => Object::name("Tx"),
        "DA" => Object::text("/Helv 9 Tf 0 0 0.502 rg"),
        "Kids" => vec![Object::from(city)],
    }),
);
// A terminal field that is its own widget.
objects.insert(
    city,
    Object::from(dict! {
        "T" => Object::text("city"),
        "Parent" => address,
        "V" => Object::text("Trenton"),
        "Q" => 2,
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(72), Object::from(700), Object::from(200), Object::from(716)],
    }),
);
objects.insert(
    agree,
    Object::from(dict! {
        "T" => Object::text("agree"),
        "FT" => Object::name("Btn"),
        "V" => Object::name("Yes"),
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(72), Object::from(680), Object::from(82), Object::from(690)],
    }),
);
let catalog = dict! {
    "Type" => Object::name("Catalog"),
    "AcroForm" => dict! {
        "Fields" => vec![Object::from(address), Object::from(agree)],
        "DA" => Object::text("/Helv 0 Tf 0 g"),
    },
};

// What reading the form may spend: the defaults of `pdf_objects::limits::Bounds`.
let mut budget = Budget::default();
let form = Form::read(&objects, &catalog, Rules::Pdfium, &mut budget).unwrap().unwrap();
assert_eq!(form.fields().len(), 3);

let city = &form.fields()[form.find("address.city").unwrap()];
assert_eq!(city.kind(), Some(FieldKind::Text));
assert_eq!(city.value(), Some(&FieldValue::Text("Trenton".into())));
assert_eq!(city.default_appearance(), Some(&b"/Helv 9 Tf 0 0 0.502 rg"[..]));
assert_eq!(city.quadding(), Quadding::Right);
assert!(!city.flags().contains(FieldFlags::MULTILINE));

// The widget is the field's own dictionary, read as an annotation.
let widget = city.widgets()[0];
assert!(widget.is_merged());
let annot = widget.annot(&objects, Rules::Pdfium, &mut budget).unwrap();
assert_eq!(annot.rect().x1, 200.0);

let agree = &form.fields()[form.find("agree").unwrap()];
assert_eq!(agree.kind(), Some(FieldKind::CheckBox));
assert_eq!(agree.value(), Some(&FieldValue::State(b"Yes")));
assert_eq!(agree.default_appearance(), Some(&b"/Helv 0 Tf 0 g"[..]));
```

Make the appearance of a text field's widget that has none, and bind what it names (`text-layout`):

```rust
use std::collections::BTreeMap;

use pdf_forms::appearance::text_for_widget;
use pdf_forms::pdf_content_streams::ResBody;
use pdf_forms::pdf_fonts::{Fonts, Std14};
use pdf_forms::pdf_gfx::Matrix;
use pdf_forms::pdf_objects::pdf_tokenizer::Rules;
use pdf_forms::Form;
use pdf_forms::pdf_objects::limits::Budget;
use pdf_forms::pdf_objects::{Object, ObjectId, Unreadable, Why, WithStreams, dict};

let (name, helv) = (ObjectId::new(2, 0), ObjectId::new(3, 0));
let mut objects = BTreeMap::new();
// A text field that is its own widget, with a value and no `/AP`.
objects.insert(
    name,
    Object::from(dict! {
        "T" => Object::text("name"),
        "FT" => Object::name("Tx"),
        "V" => Object::text("Ada"),
        "DA" => Object::text("/Helv 12 Tf 0 g"),
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(72), Object::from(700), Object::from(172), Object::from(720)],
    }),
);
objects.insert(helv, Object::from(Std14::Helvetica.dict()));
let catalog = dict! {
    "AcroForm" => dict! {
        "Fields" => vec![Object::from(name)],
        "DR" => dict! { "Font" => dict! { "Helv" => helv } },
    },
};
// A font's streams are read through the same source; these objects have none.
let source = WithStreams::new(&objects, |id: ObjectId, _| -> Result<Vec<u8>, Unreadable> {
    Err(Unreadable::new(id, Why::Damaged, "no streams".to_string()))
});

let mut budget = Budget::default();
let form = Form::read(&source, &catalog, Rules::Iso, &mut budget).unwrap().unwrap();
let field = &form.fields()[form.find("name").unwrap()];
let widget = &field.widgets()[0];
// The document's fonts, each read once for every field and page drawn in it.
let fonts = Fonts::default();
let made = text_for_widget(
    &source, &form, field, widget, &fonts, Rules::Iso, None, &mut budget, &mut (),
)
.unwrap();

// The form XObject to write as the widget's `/AP /N`: its `/BBox`, its
// `/Matrix`, its content, and in its `/Resources` each resource the content
// names, here the default resources' own font, by its object number.
let appearance = &made.appearance;
assert_eq!((appearance.bbox.width(), appearance.bbox.height()), (100.0, 20.0));
assert_eq!(appearance.matrix, Matrix::IDENTITY);
let mut resources = dict! {};
for need in &appearance.needs.0 {
    match need.res.body() {
        ResBody::Written(id) => resources.set(need.name.clone(), *id),
        // A fallback font's dictionary, which the caller writes as an object.
        other => panic!("not an object of the file: {other:?}"),
    }
}
assert_eq!(resources.len(), 1);
assert!(appearance.content.ends_with(b"(Ada) Tj\nET\nQ\nEMC\n"));
// The font was found in `/DR` under the name `/DA` gives, so `/DR` is whole.
assert!(!made.font.is_fallback());
assert_eq!(made.font_name.as_deref(), Some(&b"Helv"[..]));
```

## Buttons and choices

What follows PDFium as of chromium/8152 here, as for a text field's appearance, was learnt from PDFium's sources (BSD-3-Clause), whose files are named where each rule is kept, and is held to what PDFium makes and presses for the same fields, recorded as cases; no PDFium code is copied or translated.

- **What the read layer gives of them.** `Field::options` decodes `/Opt`: a choice field's options (`FieldOption`, an export value and the label shown for it) or a button field's export values, one for each widget. An item that is neither a text string nor a pair of them, a stream among them, keeps its place with no text, and a `Fault`; under `Rules::Pdfium` a choice field's array gives its first item as the export value and its second as the label whatever its length, each of no text where it's no string, as PDFium reads one (as of chromium/8152). `Field::option_count` is how many items `/Opt` has, none decoded, and tells a field with an `/Opt` array, even an empty one, from a field with none. `Field::top_index` is `/TI`, `Field::selected` is `/I`, and `Field::selection` the options the field's value selects, as `selected_options` finds them over plain data: `/I` where it agrees with `/V`, else the options whose export values `/V` gives, as PDFium as of chromium/8152 finds them, and none where the field has no value, whatever `/I` has. `/Opt`, `/TI`, and `/I` are each the field's own or the nearest ancestor's under either rules. `/Opt` and `/I` are found with the field and decoded only when they're asked for, within the budget of the call that asks, and one that can't be read fails the call that asks for it, not `Form::read`; `/TI`, a number, is read with the field, as `/Q` and `/MaxLen` are, and one that can't be read fails `Form::read` as theirs does. `Widget::index` is a widget's place among its field's widgets, which a button's export value and the group's rules go by. `Widget::states` reads a widget's on state, its `/AS`, and whether it has an `Off` appearance from `/AP` and `/AS` alone.
- **A group's rules (`group`).** `Group` and `GroupWidget` hold a check box or radio button field's widgets as plain data, filled by a caller from a model of its own or read by `Field::group` (none for a field that is neither). `Group::press`, `Group::states_for`, and `Group::states_for_export` say which widgets are on after a press, for a state's name, or for an export value; `Group::value` and `Group::state_name` what the field's `/V` and each widget's `/AS` become; `on_state_name` names the state a made appearance goes under. They follow PDFium as of chromium/8152 where ISO 32000-2 says less: a check box field's widgets are always in unison, and in unison a widget goes with those of its on state and export value; in a field with an `/Opt` array (`Group::has_opt`), a widget with no name for its on state is named by its index, and one whose entry is empty, or that a short `/Opt` ends before, exports `Yes`. With no `/Opt`, a widget's export value is its on state's name read as text: a text string's by its byte order mark, else UTF-8, else, where it isn't UTF-8, PDFDocEncoding (PDFium reads a name with no mark so, whether or not it's UTF-8). `Group::state_name` answers `Off` for a widget that is off, for the caller to write as a name (`pdf_annots::AnnotMut::set_appearance_state`), where PDFium sets the string `(Off)` on a widget with no `/AS`. Where PDFium departs from ISO 32000-2, the standard's rules are kept, each held by a recorded case:
  - **A radio button pressed while on turns off** where the field hasn't NoToggleToOff (ISO 32000-2, §12.7.5.2.4); PDFium never turns a radio button off by a press, reading the flag nowhere.
  - **The value is the name of the on widget's state, `Off` with none,** as `/V` and `/AS` are the same (ISO 32000-2, §12.7.5.2.3); with `/Opt`, PDFium writes the pressed widget's index whatever its state's name, and leaves `/V` as it was when a widget is turned off. A two-string `[export label]` item in a button's `/Opt` gives its first string as the export value (as `Field::options` decodes `/Opt`), whereas PDFium's `GetByteStringAt` reads an array item as empty so every such widget exports `Yes`. Where a toggle's `/AP /N` is a single stream rather than a state subdictionary, no state is read from the stream's own dictionary (defaulting to `Yes`), whereas PDFium takes the stream dictionary's first key (`/BBox`).
- **Their appearances (`text-layout`).** `appearance::check_box` and `appearance::radio_button` make a check box's and a radio button's appearances from plain data, as PDFium as of chromium/8152 makes them but for the mark: a `ToggleButton` (its caption), a `WidgetLook`, the `/DA` parsed, and the resource ZapfDingbats is drawn under; they give the normal and the down appearance of the on state and of `Off` (`ToggleAppearances`), each to be bound in its slot's state dictionary. `appearance::push_button` makes a push button's normal, rollover, and down appearances (`PushAppearances`) from a `PushButton` (its captions, and whether its highlighting calls for the pressed states) in a font or `pdf_gfx::FontSet`, as PDFium makes them. `appearance::widget_toggle` and `appearance::widget_push` read a widget into that data, and `appearance::toggle_for_widget` and `appearance::push_for_widget` make one widget's, a toggle's under the on state's name its group gives it (`group::on_state_name`); reading a toggle decodes nothing of `/Opt`, so each of a field's widgets is read in the time one takes, and what's wrong in `/Opt` is told once, by `Field::options_with` or `Field::group_with`.
  - **The mark is the ZapfDingbats glyph the caption names** (`appearance::Mark`), as ISO 32000-2's example of a check box draws it, centred on the box less its border and as large as PDFium's own shape for it (or at the size `/DA` gives); PDFium draws six shapes of its own, and its default for any other caption.
  - **An `Off` that would paint nothing isn't made,** so a widget bound from what's made has no `/Off` in its normal appearance (ISO 32000-2, §12.7.5.2.3 makes it optional); PDFium writes an empty stream.
  - **A widget's own name for its on state is kept,** in a field with `/Opt` too, so its appearance is found under the name its `/AS` gives; PDFium, making a widget's appearances anew for `/NeedAppearances` in a field with `/Opt`, names the on state by the widget's index and leaves the widget's own beside it.
  - **A push button that shows an icon is refused** (`appearance::Unmade::Icon`): no icon is drawn, and `/MK /IF` (such as `/FB true` with no icon stream) never widens the caption's clip over the border.
  - **A `/DA` size below 0 is none,** as 0 is, so a push button's caption and a combo box's text are sized to their boxes and a list box's lines set at 12; PDFium sets no font and a size of 0 for it, which shows nothing.
- **A choice field's appearance (`text-layout`).** `appearance::combo_box` makes a combo box's from a `ComboBox` (the text it shows, and whether its drop button is drawn), and `appearance::list_box` a list box's from a `ListBox` (its options' labels, a slice of any text, those selected, and the one at its top), each with a `WidgetLook`, the `/DA` parsed, and a font or `pdf_gfx::FontSet`, as PDFium as of chromium/8152 makes them: a combo box's text on one line at the left of its box less the drop button's 13 points, at `/DA`'s size or automatic, the button after it; a list box's lines from its top, each a line height below the one before, at `/DA`'s size or 12, a selected one over PDFium's blue highlight in white; `/Q` applied to neither, as PDFium applies it. `appearance::field_choice` reads what a field shows into that data, once for all its widgets (`FieldChoice`: a combo box shows the label of the option its value selects, else its value as it is), `appearance::widget_choice` reads a widget's box beside it, and `appearance::choice_for_widget` makes one widget's, with its font as a text field's (`MadeText`). A list box's lines from its top, or their bytes, past what's left of the budget are refused before anything is laid out, and a character no font draws is told with its option's index and its offset in that label (`appearance::Unmade::UnencodableOption`). Where it differs from PDFium:
  - **The text is always clipped, and an empty combo box or a list box of no option has an empty `/Tx BMC EMC`,** as a text field's (above); PDFium writes a combo box's clip only where its text passes its box, and no `/Tx` with nothing to show.
  - **A list box's lines below its box less its border aren't written,** so what's written is bounded by that box: PDFium writes every option to the last, clipped away, and nothing visible differs.
  - **The drop button can be left out** (`ComboBox::drop_button`), giving the text the whole box; PDFium always draws it. A drop button too low for its bands is drawn without them, as a beveled border's are (`pdf_gfx::Canvas::box_bands_in`).
  - **A choice field with no value shows no text and no selection.** A combo box with no `/V` shows nothing, where PDFium shows its default value (`/DV`), which ISO 32000-2 gives to a form's reset (Table 226), not to what a field shows. `/I` alone selects nothing, in a list box or a combo box, as it only tells apart the options a value selects (Table 234); PDFium selects nothing for an `/I` array alone either, but takes a number written in `/I`'s place for the selected option's index.
  - **A top index (`/TI`) below 0 is 0;** PDFium takes the number as it is, and writes an empty line above the first option.

Press a radio button and set what its group's widgets and field become:

```rust
use std::collections::BTreeMap;

use pdf_forms::pdf_objects::pdf_tokenizer::Rules;
use pdf_forms::pdf_objects::{Object, ObjectId, Stream, dict};
use pdf_forms::Form;
use pdf_forms::pdf_objects::limits::Budget;

let (answer, on) = (ObjectId::new(2, 0), ObjectId::new(3, 0));
let (yes, no) = (ObjectId::new(4, 0), ObjectId::new(5, 0));
let mut objects = BTreeMap::new();
objects.insert(on, Object::from(Stream::new(dict! { "Subtype" => Object::name("Form") }, Vec::new())));
// A radio button field of two widgets, the first on.
objects.insert(
    answer,
    Object::from(dict! {
        "T" => Object::text("answer"),
        "FT" => Object::name("Btn"),
        "Ff" => 1 << 15,
        "V" => Object::name("yes"),
        "Kids" => vec![Object::from(yes), Object::from(no)],
    }),
);
for (id, name, state) in [(yes, "yes", "yes"), (no, "no", "Off")] {
    objects.insert(
        id,
        Object::from(dict! {
            "Parent" => answer,
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(72), Object::from(700), Object::from(84), Object::from(712)],
            "AS" => Object::name(state),
            "AP" => dict! { "N" => dict! { name => on } },
        }),
    );
}
let catalog = dict! { "AcroForm" => dict! { "Fields" => vec![Object::from(answer)] } };

let mut budget = Budget::default();
let form = Form::read(&objects, &catalog, Rules::Iso, &mut budget).unwrap().unwrap();
let field = &form.fields()[form.find("answer").unwrap()];
let read = field.group(&objects, Rules::Iso, &mut budget).unwrap().expect("a radio button field");
assert_eq!(read.states(), [true, false]);

// The second pressed: the first's `/AS` becomes `Off`, the second's and the
// field's `/V` its on state.
let group = read.group();
let states = group.press(read.states(), 1);
assert_eq!(states, [false, true]);
assert_eq!(&*group.state_name(0, states[0]), b"Off");
assert_eq!(&*group.state_name(1, states[1]), b"no");
assert_eq!(&*group.value(&states), b"no");
```

## Features

- `programs` (default): forwards `programs` to `pdf-annots`, `pdf-gfx`, and `pdf-fonts`, for embedded font program metrics.
- `text-layout` (default): forwards `text-layout` to `pdf-annots` and `pdf-gfx`, and adds the `appearance` module, with [unicode-normalization](https://crates.io/crates/unicode-normalization) and [unicode-segmentation](https://crates.io/crates/unicode-segmentation).
- `embed`: forwards `embed` to `pdf-fonts` (which brings in [subsetter](https://crates.io/crates/subsetter) and [cff-font](https://crates.io/crates/cff-font)) and `pdf-gfx`; with `text-layout`, adds `appearance::text_with_fallback`. It doesn't turn `text-layout` on.
- `xfa`: adds the `xfa` module, which reads a form's XFA copy, with [quick-xml](https://crates.io/crates/quick-xml).
- `predefined-cmaps`: forwards `predefined-cmaps` to `pdf-annots`, `pdf-gfx`, and `pdf-fonts`.
- `tracing`: `debug`-level spans with numeric counts only.

## Minimum supported Rust version

Rust 1.92.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT) at your option.
