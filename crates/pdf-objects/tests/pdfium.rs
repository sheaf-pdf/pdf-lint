//! pdf-objects' reading by PDFium's rules held to PDFium's own object
//! parser and getters, case by case. Each case is in `tests/pdfium`
//! (`cases.tsv`, its bytes in `cases/`, written by `cases.py`), with
//! PDFium's answer for it recorded beside it at the pinned build
//! (`chromium-N.txt`, by pdfium-oracle (`just pdfium-answers`), whose
//! README describes the kinds); here the same answer is made from what
//! the parser reads by PDFium's rules (`Parser::rules`) and what
//! [`access`]' readers read of it under [`Rules::Pdfium`], over the case's
//! own objects and nothing else, and the two must agree, but for the cases
//! `differ.tsv` names, which must still differ. Where PDFium gives a
//! surrogate alone, which a Rust string can't hold, a listed case's answer
//! here must be PDFium's with U+FFFD in each such surrogate's place, so the
//! rest of the answer is still held.
//!
//! A case is an object as written (`.obj`), with the objects after the
//! page's where it has them (`.objects`), or a whole file (`.pdf`), asked of
//! PDFium as its kind says, and so read here (the getter each answer is made
//! by is said in `cases.py`):
//! - `mediabox`: a page's `/MediaBox`, PDFium's answer the page's width and
//!   height; here [`access::numbers_of_with`], its corners put in order,
//!   and where it's none, or empty, the 612 by 792 PDFium gives a page then.
//! - `info`: the document's `/Info` dictionary, PDFium's answer the text of
//!   its entry under the key `.tag` holds; here
//!   [`access::string_for_with`], decoded by PDFium's rules
//!   (`text::pdfium::decode`).
//! - `kids`: what a page tree's `/Kids` holds, the page object 3, of 50 by
//!   60, PDFium's answer the page's size, or `no-page`; here whether the
//!   array's first element, one reference followed ([`access::direct_with`]),
//!   is object 3's dictionary.
//! - `viewer`: a file, PDFium's answer its catalog's viewer preferences and
//!   language; here each entry by the reader of its getter.
//! - `annots`: a file, PDFium's answer page 0's annotations' subtype, flags,
//!   box, border and text; here each by the reader of its getter.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use pdf_objects::access::{self, own_dict};
use pdf_objects::parse::{Body, Parser};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Unreadable, Value, Why, text};

/// A case's text or data longer than this is written by its length and
/// FNV-1a 64 hash, as the oracle writes it.
const LONG: usize = 64;

/// The set's folder.
fn set() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pdfium")
}

