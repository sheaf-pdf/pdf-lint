//! The strings content shows, built in code: each operator the walk reads, the forms
//! it follows and how far, the resources each looks fonts up in, and what isn't read,
//! each as PDFium (chromium/8152) reads it for its text.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use pdf_content_streams::{Concat, Join, ResCx};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::object::Stream;
use pdf_objects::{Object, ObjectId, Resolve, Streams, Unreadable, Why, dict};

use super::{bytes, out_of};
use crate::*;

/// A page's budget, as the tests read within it.
const BUDGET: usize = 256 << 20;

/// What a string of `len` bytes shown is charged of the budget's memory, kept.
const fn kept(len: usize) -> usize {
    size_of::<ShownString>() + len
}

/// What a step of the walk that holds `len` bytes, a name or a string, is charged of
/// the budget's memory while the walk holds it.
const fn step(len: usize) -> usize {
    size_of::<crate::shown::Step>() + len
}

/// A file's objects in a map, each stream's data as it is but one's, which doesn't
/// read for `why`, and each object as it is but one, which doesn't read for its own.
#[derive(Default)]
struct File {
    objects: BTreeMap<ObjectId, Object>,
    failing: Option<(ObjectId, Why)>,
    unresolved: Option<(ObjectId, Why)>,
}

impl File {
    fn add(&mut self, object: impl Into<Object>) -> ObjectId {
        let id = ObjectId::new(self.objects.len() as u32 + 1, 0);
        self.objects.insert(id, object.into());
        id
    }

    /// A form whose content is `content`, with `resources` of its own where they're
    /// given.
    fn form(&mut self, content: &str, resources: Option<Object>) -> ObjectId {
        let mut form = dict! {
            "Type" => Object::name("XObject"), "Subtype" => Object::name("Form"),
        };
        if let Some(resources) = resources {
            form.set("Resources", resources);
        }
        self.add(Stream::new(form, content.as_bytes().to_vec()))
    }
}

impl<'o> Resolve<'o> for &'o File {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        let file: &'o File = self;
        if let Some((unresolved, why)) = file.unresolved
            && unresolved == id
        {
            return Err(Unreadable::new(id, why, "it doesn't read"));
        }
        Ok(file.objects.get(&id))
    }
}

impl Streams for &File {
    fn decoded(&self, id: ObjectId, limit: usize) -> Result<Cow<'_, [u8]>, Unreadable> {
        if let Some((failing, why)) = self.failing
            && failing == id
        {
            return Err(Unreadable::new(id, why, "it doesn't read"));
        }
        let Some(stream) = self.objects.get(&id).and_then(Object::as_stream) else {
            return Err(Unreadable::new(id, Why::Damaged, "no such stream"));
        };
        let data = stream.data.bytes().unwrap_or_default();
        match data.len() > limit {
            true => Err(Unreadable::new(id, Why::Limit, "past the limit")),
            false => Ok(Cow::Borrowed(data)),
        }
    }
}

/// Courier, each code its own glyph: what most tests show in.
fn courier() -> Object {
    dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Courier"),
        "Encoding" => Object::name("WinAnsiEncoding"),
    }
    .into()
}

/// Courier with `A` drawn as `glyph`, so which font shows a string can be told by its
/// text.
fn courier_as(glyph: &str) -> Object {
    dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Courier"),
        "Encoding" => dict! { "Differences" => vec![Object::from(65), Object::name(glyph)] },
    }
    .into()
}

/// What `content`, drawn with `resources`, shows over `file`, within `budget`, fonts
/// read anew.
fn walk_with(file: &File, resources: &Object, content: &str, budget: &mut Budget) -> Shown {
    let content = Concat::new(&[content.as_bytes()]);
    let fonts = Fonts::default();
    shown(
        file,
        &fonts,
        Some(resources),
        &content,
        &ResCx::none(),
        budget,
    )
}

/// [`walk_with`] a page's budget.
fn walk(file: &File, resources: &Object, content: &str) -> Shown {
    walk_with(file, resources, content, &mut bytes(BUDGET))
}

/// Each string's text, and the form it's in.
fn texts(shown: &Shown) -> Vec<(String, Option<ObjectId>)> {
    let text = |s: &ShownString| s.text().unwrap_or_else(|| "?".into());
    shown.strings.iter().map(|s| (text(s), s.form)).collect()
}

/// Each operator that shows a string shows it, at its operand, and `TJ` each string
/// of its array, its numbers passed over; `BT` and `ET` change nothing, and a string
/// shown outside them is shown, as PDFium shows it.
#[test]
fn each_operator_shows_its_string() {
    let file = File::default();
    let resources = Object::from(dict! { "Font" => dict! { "F1" => courier() } });
    let content = "/F1 12 Tf (a) Tj BT [(b) -20 1.5 (c) /N true ()] TJ 14 TL (d) ' 1 2 (e) \" ET";
    let read = walk(&file, &resources, content);
    assert!(read.is_whole());
    assert_eq!(read.text(), "abcde");
    let at: Vec<_> = read
        .strings
        .iter()
        .map(|s| &content[s.at.clone()])
        .collect();
    assert_eq!(at, ["(a)", "(b)", "(c)", "(d)", "(e)"]);
    // Each is Courier, read once.
    let font = &read.strings[0].font;
    assert!(read.strings.iter().all(|s| Arc::ptr_eq(&s.font, font)));
}

/// `Tj`'s operand as PDFium's parser reads a string of it: a name's bytes and `true`
/// and `false` as written; a number, `null`, an array or nothing shows nothing, nor
/// does an empty string. A `Tj` of two shows the last. A `TJ` of no array, or of an
/// array PDFium ends at an array inside it, shows nothing.
#[test]
fn what_an_operand_shows_is_pdfiums_string_of_it() {
    let file = File::default();
    let resources = Object::from(dict! { "Font" => dict! { "F1" => courier() } });
    let content = "/F1 12 Tf /Ab#43 Tj true Tj false Tj 12 Tj null Tj [(x)] Tj () Tj Tj \
                   (x) (y) Tj (z) TJ [(A) [(Z)] (Y)] TJ";
    let read = walk(&file, &resources, content);
    assert_eq!(read.text(), "AbCtruefalsey");
}