/// Bytes as the oracle writes them: printable ASCII as it is but `%`, any
/// other byte `%XX`; none, `%` alone; past [`LONG`] bytes, `#`, its
/// length, `:` and its hash.
fn esc(data: &[u8]) -> String {
    if data.is_empty() {
        return "%".to_string();
    }
    if data.len() > LONG {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in data {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
        return format!("#{}:{h:016x}", data.len());
    }
    let mut out = String::new();
    for &b in data {
        if (0x21..=0x7e).contains(&b) && b != b'%' {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Whether two answers are alike, word by word, numbers as `f32`s.
fn agree(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (
        a.split_whitespace().collect(),
        b.split_whitespace().collect(),
    );
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| {
            x == y
                || match (x.parse::<f32>(), y.parse::<f32>()) {
                    (Ok(x), Ok(y)) => x == y || (x.is_nan() && y.is_nan()),
                    _ => false,
                }
        })
}

/// PDFium's answer with each surrogate it gives alone written as U+FFFD,
/// as here, or `None` where it gives none. PDFium gives a surrogate alone as
/// the text has it, which the oracle writes as WTF-8: `ED`, then `A0` to
/// `BF`, then `80` to `BF`, each `%XX` as [`esc`] writes a byte. A Rust
/// string can't hold one, and `text::pdfium::decode` writes U+FFFD in its
/// place, `%EF%BF%BD`; every other byte of the answer is PDFium's.
fn lone_surrogates_as_replacement(answer: &str) -> Option<String> {
    let bytes = answer.as_bytes();
    let escaped = |at: usize| match *bytes.get(at..at + 3)? {
        [b'%', high, low] => {
            let digit = |d: u8| char::from(d).to_digit(16);
            u8::try_from((digit(high)? << 4) | digit(low)?).ok()
        }
        _ => None,
    };
    let mut out = String::with_capacity(answer.len());
    let (mut at, mut found) = (0, false);
    while at < bytes.len() {
        let three = (escaped(at), escaped(at + 3), escaped(at + 6));
        let step = if let (Some(0xED), Some(0xA0..=0xBF), Some(0x80..=0xBF)) = three {
            out.push_str("%EF%BF%BD");
            found = true;
            9
        } else {
            let step = match escaped(at) {
                Some(_) => 3,
                None => answer[at..].chars().next().map_or(1, char::len_utf8),
            };
            out.push_str(&answer[at..at + step]);
            step
        };
        at += step;
    }
    found.then_some(out)
}

/// A file's lines that aren't comments, each cut at its tabs.
fn rows(path: &Path) -> Vec<Vec<String>> {
    let text = fs::read_to_string(path).unwrap_or_default();
    (text.lines())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

/// The answers recorded at the pinned build: the set's one
/// `chromium-N.txt`.
fn recorded() -> HashMap<String, String> {
    let files: Vec<PathBuf> = (fs::read_dir(set()).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("chromium-") && name.ends_with(".txt")
        })
        .collect();
    assert_eq!(files.len(), 1, "one recorded answer file: {files:?}");
    (rows(&files[0]).into_iter())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect()
}

/// A value as PDFium's rules read it, alone.
fn value(bytes: &[u8]) -> Option<Object> {
    Parser::at(bytes, 0)
        .rules(Rules::Pdfium)
        .value(&mut ())
        .ok()
}

/// A case's objects, as PDFium's holder of a file's objects keeps them: by
/// number alone, a reference's generation unread; one whose body doesn't
/// parse damaged, as no object.
#[derive(Default)]
struct Objects(BTreeMap<u32, Option<Object>>);

impl<'o> Resolve<'o> for &'o Objects {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
        match self.0.get(&id.number) {
            None => Ok(None),
            Some(Some(object)) => Ok(Some(object)),
            Some(None) => Err(Unreadable::new(id, Why::Damaged, "it doesn't parse")),
        }
    }
}

impl Objects {
    /// The object written at `at` of `data`, by PDFium's rules: a stream's
    /// data to the `endstream` after it.
    fn read(&mut self, data: &[u8], at: usize) {
        let mut parser = Parser::at(data, at).rules(Rules::Pdfium);
        let Ok(id) = parser.header(&mut ()) else {
            return;
        };
        let object = match parser.body(id, &mut ()) {
            Ok(Body::Object(object)) => Some(object),
            Ok(Body::Stream(head)) => {
                let data = head.scanned();
                parser.stream(head, data, &mut ()).ok()
            }
            Err(_) => None,
        };
        self.0.insert(id.number, object);
    }

    /// A case's `.objects`, the objects numbered from `first` on, each
    /// followed by a line `endobj`.
    fn numbered(written: Option<&[u8]>, first: u32) -> Objects {
        let mut objects = Objects::default();
        let mut number = first;
        let mut rest = written.unwrap_or_default();
        while let Some(end) = find(rest, b"\nendobj\n") {
            let made = [
                format!("{number} 0 obj\n").as_bytes(),
                &rest[..end],
                b"\nendobj\n",
            ]
            .concat();
            objects.read(&made, 0);
            rest = &rest[end + b"\nendobj\n".len()..];
            number += 1;
        }
        objects
    }

    /// A file's objects, by its cross-reference table (`cases.py`'s
    /// `build` writes one section from 0), and its catalog's number.
    fn file(data: &[u8]) -> (Objects, ObjectId) {
        let mut objects = Objects::default();
        let start = find_last(data, b"startxref").expect("a startxref");
        let xref = std::str::from_utf8(&data[start + 9..])
            .unwrap()
            .split_whitespace()
            .next();
        let xref: usize = xref.unwrap().parse().unwrap();
        let mut lines = data[xref..].split(|&b| b == b'\n').skip(1);
        let header = std::str::from_utf8(lines.next().unwrap()).unwrap();
        let count: usize = header.split_whitespace().nth(1).unwrap().parse().unwrap();
        for line in lines.take(count) {
            let line = std::str::from_utf8(line).unwrap();
            let mut words = line.split_whitespace();
            let offset: usize = words.next().unwrap().parse().unwrap();
            if words.nth(1) == Some("n") {
                objects.read(data, offset);
            }
        }
        let trailer = find_last(data, b"trailer").expect("a trailer");
        let trailer = value(&data[trailer + 7..]).expect("a trailer dictionary");
        let root = trailer
            .as_dict()
            .and_then(|t| t.get(b"Root")?.as_reference());
        (objects, root.expect("a /Root"))
    }

    /// Object `n`'s dictionary.
    fn dict(&self, n: u32) -> &Dict {
        self.0[&n]
            .as_ref()
            .and_then(Object::as_dict)
            .expect("a dictionary")
    }
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|w| w == what)
}