/// `Tf` by a name the resources' `/Font` hasn't, or whose value is no dictionary,
/// picks PDFium's stock Helvetica; a string shown before any `Tf` isn't shown, as
/// PDFium draws none; and `Tf`'s name may be a string, as PDFium reads it.
#[test]
fn a_font_the_resources_havent_is_pdfiums_stock_helvetica() {
    let mut file = File::default();
    let stream = file.add(Stream::new(courier().as_dict().unwrap().clone(), vec![]));
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier_as("B"), "S" => Object::from(stream), "N" => 5 },
    });
    let read = walk(
        &file,
        &resources,
        "(A) Tj /F9 12 Tf (A) Tj /S 9 Tf (A) Tj /N 9 Tf (A) Tj",
    );
    assert_eq!(read.text(), "AAA");
    let fonts = Fonts::default();
    for string in &read.strings {
        assert_eq!(string.font.id(), None);
        assert_eq!(string.font.kind(), fonts.stock().kind());
    }
    let read = walk(&file, &resources, "(F1) 12 Tf (A) Tj 12 12 Tf (A) Tj");
    assert_eq!(read.text(), "BA");
    assert!(read.is_whole());
}

/// `q` saves the font, `Q` restores it, and a `Q` with nothing saved is passed over;
/// `BT` keeps it.
#[test]
fn q_and_q_save_and_restore_the_font() {
    let file = File::default();
    let resources = Object::from(dict! {
        "Font" => dict! { "B" => courier_as("B"), "C" => courier_as("C") },
    });
    let read = walk(
        &file,
        &resources,
        "/B 9 Tf (A) Tj q /C 9 Tf (A) Tj Q (A) Tj BT (A) Tj ET",
    );
    assert_eq!(read.text(), "BCBB");
    let read = walk(&file, &resources, "q /B 9 Tf (A) Tj Q Q (A) Tj");
    assert_eq!(read.text(), "B", "the font before any was none");
    let read = walk(
        &file,
        &resources,
        "/B 9 Tf (A) Tj Q Q /C 9 Tf (A) Tj Q (A) Tj",
    );
    assert_eq!(read.text(), "BCC", "a Q with nothing saved is passed over");
}

/// A font PDFium doesn't load, a Type 0 font of no CIDFont, leaves the one before
/// it, or none.
#[test]
fn a_font_pdfium_doesnt_load_leaves_the_one_before() {
    let file = File::default();
    let unloaded = dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type0"),
        "Encoding" => Object::name("Identity-H"),
    };
    let resources = Object::from(dict! {
        "Font" => dict! { "B" => courier_as("B"), "T" => unloaded },
    });
    let read = walk(
        &file,
        &resources,
        "/T 9 Tf (A) Tj /B 9 Tf (A) Tj /T 9 Tf (A) Tj",
    );
    assert_eq!(read.text(), "BB");
    assert!(read.is_whole());
}

/// `gs` picks a font as `Tf` does where its ExtGState has a `/Font` array, by the
/// name its first element is read as: a name or a string picks that font, and a
/// reference to a font, as the standard has it, the stock Helvetica, as PDFium (the
/// pin) draws it. A later `Tf` picks again, a `gs` after a `Tf` picks again, and `q`
/// and `Q` save and restore what it picks.
#[test]
fn gs_picks_a_font_by_its_extgstates_font() {
    let mut file = File::default();
    let font = file.add(courier_as("D"));
    let resources = Object::from(dict! {
        "Font" => dict! { "B" => courier_as("B"), "C" => courier_as("C"), "R" => Object::from(font) },
        "ExtGState" => dict! {
            "G" => dict! { "Font" => vec![Object::name("B"), Object::from(12)] },
            "S" => dict! { "Font" => vec![Object::bytes(*b"B"), Object::from(12)] },
            "R" => dict! { "Font" => vec![Object::from(font), Object::from(12)] },
        },
    });
    let cases = [
        ("/G gs (A) Tj", "B"),
        ("(G) gs (A) Tj", "B"),
        ("/S gs (A) Tj", "B"),
        ("/R gs (A) Tj", "A"),
        ("/G gs (A) Tj /C 9 Tf (A) Tj", "BC"),
        ("/C 9 Tf (A) Tj /G gs (A) Tj /R gs (A) Tj", "CBA"),
        ("/C 9 Tf q /G gs (A) Tj Q (A) Tj", "BC"),
        ("/G gs BT (A) Tj ET", "B"),
    ];
    for (content, text) in cases {
        let read = walk(&file, &resources, content);
        assert_eq!(read.text(), text, "{content}");
        assert!(read.is_whole(), "{content}");
    }
    let read = walk(&file, &resources, "/R gs (A) Tj");
    assert_eq!(read.strings[0].font.id(), None, "the stock Helvetica");
}