fn find_last(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).rposition(|w| w == what)
}

/// The page's size from its `/MediaBox`, object 3's, the objects after the
/// page's `objects`.
fn mediabox(bytes: &[u8], objects: Option<&[u8]>) -> String {
    let objects = Objects::numbered(objects, 4);
    let written = value(bytes).unwrap_or(Object::null());
    let corners = access::numbers_of_with::<4, _, _>(
        &objects,
        &written,
        Some(ObjectId::new(3, 0)),
        Rules::Pdfium,
        &mut (),
    );
    let corners = corners
        .expect("the case's objects read")
        .map(|c| c.map(|n| n as f32));
    let (w, h) = match corners {
        Some([l, b, r, t]) => {
            let (l, r) = if l > r { (r, l) } else { (l, r) };
            let (b, t) = if b > t { (t, b) } else { (b, t) };
            if l >= r || b >= t {
                (612.0, 792.0)
            } else {
                (r - l, t - b)
            }
        }
        _ => (612.0, 792.0),
    };
    format!("{w} {h}")
}

/// The text of a dictionary's entry `key`, object `at`'s, by
/// `GetUnicodeTextFor`: decoded by PDFium's rules, empty where it's none.
fn text_for(objects: &Objects, dict: &Dict, at: u32, key: &[u8]) -> String {
    let within = Some(ObjectId::new(at, 0));
    let bytes = access::string_for_with(objects, dict, within, key, Rules::Pdfium, &mut ());
    let bytes = bytes.expect("the case's objects read");
    bytes.map_or_else(String::new, |bytes| text::pdfium::decode(bytes).text)
}

/// The text of the `/Info` dictionary's entry under `tag`, the dictionary
/// object 4, the objects after it `objects`, in pdfium-oracle's words: no
/// text at all (`no-text`, PDFium's reply of 0) where object 4 is no
/// dictionary.
fn info(bytes: &[u8], tag: &[u8], objects: Option<&[u8]>) -> String {
    let objects = Objects::numbered(objects, 5);
    let dictionary = value(bytes);
    let Some(dict) = dictionary.as_ref().and_then(Object::as_dict) else {
        return "no-text".to_string();
    };
    let text = text_for(&objects, dict, 4, tag);
    format!("text {}", esc(text.as_bytes()))
}

/// The page's size, where `/Kids` names it: its first element, one
/// reference followed, is object 3's dictionary.
fn kids(bytes: &[u8], objects: Option<&[u8]>) -> String {
    let mut objects = Objects::numbered(objects, 4);
    objects.0.insert(
        3,
        Some(Object::from(
            pdf_objects::dict! { "Type" => Object::name("Page") },
        )),
    );
    let array = value(&[&b"["[..], bytes, b"]"].concat());
    let first = array.as_ref().and_then(|a| a.as_array()?.first());
    let pages = Some(ObjectId::new(2, 0));
    let reached = first.map(|first| access::direct_with(&objects, first, pages, &mut ()));
    let reached = reached
        .transpose()
        .expect("the case's objects read")
        .flatten();
    let page =
        reached.filter(|r| r.owner.map(|o| o.number) == Some(3) && own_dict(r.object).is_some());
    match page {
        Some(_) => "50 60".to_string(),
        None => "no-page".to_string(),
    }
}

/// A file's catalog's viewer preferences and language, as the oracle asks
/// them of PDFium (`FPDF_VIEWERREF_*`, `FPDFCatalog_GetLanguage`).
fn viewer(data: &[u8]) -> String {
    let (objects, root) = Objects::file(data);
    let catalog = objects.dict(root.number);
    let read = "the case's objects read";
    let pdfium = Rules::Pdfium;
    let preferences = access::dict_for_with(
        &objects,
        catalog,
        Some(root),
        b"ViewerPreferences",
        pdfium,
        &mut (),
    );
    let preferences = preferences.expect(read);
    let bytes = |key: &[u8]| {
        preferences.and_then(|(dict, at)| {
            access::byte_string_for_with(&objects, dict, at, key, pdfium, &mut ()).expect(read)
        })
    };
    let scaling = preferences.is_none() || bytes(b"PrintScaling").as_deref() != Some(b"None");
    let copies = preferences.map_or(1, |(dict, at)| {
        let copies = access::integer_for_with(&objects, dict, at, b"NumCopies", 0, pdfium, &mut ());
        copies.expect(read)
    });
    let duplex = match preferences
        .map(|_| bytes(b"Duplex").unwrap_or_default())
        .as_deref()
    {
        Some(b"Simplex") => 1,
        Some(b"DuplexFlipShortEdge") => 2,
        Some(b"DuplexFlipLongEdge") => 3,
        _ => 0,
    };
    let range = preferences.and_then(|(dict, at)| {
        access::array_for_with(&objects, dict, at, b"PrintPageRange", pdfium, &mut ()).expect(read)
    });
    let range: Vec<String> = range.map_or_else(Vec::new, |(items, at, _)| {
        (items.iter())
            .map(|item| {
                let n = access::integer_of_with(&objects, item, at, pdfium, &mut ());
                n.expect(read).unwrap_or(0).to_string()
            })
            .collect()
    });
    let mut words = vec![
        format!("scaling {}", u8::from(scaling)),
        format!("copies {copies}"),
        format!("duplex {duplex}"),
        format!(
            "range {}",
            if range.is_empty() {
                "none".to_string()
            } else {
                range.join(",")
            }
        ),
    ];
    for key in [
        &b"Direction"[..],
        b"NonFullScreenPageMode",
        b"ViewArea",
        b"PrintArea",
    ] {
        let name = preferences.and_then(|(dict, at)| {
            access::name_for_with(&objects, dict, at, key, pdfium, &mut ()).expect(read)
        });
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            words.push(format!("{} {}", String::from_utf8_lossy(key), esc(name)));
        }
    }
    let lang = text_for(&objects, catalog, root.number, b"Lang");
    words.push(format!("lang {}", esc(lang.as_bytes())));
    words.join(" ")
}