/// A `gs` that sets no font changes nothing: one the resources' `/ExtGState` hasn't,
/// one whose value is a stream, not a dictionary, and one whose `/Font` is no array,
/// or a reference to nothing. One whose `/Font` names a font PDFium doesn't load
/// leaves none, where a `Tf` of it leaves the one before, so nothing's shown until a
/// font is picked again; and one whose `/Font` array is empty names none, the stock
/// Helvetica. A `gs` of a number names nothing.
#[test]
fn a_gs_that_sets_no_font_changes_nothing() {
    let mut file = File::default();
    let stream = file.add(Stream::new(
        dict! { "Font" => vec![Object::name("B"), Object::from(12)] },
        vec![],
    ));
    let array = file.add(vec![Object::name("B"), Object::from(12)]);
    let unloaded = dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type0"),
        "Encoding" => Object::name("Identity-H"),
    };
    let resources = Object::from(dict! {
        "Font" => dict! { "B" => courier_as("B"), "C" => courier_as("C"), "T" => unloaded },
        "ExtGState" => dict! {
            "M" => Object::from(stream),
            "N" => dict! { "Font" => Object::name("B") },
            "O" => dict! { "Font" => Object::reference(99) },
            "P" => dict! { "Font" => Object::from(array) },
            "U" => dict! { "Font" => vec![Object::name("T"), Object::from(12)] },
            "E" => dict! { "Font" => Vec::<Object>::new() },
            "1" => dict! { "Font" => vec![Object::name("B"), Object::from(12)] },
        },
    });
    let cases = [
        (
            "/C 9 Tf /X gs (A) Tj /M gs (A) Tj /N gs (A) Tj /O gs (A) Tj 1 gs (A) Tj",
            "CCCCC",
        ),
        ("/X gs (A) Tj /M gs (A) Tj /N gs (A) Tj", ""),
        ("/C 9 Tf /P gs (A) Tj", "B"),
        ("/C 9 Tf (A) Tj /U gs (A) Tj /C 9 Tf (A) Tj", "CC"),
        ("/C 9 Tf (A) Tj /T 9 Tf (A) Tj", "CC"),
        ("/C 9 Tf /E gs (A) Tj", "A"),
    ];
    for (content, text) in cases {
        let read = walk(&file, &resources, content);
        assert_eq!(read.text(), text, "{content}");
        assert!(read.is_whole(), "{content}");
    }
}

/// The name `gs`'s `/Font` gives is its first element as PDFium reads it as text:
/// `true` as written, an integer as PDFium holds it, in 32 bits, a real as PDFium
/// writes it, with no 0 before its point, and a name through a reference once,
/// but not twice.
#[test]
fn gs_names_a_font_as_pdfium_reads_its_first_element() {
    let mut file = File::default();
    let name = file.add(Object::name("B"));
    let twice = file.add(Object::from(name));
    let font = |first: Object| dict! { "Font" => vec![first, Object::from(12)] };
    let resources = Object::from(dict! {
        "Font" => dict! {
            "B" => courier_as("B"), "true" => courier_as("C"), "-1" => courier_as("D"),
            ".5" => courier_as("E"), "0" => courier_as("F"), "1.5" => courier_as("G"),
            "100000" => courier_as("H"),
        },
        "ExtGState" => dict! {
            "Ref" => font(Object::from(name)),
            "Twice" => font(Object::from(twice)),
            "True" => font(Object::from(true)),
            "Wraps" => font(Object::from(4_294_967_295_i64)),
            "Half" => font(Object::from(0.5)),
            "Zero" => font(Object::from(-0.0)),
            "Tenths" => font(Object::from(1.50)),
            "Whole" => font(Object::from(100_000.0)),
        },
    });
    let cases = [
        ("/Ref gs (A) Tj", "B"),
        ("/Twice gs (A) Tj", "A"),
        ("/True gs (A) Tj", "C"),
        ("/Wraps gs (A) Tj", "D"),
        ("/Half gs (A) Tj", "E"),
        ("/Zero gs (A) Tj", "F"),
        ("/Tenths gs (A) Tj", "G"),
        ("/Whole gs (A) Tj", "H"),
    ];
    for (content, text) in cases {
        let read = walk(&file, &resources, content);
        assert_eq!(read.text(), text, "{content}");
    }
}

/// A form's `gs` finds its ExtGState as any resource: in its own resources, else,
/// where they've no `/ExtGState`, the page's; and its font in its own `/Font`, the
/// stock Helvetica where that hasn't it. What a form's `gs` picks isn't kept after it.
#[test]
fn a_forms_gs_finds_its_extgstate_as_any_resource() {
    let mut file = File::default();
    let states = dict! { "G" => dict! { "Font" => vec![Object::name("B"), Object::from(12)] } };
    let own = file.form(
        "/G gs (A) Tj",
        Some(dict! { "Font" => dict! { "B" => courier_as("C") } }.into()),
    );
    let lacking = file.form(
        "/G gs (A) Tj",
        Some(dict! { "Font" => dict! { "Z" => courier() } }.into()),
    );
    let none = file.form("/G gs", None);
    let resources = Object::from(dict! {
        "Font" => dict! { "B" => courier_as("B") },
        "ExtGState" => states,
        "XObject" => dict! {
            "Own" => Object::from(own), "Lacking" => Object::from(lacking),
            "None" => Object::from(none),
        },
    });
    let read = walk(&file, &resources, "/Own Do /Lacking Do");
    assert_eq!(read.text(), "CA");
    let read = walk(&file, &resources, "/None Do (A) Tj");
    assert_eq!(
        read.text(),
        "",
        "nothing picked before the form, nor after it"
    );
}

/// A graphics state that doesn't read for a reason that's the caller's is told, and
/// what's shown after it isn't, as it may pick a font, until one is picked or `Q`
/// restores one; a font it picks that doesn't read is told as a font.
#[test]
fn a_gs_that_doesnt_read_is_told() {
    let mut file = File::default();
    let locked = file.add(dict! { "Font" => vec![Object::name("B"), Object::from(12)] });
    file.unresolved = Some((locked, Why::Locked));
    let to_unicode = file.add(Stream::new(
        dict! {},
        b"1 beginbfchar <41> <0042> endbfchar".to_vec(),
    ));
    file.failing = Some((to_unicode, Why::Locked));
    let mut font = courier().as_dict().unwrap().clone();
    font.set("ToUnicode", Object::from(to_unicode));
    let resources = Object::from(dict! {
        "Font" => dict! { "C" => courier_as("C"), "L" => font },
        "ExtGState" => dict! {
            "Locked" => Object::from(locked),
            "Font" => dict! { "Font" => vec![Object::name("L"), Object::from(12)] },
        },
    });
    let read = walk(
        &file,
        &resources,
        "/C 9 Tf q /Locked gs (A) Tj Q (A) Tj /Locked gs (A) Tj /C 9 Tf (A) Tj /Font gs (A) Tj",
    );
    assert_eq!(read.text(), "CC");
    let told: Vec<_> = (read.unread.iter())
        .map(|u| match u {
            Unread::State {
                name,
                error: Error::Unreadable(u),
            } => ("state", name.clone(), u.why),
            Unread::Font {
                name,
                error: Error::Unreadable(u),
            } => ("font", name.clone(), u.why),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        told,
        [
            ("state", b"Locked".to_vec(), Why::Locked),
            ("state", b"Locked".to_vec(), Why::Locked),
            ("font", b"L".to_vec(), Why::Locked),
        ]
    );
}

/// A simple font's `/ToUnicode` gives its codes' text; a Type 0 font's codes are
/// split as it draws them, each its `/ToUnicode`'s text.
#[test]
fn a_strings_text_is_its_fonts() {
    let mut file = File::default();
    let to_unicode = file.add(Stream::new(
        dict! {},
        b"1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <005A> endbfchar"
            .to_vec(),
    ));
    let mut simple = courier().as_dict().unwrap().clone();
    simple.set("ToUnicode", Object::from(to_unicode));
    let cmap = file.add(Stream::new(
        dict! {},
        b"1 begincodespacerange <0000> <FFFF> endcodespacerange \
          2 beginbfchar <0041> <0048> <0042> <00E9> endbfchar"
            .to_vec(),
    ));
    let descendant = file.add(dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("CIDFontType2"),
        "BaseFont" => Object::name("Foo"),
        "CIDSystemInfo" => dict! {
            "Registry" => Object::text("Adobe"), "Ordering" => Object::text("Identity"),
            "Supplement" => 0,
        },
    });
    let type0 = dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type0"),
        "BaseFont" => Object::name("Foo"), "Encoding" => Object::name("Identity-H"),
        "DescendantFonts" => vec![Object::from(descendant)], "ToUnicode" => Object::from(cmap),
    };
    let resources = Object::from(dict! { "Font" => dict! { "S" => simple, "T" => type0 } });
    let read = walk(
        &file,
        &resources,
        "/S 9 Tf (AA) Tj /T 9 Tf <00410042> Tj [<0041> 5 <0042>] TJ",
    );
    assert_eq!(
        texts(&read),
        [
            ("ZZ".into(), None),
            ("Hé".into(), None),
            ("H".into(), None),
            ("é".into(), None)
        ]
    );
    assert_eq!(read.text(), "ZZHéHé");
    // A code its font says no text of is U+FFFD in the text joined.
    let read = walk(&file, &resources, "/T 9 Tf <00410043> Tj");
    assert_eq!(read.strings[0].text(), None);
    assert_eq!(read.text(), "\u{FFFD}\u{FFFD}");
}

/// A form shows its strings where it's drawn, in the font of what draws it, a form
/// two deep too, each string said to be in its form; what a form picks isn't kept
/// after it, and its `Q` can't restore what draws it.
#[test]
fn a_forms_strings_are_shown_where_its_drawn() {
    let mut file = File::default();
    let inner = file.form("(A) Tj /C 9 Tf (A) Tj", None);
    let outer = file.form(
        "Q Q (A) Tj /X Do (A) Tj",
        Some(dict! { "XObject" => dict! { "X" => Object::from(inner) } }.into()),
    );
    let resources = Object::from(dict! {
        "Font" => dict! { "B" => courier_as("B"), "C" => courier_as("C") },
        "XObject" => dict! { "X" => Object::from(outer) },
    });
    let read = walk(&file, &resources, "/B 9 Tf /X Do (A) Tj");
    let (outer, inner) = (Some(outer), Some(inner));
    let expected = [
        ("B", outer),
        ("B", inner),
        ("C", inner),
        ("B", outer),
        ("B", None),
    ];
    let expected: Vec<_> = expected.into_iter().map(|(t, f)| (t.into(), f)).collect();
    assert_eq!(texts(&read), expected);
    assert!(read.is_whole());
}

/// A form's resources are its own, else those of what draws it; a category its own
/// haven't got, or one that's no dictionary, is the page's; one they have, without
/// the name, is the stock font.
#[test]
fn a_forms_resources_are_its_own_else_its_callers_else_the_pages() {
    let mut file = File::default();
    let b = file.add(courier_as("B"));
    let c = file.add(courier_as("C"));
    let page_font = dict! { "F1" => Object::from(b) };
    let shows = file.form("/F1 9 Tf (A) Tj", None);
    let cases: [(Object, &str); 5] = [
        // Its own, with no `/Font`: the page's.
        (dict! { "ProcSet" => vec![Object::name("PDF")] }.into(), "B"),
        // Its own `/Font` no dictionary: the page's.
        (dict! { "Font" => 7 }.into(), "B"),
        // Its own `/Font`, without `F1`: the stock font.
        (
            dict! { "Font" => dict! { "F2" => Object::from(c) } }.into(),
            "A",
        ),
        // Its own `/Font` with `F1`.
        (
            dict! { "Font" => dict! { "F1" => Object::from(c) } }.into(),
            "C",
        ),
        // No dictionary: none of its own, so what draws it's, the page's.
        (Object::from(9), "B"),
    ];
    for (own, text) in cases {
        let form = file.form("/F1 9 Tf (A) Tj", Some(own.clone()));
        let resources = Object::from(dict! {
            "Font" => page_font.clone(), "XObject" => dict! { "X" => Object::from(form) },
        });
        assert_eq!(walk(&file, &resources, "/X Do").text(), text, "{own:?}");
    }
    // A form of no resources drawn by one of its own looks up in its caller's, but a
    // category they haven't got in the page's.
    let caller = file.form(
        "/Y Do",
        Some(
            dict! {
                "XObject" => dict! { "Y" => Object::from(shows) },
                "Font" => dict! { "F1" => Object::from(c) },
            }
            .into(),
        ),
    );
    let resources = Object::from(dict! {
        "Font" => page_font.clone(), "XObject" => dict! { "X" => Object::from(caller) },
    });
    assert_eq!(walk(&file, &resources, "/X Do").text(), "C");
    let caller = file.form(
        "/Y Do",
        Some(dict! { "XObject" => dict! { "Y" => Object::from(shows) } }.into()),
    );
    let resources = Object::from(dict! {
        "Font" => page_font, "XObject" => dict! { "X" => Object::from(caller) },
    });
    assert_eq!(walk(&file, &resources, "/X Do").text(), "B");
}