/// Page 0's annotations, object 3's `/Annots`, as the oracle asks them of
/// PDFium (`FPDFAnnot_*`): each one's subtype, flags, box, border and text.
/// The set's annotations are of two subtypes, `/Text` and `/Square`, or of
/// one PDFium doesn't know, so that PDFium answers nothing more of them.
fn annots(data: &[u8]) -> String {
    let (objects, _) = Objects::file(data);
    let (page, read, pdfium) = (
        ObjectId::new(3, 0),
        "the case's objects read",
        Rules::Pdfium,
    );
    let annots = access::array_for_with(
        &objects,
        objects.dict(3),
        Some(page),
        b"Annots",
        pdfium,
        &mut (),
    );
    let Some((items, at, _)) = annots.expect(read) else {
        return "none".to_string();
    };
    let mut out = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let reached = access::direct_with(&objects, item, at, &mut ()).expect(read);
        // A plain dictionary alone (`ToDictionary`): not a stream's.
        let Some((Value::Dict(annot), at)) = reached.map(|r| (r.object.value(), r.owner)) else {
            continue;
        };
        let subtype = access::name_for_with(&objects, annot, at, b"Subtype", pdfium, &mut ());
        let subtype = match subtype.expect(read) {
            Some(b"Text") => 1,
            Some(b"Square") => 5,
            _ => 0,
        };
        let flags = access::integer_for_with(&objects, annot, at, b"F", 0, pdfium, &mut ());
        let flags = flags.expect(read) as u32;
        let rect =
            access::numbers_for_with::<4, _, _>(&objects, annot, at, b"Rect", pdfium, &mut ());
        let rect = rect
            .expect(read)
            .unwrap_or_default()
            .map(|n| (n as f32).to_string());
        let mut words = vec![format!(
            "idx {i} sub {subtype} flags {flags} rect {}",
            rect.join(" ")
        )];
        let border = access::array_for_with(&objects, annot, at, b"Border", pdfium, &mut ());
        if let Some((border, at, _)) = border.expect(read).filter(|(items, ..)| items.len() >= 3) {
            let widths: Vec<String> = (border[..3].iter())
                .map(|item| {
                    let width = access::f32_of_with(&objects, item, at, pdfium, &mut ());
                    width.expect(read).unwrap_or(0.0).to_string()
                })
                .collect();
            words.push(format!("border {}", widths.join(" ")));
        }
        let number = at.map_or(0, |at| at.number);
        for (key, label) in [
            (&b"Contents"[..], "contents"),
            (b"T", "author"),
            (b"NM", "nm"),
        ] {
            let text = text_for(&objects, annot, number, key);
            if !text.is_empty() {
                words.push(format!("{label} {}", esc(text.as_bytes())));
            }
        }
        out.push(words.join(" "));
    }
    if out.is_empty() {
        "none".to_string()
    } else {
        out.join(" ; ")
    }
}