/// `Do` follows a form, by its `/Subtype`, as PDFium does: an image, another
/// subtype, none, a stream written in place and what's no stream show nothing, and
/// aren't told.
#[test]
fn only_a_form_is_followed() {
    let mut file = File::default();
    let content = b"/F1 9 Tf (A) Tj".to_vec();
    let with = |subtype: Option<&str>| {
        let mut dict = dict! { "Resources" => dict! { "Font" => dict! { "F1" => courier() } } };
        if let Some(subtype) = subtype {
            dict.set("Subtype", Object::name(subtype));
        }
        Stream::new(dict, content.clone())
    };
    let image = file.add(with(Some("Image")));
    let ps = file.add(with(Some("PS")));
    let none = file.add(with(None));
    let not_a_stream = file.add(dict! { "Subtype" => Object::name("Form") });
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier() },
        "XObject" => dict! {
            "I" => Object::from(image), "P" => Object::from(ps), "N" => Object::from(none),
            "D" => Object::from(not_a_stream), "W" => Object::from(with(Some("Form"))),
            "R" => Object::reference(99),
        },
    });
    let read = walk(
        &file,
        &resources,
        "/F1 9 Tf /I Do /P Do /N Do /D Do /W Do /R Do /Q Do",
    );
    assert!(read.strings.is_empty() && read.is_whole(), "{read:?}");
}

/// A stream whose data doesn't decode for the file's own reason, damaged or through
/// a filter the reader doesn't take, a form's or one of the content given's, shows
/// nothing, and is said each time it's drawn; what's around it is read. PDFium reads
/// its data as written: a page showing `(AB)` and drawing a form under `/Filter
/// /Bogus`, or `/FlateDecode` over plain bytes, that shows `(CD)` gives AB and CD in
/// its text page at chromium/8152, where this reads AB and says the form.
#[test]
fn a_stream_that_does_not_decode_shows_nothing_and_is_said() {
    for why in [Why::Damaged, Why::Filter] {
        let mut file = File::default();
        let form = file.form("(CD) Tj", None);
        file.failing = Some((form, why));
        let resources = Object::from(dict! {
            "Font" => dict! { "F1" => courier() },
            "XObject" => dict! { "X" => Object::from(form) },
        });
        let read = walk(&file, &resources, "/F1 9 Tf (AB) Tj /X Do (EF) Tj /X Do");
        assert_eq!(read.text(), "ABEF");
        let said = |form| Unread::Undecoded {
            form,
            error: Unreadable::new(form.unwrap(), why, "it doesn't read"),
        };
        assert_eq!(read.unread, [said(Some(form)), said(Some(form))]);
        assert!(!read.is_whole());

        // One of the content given's streams, joined as none, is said first.
        let page = file.add(Stream::new(dict! {}, b"/F1 9 Tf (GH) Tj".to_vec()));
        let mut join = Join::new(&Bounds::DEFAULT);
        for stream in [page, form, page] {
            join.push_or_empty(&&file, stream, &mut Budget::default())
                .unwrap();
        }
        let content = join.finish();
        let read = shown(
            &file,
            &Fonts::default(),
            Some(&resources),
            &content,
            &ResCx::none(),
            &mut bytes(BUDGET),
        );
        let undecoded = Unread::Undecoded {
            form: None,
            error: Unreadable::new(form, why, "it doesn't read"),
        };
        assert_eq!(read.unread, [undecoded]);
        assert_eq!(read.text(), "GHGH");
    }
}

/// Forms are followed [`FORM_DEPTH`](pdf_content_streams::FORM_DEPTH) deep and no
/// deeper, the next, 41 deep, told as not followed; a form within itself too, to that
/// depth, as PDFium draws it.
#[test]
fn forms_are_followed_to_the_cap() {
    let mut file = File::default();
    let mut next = None;
    let mut ids = Vec::new();
    // Forms 1 to 41 deep, the page drawing the first, each showing its depth.
    for depth in (1..=41).rev() {
        let draws = next.map(|id| dict! { "XObject" => dict! { "X" => Object::from(id) } });
        let form = file.form(
            &format!("({}) Tj /X Do", depth % 10),
            draws.map(Object::from),
        );
        ids.push(form);
        next = Some(form);
    }
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier() },
        "XObject" => dict! { "X" => Object::from(next.unwrap()) },
    });
    let read = walk(&file, &resources, "/F1 9 Tf /X Do");
    assert_eq!(read.strings.len(), pdf_content_streams::FORM_DEPTH);
    assert_eq!(read.text(), "1234567890".repeat(4));
    assert_eq!(read.unread, [Unread::Deep { form: ids[0] }]);
    // Within as little work as the forms drawn, a unit each and one for each of its
    // two steps, the same.
    let mut budget = Bounds::DEFAULT.with_work(40 * 3).budget();
    let within = walk_with(&file, &resources, "/F1 9 Tf /X Do", &mut budget);
    assert_eq!(
        (texts(&within), &within.unread),
        (texts(&read), &read.unread)
    );
    assert_eq!(budget.work_remaining(), 0);
    // Within itself: drawn 40 deep, the 41st told.
    let mut file = File::default();
    let font = dict! { "F1" => courier() };
    let itself = file.form("/F1 9 Tf (A) Tj /X Do", None);
    let own = dict! { "Font" => font.clone(), "XObject" => dict! { "X" => Object::from(itself) } };
    file.objects
        .get_mut(&itself)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set("Resources", own);
    let resources = Object::from(dict! { "XObject" => dict! { "X" => Object::from(itself) } });
    let read = walk(&file, &resources, "/X Do");
    assert_eq!(read.text(), "A".repeat(40));
    assert_eq!(read.unread, [Unread::Deep { form: itself }]);
}

/// Forms are drawn as many times a call as its budget's work, a unit each and a unit
/// for each step of it walked, and no more, a form a form draws among them, each past
/// it told as not followed; forms that each draw another twice, 40 deep, are drawn so
/// far and stop, on the work or on the memory each string kept is charged.
#[test]
fn forms_are_drawn_as_many_times_as_the_budget_allows() {
    let mut file = File::default();
    let inner = file.form("(B) Tj", None);
    let outer = file.form(
        "(A) Tj /Y Do",
        Some(dict! { "XObject" => dict! { "Y" => Object::from(inner) } }.into()),
    );
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier() },
        "XObject" => dict! { "X" => Object::from(outer) },
    });
    // The outer form's two steps and the inner's one: what draws the outer, the
    // inner and the outer again.
    let mut budget = Bounds::DEFAULT.with_work(3 + 2 + 3).budget();
    let read = walk_with(&file, &resources, "/F1 9 Tf /X Do /X Do /X Do", &mut budget);
    assert_eq!(read.text(), "ABA");
    let many = |form| Unread::Many { form };
    assert_eq!(read.unread, [many(inner), many(outer)]);
    assert_eq!(budget.work_remaining(), 0);
    // Twice in each, 40 deep: 2 to the 40 uses, cut where the work runs out.
    let mut file = File::default();
    let twice = file.form("/F1 9 Tf (A) Tj /X Do /X Do", None);
    let own = dict! { "Font" => dict! { "F1" => courier() }, "XObject" => dict! { "X" => Object::from(twice) } };
    file.objects
        .get_mut(&twice)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set("Resources", own.clone());
    let own = Object::from(own);
    let mut budget = Bounds::DEFAULT.with_work(1 << 16).budget();
    let read = walk_with(&file, &own, "/X Do", &mut budget);
    // A unit each draw and one for each of its four steps; a string each draw.
    assert_eq!(read.strings.len(), (1 << 16) / 5);
    assert!(read.unread.contains(&Unread::Many { form: twice }));
    // Each deepest draw, 41 deep, is past the depth; the rest, past the work.
    let deep = Unread::Deep { form: twice };
    let many = Unread::Many { form: twice };
    assert!(read.unread.iter().all(|u| *u == deep || *u == many));
    // Or where the memory the strings are charged runs out first, the form's content
    // and the steps held once, while the walk lasts.
    let form = "/F1 9 Tf (A) Tj /X Do /X Do";
    let held = step(1) + form.len() + step(2) + 3 * step(1);
    let limit = held + 1000 * kept(1);
    let mut budget = bytes(limit);
    let read = walk_with(&file, &own, "/X Do", &mut budget);
    assert_eq!(read.strings.len(), 1000);
    let out = Unread::Strings {
        form: Some(twice),
        at: 9..12,
        error: out_of(limit, kept(1), limit),
    };
    assert_eq!(read.unread.last(), Some(&out));
    assert!(read.unread.iter().all(|u| *u == deep || *u == out));
    // The 1,001st draw is drawn; its string isn't kept, and the walk stops there.
    assert_eq!(budget.work_used(), 1001 * 5);
    assert_eq!(budget.memory_used(), 1000 * kept(1));
}

/// A form whose stream doesn't read for a reason that's the caller's is told, with
/// why, never passed over; what's drawn after it is read.
#[test]
fn a_form_that_doesnt_read_is_told() {
    for why in [Why::Locked, Why::Capped, Why::Source] {
        let mut file = File::default();
        let form = file.form("(B) Tj", None);
        let other = file.form("(C) Tj", None);
        file.failing = Some((form, why));
        let resources = Object::from(dict! {
            "Font" => dict! { "F1" => courier() },
            "XObject" => dict! { "X" => Object::from(form), "Y" => Object::from(other) },
        });
        let read = walk(&file, &resources, "/F1 9 Tf (A) Tj /X Do /Y Do /X Do");
        assert_eq!(read.text(), "AC");
        let told = |unread: &Unread| match unread {
            Unread::Form {
                name,
                form: Some(id),
                error: Error::Unreadable(u),
            } => (name.clone(), *id, u.why),
            other => panic!("{other:?}"),
        };
        let told: Vec<_> = read.unread.iter().map(told).collect();
        assert_eq!(
            told,
            [(b"X".to_vec(), form, why), (b"X".to_vec(), form, why)]
        );
    }
}