#[test]
fn every_case_reads_as_pdfium_reads_it() {
    let recorded = recorded();
    let differ: HashMap<String, String> = (rows(&set().join("differ.tsv")).into_iter())
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect();
    let mut wrong = Vec::new();
    let cases = rows(&set().join("cases.tsv"));
    assert!(!cases.is_empty());
    for case in &cases {
        let (name, kind) = (&case[0], &case[1]);
        let read = |ext: &str| fs::read(set().join("cases").join(format!("{name}.{ext}"))).unwrap();
        let more = fs::read(set().join("cases").join(format!("{name}.objects"))).ok();
        let more = more.as_deref();
        let ours = match kind.as_str() {
            "mediabox" => mediabox(&read("obj"), more),
            "info" => info(&read("obj"), &read("tag"), more),
            "kids" => kids(&read("obj"), more),
            "viewer" => viewer(&read("pdf")),
            "annots" => annots(&read("pdf")),
            _ => panic!("{name}: a kind this test doesn't read, {kind}"),
        };
        let pdfium = recorded
            .get(name)
            .unwrap_or_else(|| panic!("{name}: no answer recorded"));
        match (agree(pdfium, &ours), differ.contains_key(name)) {
            (true, false) => {}
            (false, true) => {
                if let Some(replaced) = lone_surrogates_as_replacement(pdfium)
                    && !agree(&replaced, &ours)
                {
                    wrong.push(format!(
                        "{name}: PDFium {pdfium}, here {ours}, where PDFium's with \
                         each surrogate alone as U+FFFD is {replaced}"
                    ));
                }
            }
            (false, false) => wrong.push(format!("{name}: PDFium {pdfium}, here {ours}")),
            (true, true) => wrong.push(format!(
                "{name}: read as PDFium reads it, but in differ.tsv"
            )),
        }
    }
    for name in differ.keys() {
        if !cases.iter().any(|c| &c[0] == name) {
            wrong.push(format!("{name}: in differ.tsv but no case"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An `/Info` that's no dictionary gives no text at all, which
/// pdfium-oracle's `info` answers `no-text` (asked of `[ ]`), told apart
/// from a key the dictionary doesn't hold, the empty text, `text %`.
#[test]
fn an_information_entry_that_is_no_dictionary_has_no_text() {
    assert_eq!(info(b"[ ]", b"Title", None), "no-text");
    assert_eq!(info(b"<< /Author (A) >>", b"Title", None), "text %");
}

#[test]
fn a_surrogate_pdfium_gives_alone_is_u_fffd_here() {
    // A text's bytes, and PDFium's text for them as the oracle writes it, in
    // WTF-8: PDFium's answer mapped is the one made here.
    for (bytes, wtf8) in [
        (&b"\xfe\xff\xd8\x00\x00A"[..], &b"\xed\xa0\x80A"[..]),
        (b"\xfe\xff\x00A\xd8\x00", b"A\xed\xa0\x80"),
        (b"\xfe\xff\xdc\x00\x00A", b"\xed\xb0\x80A"),
        (
            b"\xfe\xff\xd8\x00\xd8\x00\xdc\x00",
            b"\xed\xa0\x80\xf0\x90\x80\x80",
        ),
        (b"\xff\xfe\x00\xd8A\x00", b"\xed\xa0\x80A"),
        (b"\xef\xbb\xbf\xed\xa0\x80A", b"\xed\xa0\x80A"),
        // The last pair, U+10FFFF, then the last low surrogate alone.
        (
            b"\xfe\xff\xdb\xff\xdf\xff\xdf\xff",
            b"\xf4\x8f\xbf\xbf\xed\xbf\xbf",
        ),
    ] {
        let pdfium = format!("text {}", esc(wtf8));
        let here = format!("text {}", esc(text::pdfium::decode(bytes).text.as_bytes()));
        assert_ne!(pdfium, here);
        assert_eq!(
            lone_surrogates_as_replacement(&pdfium).as_deref(),
            Some(&*here),
            "{pdfium}"
        );
    }
    // Each surrogate alone is one U+FFFD, in any case of hex, and nothing
    // else of the answer moves.
    assert_eq!(
        lone_surrogates_as_replacement("idx 0 \u{e9} %ed%bf%bf%ED%A0%80A b").as_deref(),
        Some("idx 0 \u{e9} %EF%BF%BD%EF%BF%BDA b")
    );
    // No surrogate: none, U+FFFD itself, the scalars either side of the
    // surrogates, a sequence cut short or not continued, a `%` and then the
    // letters ED, a long text by its hash, numbers.
    for answer in [
        "text %",
        "text %EF%BF%BDA",
        "text %ED%9F%BF",
        "text %EE%80%80",
        "text %ED%A0",
        "text %ED%A0%C0",
        "text %25ED%A0%80",
        "text #70:0123456789abcdef",
        "98.8000031 100",
    ] {
        assert_eq!(lone_surrogates_as_replacement(answer), None, "{answer}");
    }
}