/// A font that doesn't read for a reason that's the caller's is told, and what's
/// shown in it isn't, until another is picked or `Q` restores one.
#[test]
fn a_font_that_doesnt_read_is_told() {
    let mut file = File::default();
    let to_unicode = file.add(Stream::new(
        dict! {},
        b"1 beginbfchar <41> <0042> endbfchar".to_vec(),
    ));
    let mut locked = courier().as_dict().unwrap().clone();
    locked.set("ToUnicode", Object::from(to_unicode));
    file.failing = Some((to_unicode, Why::Locked));
    let resources = Object::from(dict! { "Font" => dict! { "F1" => courier(), "L" => locked } });
    let read = walk(
        &file,
        &resources,
        "/F1 9 Tf (A) Tj q /L 9 Tf (A) Tj Q (C) Tj /L 9 Tf (D) Tj",
    );
    assert_eq!(read.text(), "AC");
    let told: Vec<_> = (read.unread.iter())
        .map(|u| match u {
            Unread::Font {
                name,
                error: Error::Unreadable(u),
            } => (name.clone(), u.why),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        told,
        [(b"L".to_vec(), Why::Locked), (b"L".to_vec(), Why::Locked)]
    );
}

/// A font, a form, the steps the walk reads and a string kept are charged to the
/// budget: a font once a call, a form's content and the steps once a call, while the
/// walk holds them, a string as it's kept. One past what's left is told, and what's
/// shown in it isn't; what's within it after is read. A string past it is told, and
/// the walk stops there.
#[test]
fn what_s_past_the_budget_is_told() {
    let mut file = File::default();
    // A map, and a form's content, each longer than a string kept costs.
    let map = [
        &b"1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <0042> endbfchar"[..],
        &[b' '; 512],
    ]
    .concat();
    let to_unicode = file.add(Stream::new(dict! {}, map.clone()));
    let mut mapped = courier().as_dict().unwrap().clone();
    mapped.set("ToUnicode", Object::from(to_unicode));
    let c = format!("(C) Tj{}", " ".repeat(kept(1)));
    let form = file.form(&c, None);
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier(), "M" => mapped },
        "XObject" => dict! { "X" => Object::from(form) },
    });
    let content = "/M 9 Tf (A) Tj /F1 9 Tf /X Do /X Do /M 9 Tf (A) Tj";
    // What the walk holds while it runs: the page's steps, each `Tf`, `Tj` and `Do`,
    // and the form's content and its one step.
    let page = 6 * step(1) + step(2);
    let held = page + c.len() + step(1);
    let mut budget = bytes(BUDGET);
    let read = walk_with(&file, &resources, content, &mut budget);
    assert_eq!(read.text(), "BCCB");
    assert_eq!(budget.memory_used(), map.len() + 4 * kept(1));
    assert_eq!(budget.work_used(), 2 * 2);
    // Too little for the font: it's told each time it's picked, the forms read.
    let less = map.len() - 1;
    let mut budget = bytes(less);
    let read = walk_with(&file, &resources, content, &mut budget);
    assert_eq!(read.text(), "CC");
    let font = |used| Unread::Font {
        name: b"M".to_vec(),
        error: out_of(used, less - used + 1, less),
    };
    let forms = c.len() + step(1) + 2 * kept(1);
    assert_eq!(read.unread, [font(page), font(page + forms)]);
    assert_eq!(budget.memory_remaining(), less - 2 * kept(1));
    // Enough for the font, the page's steps and the strings, and a byte short of the
    // form's content: it's told each time it's drawn.
    let short = page + map.len() + kept(1) + c.len() - 1;
    let mut budget = bytes(short);
    let read = walk_with(&file, &resources, content, &mut budget);
    assert_eq!(read.text(), "BB");
    let unread = Unread::Form {
        name: b"X".to_vec(),
        form: Some(form),
        error: out_of(short - (c.len() - 1), c.len(), short),
    };
    assert_eq!(read.unread, [unread.clone(), unread]);
    assert_eq!(budget.memory_used(), map.len() + 2 * kept(1));
    // Enough for all of it: what's held is given back.
    let enough = held + map.len() + 4 * kept(1);
    let mut budget = bytes(enough);
    let read = walk_with(&file, &resources, content, &mut budget);
    assert_eq!(read.text(), "BCCB");
    assert_eq!(read.unread, []);
    assert_eq!(budget.memory_remaining(), held);
    // A byte less: the last string isn't kept, and that's told where it's written.
    let mut budget = bytes(enough - 1);
    let read = walk_with(&file, &resources, content, &mut budget);
    assert_eq!(read.text(), "BCC");
    let last = content.rfind("(A)").unwrap();
    let strings = Unread::Strings {
        form: None,
        at: last..last + 3,
        error: out_of(enough - kept(1), kept(1), enough - 1),
    };
    assert_eq!(read.unread, [strings]);
    assert_eq!(budget.memory_remaining(), held + kept(1) - 1);
    // Too little for the page's steps: they stop at the operation past it, which is
    // told, and what's before it is read.
    let long = "B".repeat(kept(1));
    let content = format!("/F1 9 Tf (A) Tj ({long}) Tj (A) Tj");
    let limit = step(2) + step(1) + kept(1);
    let mut budget = bytes(limit);
    let read = walk_with(&file, &resources, &content, &mut budget);
    assert_eq!(read.text(), "A");
    let at = content.find("(B").unwrap();
    let steps = Unread::Steps {
        form: None,
        at,
        error: out_of(step(2) + step(1), step(long.len()), limit),
    };
    assert_eq!(read.unread, [steps]);
    assert_eq!(budget.memory_used(), kept(1));
    // A form past the budget's `stream_bytes` is refused alone, the rest read.
    let mut budget = Bounds::DEFAULT.with_stream_bytes(5).budget();
    let read = walk_with(&file, &resources, "/F1 9 Tf /X Do (A) Tj", &mut budget);
    assert_eq!(read.text(), "A");
    match &read.unread[..] {
        [
            Unread::Form {
                form: f,
                error: Error::Unreadable(u),
                ..
            },
        ] => {
            assert_eq!((*f, u.id, u.why), (Some(form), form, Why::Limit));
        }
        other => panic!("{other:?}"),
    }
}

/// A form drawn many times is read once a walk, and its content and its steps
/// charged to the budget's memory once, while the walk holds them, and given back as
/// the walk returns: a budget whose memory holds them once holds every draw. A byte
/// less, and the last string kept is past it.
#[test]
fn a_form_drawn_many_times_is_held_once() {
    let mut file = File::default();
    let c = "(C) Tj";
    let form = file.form(c, None);
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier() },
        "XObject" => dict! { "X" => Object::from(form) },
    });
    let content = format!("/F1 9 Tf {}", "/X Do ".repeat(100));
    // The page's steps (`Tf`, and each `Do`), the form's content and its one step,
    // and the strings kept.
    let steps = step(2) + 100 * step(1) + step(1);
    let need = steps + c.len() + 100 * kept(1);
    let mut budget = bytes(need);
    let read = walk_with(&file, &resources, &content, &mut budget);
    assert_eq!(read.unread, []);
    assert_eq!(read.text(), "C".repeat(100));
    assert_eq!(budget.memory_used(), 100 * kept(1));
    let mut budget = bytes(need - 1);
    let read = walk_with(&file, &resources, &content, &mut budget);
    assert_eq!(read.text(), "C".repeat(99));
    let strings = Unread::Strings {
        form: Some(form),
        at: 0..3,
        error: out_of(need - kept(1), kept(1), need - 1),
    };
    assert_eq!(read.unread, [strings]);
}

/// A second page's walk over the same fonts is charged for each it picks again, as
/// the first was: what each page costs is the same whichever read a font first.
#[test]
fn each_page_is_charged_for_its_fonts() {
    let mut file = File::default();
    let map =
        b"1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <0042> endbfchar";
    let to_unicode = file.add(Stream::new(dict! {}, map.to_vec()));
    let font = file.add(dict! {
        "Type" => Object::name("Font"), "Subtype" => Object::name("Type1"),
        "BaseFont" => Object::name("Courier"),
        "ToUnicode" => Object::from(to_unicode),
    });
    let resources = Object::from(dict! { "Font" => dict! { "F1" => Object::from(font) } });
    let content = Concat::new(&[b"/F1 9 Tf (A) Tj /F1 9 Tf (A) Tj"]);
    let fonts = Fonts::default();
    let page = map.len() + 2 * kept(1);
    // The steps a walk holds while it runs, given back as it returns.
    let steps = 2 * step(2) + 2 * step(1);
    let mut budget = bytes(2 * page + steps);
    for _ in 0..2 {
        let read = shown(
            &file,
            &fonts,
            Some(&resources),
            &content,
            &ResCx::none(),
            &mut budget,
        );
        assert_eq!(read.text(), "BB");
        assert!(read.is_whole());
    }
    assert_eq!(budget.memory_remaining(), steps);
    let read = shown(
        &file,
        &fonts,
        Some(&resources),
        &content,
        &ResCx::none(),
        &mut budget,
    );
    assert_eq!(read.text(), "");
    let past = Unread::Font {
        name: b"F1".to_vec(),
        error: out_of(2 * page + steps, map.len(), 2 * page + steps),
    };
    assert_eq!(read.unread, [past.clone(), past]);
}

/// Content that doesn't lex past a point is read to there, and that's told, for the
/// content given and for a form, whose caller reads on after it.
#[test]
fn content_read_as_far_as_it_lexes_is_told() {
    let mut file = File::default();
    let form = file.form("(B) Tj (C", None);
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier() },
        "XObject" => dict! { "X" => Object::from(form) },
    });
    let read = walk(&file, &resources, "/F1 9 Tf /X Do (A) Tj [(D) (E");
    assert_eq!(texts(&read), [("B".into(), Some(form)), ("A".into(), None)]);
    let kinds: Vec<_> = (read.unread.iter())
        .map(|u| match u {
            Unread::Content { form, error } => (*form, error.kind),
            other => panic!("{other:?}"),
        })
        .collect();
    use pdf_content_streams::ErrorKind;
    assert_eq!(
        kinds,
        [(Some(form), ErrorKind::String), (None, ErrorKind::String)]
    );
    // Past a cap of the content's.
    let past = format!(
        "/F1 9 Tf (A) Tj {}(B) Tj",
        "1 ".repeat(pdf_content_streams::OPERANDS)
    );
    let read = walk_with(&file, &resources, &past, &mut bytes(BUDGET));
    assert_eq!(read.text(), "A");
    assert!(
        matches!(&read.unread[..], [Unread::Content { form: None, error }] if error.kind == pdf_content_streams::ErrorKind::Operands)
    );
}

/// A form's content is lexed with its own color spaces where its resources name
/// some, else the page's, so an inline image in it ends where PDFium ends it.
#[test]
fn a_forms_inline_images_end_by_its_own_color_spaces() {
    let mut file = File::default();
    // Four components of a byte each: the image's data runs past the content, where
    // with the page's, which haven't the space, it ends at its `EI`.
    let spaces = dict! {
        "ColorSpace" => dict! {
            "CS0" => vec![Object::name("Pattern"), Object::name("DeviceRGB")],
        },
    };
    let image = "BI /W 2 /H 1 /BPC 8 /CS /CS0 ID (A) Tj EI (B) Tj";
    let own = file.form(image, Some(spaces.into()));
    let none = file.form(image, Some(dict! { "ProcSet" => 1 }.into()));
    let resources = Object::from(dict! {
        "Font" => dict! { "F1" => courier() },
        "XObject" => dict! { "O" => Object::from(own), "N" => Object::from(none) },
    });
    let read = walk(&file, &resources, "/F1 9 Tf /O Do /N Do");
    assert_eq!(texts(&read), [("B".into(), Some(none))]);
    let kind = pdf_content_streams::ErrorKind::InlineImage;
    assert!(
        matches!(&read.unread[..], [Unread::Content { form, error }] if *form == Some(own) && error.kind == kind),
        "{read:?}"
    );
}

/// A `Debug` of what's shown gives a string of 2,000 bytes, and the names
/// of a font, a form and a graphics state of 100, never whole (the crate's
/// bound, `hygiene`). Content's names are read to 255 bytes, as PDFium reads
/// them, so a longer one names no resource.
#[test]
fn a_debug_of_whats_shown_is_bounded() {
    let long = crate::hygiene::long();
    let name = |tag: &str| format!("{tag}{}", &long[long.len() - 99..]);
    let (font, form_name, state_name) = (name("F"), name("X"), name("G"));
    let mut file = File::default();
    let form = file.form(&format!("({long}) Tj"), None);
    file.failing = Some((form, Why::Locked));
    let state = file.add(dict! { "Font" => vec![Object::name(font.as_str()), Object::from(9)] });
    file.unresolved = Some((state, Why::Locked));
    let resources = Object::from(dict! {
        "Font" => dict! { font.as_str() => courier() },
        "XObject" => dict! { form_name.as_str() => Object::from(form) },
        "ExtGState" => dict! { state_name.as_str() => Object::from(state) },
    });
    let read = walk(
        &file,
        &resources,
        &format!("/{font} 9 Tf ({long}) Tj /{form_name} Do /{state_name} gs"),
    );
    assert_eq!(read.text(), long);
    assert_eq!(read.unread.len(), 2);
    for (what, printed) in [
        ("Shown", format!("{read:?}")),
        ("ShownString", format!("{:?}", read.strings[0])),
        ("Unread", format!("{:?}", read.unread)),
    ] {
        crate::hygiene::bounded(what, &printed);
    }
}

/// What's shown can be kept and shared across threads.
#[test]
fn whats_shown_is_send_and_sync() {
    fn held<T: Send + Sync>() {}
    held::<Shown>();
    held::<ShownString>();
    held::<Unread>();
}
